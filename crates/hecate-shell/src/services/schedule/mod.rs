//! Alarms and calendar reminders on one scheduler that sleeps until the next.
//!
//! [`engine`] says what is due and when to look again, [`clock`] sleeps until that time of day
//! (so nothing is missed over a suspend, and nothing ever wakes the computer), and the service
//! here does the rest: it keeps `alarms.json` and `schedule.json` in the shell's state
//! directory, sends reminders as ordinary notifications, and plays the sounds. The ringing
//! window is [`Target`]; other panels read [`face`] without starting anything.

pub mod alarms;
pub mod clock;
pub mod engine;
pub mod face;
pub mod reminders;
pub mod sound;
mod window;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::config::schema::section;
use crate::panels::widgets::time::{Local, Ms, now_ms};
use crate::services::apple::calendars::{self, Calendars};
use crate::services::hub::{Handle, Io, Publisher, Service, bus};
use crate::services::idle;
use crate::services::notifications::rules::{self, Rules};
use crate::services::notifications::{self, Notifications};

use alarms::{Alarm, MAX_LABEL, day_word};
use engine::{Engine, Late, Memory, Missed, Out, Ring};
use reminders::{Reminder, clean, markup_safe};

pub use window::{Target, ringing_window};

section! {
    /// Reminders and alarms (`schedule`).
    pub struct Config {
        /// A notice before a calendar event starts.
        reminders: bool = true,
        /// By calendar (`local` or `account: calendar`): `none`, `day` or minutes before.
        calendar_leads: std::collections::BTreeMap<String, String> = Default::default(),
        /// Minutes before, for a calendar that isn't listed.
        lead_minutes: i64 = 10,
        /// An alarm set on the event itself counts as well.
        event_alarms: bool = true,
        /// When an all-day event's notice comes, `HH:MM`.
        all_day_at: String = "09:00".to_owned(),
        /// Minutes.
        reminder_snooze: i64 = 5,
        reminder_sound: String = "chime".to_owned(),
        /// Minutes.
        alarm_snooze: i64 = 9,
        /// Minutes an unanswered alarm rings before it is listed as missed.
        ring_minutes: i64 = 5,
        /// Alarms ring through do-not-disturb and over a fullscreen window.
        through_dnd: bool = true,
        /// A bell and the next alarm's time in the bar.
        bar_alarm: bool = true,
        /// What a new alarm sounds like.
        alarm_sound: String = "bell".to_owned(),
    }
}

/// Between two rounds of a ringing alarm's sound, once the last one has ended.
const RING_EVERY: Duration = Duration::from_secs(3);
/// Between two tries at reaching the notification server.
const RETRY: Duration = Duration::from_secs(2);
const TRIES: u32 = 10;
/// Rows of the "while it slept" notice: a notification shows four lines.
const LATE_ROWS: usize = 3;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub ready: bool,
    /// By time of day.
    pub alarms: Vec<Alarm>,
    /// Oldest first.
    pub ringing: Vec<Ring>,
    /// The ringing ones that stay a notification: do-not-disturb is to be kept.
    pub quiet: BTreeSet<u64>,
    pub snoozed: Vec<Ring>,
    pub missed: Vec<Missed>,
}

impl State {
    /// What the ringing window shows: the oldest that rings out loud.
    pub fn loud(&self) -> impl Iterator<Item = &Ring> {
        self.ringing.iter().filter(|r| !self.quiet.contains(&r.id))
    }

    /// Snoozed until when, if it is.
    pub fn snoozed_until(&self, id: u64) -> Option<Ms> {
        self.snoozed.iter().find(|s| s.id == id).map(|s| s.at)
    }
}

#[derive(Debug)]
pub enum Command {
    /// A new alarm (id 0) or a changed one.
    Save(Alarm),
    Delete(u64),
    /// On or off.
    Toggle(u64),
    Snooze(u64),
    Stop(u64),
    ClearMissed,
    /// A fullscreen window is on the screen in use.
    Fullscreen(bool),
}

pub struct Schedule;

impl Service for Schedule {
    const NAME: &'static str = "schedule";
    type State = State;
    type Command = Command;

    async fn run(io: Io<Self>) {
        let Io {
            state,
            commands,
            config,
        } = io;
        service(Paths::new(), state, commands, config).await;
    }
}

/// Where the alarms and the scheduler's memory are kept.
#[derive(Debug, Clone)]
pub struct Paths {
    pub alarms: PathBuf,
    pub memory: PathBuf,
    /// The calendar accounts, and the local calendar: with neither there is nothing to remind of.
    pub accounts: PathBuf,
    pub local: PathBuf,
    /// What says which time zone this is.
    pub zone: PathBuf,
}

impl Paths {
    pub fn new() -> Paths {
        let state = crate::panels::quick::support::state_dir();
        let calendars = calendars::Paths::new();
        Paths {
            alarms: state.join("alarms.json"),
            memory: state.join("schedule.json"),
            accounts: calendars.config,
            local: calendars.local,
            zone: "/etc/localtime".into(),
        }
    }

    fn has_calendars(&self) -> bool {
        self.local.exists()
            || std::fs::read_to_string(&self.accounts)
                .is_ok_and(|t| !crate::panels::settings::calendars::parse(&t).is_empty())
    }
}

impl Default for Paths {
    fn default() -> Paths {
        Paths::new()
    }
}

/// Reads a JSON file. One that can't be read is moved aside first, so it is never written over.
fn load<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(text) = std::fs::read_to_string(path) else {
        return T::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        let aside = path.with_extension("json.unreadable");
        tracing::warn!("schedule: {}: {e}; kept as {}", path.display(), aside.display());
        let _ = std::fs::rename(path, aside);
        T::default()
    })
}

fn store<T: serde::Serialize>(path: &Path, value: &T) {
    let written = serde_json::to_string_pretty(value)
        .map_err(std::io::Error::other)
        .and_then(|t| crate::panels::widgets::sources::write_file(path, &t));
    if let Err(e) = written {
        tracing::warn!("schedule: writing {}: {e}", path.display());
    }
}

/// What a notification we sent stands for.
#[derive(Debug, Clone, PartialEq)]
enum Sent {
    Reminder(Reminder),
    Alarm(u64),
    Late,
}

/// A notification to send.
#[derive(Debug, Clone, PartialEq)]
struct Note {
    app: String,
    summary: String,
    body: String,
    actions: Vec<(&'static str, String)>,
    sent: Sent,
}

impl Note {
    fn reminder(r: Reminder, now: Ms, cfg: &Config) -> Note {
        Note {
            app: format!("remind: {}", r.calendar),
            summary: r.title.clone(),
            body: markup_safe(&r.body(now)),
            actions: vec![
                (
                    "snooze",
                    format!("snooze {} min", cfg.reminder_snooze.clamp(1, 120)),
                ),
                ("open", "open".into()),
                ("dismiss", "dismiss".into()),
            ],
            sent: Sent::Reminder(r),
        }
    }

    fn alarm(r: &Ring, cfg: &Config) -> Note {
        Note {
            app: format!("alarm: {}", r.time()),
            summary: if r.label.is_empty() {
                "alarm".into()
            } else {
                r.label.clone()
            },
            body: String::new(),
            actions: vec![
                ("snooze", format!("snooze {} min", cfg.alarm_snooze.clamp(1, 120))),
                ("stop", "stop".into()),
            ],
            sent: Sent::Alarm(r.id),
        }
    }

    fn late(list: &[Late], slept: Option<(Ms, Ms)>, now: Ms) -> Note {
        let (app, summary) = match slept {
            Some((from, to)) => (
                "remind: while it slept",
                format!(
                    "The computer was asleep from {} to {}.",
                    Local::at(from).hhmm(false),
                    Local::at(to).hhmm(false)
                ),
            ),
            None => ("remind: missed", "These went by unseen.".to_owned()),
        };
        let row = |l: &Late| {
            let day = day_word(l.at, now);
            let when = match (l.all_day, day == "today") {
                (true, _) => day,
                (false, true) => Local::at(l.at).hhmm(false),
                (false, false) => format!("{} {}", &day[..3], Local::at(l.at).hhmm(false)),
            };
            let what = if l.what.is_empty() { "alarm" } else { &l.what };
            format!("{when}  {} · {}", clean(what, 40), clean(&l.from, 24))
        };
        // the newest are the ones still worth reading
        let shown = list.len().min(LATE_ROWS);
        let mut rows: Vec<String> = list[list.len() - shown..].iter().map(row).collect();
        if list.len() > shown {
            rows.insert(0, format!("{} earlier", list.len() - shown));
        }
        Note {
            app: app.into(),
            summary,
            body: markup_safe(&rows.join("\n")),
            actions: vec![("dismiss", "dismiss".into())],
            sent: Sent::Late,
        }
    }

    async fn send(&self) -> zbus::Result<u32> {
        use zbus::zvariant::Value;
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("urgency", Value::U8(1));
        // not `alarm`: what is sent here keeps do-not-disturb
        hints.insert("category", Value::from("x-hecate.reminder"));
        // the sound is ours, by the setting
        hints.insert("suppress-sound", Value::Bool(true));
        let actions: Vec<&str> = self
            .actions
            .iter()
            .flat_map(|(key, label)| [*key, label.as_str()])
            .collect();
        bus::session()
            .await?
            .call_method(
                Some(SERVER),
                SERVER_PATH,
                Some(SERVER),
                "Notify",
                &(
                    &self.app,
                    0u32,
                    "",
                    &self.summary,
                    &self.body,
                    actions,
                    hints,
                    0i32,
                ),
            )
            .await?
            .body()
            .deserialize::<u32>()
    }
}

const SERVER: &str = "org.freedesktop.Notifications";
const SERVER_PATH: &str = "/org/freedesktop/Notifications";

async fn server_signals() -> BoxStream<'static, zbus::Message> {
    let signals = async {
        let conn = bus::session().await?;
        crate::services::dbus::all_signals(&conn, SERVER, SERVER_PATH).await
    };
    match signals.await {
        Ok(s) => s.chain(futures::stream::pending()).boxed(),
        Err(e) => {
            tracing::warn!("schedule: no answers from notifications: {e}");
            futures::stream::pending().boxed()
        }
    }
}

async fn close(id: u32) {
    if let Ok(conn) = bus::session().await {
        let _ = conn
            .call_method(
                Some(SERVER),
                SERVER_PATH,
                Some(SERVER),
                "CloseNotification",
                &(id,),
            )
            .await;
    }
}

/// Milliseconds the computer has spent asleep since it started: what the clock that counts
/// suspend is ahead of the one that doesn't.
fn slept_total() -> Ms {
    let read = |clock| {
        let mut t = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: writes the `timespec` we own.
        unsafe { libc::clock_gettime(clock, &mut t) };
        t.tv_sec as Ms * 1000 + t.tv_nsec as Ms / 1_000_000
    };
    read(libc::CLOCK_BOOTTIME) - read(libc::CLOCK_MONOTONIC)
}

struct Loop {
    paths: Paths,
    state: Publisher<State>,
    engine: Engine,
    saved_alarms: Vec<Alarm>,
    saved_memory: Memory,
    quiet: BTreeSet<u64>,
    fullscreen: bool,
    silent_in_fullscreen: bool,
    outbox: Vec<(Note, u32, Instant)>,
    sent: BTreeMap<u32, Sent>,
}

impl Loop {
    /// Whether a notice would be held back now.
    /// Whether the shell keeps quiet right now.
    fn muted(&self) -> bool {
        let server = Handle::<Notifications>::is_running().then(|| Handle::<Notifications>::get().state());
        hushed(self.fullscreen && self.silent_in_fullscreen, server.as_deref())
    }

    fn take(&mut self, outs: Vec<Out>, now: Ms, config: &crate::config::Config, slept: Option<(Ms, Ms)>) {
        let cfg = &config.schedule;
        for out in outs {
            match out {
                Out::Rang(id) => {
                    self.quiet.remove(&id);
                    if !cfg.through_dnd && self.muted() {
                        self.quiet.insert(id);
                        if let Some(r) = self.engine.memory.ringing.iter().find(|r| r.id == id) {
                            self.outbox.push((Note::alarm(r, cfg), 0, Instant::now()));
                        }
                    }
                }
                Out::Remind(r) => {
                    let note = Note::reminder(r, now, cfg);
                    if heard(&Rules::new(config), &note.app, self.muted(), now) {
                        sound::play(&cfg.reminder_sound, config);
                    }
                    self.outbox.push((note, 0, Instant::now()));
                }
                Out::Late(list) => {
                    self.outbox
                        .push((Note::late(&list, slept, now), 0, Instant::now()));
                }
            }
        }
    }

    /// The sound to play for what rings out loud now.
    fn ringing_sound(&self) -> Option<String> {
        self.engine
            .memory
            .ringing
            .iter()
            .find(|r| !self.quiet.contains(&r.id))
            .map(|r| r.sound.clone())
    }

    async fn flush(&mut self) {
        let now = Instant::now();
        let mut kept = Vec::new();
        for (note, tries, at) in std::mem::take(&mut self.outbox) {
            if at > now {
                kept.push((note, tries, at));
                continue;
            }
            match note.send().await {
                Ok(id) => {
                    self.sent.insert(id, note.sent);
                }
                Err(e) if tries + 1 < TRIES => {
                    tracing::debug!("schedule: notification: {e}");
                    kept.push((note, tries + 1, now + RETRY));
                }
                Err(e) => tracing::warn!("schedule: \"{}\" was not shown: {e}", note.summary),
            }
        }
        self.outbox = kept;
    }

    /// Persists and publishes what changed, and takes down notices of alarms that are over.
    async fn settle(&mut self, now: Ms) {
        let ringing: BTreeSet<u64> = self.engine.memory.ringing.iter().map(|r| r.id).collect();
        self.quiet.retain(|id| ringing.contains(id));
        let over: Vec<u32> = self
            .sent
            .iter()
            .filter(|(_, s)| matches!(s, Sent::Alarm(a) if !ringing.contains(a)))
            .map(|(id, _)| *id)
            .collect();
        for id in over {
            self.sent.remove(&id);
            close(id).await;
        }
        self.outbox
            .retain(|(n, ..)| !matches!(n.sent, Sent::Alarm(a) if !ringing.contains(&a)));

        if self.engine.alarms != self.saved_alarms {
            store(&self.paths.alarms, &self.engine.alarms);
            self.saved_alarms = self.engine.alarms.clone();
        }
        // `checked` and `seen` move at every look: not worth a write by themselves
        let mut remembered = self.engine.memory.clone();
        remembered.checked = self.saved_memory.checked;
        remembered.seen = self.saved_memory.seen;
        if remembered != self.saved_memory || now - self.saved_memory.checked > 3_600_000 {
            store(&self.paths.memory, &self.engine.memory);
            self.saved_memory = self.engine.memory.clone();
        }

        let m = &self.engine.memory;
        idle::hold(
            idle::Source::Alarm,
            !m.ringing.is_empty() || !m.snoozed.is_empty(),
        );
        self.state.set(State {
            ready: true,
            alarms: self.engine.alarms.clone(),
            ringing: m.ringing.clone(),
            quiet: self.quiet.clone(),
            snoozed: m.snoozed.clone(),
            missed: m.missed.clone(),
        });
        let next = self.engine.next_alarm(now);
        let loud = self.ringing_sound().is_some();
        face::publish(|f| {
            f.next = next;
            f.ringing = if loud { window::TAKES } else { 0 };
        });
    }

    fn command(&mut self, command: Command, cfg: &Config) {
        let now = now_ms();
        match command {
            Command::Save(mut a) => {
                a.label = clean(&a.label, MAX_LABEL);
                a.hour = a.hour.min(23);
                a.minute = a.minute.min(59);
                self.engine.save(a, now);
            }
            Command::Delete(id) => self.engine.delete(id),
            Command::Toggle(id) => self.engine.toggle(id, now),
            Command::Snooze(id) => self.engine.snooze(id, now, cfg),
            Command::Stop(id) => self.engine.stop(id),
            Command::ClearMissed => self.engine.memory.missed.clear(),
            Command::Fullscreen(on) => self.fullscreen = on,
        }
    }

    /// An `ActionInvoked` or `NotificationClosed` of the notification server.
    fn answer(&mut self, m: &zbus::Message, cfg: &Config) {
        let header = m.header();
        match header.member().map(|m| m.as_str()) {
            Some("ActionInvoked") => {
                let Ok((id, action)) = m.body().deserialize::<(u32, String)>() else {
                    return;
                };
                let Some(sent) = self.sent.remove(&id) else {
                    return;
                };
                let now = now_ms();
                match (sent, action.as_str()) {
                    (Sent::Reminder(r), "snooze") => self.engine.snooze_reminder(r, now, cfg),
                    (Sent::Reminder(r), "open" | "default") => open_day(r.start),
                    (Sent::Alarm(a), "snooze") => self.engine.snooze(a, now, cfg),
                    (Sent::Alarm(a), "stop") => self.engine.stop(a),
                    _ => {}
                }
            }
            Some("NotificationClosed") => {
                if let Ok((id, _)) = m.body().deserialize::<(u32, u32)>() {
                    self.sent.remove(&id);
                }
            }
            _ => {}
        }
    }
}

/// Do not disturb, a shared screen, or a fullscreen window that asks for silence.
fn hushed(fullscreen: bool, server: Option<&notifications::State>) -> bool {
    fullscreen || server.is_some_and(notifications::State::keeps_quiet)
}

/// Whether a reminder's chime may sound: as its notification would, by the calendar's own rule
/// under Settings › notifications.
fn heard(rules: &Rules, app: &str, quiet: bool, now: Ms) -> bool {
    let key = rules::key(app);
    let rule = rules.app(&key, now);
    // the chime has its own setting, so only this calendar's "no sound" silences it, not the
    // switch for every notification's sound (off unless asked for)
    let silenced = rules.apps.get(&key).is_some_and(|own| own.sound == Some(false));
    !silenced && rule.popups && rule.muted.is_none() && (!quiet || rule.through)
}

/// Shows the day of `at` in the quick panel's calendar.
fn open_day(at: Ms) {
    face::ask_for_day(at);
    crate::services::hub::runtime().spawn_blocking(|| {
        crate::ipc::client::msg(crate::ipc::Call::new("quickPanel", "tab", &["calendar"]))
    });
}

impl Drop for Loop {
    /// Switched off, it keeps nothing awake.
    fn drop(&mut self) {
        idle::hold(idle::Source::Alarm, false);
    }
}

/// The service's loop, apart from where its parts come from.
pub async fn service(
    paths: Paths,
    state: Publisher<State>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    mut config: watch::Receiver<Arc<crate::config::Config>>,
) {
    let clock = clock::WallClock::new()
        .inspect_err(|e| tracing::warn!("schedule: no wall clock timer: {e}"))
        .ok();
    let alarms: Vec<Alarm> = load(&paths.alarms);
    let memory: Memory = load(&paths.memory);
    let mut l = Loop {
        saved_alarms: alarms.clone(),
        saved_memory: memory.clone(),
        engine: Engine { alarms, memory },
        paths: paths.clone(),
        state,
        quiet: BTreeSet::new(),
        fullscreen: false,
        silent_in_fullscreen: false,
        outbox: Vec::new(),
        sent: BTreeMap::new(),
    };
    let mut answers = server_signals().await;
    let mut files: std::pin::Pin<Box<dyn futures::Stream<Item = _> + Send>> =
        Box::pin(crate::panels::widgets::files::watch(vec![
            paths.accounts.clone(),
            paths.local.clone(),
            paths.zone.clone(),
        ]));
    let mut has_calendars = paths.has_calendars();
    let mut calendar: Option<(Handle<Calendars>, BoxStream<'static, Arc<calendars::State>>)> = None;
    let mut asleep = slept_total();
    let mut slept: Option<(Ms, Ms)> = None;
    let mut ring_at: Option<Instant> = None;
    let mut playing: Option<crate::services::sounds::Playing> = None;

    loop {
        let root = config.borrow().clone();
        let cfg = &root.schedule;
        l.silent_in_fullscreen = root.notifications.silent_in_fullscreen;

        if !(cfg.reminders && has_calendars) {
            calendar = None;
        } else if calendar.is_none() {
            let handle = Handle::<Calendars>::get();
            let changes = handle.changes().boxed();
            calendar = Some((handle, changes));
        }
        // no calendars at all reads as no events; calendars not read yet as not known
        let events = match &calendar {
            Some((h, _)) => {
                let s = h.state();
                s.ready.then(|| s.events.clone())
            }
            None => Some(Arc::default()),
        };
        let events = events.as_deref().map(Vec::as_slice);

        let now = now_ms();
        let total = slept_total();
        if total - asleep > 5_000 {
            slept = Some((now - (total - asleep), now));
        }
        asleep = total;
        let outs = l.engine.step(now, events, cfg);
        l.take(outs, now, &root, slept);
        if slept.is_some_and(|(_, woke)| now - woke > 60_000) {
            slept = None;
        }
        l.settle(now).await;
        l.flush().await;

        let next = l.engine.next_wake(now, events, cfg);
        match l.ringing_sound() {
            Some(_) => ring_at = Some(ring_at.unwrap_or_else(Instant::now)),
            // answered: the sound stops with it
            None => (ring_at, playing) = (None, None),
        }
        let retry = l.outbox.iter().map(|(_, _, at)| *at).min();

        tokio::select! {
            () = wake(clock.as_ref(), next) => {}
            command = commands.recv() => match command {
                Some(c) => l.command(c, cfg),
                None => return,
            },
            c = config.changed() => if c.is_err() {
                return;
            },
            Some(m) = answers.next() => l.answer(&m, cfg),
            _ = async { match &mut calendar {
                Some((_, changes)) => { changes.next().await; }
                None => std::future::pending().await,
            } } => {}
            Some(file) = files.next() => {
                if file.path == paths.zone {
                    // every time of day is another moment now
                    clock::new_zone();
                }
                has_calendars = paths.has_calendars();
            }
            () = at(ring_at) => {
                if playing.as_ref().is_none_or(|p| p.ended())
                    && let Some(name) = l.ringing_sound()
                {
                    playing = sound::start(&name, &root);
                }
                ring_at = Some(Instant::now() + RING_EVERY);
            }
            () = at(retry) => {}
        }
    }
}

async fn at(when: Option<Instant>) {
    match when {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

async fn wake(clock: Option<&clock::WallClock>, next: Option<Ms>) {
    match (clock, next) {
        (Some(c), next) => c.until(next).await,
        (None, Some(t)) => {
            let left = (t - now_ms()).clamp(0, 60_000);
            tokio::time::sleep(Duration::from_millis(left as u64)).await;
        }
        (None, None) => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests;
