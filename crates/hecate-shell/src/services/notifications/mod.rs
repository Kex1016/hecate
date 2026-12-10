//! The notification server (`org.freedesktop.Notifications`, spec 1.2), replacing Quickshell's
//! `NotificationServer` and `services/Notifications.qml`. The rules are in [`store`].
//!
//! It asks for the bus name with queueing allowed: while the QML shell still owns the name
//! (its `Notifications` singleton), this server waits in the queue ([`Ownership::Waiting`])
//! and takes over the moment the QML side lets go.

pub mod store;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use zbus::fdo::{DBusProxy, RequestNameFlags, RequestNameReply};
use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Structure, Value};

pub use store::{Action, CloseReason, Notification, Urgency};
use store::{Incoming, Outgoing, Store};

use super::hub::{Io, Publisher, Service, Status};

pub const BUS_NAME: &str = "org.freedesktop.Notifications";
pub const PATH: &str = "/org/freedesktop/Notifications";

/// Whether this server has the bus name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ownership {
    #[default]
    None,
    /// Someone else (the QML shell, mako, ...) has it; we are next in the queue.
    Waiting,
    Owned,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub ownership: Ownership,
    /// Oldest first.
    pub list: Vec<Notification>,
    pub unread: u32,
    pub silent: bool,
    pub popups_inhibited: bool,
}

impl State {
    pub fn popups(&self) -> impl Iterator<Item = &Notification> {
        self.list.iter().filter(|n| n.popup)
    }

    /// Grouped by app, the group with the newest notification first; inside a group oldest
    /// first (the QML shell's `groupsByAppName` + `appNameList`).
    pub fn groups(&self) -> Vec<(&str, Vec<&Notification>)> {
        group(self.list.iter())
    }

    pub fn popup_groups(&self) -> Vec<(&str, Vec<&Notification>)> {
        group(self.popups())
    }
}

fn group<'a>(it: impl Iterator<Item = &'a Notification>) -> Vec<(&'a str, Vec<&'a Notification>)> {
    let mut groups: Vec<(&str, Vec<&Notification>)> = Vec::new();
    for n in it {
        match groups.iter_mut().find(|(app, _)| *app == n.app_name) {
            Some((_, list)) => list.push(n),
            None => groups.push((&n.app_name, vec![n])),
        }
    }
    let latest = |l: &Vec<&Notification>| l.iter().map(|n| n.time).max().unwrap_or(0);
    groups.sort_by_key(|(_, l)| std::cmp::Reverse(latest(l)));
    groups
}

#[derive(Debug, Clone)]
pub enum Command {
    Discard(Vec<u32>),
    DiscardAll,
    /// Invoke an action (`"default"` for a click on the card), with an XDG activation token
    /// for the app's window if the panel has one.
    Invoke {
        id: u32,
        action: String,
        activation_token: Option<String>,
    },
    /// Keep a popup up while the pointer is over it.
    CancelTimeout(u32),
    /// Take a popup down now (it stays in the history).
    Timeout(u32),
    TimeoutAll,
    MarkAllRead,
    /// Do-not-disturb.
    SetSilent(bool),
    /// Hold popups off (the quick panel is open, a fullscreen game with
    /// `notifications.silentInFullscreen`).
    InhibitPopups(bool),
}

pub struct Notifications;

impl Service for Notifications {
    const NAME: &'static str = "notifications";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = super::hub::Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = serve(&mut io).await {
                tracing::warn!("notifications: {e}");
                io.state.modify(|s| {
                    s.status = Status::Unavailable(e.to_string());
                    s.ownership = Ownership::None;
                });
            }
            backoff.wait().await;
        }
    }
}

/// Shared by the D-Bus interface and the command loop.
struct Shared {
    store: Mutex<Store>,
    publisher: Publisher<State>,
    timeout_ms: Mutex<i64>,
    file: std::path::PathBuf,
    /// Wakes the timer when a popup with a sooner timeout arrives.
    wake: tokio::sync::Notify,
}

impl Shared {
    fn publish(&self, store: &Store) {
        self.publisher.modify(|s| {
            s.list = store.list.clone();
            s.unread = store.unread;
            s.silent = store.silent;
            s.popups_inhibited = store.popups_inhibited;
        });
    }

    fn save(&self, store: &Store) {
        let text = store.to_json();
        let file = self.file.clone();
        // Off the async threads; the last write wins, like the QML shell's FileView.
        super::hub::runtime().spawn_blocking(move || {
            if let Err(e) = store::save(&file, &text) {
                tracing::warn!("notifications: writing {}: {e}", file.display());
            }
        });
    }

    /// Run `f` on the store, publish, save if `persist`, and send the signals it produced.
    async fn change(
        &self,
        emitter: &SignalEmitter<'_>,
        persist: bool,
        f: impl FnOnce(&mut Store) -> Vec<Outgoing>,
    ) {
        let out = {
            let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            let out = f(&mut store);
            self.publish(&store);
            if persist {
                self.save(&store);
            }
            out
        };
        self.wake.notify_one();
        for o in out {
            let r = match &o {
                Outgoing::Closed(id, reason) => {
                    Server::notification_closed(emitter, *id, *reason as u32).await
                }
                Outgoing::Action(id, key) => Server::action_invoked(emitter, *id, key).await,
            };
            if let Err(e) = r {
                tracing::debug!("notifications: signal {o:?}: {e}");
            }
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

async fn serve(io: &mut Io<Notifications>) -> zbus::Result<()> {
    let file = store::path();
    let list = match tokio::fs::read_to_string(&file).await {
        Ok(text) => store::parse(&text),
        Err(_) => vec![],
    };
    let shared = Arc::new(Shared {
        store: Mutex::new(Store::new(list)),
        publisher: io.state.clone(),
        timeout_ms: Mutex::new(io.config.borrow().notifications.timeout),
        file,
        wake: tokio::sync::Notify::new(),
    });
    {
        let store = shared.store.lock().unwrap_or_else(|e| e.into_inner());
        shared.publish(&store);
    }

    // Our own connection: dropping it (the service stopping) gives the name back.
    let conn = zbus::connection::Builder::session()?
        .serve_at(
            PATH,
            Server {
                shared: shared.clone(),
            },
        )?
        .build()
        .await?;
    let dbus = DBusProxy::new(&conn).await?;
    let mut acquired = dbus.receive_name_acquired().await?;
    let mut lost = dbus.receive_name_lost().await?;
    let reply = conn
        .request_name_with_flags(BUS_NAME, RequestNameFlags::AllowReplacement.into())
        .await?;
    let ownership = match reply {
        RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => Ownership::Owned,
        _ => Ownership::Waiting,
    };
    if ownership == Ownership::Waiting {
        tracing::info!("notifications: {BUS_NAME} is taken; waiting in the queue");
    }
    io.state.modify(|s| {
        s.status = Status::Ready;
        s.ownership = ownership;
    });

    let emitter = SignalEmitter::new(&conn, PATH)?.into_owned();
    let mut config = io.config.clone();
    loop {
        let next = {
            let store = shared.store.lock().unwrap_or_else(|e| e.into_inner());
            store.next_expiry()
        };
        let sleep = async {
            match next {
                Some(at) => {
                    let ms = (at - now_ms()).max(0) as u64;
                    tokio::time::sleep(Duration::from_millis(ms)).await
                }
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = sleep => {
                let now = now_ms();
                shared.change(&emitter, true, |s| s.tick(now)).await;
            }
            () = shared.wake.notified() => {}
            Some(signal) = acquired.next() => {
                if signal.args().is_ok_and(|a| a.name() == BUS_NAME) {
                    tracing::info!("notifications: now serving {BUS_NAME}");
                    io.state.modify(|s| s.ownership = Ownership::Owned);
                }
            }
            Some(signal) = lost.next() => {
                if signal.args().is_ok_and(|a| a.name() == BUS_NAME) {
                    io.state.modify(|s| s.ownership = Ownership::Waiting);
                }
            }
            Ok(()) = config.changed() => {
                let ms = config.borrow_and_update().notifications.timeout;
                *shared.timeout_ms.lock().unwrap_or_else(|e| e.into_inner()) = ms;
            }
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                command_(&shared, &emitter, command).await;
            }
        }
    }
}

async fn command_(shared: &Shared, emitter: &SignalEmitter<'_>, command: Command) {
    match command {
        Command::Discard(ids) => shared.change(emitter, true, |s| s.discard(&ids)).await,
        Command::DiscardAll => shared.change(emitter, true, Store::discard_all).await,
        Command::Invoke {
            id,
            action,
            activation_token,
        } => {
            if let Some(token) = activation_token
                && let Err(e) = Server::activation_token(emitter, id, &token).await
            {
                tracing::debug!("notifications: activation token: {e}");
            }
            shared.change(emitter, true, |s| s.invoke(id, &action)).await
        }
        Command::CancelTimeout(id) => {
            shared
                .change(emitter, false, |s| {
                    s.cancel_timeout(id);
                    vec![]
                })
                .await
        }
        Command::Timeout(id) => {
            shared
                .change(emitter, false, |s| {
                    s.timeout(id);
                    vec![]
                })
                .await
        }
        Command::TimeoutAll => {
            shared
                .change(emitter, false, |s| {
                    s.timeout_all();
                    vec![]
                })
                .await
        }
        Command::MarkAllRead => {
            shared
                .change(emitter, false, |s| {
                    s.mark_all_read();
                    vec![]
                })
                .await
        }
        Command::SetSilent(on) => {
            shared
                .change(emitter, false, |s| {
                    s.silent = on;
                    vec![]
                })
                .await
        }
        Command::InhibitPopups(on) => {
            shared
                .change(emitter, false, |s| {
                    s.popups_inhibited = on;
                    vec![]
                })
                .await
        }
    }
}

struct Server {
    shared: Arc<Shared>,
}

#[interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> u32 {
        let mut incoming = incoming(app_name, replaces_id, app_icon, summary, body, actions, &hints);
        incoming.expire_timeout = expire_timeout;
        let pixels = image_data(&hints);
        let timeout = *self.shared.timeout_ms.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_ms();
        let mut id = 0;
        self.shared
            .change(&emitter, true, |s| {
                id = s.notify(incoming, now, timeout);
                vec![]
            })
            .await;
        if let Some((w, h, rgba)) = pixels {
            // Saved as a file so it outlives the app and the history can show it.
            let path = store::images_dir().join(format!("{id}-{now}.png"));
            let saved = {
                let path = path.clone();
                super::hub::runtime()
                    .spawn_blocking(move || store::write_png(&path, w, h, &rgba))
                    .await
            };
            match saved {
                Ok(Ok(())) => {
                    let image = path.to_string_lossy().into_owned();
                    self.shared
                        .change(&emitter, true, |s| {
                            if let Some(n) = s.list.iter_mut().find(|n| n.id == id) {
                                n.image = image;
                            }
                            vec![]
                        })
                        .await;
                }
                Ok(Err(e)) => tracing::debug!("notifications: image: {e}"),
                Err(e) => tracing::debug!("notifications: image: {e}"),
            }
        }
        id
    }

    async fn close_notification(&self, id: u32, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.shared
            .change(&emitter, true, |s| {
                if s.close(id) {
                    vec![Outgoing::Closed(id, CloseReason::Closed)]
                } else {
                    vec![]
                }
            })
            .await;
    }

    fn get_capabilities(&self) -> Vec<&'static str> {
        vec![
            "actions",
            "body",
            "body-hyperlinks",
            "body-images",
            "body-markup",
            "icon-static",
            "persistence",
        ]
    }

    fn get_server_information(&self) -> (&'static str, &'static str, &'static str, &'static str) {
        ("hecate-shell", "haiiro", env!("CARGO_PKG_VERSION"), "1.2")
    }

    #[zbus(signal)]
    async fn notification_closed(emitter: &SignalEmitter<'_>, id: u32, reason: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(emitter: &SignalEmitter<'_>, id: u32, action_key: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn activation_token(emitter: &SignalEmitter<'_>, id: u32, token: &str) -> zbus::Result<()>;
}

/// Take a `Notify` call apart (everything but the pixel data).
pub(crate) fn incoming(
    app_name: String,
    replaces_id: u32,
    app_icon: String,
    summary: String,
    body: String,
    actions: Vec<String>,
    hints: &HashMap<String, OwnedValue>,
) -> Incoming {
    let s = |k: &str| -> Option<String> {
        hints
            .get(k)
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
    };
    let b = |k: &str| -> bool {
        hints.get(k).is_some_and(|v| match &**v {
            Value::Bool(b) => *b,
            Value::U8(n) => *n != 0,
            Value::I32(n) => *n != 0,
            Value::U32(n) => *n != 0,
            Value::I64(n) => *n != 0,
            _ => false,
        })
    };
    let urgency = hints
        .get("urgency")
        .map(|v| match &**v {
            Value::U8(n) => *n,
            Value::I32(n) => *n as u8,
            Value::U32(n) => *n as u8,
            _ => 1,
        })
        .map(Urgency::from_byte)
        .unwrap_or_default();
    let image = s("image-path").or_else(|| s("image_path")).unwrap_or_default();
    Incoming {
        app_name,
        replaces_id,
        app_icon,
        summary,
        body,
        actions: actions
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| Action {
                identifier: c[0].clone(),
                text: c[1].clone(),
            })
            .collect(),
        urgency,
        category: s("category").unwrap_or_default(),
        desktop_entry: s("desktop-entry").unwrap_or_default(),
        image,
        transient: b("transient"),
        resident: b("resident"),
        claude_request: hints.contains_key("x-hecate-claude-request"),
        progress: hints.get("value").and_then(|v| progress_value(v)),
        expire_timeout: -1,
    }
}

/// The `value` hint (an int, 0 to 100 by the spec) as a percentage; anything else is ignored.
pub(crate) fn progress_value(v: &Value<'_>) -> Option<u8> {
    let n: i64 = match v {
        Value::U8(n) => *n as i64,
        Value::I16(n) => *n as i64,
        Value::U16(n) => *n as i64,
        Value::I32(n) => *n as i64,
        Value::U32(n) => *n as i64,
        Value::I64(n) => *n,
        Value::U64(n) => (*n).min(100) as i64,
        Value::F64(f) if f.is_finite() => f.round() as i64,
        _ => return None,
    };
    Some(n.clamp(0, 100) as u8)
}

/// The `image-data` hint (or its older names) as RGBA8.
fn image_data(hints: &HashMap<String, OwnedValue>) -> Option<(u32, u32, Vec<u8>)> {
    let v = ["image-data", "image_data", "icon_data"]
        .iter()
        .find_map(|k| hints.get(*k))?;
    let Value::Structure(s) = &**v else {
        return None;
    };
    pixels(s)
}

fn pixels(s: &Structure<'_>) -> Option<(u32, u32, Vec<u8>)> {
    let f = s.fields();
    if f.len() != 7 {
        return None;
    }
    let int = |v: &Value| match v {
        Value::I32(n) => Some(*n),
        _ => None,
    };
    let Value::Bool(alpha) = f[3] else { return None };
    let data: Vec<u8> = match &f[6] {
        Value::Array(a) => a
            .iter()
            .map(|v| match v {
                Value::U8(b) => Some(*b),
                _ => None,
            })
            .collect::<Option<Vec<u8>>>()?,
        _ => return None,
    };
    store::to_rgba(
        int(&f[0])?,
        int(&f[1])?,
        int(&f[2])?,
        alpha,
        int(&f[4])?,
        int(&f[5])?,
        &data,
    )
}

#[cfg(test)]
mod tests;
