//! `org.freedesktop.impl.portal.Background`: apps that keep running with no window.
//!
//! - **GetAppState** comes from hecate's window list: an app with a window is running (1), the
//!   one with the focused window is active (2). An app the frontend knows of that isn't listed
//!   has no window, so it is in the background (0).
//! - **RunningApplicationsChanged** fires when those states change (hecate's event stream).
//! - **NotifyBackground** asks the person once, in the shell's dialog (`portal ask`, kind
//!   `background`): let it run or close it, remembered or not. The frontend keeps the answer
//!   in its permission store: "let it run" remembered is 1 (allow), not remembered 2 (this
//!   time only), "close it" is 0 (the frontend stops the app, and keeps that answer too).

use std::collections::{BTreeMap, HashMap};

use hecate_ipc::{Event, Payload, Request as Ipc, Window};
use serde_json::{Value as Json, json};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use crate::compositor::{self, Update};
use crate::shell::{self, Outcome};

/// App id -> 0 background, 1 running, 2 active, from hecate's windows. Ids are the windows'
/// Wayland app ids (a Flatpak app's is its id).
pub fn states(windows: &[Window]) -> BTreeMap<String, u32> {
    let mut out: BTreeMap<String, u32> = BTreeMap::new();
    for w in windows {
        let Some(id) = w.app_id.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        let id = id.strip_suffix(".desktop").unwrap_or(id);
        let state = if w.is_focused { 2 } else { 1 };
        let e = out.entry(id.to_owned()).or_insert(state);
        *e = (*e).max(state);
    }
    out
}

/// The portal's `result` from the dialog's answer.
pub fn result(answer: &Json) -> u32 {
    let allow = answer.get("allow").and_then(Json::as_bool).unwrap_or(false);
    let remember = answer.get("remember").and_then(Json::as_bool).unwrap_or(false);
    match (shell::response(answer), allow, remember) {
        (0, true, true) => 1,
        (0, true, false) => 2,
        (0, false, _) => 0,
        // the person didn't answer (Esc closes the dialog): this time only, nothing kept
        _ => 2,
    }
}

pub fn question(app_id: &str, name: &str) -> Json {
    let entry = crate::desktop::find(app_id).unwrap_or_default();
    let shown = if name.is_empty() {
        crate::desktop::display_name(app_id)
    } else {
        name.to_owned()
    };
    json!({
        "kind": "background",
        "app_id": app_id,
        "app_name": shown,
        "app_icon": entry.icon,
        "comment": entry.comment,
        "parent_window": "",
    })
}

async fn windows() -> Result<Vec<Window>, String> {
    match compositor::request(Ipc::Windows).await? {
        Payload::Windows(w) => Ok(w),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

pub struct Interface {
    pub requests: crate::request::Registry,
}

/// Fire `RunningApplicationsChanged` whenever the app states change, for as long as
/// Crossroads runs.
pub fn watch(conn: Connection) {
    tokio::spawn(async move {
        let mut events = compositor::events();
        let mut last: BTreeMap<String, u32> = BTreeMap::new();
        loop {
            let update = match events.recv().await {
                Ok(u) => u,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Update::Connected,
                Err(_) => return,
            };
            let relevant = match &update {
                Update::Connected | Update::Disconnected => true,
                Update::Event(e) => matches!(
                    **e,
                    Event::WindowsChanged { .. } | Event::WindowFocusChanged { .. }
                ),
            };
            if !relevant {
                continue;
            }
            let now = windows().await.map(|w| states(&w)).unwrap_or_default();
            if now != last {
                last = now;
                if let Ok(emitter) = SignalEmitter::new(&conn, crate::PORTAL_PATH) {
                    let _ = Interface::running_applications_changed(&emitter).await;
                }
            }
        }
    });
}

#[interface(name = "org.freedesktop.impl.portal.Background")]
impl Interface {
    async fn get_app_state(&self) -> HashMap<String, OwnedValue> {
        let windows = windows().await.unwrap_or_else(|e| {
            tracing::debug!("background: {e}");
            Vec::new()
        });
        states(&windows)
            .into_iter()
            .filter_map(|(id, s)| Some((id, OwnedValue::try_from(Value::U32(s)).ok()?)))
            .collect()
    }

    async fn notify_background(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        name: &str,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("background: {e}");
                return (2, HashMap::new());
            }
        };
        let out = match shell::ask(&request, question(app_id, name)).await {
            Outcome::Answered(answer) => {
                let r = result(&answer);
                let v = OwnedValue::try_from(Value::U32(r)).ok();
                (
                    0,
                    v.map(|v| HashMap::from([("result".to_owned(), v)]))
                        .unwrap_or_default(),
                )
            }
            Outcome::Closed => (2, HashMap::new()),
            Outcome::Refused(why) => {
                crate::refuse::tell(conn, app_id, "to keep running in the background", &why.0).await;
                (2, HashMap::new())
            }
        };
        request.finish().await;
        out
    }

    /// Deprecated, and the frontend no longer calls it: it writes autostart files itself.
    fn enable_autostart(&self, _app_id: &str, _enable: bool, _commandline: Vec<String>, _flags: u32) -> bool {
        false
    }

    #[zbus(signal)]
    async fn running_applications_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(app: &str, focused: bool) -> Window {
        serde_json::from_value(json!({
            "id": 1, "title": null, "app_id": app, "pid": null, "workspace_id": null,
            "is_focused": focused, "is_floating": false, "is_urgent": false,
            "layout": {"window_size": [1, 1], "tile_size": [1.0, 1.0], "pos_in_scrolling_layout": null,
                "tile_pos_in_workspace_view": null, "window_offset_in_tile": [0.0, 0.0]},
            "output": null, "geometry": {"x": 0, "y": 0, "width": 1, "height": 1},
            "stacking": 0, "is_maximized": false, "is_fullscreen": false, "is_minimized": false,
            "always_on_top": false, "always_on_bottom": false, "omnipresent": false, "is_x11": false
        }))
        .unwrap()
    }

    #[test]
    fn app_states() {
        let s = states(&[
            win("dev.vesktop", false),
            win("app.zen_browser.zen", true),
            win("app.zen_browser.zen", false),
            win("", true),
        ]);
        assert_eq!(s.len(), 2);
        assert_eq!(s["dev.vesktop"], 1);
        assert_eq!(s["app.zen_browser.zen"], 2);
    }

    #[test]
    fn results() {
        assert_eq!(
            result(&json!({"response": 0, "allow": true, "remember": true})),
            1
        );
        assert_eq!(
            result(&json!({"response": 0, "allow": true, "remember": false})),
            2
        );
        assert_eq!(
            result(&json!({"response": 0, "allow": false, "remember": false})),
            0
        );
        assert_eq!(result(&json!({"response": 1})), 2);
    }
}
