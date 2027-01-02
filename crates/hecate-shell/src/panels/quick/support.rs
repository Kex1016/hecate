//! What the four N9 panels (quick, media, eq, updater) share: running a shell command on the
//! services' runtime, calling a shell target, the QML shell's state directory and where its
//! scripts live.

use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// How long a small command may take.
pub const LIMIT: Duration = Duration::from_secs(30);

/// The most that is read from a command.
const MOST_OUTPUT: u64 = 1024 * 1024;

/// The output of `bash -c script`, or `None` when it could not run, exited non-zero or took
/// longer than [`LIMIT`].
pub async fn out(script: String) -> Option<String> {
    out_within(script, LIMIT).await
}

/// [`out`] for a command that may take longer.
pub async fn out_within(script: String, limit: Duration) -> Option<String> {
    let mut bash = Command::new("bash");
    bash.args(["-c", &script]);
    let (status, text) = read(bash, limit).await?;
    status.success().then_some(text)
}

/// How `cmd` ended and what it printed (no more than [`MOST_OUTPUT`] of it). `None` when it
/// couldn't start, or took longer than `limit`: then it is ended.
pub async fn read(mut cmd: Command, limit: Duration) -> Option<(ExitStatus, String)> {
    let fut = async move {
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut from = child.stdout.take()?.take(MOST_OUTPUT);
        let all = async {
            let mut text = Vec::new();
            from.read_to_end(&mut text).await.ok()?;
            // one that has more to say gets a closed pipe, not a full one
            drop(from);
            Some((child.wait().await.ok()?, text))
        };
        let (status, text) = tokio::time::timeout(limit, all).await.ok()??;
        Some((status, String::from_utf8_lossy(&text).into_owned()))
    };
    crate::services::hub::runtime().spawn(fut).await.ok()?
}

/// Whether `bash -c script` exits 0 within [`LIMIT`].
pub async fn ok(script: String) -> bool {
    // no pipe: what the script leaves running (wlsunset) would hold it, and lose it with us
    let fut = async move {
        let mut bash = Command::new("bash")
            .args(["-c", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        tokio::time::timeout(LIMIT, bash.wait()).await.ok()?.ok()
    };
    let ended = crate::services::hub::runtime().spawn(fut).await;
    ended.ok().flatten().is_some_and(|s| s.success())
}

/// Run `bash -c script` and wait for it, at most [`LIMIT`].
pub async fn run(script: String) {
    let _ = ok(script).await;
}

/// `hecate-shell msg <target> <function>`: the native shell first, then QML (the way a bind
/// calls it).
pub async fn shell_msg(target: &'static str, function: &'static str) {
    let exe = std::env::current_exe().unwrap_or_else(|_| "hecate-shell".into());
    let fut = Command::new(exe)
        .args(["msg", target, function])
        .stdout(Stdio::null())
        .status();
    match crate::services::hub::runtime().spawn(fut).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => tracing::warn!("hecate-shell msg {target} {function}: {e}"),
        Err(e) => tracing::warn!("hecate-shell msg {target} {function}: {e}"),
    }
}

/// `'…'` for bash.
pub fn q(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `~/.local/state/quickshell/user`: where the QML shell keeps the todo list and the equalizer's
/// state (`Directories.state` + `/user`). `$HECATE_SHELL_STATE` overrides it (tests, harnesses).
pub fn state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("HECATE_SHELL_STATE") {
        return PathBuf::from(dir);
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"));
    base.join("quickshell/user")
}

/// `scripts/<rel>` (see [`crate::scripts`]).
pub fn script(rel: &str) -> String {
    crate::scripts::path(rel).display().to_string()
}

/// Every key press, with whether a widget already took it (a focused field).
pub fn keys(
    event: haiiro_iced::iced::Event,
    status: haiiro_iced::iced::event::Status,
    _: haiiro_iced::iced::window::Id,
) -> Option<(
    haiiro_iced::iced::keyboard::Key,
    haiiro_iced::iced::keyboard::Modifiers,
    bool,
)> {
    use haiiro_iced::iced::{event, keyboard};
    match event {
        haiiro_iced::iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            Some((key, modifiers, status == event::Status::Captured))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that hangs is ended, and whoever waits goes on.
    #[tokio::test]
    async fn a_command_that_hangs_gives_no_answer() {
        let pid = tempfile::NamedTempFile::new().unwrap();
        let script = format!("echo $$ > {}; echo half; exec sleep 60", pid.path().display());
        let started = std::time::Instant::now();
        assert_eq!(out_within(script, Duration::from_millis(500)).await, None);
        assert!(started.elapsed() < Duration::from_secs(20));
        let pid = std::fs::read_to_string(pid.path()).unwrap();
        for _ in 0..200 {
            // SAFETY: signal 0 only asks whether the process is there.
            if unsafe { libc::kill(pid.trim().parse().unwrap(), 0) } != 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("it still runs");
    }

    #[tokio::test]
    async fn a_command_gives_its_output_up_to_a_limit() {
        assert_eq!(out("echo a; echo b >&2".into()).await.as_deref(), Some("a\n"));
        assert_eq!(out("echo a; exit 3".into()).await, None);
        // `yes` prints for ever: it is read up to the most, then its pipe is closed
        let mut yes = Command::new("yes");
        yes.arg("a line");
        let (status, text) = read(yes, LIMIT).await.expect("it ends");
        assert!(!status.success());
        assert_eq!(text.len() as u64, MOST_OUTPUT);
    }

    #[tokio::test]
    async fn what_a_script_leaves_running_is_not_waited_for() {
        let started = std::time::Instant::now();
        assert!(ok("sleep 10 & disown".into()).await);
        assert!(started.elapsed() < Duration::from_secs(8));
        assert!(!ok("exit 1".into()).await);
    }

    #[test]
    fn quotes_for_bash() {
        assert_eq!(q("it's"), "'it'\\''s'");
    }

    #[test]
    fn state_dir_override() {
        // SAFETY: tests in this module don't run concurrently with other env readers of this key.
        unsafe { std::env::set_var("HECATE_SHELL_STATE", "/tmp/x") };
        assert_eq!(state_dir(), PathBuf::from("/tmp/x"));
        unsafe { std::env::remove_var("HECATE_SHELL_STATE") };
    }
}
