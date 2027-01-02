//! One-shot `claude -p` runs for the desktop widgets (`ClaudeRunner.qml`, `ClaudeBrief.qml`):
//! a system prompt and some text in, plain text out. Isolated like the ask panel: no tools, no
//! MCP, no hooks, no CLAUDE.md, no session on disk, and not a session for the sessions panel.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::ask::{ENV, ask_dir, find_claude};

/// The arguments after the binary. An empty `system` leaves Claude Code's own.
pub fn args(system: &str) -> Vec<String> {
    [
        "-p",
        "--tools",
        "",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--settings",
        r#"{"disableAllHooks":true}"#,
        "--no-session-persistence",
        "--output-format",
        "text",
        "--system-prompt",
        system,
    ]
    .into_iter()
    // no system prompt of its own: the prompt says everything (the Apple cards)
    .take(if system.is_empty() { 10 } else { 12 })
    .map(str::to_owned)
    .collect()
}

/// Runs claude on `input` under `system`. Errors read as the QML runner's did: the first line
/// of stderr, lower-cased, or `claude exited with <code>`.
pub async fn run(system: String, input: String) -> Result<String, String> {
    crate::services::hub::runtime()
        .spawn(run_inner(system, input))
        .await
        .unwrap_or_else(|e| Err(format!("{e}")))
}

async fn run_inner(system: String, input: String) -> Result<String, String> {
    let Some(bin) = find_claude() else {
        return Err("claude is not installed".into());
    };
    run_with(bin, system, input).await
}

/// A question that takes longer is given up, and its process is ended.
const LIMIT: Duration = Duration::from_secs(120);

async fn run_with(bin: std::path::PathBuf, system: String, input: String) -> Result<String, String> {
    limited(LIMIT, bin, system, input).await
}

async fn limited(
    limit: Duration,
    bin: std::path::PathBuf,
    system: String,
    input: String,
) -> Result<String, String> {
    // dropping the run kills the process
    tokio::time::timeout(limit, feed(bin, system, input))
        .await
        .unwrap_or_else(|_| Err("claude took too long".into()))
}

async fn feed(bin: std::path::PathBuf, system: String, input: String) -> Result<String, String> {
    let dir = ask_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut cmd = Command::new(bin);
    cmd.args(args(&system))
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in ENV {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string().to_lowercase())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(format!("{input}\n").as_bytes()).await;
    }
    let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let first = stderr.trim().lines().next().unwrap_or("").to_lowercase();
    if !out.status.success() {
        return Err(if first.is_empty() {
            format!("claude exited with {}", out.status.code().unwrap_or(-1))
        } else {
            first
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests;
