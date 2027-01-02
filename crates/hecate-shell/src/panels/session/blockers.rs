//! Who keeps the session (plan part 3, S3): Crossroads' portal inhibitions, read from its own
//! `moe.haiiro.hecate.Crossroads1` (see `hecate-crossroads/src/control.rs`).
//!
//! Opening the menu asks `Inhibitors` (only when Crossroads already runs: the menu never
//! starts it). Log out, reboot, shut down and firmware settings first ask `QueryEnd`, which
//! tells apps watching the session (`CreateMonitor`) that it is about to end and waits up to
//! 5 s for them; what it returns is listed in the menu's warning. Going ahead sends
//! `EndSession`, backing out `CancelEnd`, so the apps hear how it ended.

use std::time::Duration;

use crate::services::idle::holds::app_name;

pub const DEST: &str = "org.freedesktop.impl.portal.desktop.hecate";
pub const PATH: &str = "/moe/haiiro/hecate/Crossroads";
pub const IFACE: &str = "moe.haiiro.hecate.Crossroads1";

/// Inhibit flags (the portal's).
pub const LOGOUT: u32 = 1;
pub const SUSPEND: u32 = 4;

/// `QueryEnd` waits up to 5 s for the apps; this is the backstop.
const QUERY_TIMEOUT: Duration = Duration::from_secs(8);

/// One app keeping the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocker {
    pub app_id: String,
    pub flags: u32,
    pub reason: String,
}

impl Blocker {
    /// "Zen is keeping the session: Download in progress".
    pub fn words(&self, sleep: bool) -> String {
        let who = app_name(&self.app_id);
        let what = if sleep {
            "asks the machine to stay awake"
        } else {
            "is keeping the session"
        };
        if self.reason.trim().is_empty() {
            format!("{who} {what}.")
        } else {
            format!("{who} {what}: {}", self.reason.trim())
        }
    }
}

fn blockers(wire: Vec<(String, String, u32, String)>) -> Vec<Blocker> {
    wire.into_iter()
        .map(|(app_id, _window, flags, reason)| Blocker {
            app_id,
            flags,
            reason,
        })
        .collect()
}

async fn on_runtime<T: Send + 'static>(f: impl Future<Output = T> + Send + 'static) -> Option<T> {
    crate::services::hub::runtime().spawn(f).await.ok()
}

async fn running(conn: &zbus::Connection) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
        return false;
    };
    match zbus::names::BusName::try_from(DEST) {
        Ok(name) => dbus.name_has_owner(name).await.unwrap_or(false),
        Err(_) => false,
    }
}

/// Every portal inhibition, or `None` when Crossroads isn't running.
pub async fn inhibitors() -> Option<Vec<Blocker>> {
    on_runtime(async {
        let conn = crate::services::hub::bus::session().await.ok()?;
        if !running(&conn).await {
            return None;
        }
        let reply = conn
            .call_method(Some(DEST), PATH, Some(IFACE), "Inhibitors", &())
            .await
            .map_err(|e| tracing::debug!("session: Crossroads Inhibitors: {e}"))
            .ok()?;
        reply.body().deserialize().ok().map(blockers)
    })
    .await
    .flatten()
}

/// The session is about to end (`what`: [`LOGOUT`]): what keeps it, after the apps had
/// their say. `None` when Crossroads didn't answer: nobody knows then.
pub async fn ask_end(what: u32) -> Option<Vec<Blocker>> {
    on_runtime(async move {
        let conn = crate::services::hub::bus::session().await.ok()?;
        let body = (what,);
        let call = conn.call_method(Some(DEST), PATH, Some(IFACE), "QueryEnd", &body);
        let reply = tokio::time::timeout(QUERY_TIMEOUT, call)
            .await
            .ok()?
            .map_err(|e| tracing::debug!("session: Crossroads QueryEnd: {e}"))
            .ok()?;
        reply.body().deserialize().ok().map(blockers)
    })
    .await
    .flatten()
}

/// [`ask_end`], with nobody in the way when Crossroads didn't answer.
pub async fn query_end(what: u32) -> Vec<Blocker> {
    ask_end(what).await.unwrap_or_default()
}

fn send(method: &'static str) {
    crate::services::hub::runtime().spawn(async move {
        let Ok(conn) = crate::services::hub::bus::session().await else {
            return;
        };
        if let Err(e) = conn.call_method(Some(DEST), PATH, Some(IFACE), method, &()).await {
            tracing::debug!("session: Crossroads {method}: {e}");
        }
    });
}

/// The session ends now (after an [`ask_end`]).
pub fn end_session() {
    send("EndSession");
}

/// It doesn't after all.
pub fn cancel_end() {
    send("CancelEnd");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_name_the_app_and_its_reason() {
        let b = Blocker {
            app_id: "app.zen_browser.zen".into(),
            flags: LOGOUT | SUSPEND,
            reason: "Download in progress".into(),
        };
        assert_eq!(b.words(false), "Zen is keeping the session: Download in progress");
        assert_eq!(
            b.words(true),
            "Zen asks the machine to stay awake: Download in progress"
        );
        let host = Blocker {
            app_id: String::new(),
            flags: LOGOUT,
            reason: " ".into(),
        };
        assert_eq!(host.words(false), "An app is keeping the session.");
    }
}
