//! Claude: the sessions panel with its permission toasts and the gold border on waiting
//! terminals (`claudeSessions`, the QML `Sessions`), and the ask panel (`claudeAsk`, the QML
//! `AskPanel`). What they run on is in `services/claude`; the Python hook bridge stays.
//!
//! Not ported here: `appleCards` (the launcher's calendar and music cards) needs the calendar
//! and Cider services, which no native task owns yet, and `claudeFailToast` is drawn from a
//! desktop widget (`ClaudeFailToastWidget`), which is N10's. Both stay QML while their names
//! are not in `nativeShell.panels`.

pub mod ask;
pub mod format;
pub mod sessions;
pub mod tint;
pub mod toasts;

use std::process::{Command, Stdio};

pub use ask::ClaudeAsk;
pub use sessions::ClaudeSessions;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Runs `argv` detached from the shell in `cwd`: its own process group, no stdio, reaped by a
/// thread so it never lingers.
pub fn detach(argv: &[String], cwd: Option<&str>) {
    let Some((program, args)) = argv.split_first() else {
        return;
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match cwd {
        Some(dir) if std::path::Path::new(dir).is_dir() => {
            cmd.current_dir(dir);
        }
        _ => {
            if let Some(home) = std::env::var_os("HOME") {
                cmd.current_dir(home);
            }
        }
    }
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    match cmd.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => tracing::warn!("claude: {program}: {e}"),
    }
}

/// `bash -c <script> _ <args...>` detached.
pub fn bash(script: &str, args: &[&str], cwd: Option<&str>) {
    let mut argv = vec!["bash".to_owned(), "-c".into(), script.into(), "_".into()];
    argv.extend(args.iter().map(|s| (*s).to_owned()));
    detach(&argv, cwd);
}
