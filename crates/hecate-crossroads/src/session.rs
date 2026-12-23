//! `org.freedesktop.impl.portal.Session`: the object a long-lived portal session lives at
//! (an Inhibit monitor now; ScreenCast, GlobalShortcuts and RemoteDesktop later). The
//! frontend ends it with `Close`; the backend ends it with the `Closed` signal.

use std::collections::{HashMap, hash_map};
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use tokio::sync::watch;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};
use zbus::{Connection, fdo, interface};

type OnClose = Box<dyn FnOnce() + Send + Sync>;

struct Entry {
    sender: Option<String>,
    app_id: String,
    closed: watch::Sender<bool>,
    on_close: Option<OnClose>,
}

/// Every live session object.
#[derive(Clone)]
pub struct Registry {
    conn: Connection,
    entries: Arc<Mutex<HashMap<OwnedObjectPath, Entry>>>,
}

impl Registry {
    pub fn new(conn: Connection) -> Registry {
        Registry {
            conn,
            entries: Arc::default(),
        }
    }

    /// Export a session object at `path` for `app_id`, created by `sender` (the frontend).
    pub async fn export(
        &self,
        path: ObjectPath<'_>,
        sender: Option<&str>,
        app_id: &str,
    ) -> zbus::Result<Session> {
        let path = OwnedObjectPath::from(path.into_owned());
        let (tx, rx) = watch::channel(false);
        match self.entries.lock().unwrap().entry(path.clone()) {
            // Whoever holds it keeps it: a second call at the same handle can't take a live
            // one's place (and its `Close`).
            hash_map::Entry::Occupied(_) => {
                return Err(fdo::Error::ObjectPathInUse(format!("{path} is in use")).into());
            }
            hash_map::Entry::Vacant(v) => v.insert(Entry {
                sender: sender.map(str::to_owned),
                app_id: app_id.to_owned(),
                closed: tx,
                on_close: None,
            }),
        };
        let object = Object {
            path: path.clone(),
            registry: self.clone(),
        };
        if let Err(e) = self.conn.object_server().at(&path, object).await {
            self.entries.lock().unwrap().remove(&path);
            return Err(e);
        }
        if let Ok(emitter) = SignalEmitter::new(&self.conn, &path) {
            let _ = Object::created(&emitter).await;
        }
        Ok(Session {
            path,
            closed: rx,
            registry: self.clone(),
        })
    }

    /// End a session. `by_backend` sends `Closed` first, as the spec asks when the backend
    /// is the one ending it.
    pub async fn close(&self, path: &OwnedObjectPath, by_backend: bool) {
        let entry = self.entries.lock().unwrap().remove(path);
        let Some(entry) = entry else { return };
        let _ = entry.closed.send(true);
        if let Some(f) = entry.on_close {
            f();
        }
        if by_backend && let Ok(emitter) = SignalEmitter::new(&self.conn, path) {
            let _ = Object::closed(&emitter).await;
        }
        let _ = self.conn.object_server().remove::<Object, _>(path).await;
    }

    /// The app a session belongs to.
    pub fn app_id(&self, path: &OwnedObjectPath) -> Option<String> {
        self.entries.lock().unwrap().get(path).map(|e| e.app_id.clone())
    }

    /// A future that ends when the session at `path` does (at once if it is gone).
    pub fn closed_future(
        &self,
        path: &OwnedObjectPath,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        let rx = self
            .entries
            .lock()
            .unwrap()
            .get(path)
            .map(|e| e.closed.subscribe());
        async move {
            if let Some(mut rx) = rx {
                let _ = rx.wait_for(|c| *c).await;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the open session at `path` was made by `caller` (a unique name). True for one
    /// that is gone: closing it does nothing.
    fn owned_by(&self, path: &OwnedObjectPath, caller: Option<&str>) -> bool {
        self.entries
            .lock()
            .unwrap()
            .get(path)
            .is_none_or(|e| e.sender.is_none() || e.sender.as_deref() == caller)
    }

    /// The session at `path`, for a method the frontend calls about it. Anyone on the bus can
    /// guess a handle and claim an app id, so for a caller that didn't make the session this is
    /// the root path, where there never is one: the method then answers as for a session that is
    /// gone.
    pub fn of_caller(&self, path: ObjectPath<'_>, header: &Header<'_>) -> OwnedObjectPath {
        let path = OwnedObjectPath::from(path.into_owned());
        let caller = header.sender().map(|s| s.as_str());
        if self.owned_by(&path, caller) {
            path
        } else {
            tracing::warn!("session {path}: {caller:?} may not use it");
            OwnedObjectPath::default()
        }
    }

    /// Close every session of a caller that leaves the bus.
    pub async fn watch_peers(&self) {
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&self.conn).await else {
            return;
        };
        let Ok(mut changes) = dbus.receive_name_owner_changed().await else {
            return;
        };
        let registry = self.clone();
        tokio::spawn(async move {
            while let Some(signal) = changes.next().await {
                let Ok(args) = signal.args() else { continue };
                if args.new_owner().is_some() {
                    continue;
                }
                let gone = args.name().to_string();
                let paths: Vec<_> = registry
                    .entries
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(_, e)| e.sender.as_deref() == Some(gone.as_str()))
                    .map(|(p, _)| p.clone())
                    .collect();
                for path in paths {
                    registry.close(&path, false).await;
                }
            }
        });
    }
}

/// One open session, from the backend's side.
pub struct Session {
    path: OwnedObjectPath,
    closed: watch::Receiver<bool>,
    registry: Registry,
}

impl Session {
    pub fn path(&self) -> &OwnedObjectPath {
        &self.path
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    pub async fn closed(&self) {
        let mut rx = self.closed.clone();
        let _ = rx.wait_for(|c| *c).await;
    }

    /// Run `f` when the session ends, whoever ends it.
    pub fn on_close(&self, f: impl FnOnce() + Send + Sync + 'static) {
        let mut entries = self.registry.entries.lock().unwrap();
        match entries.get_mut(&self.path) {
            Some(entry) => entry.on_close = Some(Box::new(f)),
            None => {
                drop(entries);
                f()
            }
        }
    }
}

struct Object {
    path: OwnedObjectPath,
    registry: Registry,
}

#[interface(name = "org.freedesktop.impl.portal.Session")]
impl Object {
    /// Only for who made the call this belongs to: anyone on the bus can guess a handle.
    async fn close(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        let caller = header.sender().map(|s| s.as_str());
        if !self.registry.owned_by(&self.path, caller) {
            tracing::warn!("session {}: {caller:?} may not close it", self.path);
            return Err(fdo::Error::AccessDenied(format!(
                "{} is not yours to close",
                self.path
            )));
        }
        tracing::debug!("session {}: closed by the frontend", self.path);
        let registry = self.registry.clone();
        let path = self.path.clone();
        tokio::spawn(async move { registry.close(&path, false).await });
        Ok(())
    }

    #[zbus(signal)]
    async fn created(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn closed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}
