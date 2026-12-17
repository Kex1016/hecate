//! Refusing a request nobody can answer (plan part 1: never a guess, and a notification
//! says why).

use std::collections::HashMap;

use zbus::Connection;
use zbus::zvariant::Value;

/// Escape text for a server that reads body markup (the shell's does).
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The notification's summary and body.
pub fn text(app_name: &str, what: &str, why: &str) -> (String, String) {
    let mut chars = app_name.chars();
    let app_name: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    };
    (
        format!("{app_name} asked for {what}"),
        format!("Nobody could answer, so Crossroads said no: {why}."),
    )
}

/// Tell the person a request was refused. Best effort: without a notification server (no
/// shell) it is only logged.
pub async fn tell(conn: &Connection, app_id: &str, what: &str, why: &str) {
    let app_name = crate::desktop::display_name(app_id);
    tracing::warn!("refused {what} for {app_name}: {why}");
    let (summary, body) = text(&app_name, what, why);
    let hints: HashMap<&str, Value<'_>> = HashMap::from([("urgency", Value::U8(1))]);
    let call = conn
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "Crossroads",
                0u32,
                "",
                escape(&summary),
                escape(&body),
                Vec::<&str>::new(),
                hints,
                -1i32,
            ),
        )
        .await;
    if let Err(e) = call {
        tracing::debug!("refused: no notification ({e})");
    }
}
