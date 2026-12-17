//! `org.freedesktop.impl.portal.Inhibit`: apps holding off idle, sleep and the end of the
//! session (H0: Zen inhibits for downloads and video).
//!
//! | Flag | What Crossroads does while the request is open |
//! | --- | --- |
//! | 8 idle | holds the Wayland idle inhibitor ([`crate::idle`]): lock, screen off and suspend wait |
//! | 4 suspend | holds a logind `sleep` inhibitor in `block` mode |
//! | 1 logout, 2 user switch | lists it: the session menu reads [`crate::control`]'s `Inhibitors` |
//!
//! An inhibition lasts until the frontend closes its request (the app called `Close` or left
//! the bus). Monitors (`CreateMonitor`) get `StateChanged` with `screensaver-active` (hecate's
//! lock) and `session-state`, which the session menu moves through running, query-end and
//! ending (`QueryEnd`, `EndSession`, `CancelEnd` on `moe.haiiro.hecate.Crossroads1`).
//! `QueryEnd` waits up to [`QUERY_END_WAIT`] for every monitor's `QueryEndResponse`.

use std::collections::{BTreeMap, HashMap};
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use crate::compositor;
use crate::idle::IdleHold;

pub const LOGOUT: u32 = 1;
pub const USER_SWITCH: u32 = 2;
pub const SUSPEND: u32 = 4;
pub const IDLE: u32 = 8;

/// `session-state` values.
pub const RUNNING: u32 = 1;
pub const QUERY_END: u32 = 2;
pub const ENDING: u32 = 3;

/// How long `QueryEnd` waits for the monitors to answer (plan part 1).
pub const QUERY_END_WAIT: Duration = Duration::from_secs(5);

/// One inhibition, as the session menu lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub app_id: String,
    pub window: String,
    pub flags: u32,
    pub reason: String,
}

struct Inhibition {
    listed: Listed,
    /// logind's inhibitor: held while this lives.
    _sleep: Option<OwnedFd>,
}

struct Monitor {
    responded: bool,
}

#[derive(Default)]
struct State {
    inhibitions: BTreeMap<String, Inhibition>,
    monitors: BTreeMap<String, Monitor>,
    session_state: u32,
    locked: bool,
}

/// Every inhibition and monitor.
pub struct Inhibits {
    conn: Connection,
    idle: IdleHold,
    state: Mutex<State>,
    /// Bumped when a monitor answers a query-end.
    answered: watch::Sender<u64>,
    /// logind, on the system bus, once asked for.
    system: tokio::sync::OnceCell<Option<Connection>>,
}

impl Inhibits {
    /// hecate says the session is locked (its `LockChanged`, as Crossroads last heard it).
    pub fn locked(&self) -> bool {
        self.state.lock().unwrap().locked
    }

    pub fn new(conn: Connection, idle: IdleHold) -> Arc<Inhibits> {
        Arc::new(Inhibits {
            conn,
            idle,
            state: Mutex::new(State {
                session_state: RUNNING,
                ..State::default()
            }),
            answered: watch::channel(0).0,
            system: tokio::sync::OnceCell::new(),
        })
    }

    /// Every inhibition now, oldest request path first.
    pub fn list(&self) -> Vec<Listed> {
        self.state
            .lock()
            .unwrap()
            .inhibitions
            .values()
            .map(|i| i.listed.clone())
            .collect()
    }

    /// Whether the idle inhibitor should be held.
    pub fn holds_idle(&self) -> bool {
        self.list().iter().any(|l| l.flags & IDLE != 0)
    }

    pub fn session_state(&self) -> u32 {
        self.state.lock().unwrap().session_state
    }

    async fn sleep_inhibitor(&self, who: &str, why: &str) -> Option<OwnedFd> {
        let conn = self
            .system
            .get_or_init(|| async {
                match crate::connect_system().await {
                    Ok(c) => Some(c),
                    Err(e) => {
                        tracing::warn!("inhibit: no system bus ({e}); suspend is not held");
                        None
                    }
                }
            })
            .await
            .as_ref()?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "Inhibit",
                &("sleep", who, why, "block"),
            )
            .await;
        match reply.and_then(|r| r.body().deserialize::<zbus::zvariant::OwnedFd>()) {
            Ok(fd) => Some(fd.into()),
            Err(e) => {
                tracing::warn!("inhibit: logind refused a sleep inhibitor: {e}");
                None
            }
        }
    }

    /// Add an inhibition at `path` (its request object), until [`Inhibits::remove`].
    pub async fn add(self: &Arc<Self>, path: OwnedObjectPath, listed: Listed) {
        let sleep = if listed.flags & SUSPEND != 0 {
            let who = if listed.app_id.is_empty() {
                "an app"
            } else {
                listed.app_id.as_str()
            };
            let why = if listed.reason.is_empty() {
                "asked through the portal"
            } else {
                listed.reason.as_str()
            };
            self.sleep_inhibitor(who, why).await
        } else {
            None
        };
        tracing::info!(
            "inhibit: {} holds {} ({})",
            if listed.app_id.is_empty() {
                "?"
            } else {
                &listed.app_id
            },
            flag_names(listed.flags),
            listed.reason
        );
        self.state.lock().unwrap().inhibitions.insert(
            path.to_string(),
            Inhibition {
                listed,
                _sleep: sleep,
            },
        );
        self.changed().await;
    }

    pub async fn remove(self: &Arc<Self>, path: &OwnedObjectPath) {
        let gone = self.state.lock().unwrap().inhibitions.remove(path.as_str());
        if let Some(gone) = gone {
            tracing::info!("inhibit: {} released", gone.listed.app_id);
            drop(gone);
            self.changed().await;
        }
    }

    async fn changed(&self) {
        self.idle.set(self.holds_idle());
        if let Ok(emitter) = SignalEmitter::new(&self.conn, crate::control::PATH) {
            let list = crate::control::wire(&self.list());
            let _ = crate::control::Interface::inhibitors_changed(&emitter, list).await;
        }
    }

    fn monitor_state(&self) -> HashMap<&'static str, OwnedValue> {
        let s = self.state.lock().unwrap();
        HashMap::from([
            ("screensaver-active", OwnedValue::from(s.locked)),
            ("session-state", OwnedValue::from(s.session_state)),
        ])
    }

    async fn emit_state(&self, only: Option<&OwnedObjectPath>) {
        let targets: Vec<OwnedObjectPath> = match only {
            Some(p) => vec![p.clone()],
            None => self
                .state
                .lock()
                .unwrap()
                .monitors
                .keys()
                .filter_map(|k| OwnedObjectPath::try_from(k.as_str()).ok())
                .collect(),
        };
        let state = self.monitor_state();
        let Ok(emitter) = SignalEmitter::new(&self.conn, crate::PORTAL_PATH) else {
            return;
        };
        for session in targets {
            let state: HashMap<&str, Value<'_>> =
                state.iter().map(|(k, v)| (*k, Value::from(v.clone()))).collect();
            if let Err(e) = Interface::state_changed(&emitter, session.as_ref(), state).await {
                tracing::debug!("inhibit: StateChanged: {e}");
            }
        }
    }

    pub async fn add_monitor(self: &Arc<Self>, session: OwnedObjectPath) {
        self.state
            .lock()
            .unwrap()
            .monitors
            .insert(session.to_string(), Monitor { responded: true });
        // The current state at once, as GNOME's backend does.
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            this.emit_state(Some(&session)).await;
        });
    }

    pub fn remove_monitor(&self, session: &OwnedObjectPath) {
        self.state.lock().unwrap().monitors.remove(session.as_str());
        self.answered.send_modify(|n| *n += 1);
    }

    pub fn query_end_response(&self, session: &OwnedObjectPath) {
        if let Some(m) = self.state.lock().unwrap().monitors.get_mut(session.as_str()) {
            m.responded = true;
        }
        self.answered.send_modify(|n| *n += 1);
    }

    fn all_answered(&self) -> bool {
        self.state.lock().unwrap().monitors.values().all(|m| m.responded)
    }

    /// The session menu is about to end the session (`what`: [`LOGOUT`] and/or
    /// [`USER_SWITCH`]): tell the monitors, wait for them (at most `wait`), and say who
    /// keeps the session.
    pub async fn query_end(&self, what: u32, wait: Duration) -> Vec<Listed> {
        {
            let mut s = self.state.lock().unwrap();
            s.session_state = QUERY_END;
            for m in s.monitors.values_mut() {
                m.responded = false;
            }
        }
        let mut answered = self.answered.subscribe();
        self.emit_state(None).await;
        let _ = tokio::time::timeout(wait, async {
            while !self.all_answered() {
                if answered.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        let what = if what == 0 { LOGOUT | USER_SWITCH } else { what };
        self.list().into_iter().filter(|l| l.flags & what != 0).collect()
    }

    pub async fn set_session_state(&self, state: u32) {
        self.state.lock().unwrap().session_state = state;
        self.emit_state(None).await;
    }

    /// Follow hecate's lock for `screensaver-active`.
    pub fn watch_lock(self: Arc<Self>) {
        tokio::spawn(async move {
            let mut events = compositor::events();
            loop {
                match events.recv().await {
                    Ok(compositor::Update::Event(e)) => {
                        if let hecate_ipc::Event::LockChanged { locked } = *e {
                            let moved = {
                                let mut s = self.state.lock().unwrap();
                                std::mem::replace(&mut s.locked, locked) != locked
                            };
                            if moved {
                                self.emit_state(None).await;
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => return,
                }
            }
        });
    }
}

/// "idle, suspend" for the log.
pub fn flag_names(flags: u32) -> String {
    let names: Vec<&str> = [
        (LOGOUT, "logout"),
        (USER_SWITCH, "user switch"),
        (SUSPEND, "suspend"),
        (IDLE, "idle"),
    ]
    .into_iter()
    .filter(|(f, _)| flags & f != 0)
    .map(|(_, n)| n)
    .collect();
    if names.is_empty() {
        "nothing".into()
    } else {
        names.join(", ")
    }
}

/// The D-Bus face.
pub struct Interface {
    pub inhibits: Arc<Inhibits>,
    pub requests: crate::request::Registry,
    pub sessions: crate::session::Registry,
}

#[interface(name = "org.freedesktop.impl.portal.Inhibit")]
impl Interface {
    async fn inhibit(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        window: &str,
        flags: u32,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<()> {
        let reason = options
            .get("reason")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        let sender = header.sender().map(|s| s.to_string());
        let request = self
            .requests
            .export(handle, sender.as_deref())
            .await
            .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?;
        let path = request.path().clone();
        self.inhibits
            .add(
                path.clone(),
                Listed {
                    app_id: app_id.to_owned(),
                    window: window.to_owned(),
                    flags: flags & (LOGOUT | USER_SWITCH | SUSPEND | IDLE),
                    reason,
                },
            )
            .await;
        let inhibits = self.inhibits.clone();
        request.on_close(move || {
            tokio::spawn(async move { inhibits.remove(&path).await });
        });
        Ok(())
    }

    async fn create_monitor(
        &self,
        #[zbus(header)] header: Header<'_>,
        _handle: ObjectPath<'_>,
        session_handle: ObjectPath<'_>,
        app_id: &str,
        _window: &str,
    ) -> u32 {
        let sender = header.sender().map(|s| s.to_string());
        let session = match self
            .sessions
            .export(session_handle, sender.as_deref(), app_id)
            .await
        {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("inhibit: CreateMonitor: {e}");
                return 2;
            }
        };
        let path = session.path().clone();
        self.inhibits.add_monitor(path.clone()).await;
        let inhibits = self.inhibits.clone();
        session.on_close(move || inhibits.remove_monitor(&path));
        0
    }

    fn query_end_response(&self, session_handle: ObjectPath<'_>) {
        self.inhibits
            .query_end_response(&OwnedObjectPath::from(session_handle.into_owned()));
    }

    #[zbus(signal)]
    async fn state_changed(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        state: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;
}
