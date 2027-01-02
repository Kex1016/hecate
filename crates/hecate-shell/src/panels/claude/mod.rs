//! Claude: the sessions panel with its permission toasts and the gold border on waiting
//! terminals (`claudeSessions`, the QML `Sessions`), and the ask panel (`claudeAsk`, the QML
//! `AskPanel`). What they run on is in `services/claude`; the Python hook bridge stays.
//! `claudeFailToast` is `fail_toast`, `appleCards` (the launcher's calendar and music cards,
//! and the note before an event) is `cards`.

pub mod ask;
pub mod cards;
pub mod fail_toast;
pub mod format;
pub mod sessions;
pub mod tint;
pub mod toasts;

pub use ask::ClaudeAsk;
pub use cards::AppleCards;
pub use fail_toast::ClaudeFailToast;
pub use sessions::ClaudeSessions;

use crate::panels::launcher::apps;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Starts `argv` in `cwd` as the user's own program: it outlives the shell.
pub fn detach(argv: &[String], cwd: Option<&str>) {
    let name = argv
        .first()
        .and_then(|p| p.rsplit('/').next())
        .unwrap_or_default();
    apps::launch(argv, name, cwd.map(std::path::Path::new));
}

/// `bash -c <script> _ <args...>` detached.
pub fn bash(script: &str, args: &[&str], cwd: Option<&str>) {
    let mut argv = vec!["bash".to_owned(), "-c".into(), script.into(), "_".into()];
    argv.extend(args.iter().map(|s| (*s).to_owned()));
    detach(&argv, cwd);
}
