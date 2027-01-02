//! The Claude desktop widgets: usage, sessions, brief, update notes, notification digest, the
//! settings asker and the clipboard actions (`widgets/free/Claude*Free.qml`,
//! `widgets/Claude*Widget.qml`, `ClaudeRunner.qml`, `ClaudeBrief.qml`). What they run on is
//! `services/claude`. Only what a widget shows with a "sent" button is ever sent to Claude.

use std::path::PathBuf;
use std::sync::Arc;

use iced::Task;
use serde_json::Value;

use super::sources::{self, Repo, Updates};
use super::state::state_dir;
use super::time::Ms;
use crate::core::arm::Arm;
use crate::services::claude::{bridge, runner, usage};
use crate::services::notifications::Notification;
use crate::services::updates::text::visible;

pub const BRIEF_SYSTEM: &str = "You write a short brief for someone's desktop: two or three plain sentences, no markdown, no greeting, no lists. Mention only what the facts below say; invent nothing. Plain words, calm tone.";
pub const DIGEST_SYSTEM: &str = "You triage desktop notifications for one person. Each input line is `number|app|title|start of text`. Reply with only the lines that need a human soon (a person asking something, a failure, a deadline), as `number: five words on why`. Nothing else. If none matter, reply with exactly `none`.";
pub const NOTES_SYSTEM: &str = "You explain software updates to the person who owns the machine. Given git commit subjects of a NixOS config, write at most four lines, one per change that matters to them, in the form `word: one plain sentence`. The word is a short topic (greetd, flake, theme...). No markdown, no jargon you do not explain, nothing the commits do not say.";
pub const SETTINGS_SYSTEM: &str = "You change one setting of a desktop shell. The user says what they want; the list below is every setting as `key = json value`. Reply with exactly one line `key = json value` using a key from the list and a value of the same type, or `none: why` if no listed setting does it. Nothing else.";

/// The clipboard widget's actions and what each asks.
pub const CLIP_ACTIONS: [&str; 4] = ["explain", "to nix", "to toml", "translate"];

pub fn clip_system(action: &str, lang: &str) -> String {
    match action {
        "explain" => "Explain what this is in two or three plain sentences. Do not repeat it.".into(),
        "to nix" => {
            "Convert this to an equivalent Nix expression. Reply with only the Nix code, no fences.".into()
        }
        "to toml" => "Convert this to equivalent TOML. Reply with only the TOML, no fences.".into(),
        "translate" => format!(
            "Translate this into English. If it is already English, translate it into the language with code '{}'. Reply with only the translation.",
            if lang == "en" { "hu" } else { lang }
        ),
        _ => String::new(),
    }
}

/// Which widget a message is about; each has its own "sent" toggle and runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Which {
    Brief,
    Digest,
    Notes,
    Settings,
    Clip,
}

/// One `claude -p` run, as `ClaudeRunner.qml` held it.
#[derive(Debug, Default, Clone)]
pub struct Run {
    pub running: bool,
    pub done: bool,
    pub result: String,
    pub error: String,
}

impl Run {
    pub fn start(&mut self) {
        self.running = true;
        self.done = false;
        self.result.clear();
        self.error.clear();
    }

    pub fn finish(&mut self, r: Result<String, String>) {
        self.running = false;
        self.done = true;
        match r {
            Ok(text) => self.result = text,
            Err(e) => self.error = e,
        }
    }

    pub fn reset(&mut self) {
        *self = Run::default();
    }

    /// Finished with an answer.
    pub fn answered(&self) -> bool {
        self.done && self.error.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Brief {
    pub scheduled: bool,
    pub every_minutes: i64,
    pub text: String,
    pub written_at: Ms,
    pub run: Run,
    pub loaded: bool,
}

impl Brief {
    pub fn next_at(&self) -> Ms {
        if self.scheduled && self.written_at > 0 {
            self.written_at + self.every_minutes * 60_000
        } else {
            0
        }
    }
}

pub fn brief_path() -> PathBuf {
    state_dir().join("user/claude-brief.json")
}

pub fn parse_brief(text: &str) -> Brief {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    Brief {
        scheduled: v["enabled"].as_bool() == Some(true),
        every_minutes: v["everyMinutes"]
            .as_i64()
            .filter(|n| *n > 0)
            .unwrap_or(60)
            .max(15),
        text: v["text"].as_str().unwrap_or("").to_owned(),
        written_at: v["writtenAt"].as_f64().map_or(0, |n| n as i64),
        run: Run::default(),
        loaded: true,
    }
}

pub fn brief_json(b: &Brief) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "enabled": b.scheduled,
        "everyMinutes": b.every_minutes,
        "text": b.text,
        "writtenAt": b.written_at,
    }))
    .unwrap_or_default()
}

/// What the brief sends, a line per fact.
pub fn brief_context(
    now: &str,
    weather: Option<(&str, i64)>,
    event: Option<(&str, &str)>,
    repos: &[Repo],
    updates: Option<&Updates>,
) -> Vec<String> {
    let mut l = vec![format!("now: {now}")];
    if let Some((desc, temp)) = weather.filter(|(d, _)| !d.is_empty()) {
        l.push(format!("weather: {desc}, {temp}"));
    }
    if let Some((title, when)) = event {
        l.push(format!("next event: {title} at {when}"));
    }
    for r in repos
        .iter()
        .filter(|r| r.changed > 0 || r.ahead > 0 || r.behind > 0)
        .take(6)
    {
        let state = if r.changed > 0 {
            "changed"
        } else if r.ahead > 0 {
            "ahead"
        } else {
            "behind"
        };
        l.push(format!("repo {}: {state}", r.name));
    }
    match updates {
        Some(Updates::CakeOs { behind: Some(n), .. }) if *n > 0 => {
            l.push(format!("cakeos updates waiting: {n}"));
        }
        Some(Updates::Packages(n)) if *n > 0 => l.push(format!("package updates waiting: {n}")),
        _ => {}
    }
    l
}

/// A line of the digest's answer: `3: a person asks`.
pub fn parse_picks(result: &str, count: usize) -> Vec<(usize, String)> {
    result
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let digits: String = line.chars().take_while(char::is_ascii_digit).collect();
            let n: usize = digits.parse().ok()?;
            let rest = line[digits.len()..].trim_start();
            let rest = rest.strip_prefix([':', '.', '-'])?;
            (1..=count).contains(&n).then(|| (n, rest.trim().to_owned()))
        })
        .collect()
}

/// The lines the digest sends: `number|app|title|start of text`.
pub fn digest_input(missed: &[&Notification]) -> String {
    missed
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let body: String = n
                .body
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(160)
                .collect();
            format!("{}|{}|{}|{}", i + 1, n.app_name, n.summary, body)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `word: one plain sentence` lines of the update notes.
pub fn parse_notes(result: &str) -> Vec<(String, String)> {
    result
        .lines()
        .map(|l| {
            l.trim_start_matches(|c: char| c == '-' || c == '*' || c.is_whitespace())
                .trim()
        })
        .filter(|l| !l.is_empty())
        .map(|l| match l.find(':') {
            Some(i) if i > 0 && i < 16 => (l[..i].to_lowercase(), l[i + 1..].trim().to_owned()),
            _ => (String::new(), l.to_owned()),
        })
        .collect()
}

/// The request the sessions widget answers: the first waiting session's.
pub fn waiting_request(b: &bridge::State) -> Option<&bridge::Request> {
    let first = b
        .sessions
        .iter()
        .find(|s| s.state == "waiting" && s.error.is_empty())?;
    b.requests.iter().find(|r| r.session_id == first.id)
}

/// The wait of a question on the desk: no click answers it until it has been drawn for a moment.
#[derive(Default)]
pub struct Wait {
    arm: Arm,
    /// Counts the questions: what the widget says it has drawn.
    pub asked: u64,
}

impl Wait {
    /// Another question, or the same one somewhere else.
    fn again(&mut self) {
        self.arm.start();
        self.asked += 1;
    }

    fn drawn(&mut self, asked: u64) {
        if asked == self.asked {
            self.arm.drawn();
        }
    }
}

/// Every setting with a boolean, number or string value, by dotted key.
pub fn flatten(v: &Value) -> std::collections::BTreeMap<String, Value> {
    fn walk(v: &Value, prefix: &str, out: &mut std::collections::BTreeMap<String, Value>) {
        if let Value::Object(o) = v {
            for (k, v) in o {
                let path = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                match v {
                    Value::Object(_) => walk(v, &path, out),
                    Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                        out.insert(path, v.clone());
                    }
                    _ => {}
                }
            }
        }
    }
    let mut out = Default::default();
    walk(v, "", &mut out);
    out
}

/// Whether a key names a secret: those are never listed and never changed from here.
pub fn secret_like(key: &str) -> bool {
    let k = key.to_lowercase();
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "api",
    ]
    .iter()
    .any(|w| k.contains(w))
}

/// `key = json value` lines of the settings that may be sent.
pub fn settings_list(flat: &std::collections::BTreeMap<String, Value>) -> Vec<String> {
    flat.iter()
        .filter(|(k, _)| !secret_like(k))
        .map(|(k, v)| format!("{k} = {v}"))
        .collect()
}

/// What Claude's one line means: a key from the list and a value of the same kind, or why not.
pub fn parse_proposal(
    answer: &str,
    flat: &std::collections::BTreeMap<String, Value>,
) -> Result<(String, Value), String> {
    let first = answer.lines().next().unwrap_or("").trim();
    let Some((key, value)) = first.split_once('=') else {
        let why = first.to_lowercase();
        return Err(if why.is_empty() {
            "no setting matched".into()
        } else {
            why
        });
    };
    let key = key.trim();
    let valid_key = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !valid_key {
        return Err(first.to_lowercase());
    }
    let Ok(v) = serde_json::from_str::<Value>(value.trim()) else {
        return Err("claude's answer was not a value".into());
    };
    let Some(old) = flat.get(key).filter(|_| !secret_like(key)) else {
        return Err(format!("no setting called {key}"));
    };
    let same = matches!(
        (old, &v),
        (Value::Bool(_), Value::Bool(_))
            | (Value::Number(_), Value::Number(_))
            | (Value::String(_), Value::String(_))
    );
    if !same {
        return Err("claude proposed the wrong kind of value".into());
    }
    if v.as_str().is_some_and(|s| !s.chars().all(visible)) {
        return Err("that value has characters that can't be shown".into());
    }
    Ok((key.to_owned(), v))
}

#[derive(Debug, Clone, Default)]
pub struct Proposal {
    pub key: String,
    pub value: Value,
}

/// The newest clipboard entry: text (decoded, at most 4000 characters) or an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clip {
    pub image: bool,
    pub body: String,
}

/// The newest entry in Reliquary's history, if any (entries are newest first).
pub fn newest(state: &crate::services::clipboard::State) -> Option<&crate::services::clipboard::EntryInfo> {
    state.entries.first()
}

/// The newest clipboard entry, read from Reliquary's history (its file, never a process).
/// The service never keeps secrets, so the card can't show one either.
pub async fn clip_read(entry: crate::services::clipboard::EntryInfo) -> Option<Clip> {
    use crate::services::clipboard::store::Kind;
    if entry.kind == Kind::Image {
        return Some(Clip {
            image: true,
            body: String::new(),
        });
    }
    crate::services::hub::runtime()
        .spawn_blocking(move || {
            use std::io::Read;
            // 4000 characters are at most 16000 bytes of UTF-8
            let mut buf = Vec::new();
            std::fs::File::open(&entry.path)
                .and_then(|f| f.take(16_000).read_to_end(&mut buf))
                .ok()?;
            let text = String::from_utf8_lossy(&buf).into_owned();
            let text = match entry.kind {
                Kind::Uris => crate::services::clipboard::select::uri_names(&text).join("\n"),
                _ => text,
            };
            Some(Clip {
                image: false,
                body: text.chars().take(4000).collect(),
            })
        })
        .await
        .ok()
        .flatten()
}

/// Everything the Claude widgets keep.
#[derive(Default)]
pub struct State {
    pub brief: Brief,
    pub digest: Run,
    /// The notifications the digest was asked about, in the order they were sent.
    pub digest_ids: Vec<u32>,
    /// Those of them that matter, and why. By id, because the list goes on changing.
    pub picks: Vec<(u32, String)>,
    /// Notification ids cleared from the digest.
    pub cleared: Vec<u32>,
    pub notes: Run,
    pub clip: Run,
    pub clip_action: String,
    pub clip_entry: Option<Clip>,
    /// Reliquary's id of the entry in `clip_entry`, so a history change that keeps the newest
    /// entry doesn't read it again.
    pub clip_id: Option<u64>,
    pub settings: Run,
    pub flat: std::collections::BTreeMap<String, Value>,
    pub prompt: String,
    pub proposal: Option<Proposal>,
    pub proposal_wait: Wait,
    pub problem: String,
    pub applied: String,
    pub context: std::collections::HashSet<&'static str>,
    pub bridge: Option<Arc<bridge::State>>,
    pub request_wait: Wait,
    pub usage: Option<Arc<usage::State>>,
    /// When the screen last locked (the idle service's lock time passing), ms.
    pub locked_at: Ms,
    pub locked: bool,
    /// Answers given, for the tests.
    #[cfg(test)]
    answered: Vec<bridge::Command>,
}

pub fn which_key(w: Which) -> &'static str {
    match w {
        Which::Brief => "brief",
        Which::Digest => "digest",
        Which::Notes => "notes",
        Which::Settings => "settings",
        Which::Clip => "clip",
    }
}

/// The tasks written from what the widgets show.
#[derive(Debug, Clone, Copy)]
pub enum Source {
    Brief,
    Notes,
    Digest,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Load,
    Loaded(Brief),
    Bridge(Arc<bridge::State>),
    Usage(Arc<usage::State>),
    Locked(bool),
    Sent(Which),
    /// A button: start this task with what there is to send now. The text isn't in the message,
    /// because it changes by itself and a click would be lost.
    Write(Source),
    Generate(Vec<String>),
    Scheduled(bool),
    Ran(Which, Result<String, String>),
    /// The lines to send and the notifications they are about.
    Digest(String, Vec<u32>),
    ClearRest(Vec<u32>),
    Notes(String),
    ClipEntry(Option<Clip>),
    ClipPick(&'static str, String),
    ClipDismiss,
    Prompt(String),
    Ask(String),
    Apply,
    No,
    Answer(String, String, bool),
    /// The sessions widget drew this question.
    RequestDrawn(u64),
    /// The settings widget drew this proposal.
    ProposalDrawn(u64),
    Terminal(String, String),
    Tick,
}

fn run_task(which: Which, system: String, input: String) -> Task<Msg> {
    Task::perform(runner::run(system, input), move |r| Msg::Ran(which, r))
}

impl State {
    pub fn load_task() -> Task<Msg> {
        Task::perform(
            async {
                let text = tokio::fs::read_to_string(brief_path()).await.unwrap_or_default();
                parse_brief(&text)
            },
            Msg::Loaded,
        )
    }

    fn save_brief(&self) {
        let path = brief_path();
        let text = brief_json(&self.brief);
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
        let _ = sources::write_file(&path, &text);
    }

    pub fn update(&mut self, msg: Msg, enabled: bool, now: Ms) -> Task<Msg> {
        match msg {
            Msg::Load => return Self::load_task(),
            Msg::Loaded(b) => {
                let run = std::mem::take(&mut self.brief.run);
                self.brief = Brief { run, ..b };
            }
            Msg::Bridge(s) => {
                // a session more or less moves the buttons
                let asks = |b: &bridge::State| {
                    waiting_request(b).map(|r| (r.id.clone(), r.session_id.clone(), b.sessions.len()))
                };
                if self.bridge.as_deref().and_then(asks) != asks(&s) {
                    self.request_wait.again();
                }
                self.bridge = Some(s);
            }
            Msg::RequestDrawn(asked) => self.request_wait.drawn(asked),
            Msg::ProposalDrawn(asked) => self.proposal_wait.drawn(asked),
            Msg::Usage(s) => self.usage = Some(s),
            Msg::Locked(l) => {
                if l && !self.locked {
                    self.locked_at = now;
                }
                self.locked = l;
            }
            Msg::Sent(w) => {
                let k = which_key(w);
                if !self.context.remove(k) {
                    self.context.insert(k);
                }
            }
            Msg::Generate(lines) => {
                if self.brief.run.running || !enabled {
                    return Task::none();
                }
                self.brief.run.start();
                return run_task(Which::Brief, BRIEF_SYSTEM.into(), lines.join("\n"));
            }
            Msg::Scheduled(on) => {
                self.brief.scheduled = on;
                self.save_brief();
            }
            Msg::Ran(w, r) => match w {
                Which::Brief => {
                    if let Ok(text) = &r
                        && !text.is_empty()
                    {
                        self.brief.text = text.clone();
                        self.brief.written_at = now;
                        self.save_brief();
                    }
                    self.brief.run.finish(r);
                }
                Which::Digest => {
                    self.digest.finish(r);
                    self.picks = parse_picks(&self.digest.result, self.digest_ids.len())
                        .into_iter()
                        .map(|(n, why)| (self.digest_ids[n - 1], why))
                        .collect();
                }
                Which::Notes => self.notes.finish(r),
                Which::Clip => self.clip.finish(r),
                Which::Settings => {
                    self.settings.finish(r.clone());
                    match r {
                        Ok(answer) => match parse_proposal(&answer, &self.flat) {
                            Ok((key, value)) => {
                                self.proposal = Some(Proposal { key, value });
                                self.proposal_wait.again();
                            }
                            Err(why) => self.problem = why,
                        },
                        Err(e) => self.problem = e,
                    }
                }
            },
            Msg::Digest(input, ids) => {
                if self.digest.running || input.is_empty() {
                    return Task::none();
                }
                self.digest.start();
                self.digest_ids = ids;
                self.picks.clear();
                return run_task(Which::Digest, DIGEST_SYSTEM.into(), input);
            }
            Msg::ClearRest(ids) => self.cleared.extend(ids),
            Msg::Notes(input) => {
                if self.notes.running || input.is_empty() {
                    return Task::none();
                }
                self.notes.start();
                return run_task(Which::Notes, NOTES_SYSTEM.into(), input);
            }
            Msg::ClipEntry(e) => self.clip_entry = e,
            Msg::ClipPick(action, body) => {
                if body.is_empty() || self.clip.running {
                    return Task::none();
                }
                self.clip_action = action.to_owned();
                self.clip.start();
                let lang: String = std::env::var("LANG")
                    .unwrap_or_else(|_| "en".into())
                    .chars()
                    .take(2)
                    .collect();
                return run_task(Which::Clip, clip_system(action, &lang), body);
            }
            Msg::ClipDismiss => self.clip.reset(),
            Msg::Prompt(p) => self.prompt = p,
            Msg::Ask(list) => {
                let text = self.prompt.trim().to_owned();
                if text.is_empty() || self.settings.running {
                    return Task::none();
                }
                self.proposal = None;
                self.problem.clear();
                self.applied.clear();
                self.settings.start();
                return run_task(
                    Which::Settings,
                    SETTINGS_SYSTEM.into(),
                    format!("settings:\n{list}\n\nrequest: {text}"),
                );
            }
            Msg::Apply if !self.proposal_wait.arm.may_click() => {}
            Msg::Apply => {
                if let Some(p) = self.proposal.take() {
                    self.applied = format!("{} is now {}", p.key, p.value);
                    super::super::common::set_config(&p.key, p.value);
                    self.prompt.clear();
                    self.reload_flat();
                }
            }
            Msg::No => {
                self.proposal = None;
                self.prompt.clear();
            }
            Msg::Answer(session, request, allow) => {
                #[cfg(not(test))]
                use crate::services::{Handle, claude::Bridge};
                // only the request the widget shows, still pending for that session, and only once
                // it can have been read
                let shown = self
                    .bridge
                    .as_deref()
                    .and_then(waiting_request)
                    .is_some_and(|r| r.id == request && r.session_id == session);
                if shown && self.request_wait.arm.may_click() {
                    let cmd = if allow {
                        bridge::Command::Allow(request)
                    } else {
                        bridge::Command::Deny {
                            id: request,
                            message: String::new(),
                            stop: false,
                        }
                    };
                    #[cfg(test)]
                    self.answered.push(cmd);
                    #[cfg(not(test))]
                    Handle::<Bridge>::get().send(cmd);
                }
            }
            Msg::Terminal(command, cwd) => {
                crate::panels::claude::detach(&["sh".into(), "-c".into(), command], Some(&cwd));
            }
            // `Widgets` has what they are written from
            Msg::Write(_) | Msg::Tick => {}
        }
        Task::none()
    }

    pub fn reload_flat(&mut self) {
        let text = std::fs::read_to_string(crate::config::path()).unwrap_or_default();
        self.flat = serde_json::from_str::<Value>(&text)
            .map(|v| flatten(&v))
            .unwrap_or_default();
    }

    /// Notifications that came in while the screen was locked and are still there.
    pub fn missed<'a>(&self, list: &'a [Notification]) -> Vec<&'a Notification> {
        if self.locked_at <= 0 {
            return vec![];
        }
        list.iter()
            .filter(|n| n.time >= self.locked_at && !self.cleared.contains(&n.id))
            .take(40)
            .collect()
    }
}

#[cfg(test)]
mod tests;
