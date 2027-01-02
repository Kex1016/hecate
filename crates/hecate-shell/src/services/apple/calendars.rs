//! The calendar service (`services/apple/Calendars.qml`): syncs every account in
//! `~/.config/hecate/calendars.toml` (iCloud and other CalDAV servers, read-only `.ics`
//! subscriptions, and the local calendar) and keeps the events for whoever asks.
//!
//! The work is done by `scripts/apple/dav.py`, which reads each account's app-specific
//! password from the keyring itself, so no password passes through the shell. It writes
//! `~/.local/state/quickshell/user/calendars/events.json` (the shown calendars, recurrences
//! expanded) and `user/contacts/contacts.json` (the launcher's contacts), and prints one JSON
//! line per account, which goes to the settings page's `status.json`. This service writes
//! `user/next-event.json` for the countdown widget.
//!
//! It syncs at start, every `calendars.syncInterval` minutes, 1.5 s after `calendars.toml`
//! changes, and 1.5 s after the settings page's `r` (`status.json`'s `syncRequested`, when it
//! is newer than this service). [`create`] adds an event (the Claude event card).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::panels::settings::calendars as accounts;
use crate::panels::widgets::sources::parse_iso;
use crate::panels::widgets::time::{Local, Ms, now_ms};
use crate::services::hub::{Handle, Io, Publisher, Service};

/// After an account change or a sync request: the settings page writes in bursts.
pub const SOON: Duration = Duration::from_millis(1500);

/// One event of `events.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Event {
    pub uid: String,
    pub title: String,
    /// ISO 8601: timed events carry an offset, all-day ones are local midnight with none.
    pub start: String,
    /// Exclusive for all-day events, as in iCalendar.
    pub end: String,
    pub all_day: bool,
    pub account: String,
    pub account_id: String,
    pub calendar: String,
    pub href: String,
    pub url: String,
    pub etag: String,
    pub color: String,
    pub location: String,
    pub notes: String,
    pub recurring: bool,
    pub writable: bool,
    /// The event's own alarms, in minutes before the start (negative: after it).
    pub alarms: Vec<i64>,
}

impl Event {
    pub fn start_ms(&self) -> Option<Ms> {
        parse_iso(&self.start)
    }

    /// The end, or a day (all-day) or a moment after the start when it has no duration.
    pub fn end_ms(&self) -> Ms {
        let start = self.start_ms().unwrap_or(0);
        match parse_iso(&self.end) {
            Some(end) if end > start => end,
            _ => start + if self.all_day { 86_400_000 } else { 1 },
        }
    }
}

/// `events.json`, sorted by start; anything unreadable is an empty list.
pub fn read_events(text: &str) -> Vec<Event> {
    let mut list: Vec<Event> = serde_json::from_str::<Vec<Value>>(text)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .filter(|e: &Event| e.start_ms().is_some())
        .collect();
    list.sort_by_key(|e| e.start_ms().unwrap_or(0));
    list
}

/// The next `count` events to start after `after` (not ones already under way).
pub fn upcoming(events: &[Event], after: Ms, count: usize) -> Vec<&Event> {
    events
        .iter()
        .filter(|e| e.start_ms().is_some_and(|s| s > after))
        .take(count)
        .collect()
}

/// The events overlapping `[from, to)`.
pub fn between(events: &[Event], from: Ms, to: Ms) -> Vec<&Event> {
    events
        .iter()
        .filter(|e| e.start_ms().is_some_and(|s| s < to) && e.end_ms() > from)
        .collect()
}

/// What `next-event.json` holds: the event, or `{}`.
pub fn next_json(next: Option<&Event>) -> Value {
    match next {
        Some(e) => json!({
            "title": e.title,
            "start": e.start,
            "end": e.end,
            "allDay": e.all_day,
            "account": e.account,
            "calendar": e.calendar,
            "location": e.location,
            "source": "calendar",
        }),
        None => json!({}),
    }
}

/// `2026-11-21T20:00:00+01:00`: an instant in local time with its offset.
pub fn iso_local(ms: Ms) -> String {
    let l = Local::at(ms);
    let off = l.offset / 60;
    let sign = if off < 0 { '-' } else { '+' };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
        l.year,
        l.month + 1,
        l.day,
        l.hour,
        l.minute,
        l.second,
        off.abs() / 60,
        off.abs() % 60
    )
}

/// The status patch of one of dav.py's account lines, and its error message.
pub fn status_patch(line: &Value) -> Option<(String, Value, Option<String>)> {
    let account = line.get("account")?.as_str()?.to_owned();
    let state = line.get("state").and_then(Value::as_str).unwrap_or("");
    let message = line.get("message").and_then(Value::as_str).unwrap_or("");
    let mut patch = json!({ "state": state, "message": message });
    let mut error = None;
    if state == "ok" {
        let synced = line
            .get("synced")
            .and_then(Value::as_str)
            .map_or_else(accounts::now_iso, str::to_owned);
        patch["synced"] = json!(synced);
        patch["checked"] = json!(synced);
    } else if !message.is_empty() {
        error = Some(message.to_owned());
    }
    Some((account, patch, error))
}

/// Where everything is.
#[derive(Debug, Clone)]
pub struct Paths {
    pub script: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
    pub local: PathBuf,
    pub contacts: PathBuf,
    pub next: PathBuf,
    pub status: PathBuf,
}

impl Paths {
    pub fn new() -> Paths {
        let state = accounts::state_dir();
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".local/share")
            });
        Paths {
            script: crate::scripts::path("apple/dav.py"),
            config: accounts::toml_path(),
            contacts: contacts_path(),
            next: crate::panels::widgets::sources::next_event_file(),
            status: accounts::status_path(),
            local: data.join("hecate/calendars/local.ics"),
            state,
        }
    }

    pub fn events(&self) -> PathBuf {
        self.state.join("events.json")
    }
}

impl Default for Paths {
    fn default() -> Paths {
        Paths::new()
    }
}

/// `user/contacts/contacts.json`, beside the calendars' state.
pub fn contacts_path() -> PathBuf {
    let state = accounts::state_dir();
    state
        .parent()
        .map_or_else(|| state.clone(), Path::to_path_buf)
        .join("contacts/contacts.json")
}

/// dav.py ends by itself well before this; a run that doesn't is ended.
const LIMIT: Duration = Duration::from_secs(15 * 60);

/// Runs dav.py: `input` goes on stdin as one JSON line, every JSON line it prints to
/// `on_line`. Returns the exit code and the last stderr line.
pub async fn run_script(
    paths: &Paths,
    args: &[&str],
    input: Option<&Value>,
    on_line: impl FnMut(Value),
) -> (i32, String) {
    // dropping the run ends the script
    tokio::time::timeout(LIMIT, run_to_end(paths, args, input, on_line))
        .await
        .unwrap_or_else(|_| (-1, "The calendar sync took too long and was stopped.".into()))
}

async fn run_to_end(
    paths: &Paths,
    args: &[&str],
    input: Option<&Value>,
    mut on_line: impl FnMut(Value),
) -> (i32, String) {
    let mut cmd = tokio::process::Command::new("sh");
    cmd.args([
        "-c",
        r#"command -v python3 >/dev/null 2>&1 || exit 127; exec python3 "$@""#,
        "sh",
    ])
    .arg(&paths.script)
    .args(args)
    .arg("--config")
    .arg(&paths.config)
    .arg("--state")
    .arg(&paths.state)
    .arg("--local")
    .arg(&paths.local)
    .arg("--contacts")
    .arg(&paths.contacts)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    let Ok(mut child) = cmd.spawn() else {
        return (-1, "the calendar sync would not start".into());
    };
    if let Some(mut stdin) = child.stdin.take() {
        if let Some(v) = input {
            let _ = stdin.write_all(format!("{v}\n").as_bytes()).await;
        }
        drop(stdin);
    }
    let stderr = child.stderr.take();
    let errors = tokio::spawn(async move {
        let mut last = String::new();
        if let Some(e) = stderr {
            let mut lines = BufReader::new(e).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if !l.trim().is_empty() {
                    last = l.trim().to_owned();
                }
            }
        }
        last
    });
    if let Some(out) = child.stdout.take() {
        let mut lines = BufReader::new(out).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                on_line(v);
            }
        }
    }
    let code = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(-1);
    let mut last = errors.await.unwrap_or_default();
    if code == 127 && last.is_empty() {
        last = "python3 is missing, so calendars cannot sync.".into();
    }
    (code, last)
}

fn note_status(paths: &Paths, line: &Value) -> Option<String> {
    let (account, patch, error) = status_patch(line)?;
    let mut status = read_status(&paths.status);
    status_set(&paths.status, &mut status, &account, patch);
    error
}

fn read_status(path: &Path) -> std::collections::BTreeMap<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn status_set(path: &Path, status: &mut std::collections::BTreeMap<String, Value>, id: &str, patch: Value) {
    let entry = status.entry(id.to_owned()).or_insert_with(|| json!({}));
    if let (Some(e), Some(p)) = (entry.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            e.insert(k.clone(), v.clone());
        }
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(status) {
        let _ = crate::panels::widgets::sources::write_file(path, &text);
    }
}

/// What the Claude event card asks for: `start`/`end` are local `YYYY-MM-DDTHH:MM` (or
/// `YYYY-MM-DD` all day), `calendar` a target (`local` or `account: calendar`, "" for the
/// default).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewEvent {
    pub title: String,
    pub start: Ms,
    pub end: Ms,
    pub all_day: bool,
    pub location: String,
    pub notes: String,
    pub calendar: String,
}

/// The JSON dav.py's `create` reads.
pub fn create_request(ev: &NewEvent, default_target: &str) -> Value {
    let date = |ms: Ms| {
        let l = Local::at(ms);
        format!("{:04}-{:02}-{:02}", l.year, l.month + 1, l.day)
    };
    let mut end = ev.end;
    if end <= ev.start {
        end = if ev.all_day {
            let l = Local::at(ev.start);
            Local::make(l.year, l.month as i32, l.day as i32 + 1, 0, 0)
        } else {
            ev.start + 3_600_000
        };
    }
    let title = ev.title.trim();
    json!({
        "title": if title.is_empty() { "event" } else { title },
        "start": if ev.all_day { date(ev.start) } else { iso_local(ev.start) },
        "end": if ev.all_day { date(end) } else { iso_local(end) },
        "allDay": ev.all_day,
        "location": ev.location,
        "notes": ev.notes,
        "target": if ev.calendar.is_empty() { default_target } else { ev.calendar.as_str() },
        "tz": "",
    })
}

/// Adds an event and has the service read the calendars again.
pub async fn create(ev: NewEvent, default_target: String) -> Result<Event, String> {
    let task = async move {
        let paths = Paths::new();
        create_at(&paths, &ev, &default_target).await
    };
    let r = crate::services::hub::runtime()
        .spawn(task)
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    if Handle::<Calendars>::is_running() {
        Handle::<Calendars>::get().send(Command::Reload);
    }
    r
}

pub async fn create_at(paths: &Paths, ev: &NewEvent, default_target: &str) -> Result<Event, String> {
    let mut result: Option<Value> = None;
    let (code, last) = run_script(
        paths,
        &["create"],
        Some(&create_request(ev, default_target)),
        |line| {
            if line.get("ok").is_some() {
                result = Some(line);
            } else {
                note_status(paths, &line);
            }
        },
    )
    .await;
    match result {
        Some(r) if r["ok"].as_bool() == Some(true) => {
            Ok(serde_json::from_value(r["event"].clone()).unwrap_or_default())
        }
        r => {
            let err = r
                .as_ref()
                .and_then(|r| r["error"].as_str())
                .filter(|e| !e.is_empty())
                .map(str::to_owned);
            Err(err.unwrap_or_else(|| {
                if last.is_empty() {
                    format!("The calendar would not take it (exit {code}).")
                } else {
                    last
                }
            }))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// `events.json` has been read (it may be empty).
    pub ready: bool,
    pub syncing: bool,
    /// When the last sync finished, and its error ("" when every account synced).
    pub last_synced: String,
    pub error: String,
    /// Every event of the shown calendars, by start.
    pub events: Arc<Vec<Event>>,
    /// Every place an event can go: `local` or `account: calendar`.
    pub targets: Vec<String>,
}

#[derive(Debug)]
pub enum Command {
    Sync,
    /// Read `events.json` again (after a create).
    Reload,
}

pub struct Calendars;

impl Service for Calendars {
    const NAME: &'static str = "calendars";
    type State = State;
    type Command = Command;

    async fn run(io: Io<Self>) {
        let Io {
            state,
            commands,
            config,
        } = io;
        service(Paths::new(), state, commands, config, SOON).await;
    }
}

struct Loop {
    paths: Paths,
    state: Publisher<State>,
    next_key: Option<String>,
}

impl Loop {
    fn load_events(&mut self) {
        let events = std::fs::read_to_string(self.paths.events())
            .map(|t| read_events(&t))
            .unwrap_or_default();
        self.state.modify(|s| {
            s.events = Arc::new(events);
            s.ready = true;
        });
        self.update_next();
    }

    fn load_targets(&self, text: Option<&str>) {
        let list = accounts::parse(text.unwrap_or(""));
        self.state
            .modify(|s| s.targets = accounts::new_event_targets(&list));
    }

    /// Writes `next-event.json` when the next event changed.
    fn update_next(&mut self) {
        let s = self.state.get();
        let next = upcoming(&s.events, now_ms(), 1).first().copied().cloned();
        let key = next
            .as_ref()
            .map_or_else(String::new, |e| format!("{}|{}|{}", e.uid, e.start, e.title));
        if self.next_key.as_ref() == Some(&key) {
            return;
        }
        self.next_key = Some(key);
        if let Some(dir) = self.paths.next.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = crate::panels::widgets::sources::write_file(
            &self.paths.next,
            &format!("{}\n", next_json(next.as_ref())),
        );
    }

    async fn sync(&mut self) {
        self.state.modify(|s| s.syncing = true);
        let mut collected: Option<String> = None;
        let paths = self.paths.clone();
        let (code, last) = run_script(&paths, &["sync"], None, |line| {
            if let Some(e) = note_status(&paths, &line) {
                collected.get_or_insert(e);
            }
        })
        .await;
        let error = if code == 0 {
            collected.unwrap_or_default()
        } else if last.is_empty() {
            format!("The calendar sync stopped (exit {code}).")
        } else {
            last
        };
        if !error.is_empty() {
            tracing::warn!("calendars: {error}");
        }
        self.state.modify(|s| {
            s.syncing = false;
            s.last_synced = accounts::now_iso();
            s.error = error;
        });
        self.load_events();
    }
}

/// The service's loop, apart from where its parts come from.
pub async fn service(
    paths: Paths,
    state: Publisher<State>,
    mut commands: tokio::sync::mpsc::UnboundedReceiver<Command>,
    mut config: tokio::sync::watch::Receiver<Arc<crate::config::Config>>,
    soon: Duration,
) {
    let started = now_ms();
    let mut l = Loop {
        paths: paths.clone(),
        state,
        next_key: None,
    };
    l.load_events();
    l.load_targets(std::fs::read_to_string(&paths.config).ok().as_deref());
    let mut files: std::pin::Pin<Box<dyn futures::Stream<Item = _> + Send>> =
        Box::pin(crate::panels::widgets::files::watch(vec![
            paths.config.clone(),
            paths.status.clone(),
            paths.events(),
        ]));
    let interval =
        |c: &crate::config::Config| Duration::from_secs(c.calendars.sync_interval.max(1) as u64 * 60);
    let mut every = interval(&config.borrow());
    let mut next_sync = tokio::time::Instant::now() + every;
    let mut minute = tokio::time::interval(Duration::from_secs(60));
    // the first sync, as the QML timer's triggeredOnStart
    let mut due: Option<tokio::time::Instant> = Some(tokio::time::Instant::now());
    let mut seen_config = false;
    let mut last_request = String::new();
    loop {
        let wait = async {
            match due {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = files.next() => {
                let Some(changed) = changed else {
                    files = Box::pin(futures::stream::pending());
                    continue;
                };
                if changed.path == paths.config {
                    l.load_targets(changed.text.as_deref());
                    // the first read is the start, which syncs anyway
                    if seen_config {
                        due = Some(tokio::time::Instant::now() + soon);
                    }
                    seen_config = true;
                } else if changed.path == paths.status {
                    let asked = changed
                        .text
                        .as_deref()
                        .and_then(|t| serde_json::from_str::<Value>(t).ok())
                        .and_then(|v| v.get("syncRequested").and_then(Value::as_str).map(str::to_owned))
                        .unwrap_or_default();
                    // `r` on the calendars page; an older request was before this shell
                    if !asked.is_empty()
                        && asked != last_request
                        && parse_iso(&asked).is_some_and(|t| t >= started)
                    {
                        last_request = asked;
                        due = Some(tokio::time::Instant::now() + soon);
                    }
                } else {
                    l.load_events();
                }
            }
            command = commands.recv() => match command {
                None => return,
                Some(Command::Sync) => due = Some(tokio::time::Instant::now()),
                Some(Command::Reload) => l.load_events(),
            },
            () = wait => {
                due = None;
                next_sync = tokio::time::Instant::now() + every;
                l.sync().await;
            }
            () = tokio::time::sleep_until(next_sync) => {
                next_sync = tokio::time::Instant::now() + every;
                l.sync().await;
            }
            _ = minute.tick() => l.update_next(),
            ch = config.changed() => {
                if ch.is_err() {
                    return;
                }
                let now = interval(&config.borrow());
                if now != every {
                    every = now;
                    next_sync = tokio::time::Instant::now() + every;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
