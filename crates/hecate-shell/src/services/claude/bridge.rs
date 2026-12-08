//! `ClaudeSessions.qml`: every Claude Code session on the machine as its hooks report it, and
//! the permission requests waiting for an answer.
//!
//! Claude Code runs `scripts/claude/hook.py` for its hook events. The hook sends each event
//! over a user-only Unix socket to `scripts/claude/bridge.py`, which this service runs as a
//! child (Python stays: Claude Code itself starts the hook, and the bridge is the part that
//! holds a hook open). The bridge keeps the session list and holds the hook of a permission
//! request until someone answers; the messages are in `scripts/claude/README.md`.
//!
//! Safety: nothing here allows anything by itself. A request is allowed only by
//! [`Command::Allow`] or [`Command::AllowAlways`], which only a press in a panel sends. When
//! the shell or the bridge is not running, the socket fails or no answer comes, the hook prints
//! no decision and Claude Code asks in its terminal as it always does. No IPC target, shortcut
//! or anything else a program can call may send an allow: a session could approve itself.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command as Process};

use crate::config::Config;
use crate::services::hub::{Backoff, Io, Service};

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Terminal {
    pub name: String,
    pub pid: i64,
    /// The compositor's window id when the hook knew it; the panel fills it in from the window
    /// list otherwise.
    pub window_id: String,
    pub tty: String,
}

/// One session, as `bridge.py` reports it (`ClaudeSessions.sessions`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub cwd: String,
    /// `cwd` with the home directory as `~`.
    pub dir: String,
    pub name: String,
    /// `waiting`, `working`, `done` or `idle`.
    pub state: String,
    /// `permission`, `input` or empty.
    pub waiting_for: String,
    pub activity: String,
    pub tool: String,
    /// Claude's last message of the finished turn, at most 400 characters.
    pub summary: String,
    /// Why the last turn failed (`rate_limit`, ...).
    pub error: String,
    pub message: String,
    pub permission_mode: String,
    pub model: String,
    pub started_at: i64,
    pub updated_at: i64,
    pub turn_started_at: i64,
    pub done_at: i64,
    pub pid: i64,
    pub terminal: Terminal,
    pub subagents: i64,
    /// The session has exited; it stays listed while it has a result to show.
    pub ended: bool,
    /// Ids of its pending permission requests.
    pub requests: Vec<String>,
    /// A fraction when the session has one (a todo list).
    pub progress: Option<f64>,
}

/// One pending permission request (`ClaudeSessions.requests`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    pub session_id: String,
    pub cwd: String,
    pub dir: String,
    pub name: String,
    pub tool: String,
    /// `run`, `edit`, `write`, `read`, `fetch`, `search` or `use`.
    pub verb: String,
    /// `nix build`, `Bar.qml`, `example.org`.
    pub subject: String,
    pub title: String,
    /// The whole command, path or URL, at most 2000 characters.
    pub detail: String,
    pub agent_type: String,
    pub created_at: i64,
    /// Claude Code offered an allow rule to stop asking.
    pub can_always: bool,
    pub always_label: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// The bridge runs and its socket is listening.
    pub available: bool,
    pub socket: String,
    /// Why the bridge is not listening, empty when it is or was never tried.
    pub error: String,
    pub sessions: Vec<Session>,
    pub requests: Vec<Request>,
    /// Counts the "look" actions of request notifications; `look` names the session.
    pub looks: u64,
    pub look: String,
}

#[derive(Debug)]
pub enum Command {
    /// Allow this one call.
    Allow(String),
    /// Allow it and stop asking for calls like it: the rule Claude Code itself suggested.
    AllowAlways(String),
    /// Deny it; `stop` also ends Claude's turn, as Esc does in the terminal.
    Deny { id: String, message: String, stop: bool },
    /// Give no answer: the prompt in the terminal stands.
    HandBack(String),
    /// Drop a done or ended session from the list.
    Dismiss(String),
}

pub struct Bridge;

/// Whether the bridge should run: `claude.enable` (off by default) and `claude.bridge.enable`.
pub fn wanted(config: &Config) -> bool {
    config.claude.enable && config.claude.bridge.enable
}

/// Where the shell's scripts are: `$HECATE_SHELL_SCRIPTS`, the linked config, next to the QML
/// IPC wrapper of the package, else the checkout.
pub fn script(rel: &str) -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("HECATE_SHELL_SCRIPTS") {
        candidates.push(PathBuf::from(dir).join(rel));
    }
    let config = std::env::var("XDG_CONFIG_HOME")
        .unwrap_or_else(|_| format!("{}/.config", std::env::var("HOME").unwrap_or_default()));
    candidates.push(PathBuf::from(format!(
        "{config}/quickshell/end4-pC/scripts/{rel}"
    )));
    if let Ok(ipc) = std::env::var(crate::ipc::client::QML_IPC_ENV)
        && let Some(bin) = std::path::Path::new(&ipc).parent()
    {
        candidates.push(
            bin.parent()
                .unwrap_or(bin)
                .join("share/hecate-shell/end4-pC/scripts")
                .join(rel),
        );
    }
    candidates.push(PathBuf::from(format!(
        "{}/../../shell/end4-pC/scripts/{rel}",
        env!("CARGO_MANIFEST_DIR")
    )));
    candidates
        .iter()
        .find(|c| c.exists())
        .cloned()
        .unwrap_or_else(|| candidates.swap_remove(0))
}

/// One line from the bridge folded into the state. Returns the line's type for the caller's
/// bookkeeping (`hello` means the config line should go out).
pub fn receive(state: &mut State, line: &str) -> Option<String> {
    let message: Value = serde_json::from_str(line).ok()?;
    let ty = message.get("type")?.as_str()?.to_owned();
    match ty.as_str() {
        "state" => {
            state.sessions = list(&message, "sessions");
            state.requests = list(&message, "requests");
        }
        "event" => {
            // a "look" is the action of a request's notification
            if message.get("name").and_then(Value::as_str) == Some("look") {
                state.looks += 1;
                state.look = message
                    .get("session")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
            }
        }
        "hello" => {
            state.socket = message
                .get("socket")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            state.error.clear();
            state.available = true;
        }
        "error" => {
            state.error = message
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the bridge failed")
                .to_owned();
            tracing::warn!("claude: bridge: {}", state.error);
        }
        "log" => {
            let said = message.get("message").and_then(Value::as_str).unwrap_or("");
            tracing::info!("claude: bridge: {said}");
        }
        _ => {}
    }
    Some(ty)
}

fn list<T: for<'de> Deserialize<'de>>(message: &Value, key: &str) -> Vec<T> {
    message
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The line a command sends to the bridge.
pub fn encode(command: &Command) -> String {
    let v = match command {
        Command::Allow(id) => json!({ "type": "decide", "id": id, "behavior": "allow", "scope": "once" }),
        Command::AllowAlways(id) => {
            json!({ "type": "decide", "id": id, "behavior": "allow", "scope": "always" })
        }
        Command::Deny { id, message, stop } => {
            let mut d = json!({ "type": "decide", "id": id, "behavior": "deny" });
            if !message.is_empty() {
                d["message"] = json!(message);
            }
            if *stop {
                d["interrupt"] = json!(true);
            }
            d
        }
        Command::HandBack(id) => json!({ "type": "pass", "id": id }),
        Command::Dismiss(session) => json!({ "type": "dismiss", "session": session }),
    };
    format!("{v}\n")
}

struct Running {
    child: Child,
    stdin: ChildStdin,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
}

fn start() -> std::io::Result<Running> {
    let mut child = Process::new("python3")
        .arg(script("claude/bridge.py"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("no stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("no stdout"))?;
    Ok(Running {
        child,
        stdin,
        lines: BufReader::new(stdout).lines(),
    })
}

impl Service for Bridge {
    const NAME: &'static str = "claude-bridge";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            let mut config = io.config.borrow().clone();
            if !wanted(&config) {
                // off: nothing runs and nothing listens
                io.state.set(State::default());
                if io.config.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let mut run = match start() {
                Ok(r) => r,
                Err(e) => {
                    io.state
                        .modify(|s| s.error = format!("cannot run python3 bridge.py: {e}"));
                    backoff.wait().await;
                    continue;
                }
            };
            backoff.started();
            let stop = serve(&mut io, &mut run, &mut config).await;
            // The bridge handed every waiting hook back to its terminal on the way out.
            let _ = run.child.start_kill();
            let _ = run.child.wait().await;
            io.state.modify(|s| {
                s.available = false;
                s.socket.clear();
                s.sessions.clear();
                s.requests.clear();
            });
            if stop == Stop::Disabled {
                continue;
            }
            backoff.wait().await;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Stop {
    /// The bridge ended or failed.
    Exited,
    /// Claude was switched off.
    Disabled,
}

async fn serve(io: &mut Io<Bridge>, run: &mut Running, config: &mut Arc<Config>) -> Stop {
    loop {
        tokio::select! {
            line = run.lines.next_line() => {
                let Ok(Some(line)) = line else { return Stop::Exited };
                let mut hello = false;
                io.state.modify(|s| hello = receive(s, &line).as_deref() == Some("hello"));
                if hello {
                    send_config(&mut run.stdin, config.claude.bridge.notifications).await;
                }
            }
            command = io.commands.recv() => {
                let Some(command) = command else { return Stop::Exited };
                // an answer is never kept for later
                if !io.state.get().available {
                    tracing::warn!("claude: the bridge is not running, dropped {command:?}");
                    continue;
                }
                if run.stdin.write_all(encode(&command).as_bytes()).await.is_err() {
                    return Stop::Exited;
                }
            }
            changed = io.config.changed() => {
                if changed.is_err() { return Stop::Exited }
                let next = io.config.borrow().clone();
                if !wanted(&next) { return Stop::Disabled }
                if next.claude.bridge.notifications != config.claude.bridge.notifications {
                    send_config(&mut run.stdin, next.claude.bridge.notifications).await;
                }
                *config = next;
            }
        }
    }
}

async fn send_config(stdin: &mut ChildStdin, notifications: bool) {
    let line = format!(
        "{}\n",
        json!({ "type": "config", "notifications": notifications })
    );
    let _ = stdin.write_all(line.as_bytes()).await;
}

#[cfg(test)]
mod tests;
