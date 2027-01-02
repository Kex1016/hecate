//! **Memento**'s side in the shell (plan part 6): the `recorder` service runs `hecate-memento`
//! for a recording and for the replay buffer, follows their events, and keeps the state the bar,
//! the region tool, the pad and Lens (C3) read. No QML state file: the state is this service's,
//! and `hecate-shell msg recorder status` prints it.
//!
//! - A **recording** is one `hecate-memento record` child, started by [`Command::Start`] and
//!   stopped by [`Command::Stop`] (`stop` on its stdin; it finishes the file and exits). Pause
//!   and resume go the same way.
//! - The **replay buffer** is one `hecate-memento replay` child on the focused screen, running
//!   while Settings › recording has it on and restarted when its settings change.
//!   [`Command::SaveClip`] makes it write the last moments to a clip. It holds encoded packets
//!   in its own memory; this service never sees a frame.
//! - Each child is started without `kill_on_drop`: if this service or the whole shell goes
//!   away, its stdin closes and Memento finishes the file by itself.
//! - A finished recording or clip is a notification with "open" and "show in folder" (board
//!   CaptureMarks), and lands in [`State::saved`] for Lens's library.
//!
//! The replay buffer's own capture session doesn't hold idle off (it would never lock):
//! [`replay_pid`] is what the idle rules leave out. A recording's session does, by S3's rule for
//! any capture (`panels/lock/idle.rs`).

pub mod options;
pub mod target;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt;
use hecate_memento_model::{self as model, Codec, Event, Mode};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdin;
use tokio::sync::mpsc;

use super::dbus;
use super::hub::{Io, Service, Status, bus};
use crate::config::schema::ScreenRecord;
pub use options::{Key, Request};

/// The replay buffer's pid while it runs (0: none).
static REPLAY_PID: AtomicI32 = AtomicI32::new(0);

/// The replay buffer's process, which the idle rules leave out: an armed buffer is not a
/// recording, and holding idle off for it would keep the screen from ever locking.
pub fn replay_pid() -> Option<i32> {
    let p = REPLAY_PID.load(Ordering::Relaxed);
    (p > 0).then_some(p)
}

/// `$HECATE_MEMENTO` (tests), else `hecate-memento` from `$PATH`.
fn program() -> std::ffi::OsString {
    std::env::var_os("HECATE_MEMENTO").unwrap_or_else(|| "hecate-memento".into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Memento is setting up (the capture, the encoder).
    Starting,
    Running,
    /// Told to stop; finishing the file.
    Stopping,
}

/// The recording that runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Recording {
    pub request: Request,
    pub phase: Phase,
    /// The file it writes.
    pub path: Option<String>,
    /// When frames started going to the file.
    pub started: Option<Instant>,
    pub paused_at: Option<Instant>,
    /// Time spent paused before `paused_at`.
    pub paused_for: Duration,
    /// The encoder (`vah264enc`, `x264enc`) and the codec really used.
    pub encoder: String,
    pub codec: Option<Codec>,
    /// Why that isn't what Settings asked for.
    pub fallback: Option<String>,
    pub size: Option<(u32, u32)>,
    pub system_audio: bool,
    pub microphone: bool,
}

impl Recording {
    pub fn paused(&self) -> bool {
        self.paused_at.is_some()
    }

    /// Time recorded so far, pauses left out.
    pub fn elapsed(&self, now: Instant) -> Duration {
        let Some(started) = self.started else {
            return Duration::ZERO;
        };
        let paused = self.paused_for
            + self
                .paused_at
                .map_or(Duration::ZERO, |p| now.saturating_duration_since(p));
        now.saturating_duration_since(started).saturating_sub(paused)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum ReplayPhase {
    #[default]
    Off,
    Starting,
    /// Keeping the last moments.
    Armed,
    /// Gave up after a few tries; another try comes with the next settings change.
    Failed(String),
}

/// The replay buffer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Replay {
    pub phase: ReplayPhase,
    /// The length Settings asks for, seconds.
    pub seconds: u32,
    /// The screen it keeps.
    pub output: Option<String>,
    /// What it holds now.
    pub held_seconds: f64,
    pub held_bytes: u64,
    /// A clip is being written.
    pub saving: bool,
    pub encoder: String,
    pub fallback: Option<String>,
}

impl Replay {
    pub fn armed(&self) -> bool {
        self.phase == ReplayPhase::Armed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Recording,
    Clip,
}

/// A finished file.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    pub kind: Kind,
    pub path: String,
    pub seconds: f64,
    pub bytes: u64,
}

/// How many finished files [`State::saved`] keeps.
const SAVED: usize = 20;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub recording: Option<Recording>,
    pub replay: Replay,
    /// Finished recordings and clips of this session, newest last.
    pub saved: Vec<Saved>,
    /// The last thing that failed, with a serial so the same words twice still count.
    pub error: Option<(u64, String)>,
}

impl State {
    /// What the record key does now.
    pub fn key(&self) -> Key {
        options::record_key(self.recording.is_some(), self.replay.armed())
    }

    /// `hecate-shell msg recorder status`.
    pub fn json(&self, now: Instant) -> serde_json::Value {
        let rec = self.recording.as_ref().map(|r| {
            serde_json::json!({
                "what": r.request.label,
                "phase": format!("{:?}", r.phase).to_lowercase(),
                "paused": r.paused(),
                "seconds": r.elapsed(now).as_secs_f64(),
                "path": r.path,
                "encoder": r.encoder,
                "codec": r.codec.map(Codec::id),
                "fallback": r.fallback,
                "size": r.size.map(|(w, h)| format!("{w}x{h}")),
                "system_audio": r.system_audio,
                "microphone": r.microphone,
            })
        });
        let phase = match &self.replay.phase {
            ReplayPhase::Off => "off".to_owned(),
            ReplayPhase::Starting => "starting".to_owned(),
            ReplayPhase::Armed => "armed".to_owned(),
            ReplayPhase::Failed(e) => format!("failed: {e}"),
        };
        serde_json::json!({
            "recording": rec,
            "replay": {
                "phase": phase,
                "seconds": self.replay.seconds,
                "output": self.replay.output,
                "held_seconds": self.replay.held_seconds,
                "held_bytes": self.replay.held_bytes,
                "saving": self.replay.saving,
                "encoder": self.replay.encoder,
                "fallback": self.replay.fallback,
            },
            "saved": self.saved.iter().map(|s| serde_json::json!({
                "kind": if s.kind == Kind::Clip { "clip" } else { "recording" },
                "path": s.path,
                "seconds": s.seconds,
                "bytes": s.bytes,
            })).collect::<Vec<_>>(),
            "error": self.error.as_ref().map(|(_, e)| e),
        })
    }
}

#[derive(Debug)]
pub enum Command {
    /// Start a recording (ignored while one runs).
    Start(Request),
    /// Stop the recording; it finishes its file.
    Stop,
    Pause,
    Resume,
    TogglePause,
    /// Write the replay buffer's last moments to a clip.
    SaveClip,
    /// The record key: stop the recording, else save a clip, else record this.
    Key(Request),
}

/// Which child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Recording,
    Replay,
}

/// What a notification says (and the file its buttons open).
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub summary: String,
    pub body: String,
    pub path: Option<String>,
    pub critical: bool,
}

/// A path as a toast shows it: the home folder as `~`.
fn tilde(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match path.strip_prefix(&home) {
        Some(rest) if !home.is_empty() && rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_owned(),
    }
}

/// Apply one of Memento's events to the state. Pure: returns what to tell the user.
pub fn apply(state: &mut State, who: Who, event: Event, now: Instant, serial: u64) -> Option<Note> {
    match (who, event) {
        (
            Who::Recording,
            Event::Started {
                path,
                encoder,
                codec,
                width,
                height,
                fallback,
            },
        ) => {
            let r = state.recording.as_mut()?;
            if r.phase == Phase::Starting {
                r.phase = Phase::Running;
            }
            r.started = Some(now);
            r.path = path;
            r.encoder = encoder;
            r.codec = Some(codec);
            r.size = Some((width, height));
            r.fallback = fallback.clone();
            fallback.map(|f| Note {
                summary: "recording with a fallback".into(),
                body: f,
                path: None,
                critical: false,
            })
        }
        (Who::Recording, Event::Paused) => {
            let r = state.recording.as_mut()?;
            r.paused_at.get_or_insert(now);
            None
        }
        (Who::Recording, Event::Resumed) => {
            let r = state.recording.as_mut()?;
            if let Some(p) = r.paused_at.take() {
                r.paused_for += now.saturating_duration_since(p);
            }
            None
        }
        (Who::Recording, Event::Stopped { path, seconds, bytes }) => {
            // told to stop before the first frame, so there is no file
            let too_early = state
                .recording
                .take()
                .is_some_and(|r| r.phase == Phase::Stopping && r.started.is_none());
            let Some(path) = path.filter(|_| bytes > 0) else {
                return too_early.then(|| Note {
                    summary: "nothing was recorded".into(),
                    body: "stopped before the recording started".into(),
                    path: None,
                    critical: false,
                });
            };
            push_saved(
                state,
                Saved {
                    kind: Kind::Recording,
                    path: path.clone(),
                    seconds,
                    bytes,
                },
            );
            Some(Note {
                summary: "recording saved".into(),
                body: format!(
                    "{} · {}\n{}",
                    model::clock(seconds.round() as u64),
                    model::human_bytes(bytes),
                    tilde(&path)
                ),
                path: Some(path),
                critical: false,
            })
        }
        (
            Who::Replay,
            Event::Started {
                encoder, fallback, ..
            },
        ) => {
            state.replay.phase = ReplayPhase::Armed;
            state.replay.encoder = encoder;
            state.replay.fallback = fallback;
            None
        }
        (Who::Replay, Event::Buffered { seconds, bytes }) => {
            state.replay.held_seconds = seconds;
            state.replay.held_bytes = bytes;
            None
        }
        (Who::Replay, Event::Saved { path, seconds, bytes }) => {
            state.replay.saving = false;
            push_saved(
                state,
                Saved {
                    kind: Kind::Clip,
                    path: path.clone(),
                    seconds,
                    bytes,
                },
            );
            Some(Note {
                summary: format!("last {} saved", model::human_seconds(seconds.round() as u32)),
                body: format!("{}\n{}", model::human_bytes(bytes), tilde(&path)),
                path: Some(path),
                critical: false,
            })
        }
        (_, Event::Error { message, fatal }) => {
            state.error = Some((serial, message.clone()));
            match who {
                Who::Replay if state.replay.saving && !fatal => {
                    state.replay.saving = false;
                    Some(Note {
                        summary: "the clip wasn't saved".into(),
                        body: message,
                        path: None,
                        critical: false,
                    })
                }
                Who::Replay if fatal => {
                    state.replay.phase = ReplayPhase::Failed(message);
                    None
                }
                Who::Recording => Some(Note {
                    summary: if fatal {
                        "recording failed".into()
                    } else {
                        "recording".into()
                    },
                    body: message,
                    path: None,
                    critical: fatal,
                }),
                Who::Replay => None,
            }
        }
        (Who::Replay, Event::Stopped { .. }) | (Who::Replay, Event::Paused | Event::Resumed) => None,
        (Who::Recording, Event::Buffered { .. } | Event::Saved { .. }) => None,
    }
}

fn push_saved(state: &mut State, s: Saved) {
    state.saved.push(s);
    let n = state.saved.len();
    if n > SAVED {
        state.saved.drain(..n - SAVED);
    }
}

pub struct Recorder;

enum Msg {
    Event(Who, u64, Event),
    Exited(Who, u64),
}

struct Child {
    serial: u64,
    stdin: Option<ChildStdin>,
}

impl Child {
    async fn say(&mut self, word: model::Command) {
        if let Some(stdin) = self.stdin.as_mut()
            && let Err(e) = stdin.write_all(format!("{}\n", word.word()).as_bytes()).await
        {
            tracing::warn!("recorder: telling memento {}: {e}", word.word());
        }
    }
}

/// The replay buffer's settings, so a change restarts it.
fn replay_key(cfg: &ScreenRecord) -> Vec<String> {
    let mode = Mode::Replay {
        seconds: options::replay_seconds(cfg),
    };
    options::options(cfg, mode, &Request::output("")).to_args()
}

/// How many times a failing replay buffer is restarted before it waits for a settings change.
const REPLAY_TRIES: u32 = 3;

struct Runner {
    io_state: super::hub::Publisher<State>,
    tx: mpsc::UnboundedSender<Msg>,
    serial: u64,
    rec: Option<Child>,
    replay: Option<Child>,
    /// The settings the replay buffer runs (or failed) with.
    replay_key: Option<Vec<String>>,
    replay_tries: u32,
    replay_retry: Option<Instant>,
    /// Notification ids and the file their buttons open.
    notes: HashMap<u32, String>,
}

impl Runner {
    fn spawn(&mut self, who: Who, opts: &model::Options) -> Result<Child, String> {
        let mut cmd = tokio::process::Command::new(program());
        cmd.args(opts.to_args())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            // never killed with this service: a closed stdin finishes the file
            .kill_on_drop(false);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("can't start hecate-memento: {e}"))?;
        self.serial += 1;
        let serial = self.serial;
        if who == Who::Replay {
            REPLAY_PID.store(child.id().map_or(0, |p| p as i32), Ordering::Relaxed);
        }
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let tx = self.tx.clone();
        // the bar's dot and Lens leave Memento out of "who is looking" (they list it themselves)
        let helper = child.id().map(super::capture_helpers::register);
        tokio::spawn(async move {
            let _helper = helper;
            if let Some(out) = stdout {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    match Event::parse(&line) {
                        Some(e) => {
                            let _ = tx.send(Msg::Event(who, serial, e));
                        }
                        None => tracing::debug!("recorder: memento said {line:?}"),
                    }
                }
            }
            let _ = child.wait().await;
            let _ = tx.send(Msg::Exited(who, serial));
        });
        Ok(Child { serial, stdin })
    }

    fn fail(&mut self, message: String) {
        self.serial += 1;
        let serial = self.serial;
        tracing::warn!("recorder: {message}");
        self.io_state.modify(|s| s.error = Some((serial, message)));
    }

    async fn command(&mut self, c: Command, cfg: &ScreenRecord) {
        match c {
            Command::Start(request) => self.start(request, cfg),
            Command::Stop => {
                if let Some(child) = self.rec.as_mut() {
                    child.say(model::Command::Stop).await;
                    self.io_state.modify(|s| {
                        if let Some(r) = s.recording.as_mut() {
                            r.phase = Phase::Stopping;
                        }
                    });
                }
            }
            Command::Pause | Command::Resume | Command::TogglePause => {
                let paused = self
                    .io_state
                    .get()
                    .recording
                    .as_ref()
                    .is_some_and(Recording::paused);
                let word = match c {
                    Command::Pause => model::Command::Pause,
                    Command::Resume => model::Command::Resume,
                    _ if paused => model::Command::Resume,
                    _ => model::Command::Pause,
                };
                if let Some(child) = self.rec.as_mut() {
                    child.say(word).await;
                }
            }
            Command::SaveClip => self.save_clip().await,
            Command::Key(request) => match self.io_state.get().key() {
                Key::Stop => Box::pin(self.command(Command::Stop, cfg)).await,
                Key::SaveClip => self.save_clip().await,
                Key::Start => self.start(request, cfg),
            },
        }
    }

    fn start(&mut self, request: Request, cfg: &ScreenRecord) {
        if self.rec.is_some() {
            tracing::info!("recorder: already recording");
            return;
        }
        let opts = options::options(cfg, Mode::Record, &request);
        match self.spawn(Who::Recording, &opts) {
            Ok(child) => {
                self.rec = Some(child);
                self.io_state.modify(|s| {
                    s.recording = Some(Recording {
                        request,
                        phase: Phase::Starting,
                        path: None,
                        started: None,
                        paused_at: None,
                        paused_for: Duration::ZERO,
                        encoder: String::new(),
                        codec: None,
                        fallback: None,
                        size: None,
                        system_audio: opts.system_audio,
                        microphone: opts.microphone,
                    })
                });
            }
            Err(e) => self.fail(e),
        }
    }

    async fn save_clip(&mut self) {
        let armed = self.io_state.get().replay.armed();
        match self.replay.as_mut() {
            Some(child) if armed => {
                child.say(model::Command::Save).await;
                self.io_state.modify(|s| s.replay.saving = true);
            }
            _ => self.fail("the replay buffer isn't on".into()),
        }
    }

    async fn message(&mut self, m: Msg) {
        match m {
            Msg::Event(who, serial, event) => {
                let current = match who {
                    Who::Recording => self.rec.as_ref().map(|c| c.serial),
                    Who::Replay => self.replay.as_ref().map(|c| c.serial),
                };
                // a clip finished by a buffer that was just restarted still counts
                let late_clip = who == Who::Replay && matches!(event, Event::Saved { .. });
                if current != Some(serial) && !late_clip {
                    return;
                }
                if let Event::Started { .. } = event
                    && who == Who::Replay
                {
                    self.replay_tries = 0;
                }
                // done with this Memento, which may take a moment to exit: don't let it hold up
                // the next recording
                if who == Who::Recording && matches!(event, Event::Stopped { .. }) {
                    self.rec = None;
                }
                self.serial += 1;
                let serial = self.serial;
                let now = Instant::now();
                let note = self.io_state.modify(|s| apply(s, who, event, now, serial));
                if let Some(n) = note {
                    self.notify(n).await;
                }
            }
            Msg::Exited(who, serial) => match who {
                Who::Recording => {
                    if self.rec.as_ref().is_some_and(|c| c.serial == serial) {
                        self.rec = None;
                        let crashed = self.io_state.modify(|s| s.recording.take().is_some());
                        if crashed {
                            self.fail("Memento stopped before finishing the recording".into());
                        }
                    }
                }
                Who::Replay => {
                    if self.replay.as_ref().is_some_and(|c| c.serial == serial) {
                        self.replay = None;
                        REPLAY_PID.store(0, Ordering::Relaxed);
                        self.replay_tries += 1;
                        let tries = self.replay_tries;
                        self.io_state.modify(|s| {
                            s.replay.saving = false;
                            if tries >= REPLAY_TRIES {
                                if !matches!(s.replay.phase, ReplayPhase::Failed(_)) {
                                    s.replay.phase = ReplayPhase::Failed("Memento keeps stopping".into());
                                }
                            } else {
                                s.replay.phase = ReplayPhase::Starting;
                            }
                        });
                        if tries < REPLAY_TRIES {
                            self.replay_retry = Some(Instant::now() + Duration::from_secs(2u64 << tries));
                        }
                    }
                }
            },
        }
    }

    /// Start, stop or restart the replay buffer to match Settings.
    async fn sync_replay(&mut self, cfg: &ScreenRecord, retry: bool) {
        let want = cfg.replay.enable;
        let key = replay_key(cfg);
        let changed = self.replay_key.as_ref() != Some(&key);
        if !want || changed {
            if let Some(mut old) = self.replay.take() {
                old.say(model::Command::Stop).await;
                REPLAY_PID.store(0, Ordering::Relaxed);
            }
            if changed {
                self.replay_tries = 0;
                self.replay_retry = None;
            }
        }
        if !want {
            self.replay_key = None;
            self.io_state.modify(|s| {
                s.replay = Replay {
                    seconds: options::replay_seconds(cfg),
                    ..Replay::default()
                }
            });
            return;
        }
        let waiting = self.replay_retry.is_some_and(|t| Instant::now() < t);
        let gave_up = self.replay_tries >= REPLAY_TRIES;
        if self.replay.is_some() || waiting || gave_up || (!changed && !retry && self.replay_key.is_some()) {
            return;
        }
        self.replay_key = Some(key);
        self.replay_retry = None;
        let output = match focused_output().await {
            Ok(o) => o,
            Err(e) => {
                self.replay_tries = REPLAY_TRIES;
                self.io_state
                    .modify(|s| s.replay.phase = ReplayPhase::Failed(format!("no screen to keep: {e}")));
                return;
            }
        };
        let seconds = options::replay_seconds(cfg);
        let opts = options::options(cfg, Mode::Replay { seconds }, &Request::output(&output));
        match self.spawn(Who::Replay, &opts) {
            Ok(child) => {
                self.replay = Some(child);
                self.io_state.modify(|s| {
                    s.replay = Replay {
                        phase: ReplayPhase::Starting,
                        seconds,
                        output: Some(output),
                        ..Replay::default()
                    }
                });
            }
            Err(e) => {
                self.replay_tries = REPLAY_TRIES;
                self.io_state.modify(|s| s.replay.phase = ReplayPhase::Failed(e));
            }
        }
    }

    async fn notify(&mut self, n: Note) {
        let actions: &[&str] = if n.path.is_some() {
            &["default", "open", "open", "open", "folder", "show in folder"]
        } else {
            &[]
        };
        match send(&n, actions).await {
            Ok(id) => {
                if let Some(p) = n.path {
                    self.notes.insert(id, p);
                    if self.notes.len() > 64 {
                        let oldest = *self.notes.keys().min().unwrap_or(&0);
                        self.notes.remove(&oldest);
                    }
                }
            }
            Err(e) => tracing::debug!("recorder: notification: {e}"),
        }
    }

    async fn action(&mut self, id: u32, action: &str) {
        let Some(path) = self.notes.get(&id).cloned() else {
            return;
        };
        match action {
            "open" | "default" => crate::panels::launcher::apps::spawn(&["xdg-open".into(), path]),
            "folder" => show_in_folder(&path).await,
            _ => {}
        }
    }
}

/// The focused output's name, from hecate.
async fn focused_output() -> Result<String, String> {
    match crate::ipc::compositor::request(hecate_ipc::Request::Outputs).await? {
        hecate_ipc::Payload::Outputs(all) => all
            .values()
            .find(|o| o.is_focused)
            .or_else(|| all.values().next())
            .map(|o| o.name.clone())
            .ok_or_else(|| "hecate has no screens".into()),
        _ => Err("hecate didn't list its screens".into()),
    }
}

async fn send(n: &Note, actions: &[&str]) -> zbus::Result<u32> {
    use zbus::zvariant::Value;
    let conn = bus::session().await?;
    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("urgency", Value::U8(if n.critical { 2 } else { 1 }));
    hints.insert("desktop-entry", Value::from("hecate-memento"));
    conn.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &(
            "memento",
            0u32,
            "media-record",
            n.summary.as_str(),
            n.body.as_str(),
            actions,
            hints,
            -1i32,
        ),
    )
    .await?
    .body()
    .deserialize::<u32>()
}

/// `org.freedesktop.FileManager1.ShowItems` (Satchel, or whatever file manager has the name),
/// else the folder itself.
pub(crate) async fn show_in_folder(path: &str) {
    let uri = hecate_preview::thumbs::file_uri(std::path::Path::new(path));
    let shown = match bus::session().await {
        Ok(conn) => conn
            .call_method(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                Some("org.freedesktop.FileManager1"),
                "ShowItems",
                &(vec![uri.as_str()], ""),
            )
            .await
            .is_ok(),
        Err(_) => false,
    };
    if !shown {
        let dir = std::path::Path::new(path)
            .parent()
            .map(|d| d.display().to_string())
            .unwrap_or_default();
        crate::panels::launcher::apps::spawn(&["xdg-open".into(), dir]);
    }
}

/// What the notifications server says.
enum Said {
    /// `ActionInvoked`: an id and an action's key.
    Action(u32, String),
    /// Another server, or none: its ids start over.
    Gone,
}

async fn server() -> Option<impl futures::Stream<Item = Said>> {
    const SERVER: &str = "org.freedesktop.Notifications";
    let conn = bus::session().await.ok()?;
    let gone = dbus::owner_changes(&conn, SERVER).await.ok()?;
    let stream = dbus::signals_from(
        &conn,
        SERVER,
        "/org/freedesktop/Notifications",
        SERVER,
        "ActionInvoked",
    )
    .await
    .ok()?;
    let actions = stream.filter_map(|m| async move {
        let (id, action) = m.body().deserialize::<(u32, String)>().ok()?;
        Some(Said::Action(id, action))
    });
    Some(futures::stream::select(gone.map(|_| Said::Gone), actions))
}

impl Service for Recorder {
    const NAME: &'static str = "recorder";
    type State = State;
    type Command = Command;

    async fn run(io: Io<Self>) {
        let Io {
            state,
            mut commands,
            mut config,
        } = io;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut r = Runner {
            io_state: state,
            tx,
            serial: 0,
            rec: None,
            replay: None,
            replay_key: None,
            replay_tries: 0,
            replay_retry: None,
            notes: HashMap::new(),
        };
        r.io_state.modify(|s| s.status = Status::Ready);
        let mut current = config.borrow().screen_record.clone();
        r.sync_replay(&current, false).await;
        let mut said = Box::pin(match server().await {
            Some(s) => s.left_stream(),
            None => futures::stream::pending().right_stream(),
        });
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                c = commands.recv() => match c {
                    Some(c) => r.command(c, &current).await,
                    None => return,
                },
                Some(m) = rx.recv() => r.message(m).await,
                Ok(()) = config.changed() => {
                    let next = config.borrow_and_update().screen_record.clone();
                    if next != current {
                        current = next;
                        r.sync_replay(&current, false).await;
                    }
                }
                _ = tick.tick(), if r.replay_retry.is_some() => {
                    if r.replay_retry.is_some_and(|t| Instant::now() >= t) {
                        r.replay_retry = None;
                        r.sync_replay(&current, true).await;
                    }
                }
                Some(s) = said.next() => match s {
                    Said::Action(id, action) => r.action(id, &action).await,
                    Said::Gone => r.notes.clear(),
                },
            }
        }
    }
}
