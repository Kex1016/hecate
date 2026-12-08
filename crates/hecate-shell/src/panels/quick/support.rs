//! What the four N9 panels (quick, media, eq, updater) share: running a shell command on the
//! services' runtime, calling a shell target, the QML shell's state directory and where its
//! scripts live.

use std::path::PathBuf;
use std::process::Stdio;

/// The output of `bash -c script`, or `None` when it could not run or exited non-zero.
pub async fn out(script: String) -> Option<String> {
    let fut = tokio::process::Command::new("bash")
        .args(["-c", &script])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let result = crate::services::hub::runtime().spawn(fut).await.ok()?.ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).into_owned())
}

/// Whether `bash -c script` exits 0.
pub async fn ok(script: String) -> bool {
    out(script).await.is_some()
}

/// Run `bash -c script` and wait for it, whatever it prints.
pub async fn run(script: String) {
    let _ = out(script).await;
}

/// `hecate-shell msg <target> <function>`: the native shell first, then QML (the way a bind
/// calls it).
pub async fn shell_msg(target: &'static str, function: &'static str) {
    let exe = std::env::current_exe().unwrap_or_else(|_| "hecate-shell".into());
    let fut = tokio::process::Command::new(exe)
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

/// A script the QML shell ships (`scripts/<rel>`): `$HECATE_SHELL_SCRIPTS`, the linked config,
/// next to the QML IPC wrapper of the package, else the checkout.
pub fn script(rel: &str) -> String {
    let mut candidates = Vec::new();
    if let Ok(dir) = std::env::var("HECATE_SHELL_SCRIPTS") {
        candidates.push(format!("{dir}/{rel}"));
    }
    let config = std::env::var("XDG_CONFIG_HOME")
        .unwrap_or_else(|_| format!("{}/.config", std::env::var("HOME").unwrap_or_default()));
    candidates.push(format!("{config}/quickshell/end4-pC/scripts/{rel}"));
    if let Ok(ipc) = std::env::var(crate::ipc::client::QML_IPC_ENV)
        && let Some(bin) = std::path::Path::new(&ipc).parent()
    {
        candidates.push(format!(
            "{}/share/hecate-shell/end4-pC/scripts/{rel}",
            bin.parent().unwrap_or(bin).display()
        ));
    }
    candidates.push(format!(
        "{}/../../shell/end4-pC/scripts/{rel}",
        env!("CARGO_MANIFEST_DIR")
    ));
    candidates
        .iter()
        .find(|c| std::path::Path::new(c).exists())
        .cloned()
        .unwrap_or_else(|| candidates[0].clone())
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
