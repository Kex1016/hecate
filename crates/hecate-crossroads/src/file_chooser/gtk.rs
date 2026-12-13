//! When Satchel can't open (not installed yet, no display, broken), the same call goes to
//! GTK's backend (`xdg-desktop-portal-gtk`), so an app can still open and save files.
//!
//! GTK exports its own Request object at the same handle on its own connection; the frontend
//! closes ours, and ours closing closes GTK's.

use std::collections::HashMap;

use zbus::Connection;
use zbus::zvariant::{ObjectPath, OwnedValue};

use crate::request::Request;

pub const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.gtk";
const IFACE: &str = "org.freedesktop.impl.portal.FileChooser";

/// The call as GTK answers it, or `Err` when GTK isn't there (or failed).
#[allow(clippy::too_many_arguments)]
pub async fn forward(
    conn: &Connection,
    method: &str,
    handle: &ObjectPath<'_>,
    app_id: &str,
    parent_window: &str,
    title: &str,
    options: &HashMap<String, OwnedValue>,
    request: &Request,
) -> Result<(u32, HashMap<String, OwnedValue>), String> {
    let body = (handle, app_id, parent_window, title, options);
    let call = conn.call_method(Some(BUS_NAME), crate::PORTAL_PATH, Some(IFACE), method, &body);
    tokio::select! {
        reply = call => {
            let reply = reply.map_err(|e| e.to_string())?;
            reply
                .body()
                .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                .map_err(|e| e.to_string())
        }
        () = request.closed() => {
            let _ = conn
                .call_method(
                    Some(BUS_NAME),
                    handle,
                    Some("org.freedesktop.impl.portal.Request"),
                    "Close",
                    &(),
                )
                .await;
            Ok((2, HashMap::new()))
        }
    }
}
