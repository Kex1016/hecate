//! `org.kde.StatusNotifierWatcher`, for when no one else runs one: items register here and the
//! host (this service) reads the list. Items are dropped when their bus name leaves.

use std::sync::{Arc, Mutex};

use zbus::interface;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;

use crate::services::dbus;

pub const NAME: &str = "org.kde.StatusNotifierWatcher";
pub const PATH: &str = "/StatusNotifierWatcher";

/// Registered items as `<bus name><object path>` (Quickshell's and waybar's form).
#[derive(Debug, Default)]
pub struct Registry {
    pub items: Vec<String>,
}

/// Items kept at a time.
const ITEMS: usize = 200;

pub struct Watcher {
    pub registry: Arc<Mutex<Registry>>,
    /// Tells the host the list changed.
    pub changed: tokio::sync::mpsc::UnboundedSender<()>,
}

/// `service` is a bus name (path defaults to `/StatusNotifierItem`) or an object path (the
/// bus name is the caller's).
pub fn item_key(service: &str, sender: Option<&str>) -> Option<String> {
    if service.starts_with('/') {
        Some(format!("{}{service}", sender?))
    } else if service.contains('/') {
        Some(service.to_owned())
    } else {
        Some(format!("{service}/StatusNotifierItem"))
    }
}

/// `<bus name><path>` split.
pub fn split(key: &str) -> (&str, &str) {
    match key.find('/') {
        Some(i) => (&key[..i], &key[i..]),
        None => (key, "/StatusNotifierItem"),
    }
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let sender = header.sender().map(|s| s.to_string());
        let Some(key) = item_key(service, sender.as_deref()) else {
            return;
        };
        // nobody would say when a name that nobody has goes
        if !dbus::has_owner(conn, split(&key).0).await {
            return;
        }
        let added = {
            let mut r = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            if r.items.contains(&key) || r.items.len() >= ITEMS {
                false
            } else {
                r.items.push(key.clone());
                true
            }
        };
        if added {
            let _ = Self::status_notifier_item_registered(&emitter, &key).await;
            let _ = self.registered_status_notifier_items_changed(&emitter).await;
            let _ = self.changed.send(());
        }
    }

    async fn register_status_notifier_host(
        &self,
        _service: &str,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let _ = Self::status_notifier_host_registered(&emitter).await;
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items
            .clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    pub async fn status_notifier_item_registered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn status_notifier_item_unregistered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_unregistered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}
