//! The system tray: a StatusNotifier host (and the watcher, when nobody runs one), replacing
//! Quickshell's `SystemTray` and `services/TrayService.qml`, with the items' dbusmenu menus.
//!
//! The watcher name is asked for with queueing: while the QML shell (Quickshell runs a
//! watcher) has it, this service reads the list from that watcher and registers as a host;
//! once the name comes to it, it serves the list itself ([`Mode`]).
//!
//! An app can take a call and never answer it, so the loop never waits for one: what an item is
//! told goes through a queue of its own ([`Known::tell`]), and a call gives up after [`REPLY`].
//!
//! Menus are fetched when a panel opens one ([`Command::OpenMenu`]) and kept current while open.

pub mod item;
pub mod menu;
pub mod watcher;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use tokio::sync::{Notify, mpsc};
use zbus::Connection;
use zbus::fdo::{DBusProxy, RequestNameFlags, RequestNameReply};
use zbus::object_server::SignalEmitter;

pub use item::{Icon, Item, ItemStatus, Pixmap, Tooltip};
pub use menu::{Entry, Menu, Toggle};

use super::dbus;
use super::hub::{Backoff, Io, Service, Status};
use super::value::LeanProps;
use crate::config::schema::Tray as TrayConfig;

const KDE: &str = "org.kde.StatusNotifierItem";
const FDO: &str = "org.freedesktop.StatusNotifierItem";

/// How long an app has to answer a call.
const REPLY: Duration = Duration::from_secs(5);
/// The first and the longest wait before an item that didn't say what it is is asked again.
const AGAIN: (Duration, Duration) = (Duration::from_millis(500), Duration::from_secs(60));
/// Calls that wait for one app; more are dropped.
const QUEUE: usize = 16;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    None,
    /// This service is the watcher.
    Watcher,
    /// Another watcher (the QML shell's) has the name; this is one of its hosts.
    Host,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub mode: Mode,
    /// In registration order.
    pub items: Vec<Item>,
    /// Open menus by item key.
    pub menus: BTreeMap<String, Menu>,
}

impl State {
    pub fn item(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.key == key)
    }

    fn shown<'a>(&'a self, c: &'a TrayConfig) -> impl Iterator<Item = &'a Item> + 'a {
        self.items
            .iter()
            .filter(move |i| !c.filter_passive || i.status != ItemStatus::Passive)
    }

    fn listed(c: &TrayConfig, i: &Item) -> bool {
        c.pinned_items.iter().any(|p| p.as_str() == Some(i.id.as_str()))
    }

    /// The pinned area's items (`TrayService.pinnedItems`): with `invertPinnedItems` the list
    /// is a blacklist here and a whitelist for the tray.
    pub fn pinned<'a>(&'a self, c: &'a TrayConfig) -> Vec<&'a Item> {
        self.shown(c)
            .filter(|i| Self::listed(c, i) != c.invert_pinned_items)
            .collect()
    }

    /// The tray's items (`TrayService.unpinnedItems`).
    pub fn unpinned<'a>(&'a self, c: &'a TrayConfig) -> Vec<&'a Item> {
        self.shown(c)
            .filter(|i| Self::listed(c, i) == c.invert_pinned_items)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone)]
pub enum Command {
    /// Left click (x, y in screen coordinates, for apps that place a window).
    Activate {
        key: String,
        x: i32,
        y: i32,
    },
    /// Middle click.
    SecondaryActivate {
        key: String,
        x: i32,
        y: i32,
    },
    /// Ask the app to show its own menu (items without a dbusmenu).
    ContextMenu {
        key: String,
        x: i32,
        y: i32,
    },
    Scroll {
        key: String,
        delta: i32,
        orientation: Orientation,
    },
    /// Fetch and follow an item's menu.
    OpenMenu(String),
    CloseMenu(String),
    /// A submenu is about to open (apps fill some in lazily).
    MenuAboutToShow {
        key: String,
        id: i32,
    },
    MenuClick {
        key: String,
        id: i32,
    },
}

pub struct Tray;

impl Service for Tray {
    const NAME: &'static str = "tray";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = host(&mut io).await {
                tracing::warn!("tray: {e}");
                io.state.modify(|s| {
                    s.status = Status::Unavailable(e.to_string());
                    s.mode = Mode::None;
                });
            }
            backoff.wait().await;
        }
    }
}

/// A known item: where it lives and which interface it speaks.
struct Known {
    bus: String,
    path: String,
    /// Its unique name, to route its signals.
    owner: String,
    /// Known once its properties were read: the KDE name, or ayatana's freedesktop one.
    iface: Arc<OnceLock<&'static str>>,
    /// Calls to it, made one after the other.
    calls: mpsc::Sender<BoxFuture<'static, zbus::Result<()>>>,
    /// There is something new to read of it.
    stale: Arc<Notify>,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for Known {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Known {
    fn new(
        conn: &Connection,
        key: &str,
        bus: &str,
        path: &str,
        owner: String,
        ev_tx: &mpsc::UnboundedSender<Event>,
    ) -> Self {
        let (calls, mut queue) = mpsc::channel::<BoxFuture<'static, zbus::Result<()>>>(QUEUE);
        let app = key.to_owned();
        tokio::spawn(async move {
            while let Some(call) = queue.recv().await {
                if let Err(e) = call.await {
                    tracing::debug!("tray: {app}: {e}");
                }
            }
        });
        let (iface, stale) = (Arc::default(), Arc::new(Notify::new()));
        stale.notify_one();
        let item = (key.to_owned(), bus.to_owned(), path.to_owned());
        let reader = read_item(
            conn.clone(),
            item,
            Arc::clone(&iface),
            Arc::clone(&stale),
            ev_tx.clone(),
        );
        Known {
            bus: bus.to_owned(),
            path: path.to_owned(),
            owner,
            iface,
            calls,
            stale,
            reader: tokio::spawn(reader),
        }
    }

    fn tell(&self, call: impl Future<Output = zbus::Result<()>> + Send + 'static) {
        if self.calls.try_send(Box::pin(call)).is_err() {
            tracing::debug!("tray: {} has enough to answer", self.bus);
        }
    }

    /// Call `method` on the item itself.
    fn call<B>(&self, conn: &Connection, method: &'static str, body: B)
    where
        B: serde::Serialize + zbus::zvariant::DynamicType + Send + Sync + 'static,
    {
        let (conn, bus, path) = (conn.clone(), self.bus.clone(), self.path.clone());
        let iface = *self.iface.get().unwrap_or(&KDE);
        self.tell(async move {
            conn.call_method(Some(bus.as_str()), path.as_str(), Some(iface), method, &body)
                .await
                .map(|_| ())
        });
    }
}

enum Event {
    /// An item's props were fetched again.
    Item(String, Box<item::Item>),
    Menu(String, Option<Menu>),
}

async fn host(io: &mut Io<Tray>) -> zbus::Result<()> {
    // Our own connection: the watcher name goes when the service stops.
    let conn = zbus::connection::Builder::session()?
        .method_timeout(REPLY)
        .build()
        .await?;
    let registry = Arc::new(Mutex::new(watcher::Registry::default()));
    let (changed_tx, mut changed_rx) = mpsc::unbounded_channel();
    conn.object_server()
        .at(
            watcher::PATH,
            watcher::Watcher {
                registry: registry.clone(),
                changed: changed_tx,
            },
        )
        .await?;
    let dbus_proxy = DBusProxy::new(&conn).await?;
    let mut acquired = dbus_proxy.receive_name_acquired().await?;
    let mut owners = dbus_proxy.receive_name_owner_changed().await?;
    let mut other_registered = dbus::signals_from(
        &conn,
        watcher::NAME,
        watcher::PATH,
        watcher::NAME,
        "StatusNotifierItemRegistered",
    )
    .await?;
    let mut other_unregistered = dbus::signals_from(
        &conn,
        watcher::NAME,
        watcher::PATH,
        watcher::NAME,
        "StatusNotifierItemUnregistered",
    )
    .await?;
    let mut item_signals = item_signals(&conn).await?;
    let mut menu_signals = dbus::signals_any_member(&conn, menu::IFACE, "LayoutUpdated").await?;
    let mut menu_props = dbus::signals_any_member(&conn, menu::IFACE, "ItemsPropertiesUpdated").await?;

    let reply = conn
        .request_name_with_flags(watcher::NAME, RequestNameFlags::DoNotQueue.into())
        .await;
    let mode = match reply {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => Mode::Watcher,
        _ => {
            // Someone else's watcher: be a host of it. (Not queued: when it leaves, the
            // owner-change below takes the name.)
            let host_name = format!("org.kde.StatusNotifierHost-{}-1", std::process::id());
            let _ = conn.request_name(host_name.as_str()).await;
            if let Err(e) = conn
                .call_method(
                    Some(watcher::NAME),
                    watcher::PATH,
                    Some(watcher::NAME),
                    "RegisterStatusNotifierHost",
                    &(host_name.as_str(),),
                )
                .await
            {
                tracing::debug!("tray: registering as a host: {e}");
            }
            Mode::Host
        }
    };
    tracing::info!("tray: {mode:?}");
    io.state.modify(|s| {
        s.status = Status::Ready;
        s.mode = mode;
    });

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<Event>();
    let mut known: HashMap<String, Known> = HashMap::new();
    let mut mode = mode;
    sync(io, &conn, &registry, mode, &mut known, &ev_tx).await;

    loop {
        tokio::select! {
            Some(()) = changed_rx.recv() => sync(io, &conn, &registry, mode, &mut known, &ev_tx).await,
            Some(_) = other_registered.next(), if mode == Mode::Host => {
                sync(io, &conn, &registry, mode, &mut known, &ev_tx).await
            }
            Some(_) = other_unregistered.next(), if mode == Mode::Host => {
                sync(io, &conn, &registry, mode, &mut known, &ev_tx).await
            }
            Some(a) = acquired.next() => {
                if a.args().is_ok_and(|a| a.name() == watcher::NAME) && mode != Mode::Watcher {
                    mode = Mode::Watcher;
                    io.state.modify(|s| s.mode = mode);
                    sync(io, &conn, &registry, mode, &mut known, &ev_tx).await;
                }
            }
            Some(change) = owners.next() => {
                let Ok(args) = change.args() else { continue };
                let name = args.name().to_string();
                if args.new_owner().is_none() {
                    if name == watcher::NAME && mode == Mode::Host {
                        // The other watcher left: take over.
                        if let Ok(RequestNameReply::PrimaryOwner) = conn
                            .request_name_with_flags(watcher::NAME, RequestNameFlags::DoNotQueue.into())
                            .await
                        {
                            mode = Mode::Watcher;
                            io.state.modify(|s| s.mode = mode);
                        }
                    }
                    // Items whose bus name (or unique name) left.
                    let gone: Vec<String> = known
                        .iter()
                        .filter(|(_, k)| k.bus == name || k.owner == name)
                        .map(|(key, _)| key.clone())
                        .collect();
                    if !gone.is_empty() {
                        {
                            let mut r = registry.lock().unwrap_or_else(|e| e.into_inner());
                            r.items.retain(|i| !gone.contains(i));
                        }
                        if mode == Mode::Watcher
                            && let Ok(emitter) = SignalEmitter::new(&conn, watcher::PATH)
                        {
                            for key in &gone {
                                let _ = watcher::Watcher::status_notifier_item_unregistered(&emitter, key).await;
                            }
                        }
                        sync(io, &conn, &registry, mode, &mut known, &ev_tx).await;
                    }
                }
            }
            Some(m) = item_signals.next() => {
                let header = m.header();
                let (Some(sender), Some(path)) = (header.sender(), header.path()) else { continue };
                let (sender, path) = (sender.to_string(), path.to_string());
                for k in known.values().filter(|k| k.owner == sender && k.path == path) {
                    k.stale.notify_one();
                }
            }
            Some(m) = menu_signals.next() => menu_changed(io, &conn, &known, &m, &ev_tx),
            Some(m) = menu_props.next() => menu_changed(io, &conn, &known, &m, &ev_tx),
            Some(ev) = ev_rx.recv() => match ev {
                Event::Item(key, fresh) => io.state.modify(|s| {
                    if let Some(i) = s.items.iter_mut().find(|i| i.key == key) {
                        *i = *fresh;
                    }
                }),
                Event::Menu(key, menu) => io.state.modify(|s| {
                    // Only while it is open.
                    if let (Some(open), Some(menu)) = (s.menus.get_mut(&key), menu) {
                        *open = menu;
                    }
                }),
            },
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                command_(io, &conn, &known, command, &ev_tx);
            }
        }
    }
}

/// Every signal of the item interfaces (`NewIcon`, `NewStatus`, ...).
async fn item_signals(conn: &Connection) -> zbus::Result<BoxStream<'static, zbus::Message>> {
    let kde = dbus::signals_any(conn, KDE).await?;
    let fdo = dbus::signals_any(conn, FDO).await?;
    Ok(futures::stream::select(kde, fdo).boxed())
}

/// Bring the item list in line with the watcher's.
async fn sync(
    io: &Io<Tray>,
    conn: &Connection,
    registry: &Arc<Mutex<watcher::Registry>>,
    mode: Mode,
    known: &mut HashMap<String, Known>,
    ev_tx: &mpsc::UnboundedSender<Event>,
) {
    let keys: Vec<String> = match mode {
        Mode::Watcher => registry.lock().unwrap_or_else(|e| e.into_inner()).items.clone(),
        _ => match dbus::get(
            conn,
            watcher::NAME,
            watcher::PATH,
            watcher::NAME,
            "RegisteredStatusNotifierItems",
        )
        .await
        {
            Ok(v) => super::value::strs(&v),
            Err(e) => {
                tracing::debug!("tray: the watcher's items: {e}");
                vec![]
            }
        },
    };
    known.retain(|k, _| keys.contains(k));
    for key in &keys {
        if known.contains_key(key) {
            continue;
        }
        let (bus, path) = watcher::split(key);
        let owner = match DBusProxy::new(conn).await {
            Ok(p) => match zbus::names::BusName::try_from(bus) {
                Ok(b) => p
                    .get_name_owner(b)
                    .await
                    .map(|o| o.to_string())
                    .unwrap_or_default(),
                Err(_) => String::new(),
            },
            Err(_) => String::new(),
        };
        if owner.is_empty() {
            // gone already: nobody will say so again
            if mode == Mode::Watcher {
                let mut r = registry.lock().unwrap_or_else(|e| e.into_inner());
                r.items.retain(|i| i != key);
            }
            continue;
        }
        let k = Known::new(conn, key, bus, path, owner, ev_tx);
        known.insert(key.clone(), k);
    }
    io.state.modify(|s| {
        s.items.retain(|i| keys.contains(&i.key));
        s.menus.retain(|k, _| keys.contains(k));
        for key in &keys {
            if !s.items.iter().any(|i| &i.key == key) && known.contains_key(key) {
                s.items.push(Item {
                    key: key.clone(),
                    ..Default::default()
                });
            }
        }
        // Registration order.
        s.items.sort_by_key(|i| keys.iter().position(|k| k == &i.key));
    });
}

/// Read an item whenever it is `stale`. An app that is busy, or has nothing there yet, is asked
/// again after a growing wait; it may never say by itself that it is ready.
async fn read_item(
    conn: Connection,
    (key, bus, path): (String, String, String),
    iface: Arc<OnceLock<&'static str>>,
    stale: Arc<Notify>,
    tx: mpsc::UnboundedSender<Event>,
) {
    loop {
        stale.notified().await;
        let mut wait = AGAIN.0;
        let props = loop {
            match item_props(&conn, &bus, &path, &iface).await {
                Ok(props) => break props,
                Err(e) => tracing::debug!("tray: {key}: {e}; again in {wait:?}"),
            }
            // or at once, when the app itself says that something is new
            let _ = tokio::time::timeout(wait, stale.notified()).await;
            wait = (wait * 2).min(AGAIN.1);
        };
        let mut item = Item {
            key: key.clone(),
            ..Default::default()
        };
        item.merge(&props);
        let _ = tx.send(Event::Item(key.clone(), Box::new(item)));
    }
}

/// An item's properties, and under which name it has them.
async fn item_props(
    conn: &Connection,
    bus: &str,
    path: &str,
    iface: &OnceLock<&'static str>,
) -> zbus::Result<LeanProps> {
    if let Some(iface) = iface.get() {
        return dbus::get_all_lean(conn, bus, path, iface).await;
    }
    let (found, props) = match dbus::get_all_lean(conn, bus, path, KDE).await {
        Ok(props) => (KDE, props),
        // the app said no, rather than nothing
        Err(zbus::Error::MethodError(..)) => (FDO, dbus::get_all_lean(conn, bus, path, FDO).await?),
        Err(e) => return Err(e),
    };
    let _ = iface.set(found);
    Ok(props)
}

fn fetch_menu(conn: &Connection, key: &str, k: &Known, path: &str, ev_tx: &mpsc::UnboundedSender<Event>) {
    let (conn, key, bus, path, tx) = (
        conn.clone(),
        key.to_owned(),
        k.bus.clone(),
        path.to_owned(),
        ev_tx.clone(),
    );
    tokio::spawn(async move {
        let _ = menu::about_to_show(&conn, &bus, &path, 0).await;
        let m = match menu::layout(&conn, &bus, &path).await {
            Ok(m) => Some(m),
            Err(e) => {
                tracing::debug!("tray: {key} menu: {e}");
                None
            }
        };
        let _ = tx.send(Event::Menu(key, m));
    });
}

fn menu_changed(
    io: &Io<Tray>,
    conn: &Connection,
    known: &HashMap<String, Known>,
    m: &zbus::Message,
    ev_tx: &mpsc::UnboundedSender<Event>,
) {
    let header = m.header();
    let (Some(sender), Some(path)) = (header.sender(), header.path()) else {
        return;
    };
    let state = io.state.get();
    for key in state.menus.keys() {
        if let (Some(k), Some(item)) = (known.get(key), state.item(key))
            && k.owner == sender.as_str()
            && item.menu.as_deref() == Some(path.as_str())
        {
            fetch_menu(conn, key, k, path.as_str(), ev_tx);
        }
    }
}

fn command_(
    io: &Io<Tray>,
    conn: &Connection,
    known: &HashMap<String, Known>,
    command: Command,
    ev_tx: &mpsc::UnboundedSender<Event>,
) {
    let menu = |key: &str| Some((known.get(key)?, io.state.get().item(key)?.menu.clone()?));
    match command {
        Command::Activate { key, x, y } => {
            if let Some(k) = known.get(&key) {
                k.call(conn, "Activate", (x, y));
            }
        }
        Command::SecondaryActivate { key, x, y } => {
            if let Some(k) = known.get(&key) {
                k.call(conn, "SecondaryActivate", (x, y));
            }
        }
        Command::ContextMenu { key, x, y } => {
            if let Some(k) = known.get(&key) {
                k.call(conn, "ContextMenu", (x, y));
            }
        }
        Command::Scroll {
            key,
            delta,
            orientation,
        } => {
            let o = match orientation {
                Orientation::Vertical => "vertical",
                Orientation::Horizontal => "horizontal",
            };
            if let Some(k) = known.get(&key) {
                k.call(conn, "Scroll", (delta, o));
            }
        }
        Command::OpenMenu(key) => {
            if let Some((k, path)) = menu(&key) {
                io.state.modify(|s| {
                    s.menus.entry(key.clone()).or_default();
                });
                fetch_menu(conn, &key, k, &path, ev_tx);
            }
        }
        Command::CloseMenu(key) => io.state.modify(|s| {
            s.menus.remove(&key);
        }),
        Command::MenuAboutToShow { key, id } => {
            if let Some((k, path)) = menu(&key) {
                let (conn, bus, tx) = (conn.clone(), k.bus.clone(), ev_tx.clone());
                k.tell(async move {
                    if menu::about_to_show(&conn, &bus, &path, id).await? {
                        let fresh = menu::layout(&conn, &bus, &path).await?;
                        let _ = tx.send(Event::Menu(key, Some(fresh)));
                    }
                    Ok(())
                });
            }
        }
        Command::MenuClick { key, id } => {
            if let Some((k, path)) = menu(&key) {
                let (conn, bus) = (conn.clone(), k.bus.clone());
                k.tell(async move { menu::click(&conn, &bus, &path, id).await });
            }
        }
    }
}

#[cfg(test)]
mod tests;
