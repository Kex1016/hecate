//! `org.freedesktop.impl.portal.Session`: the object a long-lived portal session lives at
//! (an Inhibit monitor now; ScreenCast, GlobalShortcuts and RemoteDesktop later). The
//! frontend ends it with `Close`; the backend ends it with the `Closed` signal.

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
        self.entries.lock().unwrap().insert(
            path.clone(),
            Entry {
                sender: sender.map(str::to_owned),
                app_id: app_id.to_owned(),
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
    async fn close(&self) {
        tracing::debug!("session {}: closed by the frontend", self.path);
        let registry = self.registry.clone();
        let path = self.path.clone();
        tokio::spawn(async move { registry.close(&path, false).await });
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
