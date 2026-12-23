//! Audio, through PipeWire's PulseAudio server and `pactl` (the plan's "wireplumber's CLI to
//! start with"), replacing Quickshell's `Pipewire` and `services/Audio.qml`: outputs, inputs,
//! app streams, the defaults, volume and mute, the volume protection, and waking a Bluetooth
//! output whose card profile went off. It remembers which device an app was put on
//! ([`memory`]) and runs the speaker test ([`tone`]); [`meter`] is the level meters' own.
//!
//! One `pactl subscribe` runs for the service's life; each event re-reads only the list it is
//! about (`pactl -f json list sinks`, ...), coalesced over 30 ms. Nothing polls. Volumes are
//! 0..1 (1 = 100 %), up to [`HARD_MAX`].

pub mod memory;
pub mod meter;
pub mod model;
pub mod tone;

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command as Process;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;

use memory::{Known, Memory, Move};
pub use model::{Bus, Card, Node, Profile, Shape, Stream};
use tone::Test;

use super::hub::{Backoff, Io, Service, Status};

/// "People keep joking about setting volume to 5172% so..." (Audio.qml).
pub const HARD_MAX: f64 = 2.0;

/// The property on every stream the shell itself makes (meters, tests, its own sounds). They
/// are left out of [`State::sink_inputs`] and [`State::source_outputs`].
pub const MARK: &str = "hecate.shell";

/// How long an app that stopped stays in [`State::recent`].
const RECENT: Duration = Duration::from_secs(60);
/// How long a connecting device may take to become the default.
const PENDING: Duration = Duration::from_secs(30);
/// How often, and how long after, moving an app to a device is checked ([`memory::unmet`]).
const AGAIN: (u8, Duration) = (4, Duration::from_millis(500));

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    /// Output devices.
    pub sinks: Vec<Node>,
    /// Input devices (monitors left out).
    pub sources: Vec<Node>,
    /// Apps playing.
    pub sink_inputs: Vec<Stream>,
    /// Apps recording.
    pub source_outputs: Vec<Stream>,
    pub cards: Vec<Card>,
    pub default_sink: String,
    pub default_source: String,
    /// The defaults the user picked. They differ from the ones above while that device is
    /// unplugged, and take over again when it is back.
    pub configured_sink: String,
    pub configured_source: String,
    pub memory: Memory,
    /// Apps that stopped playing within the last minute, the latest first.
    pub recent: Vec<Ended>,
    /// The speaker test that runs.
    pub test: Option<Test>,
    /// A Bluetooth address whose sink becomes the default when it appears (after a wake).
    pub pending_default: Option<String>,
    /// The protection put the volume back; the reason, for an OSD or toast. Counts up so
    /// the same reason twice is still a change.
    pub protection: Option<(u64, String)>,
}

/// An app that stopped playing.
#[derive(Debug, Clone, PartialEq)]
pub struct Ended {
    pub stream: Stream,
    until: Instant,
}

impl State {
    /// What `name` is, also when it is unplugged.
    pub fn known(&self, name: &str) -> Option<Known> {
        self.sinks
            .iter()
            .chain(&self.sources)
            .find(|n| n.name == name)
            .map(Known::of)
            .or_else(|| self.memory.known.get(name).cloned())
    }

    /// The device `s` was put on, `None` for the default.
    pub fn route(&self, s: &Stream) -> Option<&str> {
        self.memory.routes.get(&s.key).map(String::as_str)
    }

    pub fn sink(&self) -> Option<&Node> {
        self.sinks.iter().find(|n| n.name == self.default_sink)
    }

    pub fn source(&self) -> Option<&Node> {
        self.sources.iter().find(|n| n.name == self.default_source)
    }

    /// The default output's volume (`Audio.value`).
    pub fn value(&self) -> f64 {
        self.sink().map(|n| n.volume).unwrap_or(0.0)
    }

    /// Whether some sink belongs to this Bluetooth address (`Audio.hasSink`).
    pub fn has_sink_for(&self, address: &str) -> bool {
        self.sinks
            .iter()
            .any(|n| n.bluez_address.eq_ignore_ascii_case(address))
    }
}

/// What a volume command acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    DefaultSink,
    DefaultSource,
    Sink(String),
    Source(String),
    SinkInput(u32),
    SourceOutput(u32),
}

#[derive(Debug, Clone)]
pub enum Command {
    SetVolume(Target, f64),
    /// `None` toggles.
    SetMute(Target, Option<bool>),
    /// A notch of the wheel: 1 % steps under 10 %, 2 % above.
    Increment,
    Decrement,
    /// A volume key, by the step set in Settings › sound.
    Key {
        up: bool,
    },
    SetDefaultSink(String),
    SetDefaultSource(String),
    /// Put an app ([`Stream::key`]) on a device, `None` for the default, now and whenever it
    /// plays (or records, without `playing`) again.
    Route {
        playing: bool,
        key: String,
        to: Option<String>,
    },
    /// Play a tone on each speaker of this output, or stop doing that.
    Test(Option<String>),
    /// Make this Bluetooth device's output the default once it is there.
    DefaultWhenReady {
        address: String,
    },
    /// Turn a Bluetooth card's A2DP profile back on and make its sink the default once it
    /// shows up (`Audio.wakeOutput`).
    WakeOutput {
        address: String,
    },
    /// Put a card on one of its profiles (Ley's A2DP / HFP pick for a Bluetooth headset).
    SetCardProfile {
        card: String,
        profile: String,
    },
}

pub struct Audio;

impl Service for Audio {
    const NAME: &'static str = "audio";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = follow(&mut io).await {
                tracing::warn!("audio: {e}");
                io.state.modify(|s| s.status = Status::Unavailable(e));
            }
            backoff.wait().await;
        }
    }
}

/// `pactl`, from `$PATH`.
fn pactl() -> Process {
    let mut p = Process::new("pactl");
    p.env("LC_ALL", "C").stdin(Stdio::null()).kill_on_drop(true);
    p
}

async fn output(args: &[&str]) -> Result<String, String> {
    let out = pactl()
        .args(args)
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("pactl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "pactl {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

async fn run(args: &[&str]) -> Result<(), String> {
    output(args).await.map(|_| ())
}

/// Which lists an event touches.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Dirty {
    pub sinks: bool,
    pub sources: bool,
    pub sink_inputs: bool,
    pub source_outputs: bool,
    pub cards: bool,
    pub server: bool,
}

impl Dirty {
    pub fn all() -> Dirty {
        Dirty {
            sinks: true,
            sources: true,
            sink_inputs: true,
            source_outputs: true,
            cards: true,
            server: true,
        }
    }

    pub fn any(&self) -> bool {
        *self != Dirty::default()
    }

    /// One `pactl subscribe` line (`Event 'change' on sink #53`).
    pub fn add(&mut self, line: &str) {
        let Some(on) = line.split(" on ").nth(1) else {
            return;
        };
        let kind = on.split(" #").next().unwrap_or(on).trim();
        match kind {
            "sink" => self.sinks = true,
            "source" => self.sources = true,
            "sink-input" => self.sink_inputs = true,
            "source-output" => self.source_outputs = true,
            "card" => self.cards = true,
            // The default sink or source changed.
            "server" => self.server = true,
            _ => {}
        }
    }
}

/// Read the lists in `dirty` again. `old` is what the changes are measured against. Returns the
/// apps it moved to their devices.
async fn refresh(io: &Io<Audio>, mut dirty: Dirty, old: &State, path: &Path) -> Result<Vec<Move>, String> {
    let list = |what: &'static str| async move { output(&["-f", "json", "list", what]).await };
    let mut next = (*io.state.get()).clone();
    if dirty.sink_inputs {
        next.sink_inputs = model::streams(&list("sink-inputs").await?, "sink");
    }
    if dirty.source_outputs {
        next.source_outputs = model::streams(&list("source-outputs").await?, "source");
    }
    // A stream moved: whether someone moved it, or its device went or the default changed, can
    // only be told from lists of the same moment.
    let moved = |a: &[Stream], b: &[Stream]| {
        b.iter()
            .any(|s| a.iter().any(|o| o.index == s.index && o.device != s.device))
    };
    if moved(&old.sink_inputs, &next.sink_inputs) || moved(&old.source_outputs, &next.source_outputs) {
        dirty.sinks = true;
        dirty.sources = true;
        dirty.server = true;
    }
    if dirty.sinks {
        next.sinks = model::nodes(&list("sinks").await?, false);
    }
    if dirty.sources {
        next.sources = model::nodes(&list("sources").await?, true);
    }
    if dirty.cards {
        next.cards = model::cards(&list("cards").await?);
    }
    if dirty.server {
        let (sink, source) = model::defaults(&output(&["-f", "json", "info"]).await?);
        let (picked_sink, picked_source) = configured().await;
        let or = |picked: String, now: &str| if picked.is_empty() { now.to_owned() } else { picked };
        next.configured_sink = or(picked_sink, &sink);
        next.configured_source = or(picked_source, &source);
        next.default_sink = sink;
        next.default_source = source;
    }
    next.status = Status::Ready;
    next.recent = recent(old, &next);

    let mut memory = next.memory.clone();
    let moves = memory.moves(old, &next);
    memory.learn(&next);
    remember(&mut next, memory, path);
    io.state.set(next);
    move_all(&moves).await;
    Ok(moves)
}

async fn move_all(moves: &[Move]) {
    for m in moves {
        let (verb, default) = if m.playing {
            ("move-sink-input", "@DEFAULT_SINK@")
        } else {
            ("move-source-output", "@DEFAULT_SOURCE@")
        };
        // to the server, "on the default" is "on nothing in particular"
        let to = m.to.as_deref().unwrap_or(default);
        if let Err(e) = run(&[verb, &m.stream.to_string(), to]).await {
            tracing::debug!("audio: {e}");
        }
    }
}

/// Put `memory` in the state, and in its file when it changed.
fn remember(state: &mut State, memory: Memory, path: &Path) {
    if state.memory == memory {
        return;
    }
    if let Err(e) = memory.save(path) {
        tracing::warn!("audio: {}: {e}", path.display());
    }
    state.memory = memory;
}

/// The apps that stopped lately: the ones of `old` that neither came back nor ran out, and the
/// ones that are gone since.
fn recent(old: &State, new: &State) -> Vec<Ended> {
    let now = Instant::now();
    let plays = |s: &Stream| new.sink_inputs.iter().any(|n| n.key == s.key);
    let mut out: Vec<Ended> = Vec::new();
    let gone = old.sink_inputs.iter().filter(|s| !plays(s)).map(|s| Ended {
        stream: s.clone(),
        until: now + RECENT,
    });
    let before = new.recent.iter().filter(|e| e.until > now && !plays(&e.stream));
    for e in gone.chain(before.cloned()) {
        if !out.iter().any(|o| o.stream.key == e.stream.key) {
            out.push(e);
        }
    }
    out
}

/// The defaults the user picked; empty where PipeWire's own tools can't say.
async fn configured() -> (String, String) {
    let out = Process::new("pw-metadata")
        .args(["-n", "default", "0"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(2), out).await {
        Ok(Ok(o)) if o.status.success() => model::configured(&String::from_utf8_lossy(&o.stdout)),
        Ok(Ok(o)) => {
            tracing::debug!("audio: pw-metadata: {}", o.status);
            Default::default()
        }
        Ok(Err(e)) => {
            tracing::debug!("audio: pw-metadata: {e}");
            Default::default()
        }
        Err(_) => Default::default(),
    }
}

/// A slider sends a volume for every pixel: skip to the last one that waits for `target`.
/// Anything else that was waiting comes back as the second value.
fn latest(
    commands: &mut mpsc::UnboundedReceiver<Command>,
    target: &Target,
    mut volume: f64,
) -> (f64, Option<Command>) {
    while let Ok(next) = commands.try_recv() {
        match next {
            Command::SetVolume(t, v) if t == *target => volume = v,
            other => return (volume, Some(other)),
        }
    }
    (volume, None)
}

async fn follow(io: &mut Io<Audio>) -> Result<(), String> {
    let mut sub = pactl()
        .arg("subscribe")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("pactl: {e}"))?;
    let stdout = sub.stdout.take().ok_or("pactl: no stdout")?;
    let mut lines = BufReader::new(stdout).lines();
    let path = memory::path();
    io.state.modify(|s| {
        s.memory = Memory::load(&path);
        s.recent.clear();
        s.test = None;
    });
    // Every index is new, so nothing from before counts.
    let moved = refresh(io, Dirty::all(), &State::default(), &path).await?;
    let mut again = Again::default();
    again.add(moved);
    let mut guard = model::Protection::default();
    let mut asked = model::Asked::default();
    guard.seen(io.state.get().sink().map(|n| n.volume));
    let mut serial = 0u64;
    // Dropping it stops the speaker test.
    let mut test = JoinSet::new();
    let mut held: Option<Command> = None;
    let mut give_up: Option<Instant> = None;

    loop {
        let mut dirty = Dirty::default();
        let before = io.state.get();
        give_up = match before.pending_default {
            Some(_) => give_up.or_else(|| Some(Instant::now() + PENDING)),
            None => None,
        };
        // Only while something runs out: nothing else wakes this up by the clock.
        let next = before
            .recent
            .iter()
            .map(|e| e.until)
            .chain(give_up)
            .chain(again.at())
            .min();
        tokio::select! {
            line = lines.next_line() => {
                match line {
                    Ok(Some(l)) => dirty.add(&l),
                    Ok(None) => return Err("pactl subscribe ended (no audio server?)".into()),
                    Err(e) => return Err(e.to_string()),
                }
                // Coalesce the burst one change makes.
                while let Ok(Ok(Some(l))) = tokio::time::timeout(Duration::from_millis(30), lines.next_line()).await {
                    dirty.add(&l);
                }
            }
            command = async {
                match held.take() {
                    Some(c) => Some(c),
                    None => io.commands.recv().await,
                }
            } => {
                let Some(mut command) = command else { return Ok(()) };
                // The protection judges every step to the default output, so it gets them all.
                let guarded = io.config.borrow().audio.protection.enable;
                if let Command::SetVolume(t, v) = &mut command
                    && !(guarded && matches!(t, Target::DefaultSink | Target::Sink(_)))
                {
                    (*v, held) = latest(&mut io.commands, t, *v);
                }
                if matches!(command, Command::WakeOutput { .. } | Command::DefaultWhenReady { .. }) {
                    give_up = None;
                }
                match command_(io, command, &path, &mut test, &mut asked).await {
                    Ok(moves) => again.add(moves),
                    Err(e) => tracing::debug!("audio: {e}"),
                }
                continue;
            }
            _ = async {
                match next {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                let now = Instant::now();
                io.state.modify(|s| {
                    s.recent.retain(|e| e.until > now);
                    if give_up.is_some_and(|at| at <= now) {
                        s.pending_default = None;
                    }
                });
                if let Some(moves) = again.due(&io.state.get()) {
                    move_all(&moves).await;
                }
                continue;
            }
        }
        if !dirty.any() {
            continue;
        }
        again.add(refresh(io, dirty, &before, &path).await?);
        let state = io.state.get();

        // The server would play the rest of the test on another output.
        if let Some(t) = &state.test
            && !state.sinks.iter().any(|n| n.name == t.sink)
        {
            test.abort_all();
            io.state.modify(|s| s.test = None);
        }

        // The protection (Audio.qml's sudden-volume guard).
        let protection = io.config.borrow().audio.protection.clone();
        let sink = state.sink().cloned();
        if dirty.server {
            // A new default sink: start over from its volume.
            guard = model::Protection::default();
        }
        if let Some(sink) = sink.as_ref().filter(|s| asked.covers(s, Instant::now())) {
            guard.seen(Some(sink.volume));
        } else if let Some(sink) = &sink
            && let Some((volume, reason)) = guard.check(sink.volume, &protection)
        {
            serial += 1;
            io.state
                .modify(|s| s.protection = Some((serial, reason.to_owned())));
            let pct = format!("{}%", (volume * 100.0).round() as i64);
            if let Err(e) = run(&["set-sink-volume", &sink.name, &pct]).await {
                tracing::debug!("audio: protection: {e}");
            }
        }

        // A woken Bluetooth output becomes the default as soon as it shows up.
        if let Some(address) = state.pending_default.clone()
            && let Some(node) = state
                .sinks
                .iter()
                .find(|n| n.bluez_address.eq_ignore_ascii_case(&address))
        {
            let name = node.name.clone();
            io.state.modify(|s| s.pending_default = None);
            if let Err(e) = run(&["set-default-sink", &name]).await {
                tracing::debug!("audio: {e}");
            }
        }
    }
}

/// Make `name` the default. Where it already stood in for an unplugged one, no event follows,
/// so the server is asked right away.
async fn set_default(io: &Io<Audio>, verb: &str, name: &str, path: &Path) -> Result<(), String> {
    run(&[verb, name]).await?;
    let before = io.state.get();
    let dirty = Dirty {
        server: true,
        ..Dirty::default()
    };
    refresh(io, dirty, &before, path).await.map(|_| ())
}

/// Moves that are looked at again.
#[derive(Debug, Default)]
struct Again {
    moves: Vec<Move>,
    left: u8,
    at: Option<Instant>,
}

impl Again {
    fn add(&mut self, moves: Vec<Move>) {
        if moves.is_empty() {
            return;
        }
        self.moves.retain(|m| {
            moves
                .iter()
                .all(|n| (n.playing, n.stream) != (m.playing, m.stream))
        });
        self.moves.extend(moves);
        self.left = AGAIN.0;
        self.at = Some(Instant::now() + AGAIN.1);
    }

    fn at(&self) -> Option<Instant> {
        self.at
    }

    /// The moves to ask for once more, when it is time to look.
    fn due(&mut self, state: &State) -> Option<Vec<Move>> {
        let now = Instant::now();
        self.at.take_if(|at| *at <= now)?;
        self.moves = memory::unmet(state, &self.moves);
        self.left = self.left.saturating_sub(1);
        if self.left == 0 {
            self.moves.clear();
        }
        self.at = (!self.moves.is_empty()).then(|| now + AGAIN.1);
        Some(self.moves.clone())
    }
}

fn percent(v: f64) -> String {
    format!("{}%", (v.clamp(0.0, HARD_MAX) * 100.0).round() as i64)
}

async fn command_(
    io: &Io<Audio>,
    command: Command,
    path: &Path,
    test: &mut JoinSet<()>,
    asked: &mut model::Asked,
) -> Result<Vec<Move>, String> {
    let state = io.state.get();
    let target = |t: &Target| -> Option<(&'static str, String)> {
        Some(match t {
            Target::DefaultSink => ("sink", state.sink()?.name.clone()),
            Target::DefaultSource => ("source", state.source()?.name.clone()),
            Target::Sink(n) => ("sink", n.clone()),
            Target::Source(n) => ("source", n.clone()),
            Target::SinkInput(i) => ("sink-input", i.to_string()),
            Target::SourceOutput(i) => ("source-output", i.to_string()),
        })
    };
    match command {
        Command::SetVolume(t, v) => {
            if let Some((kind, id)) = target(&t) {
                if kind == "sink" {
                    *asked = model::Asked::default();
                }
                run(&[&format!("set-{kind}-volume"), &id, &percent(v)]).await?;
            }
        }
        Command::SetMute(t, on) => {
            if let Some((kind, id)) = target(&t) {
                let v = match on {
                    Some(true) => "1",
                    Some(false) => "0",
                    None => "toggle",
                };
                run(&[&format!("set-{kind}-mute"), &id, v]).await?;
            }
        }
        Command::Increment | Command::Decrement | Command::Key { .. } => {
            if let Some(sink) = state.sink() {
                let from = asked.from(sink, Instant::now());
                let v = {
                    let c = io.config.borrow();
                    let mut max = model::ceiling(c.sound.louder);
                    if c.audio.protection.enable {
                        max = max.min(c.audio.protection.max_allowed / 100.0);
                    }
                    let by = c.sound.step.clamp(1, 20);
                    match command {
                        Command::Key { up } => model::nudge(from, if up { by } else { -by }, max),
                        _ => model::step(from, matches!(command, Command::Increment), max),
                    }
                };
                run(&["set-sink-volume", &sink.name, &percent(v)]).await?;
                asked.ask(sink, v, Instant::now());
            }
        }
        Command::SetDefaultSink(n) => {
            // the pick now beats one that was waiting for its device
            io.state.modify(|s| s.pending_default = None);
            set_default(io, "set-default-sink", &n, path).await?;
        }
        Command::SetDefaultSource(n) => set_default(io, "set-default-source", &n, path).await?,
        Command::DefaultWhenReady { address } => io
            .state
            .modify(|s| s.pending_default = Some(address.to_uppercase())),
        Command::Route { playing, key, to } => {
            io.state.modify(|s| {
                let mut memory = s.memory.clone();
                match &to {
                    Some(name) => memory.routes.insert(key.clone(), name.clone()),
                    None => memory.routes.remove(&key),
                };
                memory.learn(s);
                remember(s, memory, path);
            });
            let (streams, there) = if playing {
                (&state.sink_inputs, &state.sinks)
            } else {
                (&state.source_outputs, &state.sources)
            };
            // it plays there once the device is back
            if to.as_ref().is_some_and(|to| there.iter().all(|n| n.name != *to)) {
                return Ok(Vec::new());
            }
            let moves: Vec<Move> = streams
                .iter()
                .filter(|s| s.key == key)
                .map(|s| Move {
                    playing,
                    stream: s.index,
                    to: to.clone(),
                })
                .collect();
            move_all(&moves).await;
            return Ok(moves);
        }
        Command::Test(sink) => {
            test.abort_all();
            while test.join_next().await.is_some() {}
            io.state.modify(|s| s.test = None);
            let Some(node) = sink.and_then(|n| state.sinks.iter().find(|s| s.name == n)) else {
                return Ok(Vec::new());
            };
            let (publish, name, channels) = (io.state.clone(), node.name.clone(), node.channels.clone());
            test.spawn(async move {
                let at = |channel| {
                    publish.modify(|s| {
                        s.test = Some(Test {
                            sink: name.clone(),
                            channel,
                        })
                    })
                };
                if let Err(e) = tone::run(name.clone(), channels, at).await {
                    tracing::warn!("audio: speaker test: {e}");
                }
                publish.modify(|s| s.test = None);
            });
        }
        Command::SetCardProfile { card, profile } => run(&["set-card-profile", &card, &profile]).await?,
        Command::WakeOutput { address } => {
            let card = format!("bluez_card.{}", address.to_uppercase().replace(':', "_"));
            io.state
                .modify(|s| s.pending_default = Some(address.to_uppercase()));
            let mut last = Err(String::new());
            for profile in ["a2dp-sink", "a2dp-sink-aac", "a2dp-sink-sbc_xq", "a2dp-sink-sbc"] {
                last = run(&["set-card-profile", &card, profile]).await;
                if last.is_ok() {
                    break;
                }
            }
            if let Err(e) = last {
                io.state.modify(|s| s.pending_default = None);
                let _ = super::notify::send(
                    "Shell",
                    &format!("Could not turn on {address}"),
                    &format!("pactl set-card-profile {card} a2dp-sink failed: {e}"),
                    false,
                    true,
                )
                .await;
            }
        }
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests;
