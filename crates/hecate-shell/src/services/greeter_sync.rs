//! Hands your look to hecate-greetd, the login screen (`GreeterSync.qml`). The greeter can't
//! read your home directory, so `hecate-greetd sync` copies what it takes (keyboard, input and
//! cursor settings, the monitor layout, the avatar) into `/var/lib/hecate-greetd/users/$USER`.
//! It reads the shell's `greeter.share`, `greeter.displays` and `greeter.input` itself: with
//! sharing off it writes a manifest that says so and nothing else. This service runs it at
//! start and two seconds after any of the files it reads changes (the shell's config, where
//! those switches live, `~/.face`, hecate's `config.toml` and `shell.toml`, and the output
//! profiles Settings › displays keeps in `$XDG_STATE_HOME/hecate/outputs.toml`), once at a time; a
//! change while one runs means one more run after it. Settings: login screen.
//!
//! The command is `$HECATE_GREETD_BIN` when set (tests), else `hecate-greetd` from PATH (the
//! NixOS module installs it). Without it the service does nothing.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::services::hub::{Io, Publisher, Service};

/// Changes come in bursts (a settings page writes config.json and shell.toml together).
pub const DEBOUNCE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// `hecate-greetd` is there.
    pub available: bool,
    pub syncing: bool,
    /// The last sync's report (`hecate-greetd sync --json`).
    pub status: Value,
    /// Why the last sync failed, "" when it didn't.
    pub error: String,
    /// Syncs run since start.
    pub runs: u64,
}

#[derive(Debug)]
pub enum Command {
    /// Sync soon (after [`DEBOUNCE`]).
    Request,
    /// Sync now.
    SyncNow,
    /// Run the login screen against your look on this session (`hecate-greetd preview`).
    Preview,
}

pub struct GreeterSync;

impl Service for GreeterSync {
    const NAME: &'static str = "greeterSync";
    type State = State;
    type Command = Command;

    fn run(io: Io<Self>) -> impl std::future::Future<Output = ()> + Send + 'static {
        let bin = std::env::var_os("HECATE_GREETD_BIN")
            .filter(|b| !b.is_empty())
            .map_or_else(|| PathBuf::from("hecate-greetd"), PathBuf::from);
        syncer(bin, watched(), DEBOUNCE, io.state, io.commands)
    }
}

/// The files `hecate-greetd sync` reads.
pub fn watched() -> Vec<PathBuf> {
    let config = crate::config::config_home();
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    vec![
        config.join("illogical-impulse/config.json"),
        home.join(".face"),
        home.join(".face.icon"),
        config.join("hecate/shell.toml"),
        config.join("hecate/config.toml"),
        // Orrery's profiles (hecate's output state file): the login screen lays them over the
        // same monitors
        state_home().join("hecate/outputs.toml"),
    ]
}

/// `$XDG_STATE_HOME`, else `~/.local/state`.
fn state_home() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".local/state")
        })
}

/// Whether `bin` runs: an existing path, or a name on PATH.
pub async fn found(bin: &Path) -> bool {
    if bin.components().count() > 1 {
        return tokio::fs::metadata(bin).await.is_ok_and(|m| m.is_file());
    }
    tokio::process::Command::new("sh")
        .args(["-c", "command -v \"$1\" >/dev/null", "sh"])
        .arg(bin)
        .status()
        .await
        .is_ok_and(|s| s.success())
}

/// The service's loop, apart from where its parts come from (tests give it a stand-in command,
/// files in a temp directory and a short debounce).
pub async fn syncer(
    bin: PathBuf,
    watched: Vec<PathBuf>,
    debounce: Duration,
    state: Publisher<State>,
    mut commands: mpsc::UnboundedReceiver<Command>,
) {
    let available = found(&bin).await;
    state.modify(|s| s.available = available);
    if !available {
        tracing::debug!("greeter sync: no {}", bin.display());
        // nothing to run; still take commands so senders aren't told it stopped
        while commands.recv().await.is_some() {}
        return;
    }
    // the first read of each file is the start's sync
    let mut files: std::pin::Pin<Box<dyn futures::Stream<Item = _> + Send>> =
        Box::pin(crate::panels::widgets::files::watch(watched));
    let mut due: Option<tokio::time::Instant> = None;
    loop {
        let wait = async {
            match due {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = files.next() => {
                if changed.is_none() {
                    // the watcher gave up; syncs still come on request
                    files = Box::pin(futures::stream::pending());
                }
                due = Some(tokio::time::Instant::now() + debounce);
            }
            command = commands.recv() => match command {
                None => return,
                Some(Command::Request) => due = Some(tokio::time::Instant::now() + debounce),
                Some(Command::SyncNow) => due = Some(tokio::time::Instant::now()),
                Some(Command::Preview) => {
                    let _ = tokio::process::Command::new(&bin)
                        .arg("preview")
                        .stdin(std::process::Stdio::null())
                        .spawn();
                }
            },
            () = wait => {
                due = None;
                sync(&bin, &state).await;
            }
        }
    }
}

async fn sync(bin: &Path, state: &Publisher<State>) {
    state.modify(|s| s.syncing = true);
    let out = tokio::process::Command::new(bin)
        .args(["sync", "--json"])
        .stdin(std::process::Stdio::null())
        .output()
        .await;
    state.modify(|s| {
        s.syncing = false;
        s.runs += 1;
        match &out {
            Ok(o) if o.status.success() => {
                s.status = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
                s.error.clear();
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_owned();
                s.error = if err.is_empty() {
                    format!("hecate-greetd sync exited with {}", o.status.code().unwrap_or(-1))
                } else {
                    err
                };
            }
            Err(e) => s.error = format!("hecate-greetd: {e}"),
        }
    });
    let s = state.get();
    if s.error.is_empty() {
        tracing::debug!("greeter sync: {}", s.status);
    } else {
        tracing::warn!("greeter sync: {}", s.error);
    }
}

#[cfg(test)]
mod tests;
