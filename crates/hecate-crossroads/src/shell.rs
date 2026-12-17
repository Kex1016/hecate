//! Asking the shell: hecate-shell's socket, the same newline-delimited JSON
//! `hecate-shell msg` speaks (`crates/hecate-shell/src/ipc`).
//!
//! # The `portal` target (the contract the shell's portal dialogs answer)
//!
//! Every question for the person is one call, answered when the person answers:
//!
//! | Call | Arguments | Answer |
//! | --- | --- | --- |
//! | `portal ask <question>` | a JSON [`question`](#questions) | a JSON answer `{"response": 0/1/2, ...}` |
//! | `portal update <id> <json>` | the question's `id`, a JSON object of changed fields | none |
//! | `portal close <id>` | the question's `id` | none: the dialog goes away, the `ask` call answers `{"response": 2}` |
//!
//! `ask` holds its connection open until the person answers (no timeout on Crossroads' side),
//! so one connection carries one question. The shell queues questions and never shows one
//! over the lock (plan part 1, "Two dialogs at once").
//!
//! ## Questions
//!
//! Each has `id` (the request's object path, unique while it is open), `kind`, `app_id` (may
//! be empty for apps outside a sandbox), `app_name` (from its desktop file, else the id),
//! `app_icon` and `parent_window` (`wayland:<xdg-foreign handle>` or empty). Then, per kind:
//!
//! - `access`: `title`, `subtitle`, `body`, `icon`, `grant_label`, `deny_label`, `modal`, and
//!   `choices`: `[{"id", "label", "options": [{"id", "label"}], "default"}]` (no `options`:
//!   a check box, `default` "true"/"false"). Answer: `{"response", "choices": [[id, value]]}`.
//! - `app_chooser`: `content_type`, `uri`, `filename`, `last_choice`, `activation_token`,
//!   `modal`, `apps`: `[{"id", "name", "icon", "comment", "default", "last"}]` in the order to
//!   show them (last choice first, then the default apps for the type). Answer:
//!   `{"response", "choice": "<app id>", "always": bool, "activation_token"}`. `always` makes
//!   Crossroads write the choice to `~/.config/hecate-mimeapps.list`. `update` sends
//!   `{"apps": [...]}`.
//!
//! - `shortcuts` (GlobalShortcuts): `configure` (true when the app asked to change shortcuts
//!   it already has), `shortcuts`: `[{"id", "description", "asked", "key", "error"}]`, keys
//!   in hecate's config syntax (`Ctrl+Shift+d`, `Super+F10`, "" for none): `asked` is what the
//!   app prefers, `key` what it would get, `error` why `key` is taken now (asked again with
//!   the reasons when hecate refused a choice). Answer: `{"response", "shortcuts":
//!   [{"id", "key"}]}`, `key` "" leaves one unbound.
//! - `background` (Background): `comment` (from the desktop file). Answer: `{"response",
//!   "allow": bool, "remember": bool}`.
//! - `wallpaper` (Wallpaper): `path` (a local file Crossroads checked), `name`, `set_on`
//!   (`background` or `both`; the lock screen keeps the blobs). The shell sets it before it
//!   answers. Answer: `{"response", "where": "all" | "<output>", "dither": bool}`.
//!
//! `response` is the portal's: 0 done, 1 cancelled by the person, 2 ended another way.
//!
//! `not_mine` (the shell runs but has no portal dialogs), an unknown target, or no shell at
//! all are a [`Refused`]: the request answers 2 and the person gets a notification.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::request::Request;

/// The variable the shell's socket can be named by (the shell reads the same one).
pub const SOCKET_ENV: &str = "HECATE_SHELL_SOCKET";

/// The target the shell's portal dialogs answer.
pub const TARGET: &str = "portal";

/// The shell's socket.
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os(SOCKET_ENV).filter(|p| !p.is_empty()) {
        return p.into();
    }
    crate::runtime_dir().join("hecate-shell.sock")
}

/// The shell's call, as `crates/hecate-shell/src/ipc` spells it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum WireRequest<'a> {
    Call {
        target: &'a str,
        function: &'a str,
        args: Vec<String>,
    },
}

/// The shell's answer, as `crates/hecate-shell/src/ipc` spells it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Ok(Option<String>),
    NotMine,
    Error(String),
    Targets(Vec<String>),
}

/// One call. `Err`: no shell listens, or it went away mid-call.
pub async fn call(target: &str, function: &str, args: Vec<String>) -> Result<Answer, String> {
    let path = socket_path();
    let stream = UnixStream::connect(&path)
        .await
        .map_err(|e| format!("no shell at {}: {e}", path.display()))?;
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_string(&WireRequest::Call {
        target,
        function,
        args,
    })
    .map_err(|e| e.to_string())?;
    line.push('\n');
    write
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("shell: {e}"))?;
    let mut lines = BufReader::new(read).lines();
    let reply = lines
        .next_line()
        .await
        .map_err(|e| format!("shell: {e}"))?
        .ok_or("the shell closed the connection")?;
    serde_json::from_str(&reply).map_err(|e| format!("bad answer from the shell: {e}"))
}

/// Why a question got no person to answer it, in words for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

/// How a question ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The shell's answer (an object with at least `response`).
    Answered(Value),
    /// The frontend closed the request first; the dialog was told to go.
    Closed,
    /// Nobody to ask: answer 2 and tell the person.
    Refused(Refused),
}

/// Ask the person `question` (its `id` is set to the request's path) and wait for the answer
/// or the request's `Close`, whichever comes first.
pub async fn ask(request: &Request, question: Value) -> Outcome {
    ask_as(request.path().as_str(), request.closed(), question).await
}

/// [`ask`] for a question that has no `Request` object (`GlobalShortcuts.ConfigureShortcuts`
/// lives as long as its session): `id` names it to the shell, and `gone` ending withdraws it.
pub async fn ask_as(id: &str, gone: impl std::future::Future<Output = ()>, mut question: Value) -> Outcome {
    let id = id.to_owned();
    if let Value::Object(map) = &mut question {
        map.insert("id".into(), Value::String(id.clone()));
    }
    let asked = call(TARGET, "ask", vec![question.to_string()]);
    let refused = |shown: &str, logged: String| {
        tracing::info!("portal: {id}: {logged}");
        Outcome::Refused(Refused(shown.to_owned()))
    };
    tokio::select! {
        answer = asked => match answer {
            Err(e) => refused("the shell isn't running", e),
            Ok(Answer::NotMine) => refused("the shell can't ask this yet", "not_mine".into()),
            Ok(Answer::Error(e)) => refused("the shell can't ask this yet", e),
            Ok(Answer::Targets(_)) => refused("the shell couldn't ask", "unexpected answer".into()),
            Ok(Answer::Ok(None)) => Outcome::Answered(serde_json::json!({ "response": 2 })),
            Ok(Answer::Ok(Some(text))) => match serde_json::from_str::<Value>(&text) {
                Ok(v @ Value::Object(_)) => Outcome::Answered(v),
                _ => {
                    tracing::warn!("portal: the shell answered {id} with {text:?}");
                    Outcome::Answered(serde_json::json!({ "response": 2 }))
                }
            },
        },
        () = gone => {
            if let Err(e) = call(TARGET, "close", vec![id.clone()]).await {
                tracing::debug!("portal: closing {id}: {e}");
            }
            Outcome::Closed
        }
    }
}

/// Tell an open dialog its question changed (`AppChooser.UpdateChoices`).
pub async fn update(id: &str, changes: Value) {
    if let Err(e) = call(TARGET, "update", vec![id.to_owned(), changes.to_string()]).await {
        tracing::debug!("portal: update {id}: {e}");
    }
}

/// `response` of an answer: 0, 1 or 2, anything else is 2.
pub fn response(answer: &Value) -> u32 {
    match answer.get("response").and_then(Value::as_u64) {
        Some(r @ 0..=2) => r as u32,
        _ => 2,
    }
}
