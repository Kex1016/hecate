//! hecate started without a part of its config, or couldn't read a change to it.

use hecate_ipc::{Payload, Request};

use super::{Notice, Sources};
use crate::ipc::compositor;

/// What hecate says is wrong with its config files, if anything (none without hecate, and from
/// one too old to be asked).
pub async fn error() -> Option<String> {
    compositor::socket()?;
    match compositor::request(Request::ConfigError).await {
        Ok(Payload::ConfigError { config_error }) => config_error,
        Ok(_) => None,
        Err(e) => {
            tracing::debug!("health: hecate's config: {e}");
            None
        }
    }
}

/// Once, as the shell starts: until then nobody could show it. The error itself stays out, it
/// can hold a command line.
pub async fn run(sources: &Sources) {
    if (sources.config_error)().await.is_none() {
        return;
    }
    let notice = Notice {
        app: "hecate",
        icon: "dialog-warning",
        summary: "some settings are not in use".into(),
        body: "hecate could not read all of its config, so some settings or keybinds are missing. \
               `hecate msg config-error` says what is wrong."
            .into(),
        critical: false,
        actions: &[],
    };
    sources.notifier.send(&notice).await;
}
