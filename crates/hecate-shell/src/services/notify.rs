//! Sending a notification as a client (what `notify-send` did for the QML services).

use std::collections::HashMap;

use zbus::zvariant::Value;

use super::hub::bus;

/// Send one notification. `critical` sets urgency 2, `transient` keeps it out of the history.
pub async fn send(
    app: &str,
    summary: &str,
    body: &str,
    critical: bool,
    transient: bool,
) -> zbus::Result<u32> {
    send_replacing(0, app, summary, body, critical, transient).await
}

/// [`send`], taking the place of the notification `replaces` (0 for none).
pub async fn send_replacing(
    replaces: u32,
    app: &str,
    summary: &str,
    body: &str,
    critical: bool,
    transient: bool,
) -> zbus::Result<u32> {
    let conn = bus::session().await?;
    let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
    hints.insert("urgency", Value::U8(if critical { 2 } else { 1 }));
    if transient {
        hints.insert("transient", Value::Bool(true));
    }
    let actions: &[&str] = &[];
    conn.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &(app, replaces, "", summary, body, actions, hints, -1i32),
    )
    .await?
    .body()
    .deserialize::<u32>()
}
