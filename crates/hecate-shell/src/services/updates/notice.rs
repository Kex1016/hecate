//! "12 updates" as a notification with two answers, at most once a day.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt;
use zbus::Connection;
use zbus::zvariant::Value;

use crate::services::hub::bus;

const DAY: i64 = 24 * 60 * 60;
const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

fn stamp() -> PathBuf {
    crate::panels::quick::support::state_dir().join("updates-notified")
}

/// Whether a day has passed since the last one.
pub fn due(now: i64) -> bool {
    due_after(std::fs::read_to_string(stamp()).ok().as_deref(), now)
}

fn due_after(last: Option<&str>, now: i64) -> bool {
    // a stamp from the future (the clock was set back) doesn't silence it
    last.and_then(|t| t.trim().parse::<i64>().ok())
        .is_none_or(|then| now - then >= DAY || then > now)
}

pub fn shown(now: i64) {
    let path = stamp();
    let write = || {
        std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
        std::fs::write(&path, now.to_string())
    };
    if let Err(e) = write() {
        tracing::warn!("updates: {}: {e}", path.display());
    }
}

/// Show it and wait for its answer: whether "show them" was chosen.
pub async fn offer(summary: String, body: String) -> bool {
    let asked = async {
        let conn = bus::session().await?;
        ask(&conn, NAME, &summary, &body).await
    };
    match tokio::time::timeout(Duration::from_secs(DAY as u64), asked).await {
        Ok(Ok(show)) => show,
        Ok(Err(e)) => {
            tracing::debug!("updates: notification: {e}");
            false
        }
        Err(_) => false,
    }
}

async fn ask(conn: &Connection, name: &str, summary: &str, body: &str) -> zbus::Result<bool> {
    let proxy = zbus::Proxy::new(conn, name.to_owned(), PATH, NAME).await?;
    // listening before asking: an answer can't slip in between
    let mut signals = proxy.receive_all_signals().await?;
    let actions: &[&str] = &["show", "show them", "later", "later"];
    let hints: HashMap<&str, Value<'_>> = HashMap::new();
    let id: u32 = proxy
        .call(
            "Notify",
            &("updates", 0u32, "", summary, body, actions, hints, -1i32),
        )
        .await?;
    while let Some(signal) = signals.next().await {
        let member = signal.header().member().map(|m| m.to_string());
        match member.as_deref() {
            Some("ActionInvoked") => {
                let (of, key): (u32, String) = signal.body().deserialize()?;
                if of == id {
                    return Ok(key == "show" || key == "default");
                }
            }
            Some("NotificationClosed") => {
                let (of, _): (u32, u32) = signal.body().deserialize()?;
                if of == id {
                    return Ok(false);
                }
            }
            _ => {}
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_a_day() {
        assert!(due_after(None, 1000));
        assert!(!due_after(Some("1000"), 1000 + DAY - 1));
        assert!(due_after(Some("1000"), 1000 + DAY));
        assert!(due_after(Some("5000"), 1000), "a clock set back");
    }
}
