//! `hecate-shell msg`: one call to the shell, native first, then the QML shell.
//!
//! The native shell answers what it draws. Anything else (`not_mine`, or no native shell
//! running) goes to the QML shell through `$HECATE_SHELL_QML_IPC`, default
//! `hecate-shell-ipc` (the package's `qs ipc --any-display call` wrapper). When the wrapper
//! itself becomes `hecate-shell msg`, that variable must name the real `qs` call; the
//! `HECATE_SHELL_MSG_FORWARDED` guard stops a loop if it doesn't.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::{Call, Request, Response};

pub const QML_IPC_ENV: &str = "HECATE_SHELL_QML_IPC";
const FORWARDED_ENV: &str = "HECATE_SHELL_MSG_FORWARDED";

/// Send one request to the running native shell. `None`: no shell listens.
pub fn request(request: &Request) -> Option<Result<Response, String>> {
    let path = super::socket_path();
    let stream = UnixStream::connect(&path).ok()?;
    Some(exchange(stream, request))
}

fn exchange(mut stream: UnixStream, request: &Request) -> Result<Response, String> {
    // A panel answers at once; the timeout only guards against a hung shell.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(&stream)
        .read_line(&mut reply)
        .map_err(|e| format!("no answer from the shell: {e}"))?;
    serde_json::from_str(&reply).map_err(|e| format!("bad answer from the shell: {e}"))
}

/// The QML side's command, split on whitespace.
fn qml_command() -> Vec<String> {
    std::env::var(QML_IPC_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "hecate-shell-ipc".into())
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// Run the call on the QML shell, printing what it prints. Returns its exit code.
fn forward(call: &Call) -> i32 {
    if std::env::var_os(FORWARDED_ENV).is_some() {
        eprintln!(
            "hecate-shell msg: nothing answers {}.{} ({QML_IPC_ENV} leads back here)",
            call.target, call.function
        );
        return 1;
    }
    let cmd = qml_command();
    let status = std::process::Command::new(&cmd[0])
        .args(&cmd[1..])
        .arg(&call.target)
        .arg(&call.function)
        .args(&call.args)
        .env(FORWARDED_ENV, "1")
        .status();
    match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("hecate-shell msg: {}: {e}", cmd[0]);
            1
        }
    }
}

/// `hecate-shell msg <target> <function> [args...]`. Returns the exit code.
pub fn msg(call: Call) -> i32 {
    // `shortcut list` lists both shells' shortcuts.
    if call.target == "shortcut" && call.function == "list" {
        return list_shortcuts(&call);
    }
    match request(&Request::Call(call.clone())) {
        Some(Ok(Response::Ok(value))) => {
            if let Some(v) = value {
                println!("{v}");
            }
            0
        }
        Some(Ok(Response::Error(e))) => {
            eprintln!("hecate-shell msg: {e}");
            1
        }
        Some(Ok(Response::NotMine)) | None => forward(&call),
        Some(Ok(other)) => {
            eprintln!("hecate-shell msg: unexpected answer {other:?}");
            1
        }
        Some(Err(e)) => {
            eprintln!("hecate-shell msg: {e}");
            1
        }
    }
}

fn list_shortcuts(call: &Call) -> i32 {
    let mut names: Vec<String> = match request(&Request::Call(call.clone())) {
        Some(Ok(Response::Ok(Some(list)))) => list.lines().map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    if std::env::var_os(FORWARDED_ENV).is_none() {
        let cmd = qml_command();
        if let Ok(out) = std::process::Command::new(&cmd[0])
            .args(&cmd[1..])
            .args(["shortcut", "list"])
            .env(FORWARDED_ENV, "1")
            .output()
        {
            names.extend(String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned));
        }
    }
    names.retain(|n| !n.is_empty());
    names.sort();
    names.dedup();
    if !names.is_empty() {
        println!("{}", names.join("\n"));
    }
    0
}
