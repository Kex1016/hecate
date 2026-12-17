//! `org.freedesktop.impl.portal.Request`: the object a backend exports at the handle path of
//! every call, for as long as the person is being asked (or, for Inhibit, for as long as the
//! inhibition lasts). The frontend ends it with `Close`.
//!
//! A [`Request`] is the backend's side of one: it says when the frontend closed it and takes
//! the object down when the call is over. Requests whose caller leaves the bus are closed too,
//! so a frontend that crashes never leaves an inhibition behind.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use tokio::sync::watch;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};
use zbus::{Connection, interface};

type OnClose = Box<dyn FnOnce() + Send + Sync>;

struct Entry {
    sender: Option<String>,
    closed: watch::Sender<bool>,
    on_close: Option<OnClose>,
}

/// Every live request object.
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

    /// Export a request object at `path` for a call from `sender` (the frontend's unique
    /// name), and say so with `Created`.
    pub async fn export(&self, path: ObjectPath<'_>, sender: Option<&str>) -> zbus::Result<Request> {
        let path = OwnedObjectPath::from(path.into_owned());
        let (tx, rx) = watch::channel(false);
        self.entries.lock().unwrap().insert(
            path.clone(),
            Entry {
                sender: sender.map(str::to_owned),
                closed: tx,
                on_close: None,
            },
        );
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
        Ok(Request {
            path,
            closed: rx,
            registry: self.clone(),
        })
    }

    /// Close the request at `path` as the frontend's `Close` does: run its close action, wake
    /// whoever waits on it and take the object down.
    pub async fn close(&self, path: &OwnedObjectPath) {
        let entry = self.entries.lock().unwrap().remove(path);
        if let Some(entry) = entry {
            let _ = entry.closed.send(true);
            if let Some(f) = entry.on_close {
                f();
            }
        }
        let _ = self.conn.object_server().remove::<Object, _>(path).await;
    }

    /// How many requests are open (tests).
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }

    /// The open requests' paths (tests, logs).
    pub fn paths(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .entries
            .lock()
            .unwrap()
            .keys()
            .map(|p| p.to_string())
            .collect();
        v.sort();
        v
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Close every request of a caller that leaves the bus.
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
                    tracing::debug!("request {path}: {gone} left the bus");
                    registry.close(&path).await;
                }
            }
        });
    }
}

/// One open request, from the backend's side.
pub struct Request {
    path: OwnedObjectPath,
    closed: watch::Receiver<bool>,
    registry: Registry,
}

impl Request {
    pub fn path(&self) -> &OwnedObjectPath {
        &self.path
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Wait for the frontend's `Close` (or the caller leaving the bus).
    pub async fn closed(&self) {
        let mut rx = self.closed.clone();
        let _ = rx.wait_for(|c| *c).await;
    }

    /// [`Request::closed`] as a future that owns what it needs.
    pub fn closed_owned(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let mut rx = self.closed.clone();
        async move {
            let _ = rx.wait_for(|c| *c).await;
        }
    }

    /// Run `f` when the request is closed, instead of waiting for it (Inhibit: the
    /// inhibition lives as long as the object). Runs at once if it is closed already.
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

    /// The call is answered: take the object down (if `Close` hasn't already).
    pub async fn finish(self) {
        let path = self.path.clone();
        let entry = self.registry.entries.lock().unwrap().remove(&path);
        drop(entry);
        let _ = self
            .registry
            .conn
            .object_server()
            .remove::<Object, _>(&path)
            .await;
    }
}

/// The exported object.
struct Object {
    path: OwnedObjectPath,
    registry: Registry,
}

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl Object {
    async fn close(&self) {
        tracing::debug!("request {}: closed by the frontend", self.path);
        // The object can't remove itself while this call holds it: finish in a task.
        let registry = self.registry.clone();
        let path = self.path.clone();
        tokio::spawn(async move { registry.close(&path).await });
    }

    #[zbus(signal)]
    async fn created(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// Lower-case on purpose: the frontend reads `version`, not zbus's `Version`.
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}
