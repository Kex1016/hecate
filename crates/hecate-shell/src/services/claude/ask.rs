//! `ClaudeAsk.qml`'s runner: one question to the local Claude Code CLI on the user's own login,
//! no API key:
//!
//! ```text
//! claude -p --input-format stream-json --output-format stream-json
//! ```
//!
//! with no tools, no MCP servers, no hooks and no CLAUDE.md, in an empty working directory of
//! its own. So the only things that leave the machine are the question and the context chips
//! that were on when it was sent, and the panel's footer lists exactly those. Commands in an
//! answer never run by themselves: only the panel's gold button runs one.
//!
//! The panel owns the context (what the chips offer) and the buttons; this service runs the
//! process and folds its stream into [`State`].

use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command as Process};

use super::parse::{self, Sent};
use crate::services::hub::{Io, Service};

/// The system prompt the ask panel gives Claude.
pub const SYSTEM_PROMPT: &str = "You answer one quick question asked from the ask panel of hecate, a Wayland desktop shell on Linux (often NixOS, through CakeOS). You have no tools: you cannot read files, open pages or run anything, and you must never claim to have. The message holds only what the user chose to share: maybe the focused window's name, a text selection, the clipboard, or a screenshot or screen region. Answer briefly and directly, in plain prose. Use Markdown only for `inline code` and fenced code blocks. Put a command the user should run in its own ```sh block with nothing else in it; they run it in a terminal by pressing a button, so prefer commands that are safe to run as they are and say when one changes the system. Commands run in bash, in the directory the window shows when there is one.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    /// Writing the question.
    #[default]
    Compose,
    /// Waiting for the first words.
    Asking,
    /// Words arriving.
    Answering,
    Done,
    Error,
}

impl Phase {
    pub fn busy(self) -> bool {
        matches!(self, Phase::Asking | Phase::Answering)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// Claude Code was found on this machine (`checked` says the search has run).
    pub available: bool,
    pub checked: bool,
    pub claude_path: String,
    pub phase: Phase,
    pub question: String,
    pub answer: String,
    pub error: String,
    pub session_id: String,
    pub model: String,
}

/// One question.
#[derive(Debug)]
pub struct Question {
    pub text: String,
    /// What the chips let through, for the message's text half.
    pub sent: Sent,
    /// Images to attach, in order (PNG files).
    pub images: Vec<PathBuf>,
}

#[derive(Debug)]
pub enum Command {
    /// Look for `claude` again.
    Find,
    Ask(Question),
    /// Stop the answer that is arriving.
    Stop,
    /// Forget the conversation and the answer (the panel opens again).
    Reset,
}

pub struct Ask;

/// Where claude is: `$HECATE_CLAUDE_BIN`, PATH, then where its installers put it.
pub fn find_claude() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("HECATE_CLAUDE_BIN")
        && !p.is_empty()
    {
        return Some(PathBuf::from(p));
    }
    let executable = |p: &Path| {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let c = dir.join("claude");
            if executable(&c) {
                return Some(c);
            }
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let user = std::env::var("USER").unwrap_or_default();
    [
        format!("{home}/.local/bin/claude"),
        format!("{home}/.claude/local/claude"),
        format!("{home}/.nix-profile/bin/claude"),
        format!("/etc/profiles/per-user/{user}/bin/claude"),
        "/run/current-system/sw/bin/claude".to_owned(),
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| executable(p))
}

/// The empty working directory every question runs in.
pub fn ask_dir() -> PathBuf {
    let state = std::env::var("XDG_STATE_HOME")
        .unwrap_or_else(|_| format!("{}/.local/state", std::env::var("HOME").unwrap_or_default()));
    PathBuf::from(state).join("quickshell/user/claude-ask")
}

/// Screenshots and copies of the clipboard live here only while the panel is up.
pub fn run_dir() -> PathBuf {
    let run = std::env::var("XDG_RUNTIME_DIR")
        .unwrap_or_else(|_| format!("{}/.cache", std::env::var("HOME").unwrap_or_default()));
    PathBuf::from(run).join("hecate-claude-ask")
}

/// The arguments after the binary: nothing but the question reaches Claude.
pub fn args(resume: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--tools",
        "",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--settings",
        r#"{"disableAllHooks":true}"#,
        "--system-prompt",
        SYSTEM_PROMPT,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if let Some(id) = resume.filter(|i| !i.is_empty()) {
        // a follow-up carries on the same conversation
        a.push("--resume".into());
        a.push(id.to_owned());
    }
    a
}

/// What the process is not allowed to inherit from this shell's idea of a user session.
pub const ENV: &[(&str, &str)] = &[
    ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1"),
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
    ("CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY", "1"),
    // a question from the panel is not a session for the sessions panel
    ("HECATE_CLAUDE_BRIDGE", "0"),
];

/// The one line of `--input-format stream-json`: images first, then the text.
pub fn message(text: &str, images: &[String]) -> String {
    let mut content: Vec<serde_json::Value> = images
        .iter()
        .map(|data| {
            serde_json::json!({
                "type": "image",
                "source": { "type": "base64", "media_type": "image/png", "data": data }
            })
        })
        .collect();
    content.push(serde_json::json!({ "type": "text", "text": text }));
    format!(
        "{}\n",
        serde_json::json!({ "type": "user", "message": { "role": "user", "content": content } })
    )
}

/// A PNG as base64, scaled down to 1568 px on its long side as `magick -resize '1568x1568>'`
/// did.
pub fn encode_image(path: &Path) -> Option<String> {
    let img = image::open(path).ok()?;
    let img = if img.width().max(img.height()) > 1568 {
        img.resize(1568, 1568, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(base64(&png))
}

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Fold one stream line into the state, as `onEvent` did.
pub fn apply(state: &mut State, line: &str, got_delta: &mut bool, got_result: &mut bool) {
    let Some(e) = parse::event(line) else { return };
    if let Some(s) = e.session {
        state.session_id = s;
    }
    if let Some(m) = e.model {
        state.model = m;
    }
    if let Some(d) = e.delta {
        *got_delta = true;
        state.answer.push_str(&d);
        state.phase = Phase::Answering;
    }
    // without partial messages, the whole message at once
    if let Some(full) = e.full
        && !*got_delta
        && !full.is_empty()
    {
        state.answer = full;
        state.phase = Phase::Answering;
    }
    if e.done {
        *got_result = true;
        if let Some(err) = e.error {
            state.error = err;
            state.phase = Phase::Error;
        } else {
            if state.answer.is_empty()
                && let Some(r) = e.result
            {
                state.answer = r;
            }
            state.phase = Phase::Done;
        }
    }
}

struct Asking {
    child: Child,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    stderr: Option<tokio::process::ChildStderr>,
    got_delta: bool,
    got_result: bool,
}

async fn begin(io: &Io<Ask>, q: Question) -> Result<Asking, String> {
    let state = io.state.get();
    if !state.available || state.phase.busy() {
        return Err(String::new());
    }
    let text = q.text.trim();
    if text.is_empty() && q.sent == Sent::default() {
        return Err(String::new());
    }
    let images = {
        let paths = q.images.clone();
        super::super::hub::runtime()
            .spawn_blocking(move || paths.iter().filter_map(|p| encode_image(p)).collect::<Vec<_>>())
            .await
            .unwrap_or_default()
    };
    let body = message(&parse::prompt(text, &q.sent), &images);
    let dir = ask_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut cmd = Process::new(&state.claude_path);
    cmd.args(args(Some(&state.session_id)))
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in ENV {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", state.claude_path))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take();
    tokio::spawn(async move {
        let _ = stdin.write_all(body.as_bytes()).await;
        // EOF is what tells `claude -p` the message is whole
        drop(stdin);
    });
    io.state.modify(|s| {
        s.question = text.to_owned();
        s.answer.clear();
        s.error.clear();
        s.phase = Phase::Asking;
    });
    Ok(Asking {
        child,
        lines: BufReader::new(stdout).lines(),
        stderr,
        got_delta: false,
        got_result: false,
    })
}

impl Service for Ask {
    const NAME: &'static str = "claude-ask";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        find(&io).await;
        let mut running: Option<Asking> = None;
        loop {
            tokio::select! {
                command = io.commands.recv() => {
                    let Some(command) = command else { return };
                    match command {
                        Command::Find => find(&io).await,
                        Command::Ask(q) => {
                            // a question while one is running is ignored (the panel's send does too)
                            // (an answer that is already Done may still be reaping its process)
                            if running.is_some() && !io.state.get().phase.busy() {
                                running = None;
                            }
                            if running.is_none() {
                                match begin(&io, q).await {
                                    Ok(a) => running = Some(a),
                                    Err(e) if !e.is_empty() => io.state.modify(|s| {
                                        s.error = e;
                                        s.phase = Phase::Error;
                                    }),
                                    Err(_) => {}
                                }
                            }
                        }
                        Command::Stop => {
                            if let Some(mut a) = running.take() {
                                let _ = a.child.start_kill();
                                io.state.modify(|s| {
                                    if s.phase.busy() {
                                        s.phase = if s.answer.is_empty() { Phase::Compose } else { Phase::Done };
                                    }
                                });
                            }
                        }
                        Command::Reset => {
                            if let Some(mut a) = running.take() {
                                let _ = a.child.start_kill();
                            }
                            io.state.modify(|s| {
                                s.phase = Phase::Compose;
                                s.question.clear();
                                s.answer.clear();
                                s.error.clear();
                                s.session_id.clear();
                            });
                        }
                    }
                }
                line = async {
                    match running.as_mut() {
                        Some(a) => a.lines.next_line().await,
                        None => std::future::pending().await,
                    }
                } => {
                    let a = running.as_mut().expect("a line came from a running process");
                    match line {
                        Ok(Some(line)) => {
                            let (mut d, mut r) = (a.got_delta, a.got_result);
                            io.state.modify(|s| apply(s, &line, &mut d, &mut r));
                            a.got_delta = d;
                            a.got_result = r;
                        }
                        _ => {
                            let mut a = running.take().expect("running");
                            let status = a.child.wait().await.ok();
                            let mut err = String::new();
                            if let Some(mut e) = a.stderr.take() {
                                let _ = e.read_to_string(&mut err).await;
                            }
                            io.state.modify(|s| finish(s, status.and_then(|s| s.code()), &err, a.got_result));
                        }
                    }
                }
            }
        }
    }
}

/// The process ended: an answer, or why there is none.
pub fn finish(s: &mut State, code: Option<i32>, stderr: &str, got_result: bool) {
    if !s.phase.busy() {
        return;
    }
    if !got_result && (code != Some(0) || s.answer.is_empty()) {
        let lines: Vec<&str> = stderr.trim().lines().collect();
        let tail = lines[lines.len().saturating_sub(3)..].join("\n");
        s.error = if tail.is_empty() {
            format!(
                "claude stopped (exit {}) without an answer.",
                code.map_or("signal".to_owned(), |c| c.to_string())
            )
        } else {
            tail
        };
        s.phase = Phase::Error;
    } else {
        s.phase = Phase::Done;
    }
}

async fn find(io: &Io<Ask>) {
    let found = super::super::hub::runtime()
        .spawn_blocking(find_claude)
        .await
        .ok()
        .flatten();
    io.state.modify(|s| {
        s.claude_path = found
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        s.available = found.is_some();
        s.checked = true;
    });
}

#[cfg(test)]
mod tests;
