//! System updates waiting, for the bar's count (the check half of `services/Updates.qml`).
//!
//! On CakeOS (`/etc/cakeos/flake.nix` and `update-cakeos`), the updates are the upstream
//! commits not installed yet (`update-cakeos check --json`); on Arch, `checkupdates` plus the
//! AUR helper's list. It checks 15 s after the start on CakeOS (60 s on Arch: the network may
//! still be coming up), then every `updates.checkInterval` minutes, while
//! `updates.enableCheck` is on. The updater window reports its own checks here, so the count
//! follows an update that was just applied.

use std::time::Duration;

use crate::config::Config;
use crate::panels::updater::{self, Status};
use crate::services::hub::{Io, Service};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// There is a way to check on this machine.
    pub available: bool,
    /// The way is `update-cakeos` (else Arch's `checkupdates`).
    pub cakeos: bool,
    /// Updates waiting: commits on CakeOS (an unknown installed version counts as one,
    /// updating records it), packages on Arch.
    pub count: i64,
    /// The last CakeOS check.
    pub status: Option<Status>,
}

#[derive(Debug)]
pub enum Command {
    /// Check now.
    Refresh,
    /// A check the updater window ran.
    Report(Status),
}

/// How this machine checks.
#[derive(Debug, Clone, PartialEq)]
enum Way {
    CakeOS(String),
    Arch,
}

pub struct Updates;

impl Service for Updates {
    const NAME: &'static str = "updates";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut way: Option<Option<Way>> = None;
        loop {
            let config: std::sync::Arc<Config> = io.config.borrow().clone();
            if !config.updates.enable_check {
                io.state.set(State::default());
                way = None;
                if io.config.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let found = match &way {
                Some(w) => w.clone(),
                None => {
                    let w = probe().await;
                    way = Some(w.clone());
                    io.state.modify(|s| {
                        s.available = w.is_some();
                        s.cakeos = matches!(w, Some(Way::CakeOS(_)));
                    });
                    // the first check waits for the network a little
                    if let Some(w) = &w {
                        let first = match w {
                            Way::CakeOS(_) => 15,
                            Way::Arch => 60,
                        };
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(first)) => {}
                            ch = io.config.changed() => {
                                if ch.is_err() { return }
                                continue;
                            }
                        }
                    }
                    w
                }
            };
            let Some(found) = found else {
                // nothing to check with; a config change looks again
                way = None;
                if io.config.changed().await.is_err() {
                    return;
                }
                continue;
            };
            check(&found, &io).await;
            let every = Duration::from_secs(config.updates.check_interval.max(1) as u64 * 60);
            let mut wait = Box::pin(tokio::time::sleep(every));
            loop {
                tokio::select! {
                    _ = &mut wait => break,
                    c = io.commands.recv() => match c {
                        None => return,
                        Some(Command::Refresh) => break,
                        Some(Command::Report(status)) => report(&io, status),
                    },
                    ch = io.config.changed() => {
                        if ch.is_err() { return }
                        // a new interval or the check switched off
                        let now = io.config.borrow().clone();
                        if !now.updates.enable_check
                            || now.updates.check_interval != config.updates.check_interval
                        {
                            break;
                        }
                    }
                }
            }
        }
    }
}

async fn probe() -> Option<Way> {
    if let Some(tool) = updater::probe().await {
        return Some(Way::CakeOS(tool));
    }
    crate::panels::quick::support::ok("command -v checkupdates >/dev/null".into())
        .await
        .then_some(Way::Arch)
}

/// One check, its answer into the state.
async fn check(way: &Way, io: &Io<Updates>) {
    match way {
        Way::CakeOS(tool) => {
            let status = Status::parse(updater::check(tool.clone()).await.as_deref());
            io.state.modify(|s| fold(s, status));
        }
        Way::Arch => {
            let out = crate::panels::quick::support::out(ARCH.into()).await;
            if let Some(n) = out.and_then(|o| o.trim().parse::<i64>().ok()) {
                io.state.modify(|s| s.count = n);
            }
        }
    }
}

fn report(io: &Io<Updates>, status: Status) {
    io.state.modify(|s| fold(s, status));
}

/// A CakeOS check folded into the state, as `Updates.qml` did: an error keeps the count.
fn fold(s: &mut State, status: Status) {
    if status.error.is_none() {
        s.count = status.behind.unwrap_or(1);
    }
    s.status = Some(status);
}

/// Arch: repository updates plus the AUR helper's.
const ARCH: &str = "pacman=$(checkupdates 2>/dev/null | wc -l); aur=$(yay -Qua 2>/dev/null | wc -l || paru -Qua 2>/dev/null | wc -l || echo 0); echo $((pacman + aur))";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_sets_the_count_and_an_error_keeps_it() {
        let mut s = State::default();
        fold(
            &mut s,
            Status::parse(Some(r#"{"behind":3,"commits":[{"sha":"abc","subject":"x"}]}"#)),
        );
        assert_eq!(s.count, 3);
        fold(&mut s, Status::parse(Some(r#"{"error":"offline"}"#)));
        assert_eq!(s.count, 3, "an error keeps the last count");
        assert!(s.status.as_ref().is_some_and(|st| st.error.is_some()));
        // an unknown installed version counts as one: updating records it
        fold(&mut s, Status::parse(Some(r#"{"behind":null,"commits":[]}"#)));
        assert_eq!(s.count, 1);
        fold(&mut s, Status::parse(Some(r#"{"behind":0,"commits":[]}"#)));
        assert_eq!(s.count, 0);
    }
}
