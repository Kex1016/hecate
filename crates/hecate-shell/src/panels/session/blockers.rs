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

/// What a question says when Crossroads gave no answer.
pub const UNHEARD: &str = "Couldn't ask the apps whether something would be lost.";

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

/// Whether Crossroads runs. `None` when the bus can't say.
async fn running(conn: &zbus::Connection) -> Option<bool> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
    let name = zbus::names::BusName::try_from(DEST).ok()?;
    dbus.name_has_owner(name).await.ok()
}

/// Every portal inhibition, or `None` when Crossroads isn't running.
pub async fn inhibitors() -> Option<Vec<Blocker>> {
    on_runtime(async {
        let conn = crate::services::hub::bus::session().await.ok()?;
        if running(&conn).await != Some(true) {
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
        query_end(&conn, what, QUERY_TIMEOUT).await
    })
    .await
    .flatten()
}

/// [`ask_end`] for who hasn't looked whether Crossroads runs: without it nothing was inhibited.
pub async fn ask_end_if_running(what: u32) -> Option<Vec<Blocker>> {
    on_runtime(async move {
        let conn = crate::services::hub::bus::session().await.ok()?;
        query_end_if_running(&conn, what, QUERY_TIMEOUT).await
    })
    .await
    .flatten()
}

async fn query_end_if_running(conn: &zbus::Connection, what: u32, limit: Duration) -> Option<Vec<Blocker>> {
    if running(conn).await? {
        query_end(conn, what, limit).await
    } else {
        Some(vec![])
    }
}

async fn query_end(conn: &zbus::Connection, what: u32, limit: Duration) -> Option<Vec<Blocker>> {
    let body = (what,);
    let call = conn.call_method(Some(DEST), PATH, Some(IFACE), "QueryEnd", &body);
    let reply = tokio::time::timeout(limit, call)
        .await
        .ok()?
        .map_err(|e| tracing::debug!("session: Crossroads QueryEnd: {e}"))
        .ok()?;
    reply.body().deserialize().ok().map(blockers)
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

    struct Crossroads;

    #[zbus::interface(name = "moe.haiiro.hecate.Crossroads1")]
    impl Crossroads {
        /// Answers for a logout, and hangs for anything else.
        async fn query_end(&self, what: u32) -> Vec<(String, String, u32, String)> {
            if what != LOGOUT {
                std::future::pending::<()>().await;
            }
            vec![("app".into(), String::new(), LOGOUT, "busy".into())]
        }
    }

    /// Nobody there keeps nothing; one that is there and says nothing is not the same.
    #[tokio::test]
    async fn no_crossroads_is_not_one_that_hangs() {
        use crate::services::testing;
        let Some(bus) = testing::bus() else { return };
        let conn = testing::client(bus).await;
        let long = Duration::from_secs(10);
        let said = query_end_if_running(&conn, LOGOUT, long).await;
        assert_eq!(said, Some(vec![]));
        let fake = testing::client(bus).await;
        fake.object_server().at(PATH, Crossroads).await.unwrap();
        fake.request_name(DEST).await.unwrap();
        let said = query_end_if_running(&conn, LOGOUT, long).await.unwrap();
        assert_eq!(said[0].reason, "busy");
        let soon = Duration::from_millis(300);
        assert_eq!(query_end_if_running(&conn, SUSPEND, soon).await, None);
    }
}
