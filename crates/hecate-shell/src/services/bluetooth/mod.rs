//! BlueZ on the system bus, replacing Quickshell's `Bluetooth` and
//! `services/BluetoothStatus.qml`: adapters, devices with their batteries, power, discovery,
//! connect/disconnect/pair/forget.
//!
//! The service is also BlueZ's pairing agent ([`agent`]): PIN, passkey and numeric-comparison
//! devices pair through questions in [`State::pairing`], which the shell's pairing dialog
//! draws and answers with [`Command::PairingReply`]. The Ley pages (Settings › bluetooth)
//! add the adapter's name and visibility, renaming, blocking and cancelling a pairing.

pub mod agent;

use std::collections::{BTreeMap, BTreeSet};

use futures::StreamExt;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, Value};

use super::dbus;
use super::hub::{Backoff, Io, Service, Status, bus};
use super::value::{Props, PropsExt};

pub use agent::{Ask, Pairing, Reply};

pub(crate) const DEST: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Adapter {
    pub path: String,
    pub address: String,
    pub name: String,
    pub powered: bool,
    pub discovering: bool,
    pub discoverable: bool,
    pub pairable: bool,
    /// Seconds discoverable stays on (0: until switched off).
    pub discoverable_timeout: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Device {
    pub path: String,
    pub adapter: String,
    pub address: String,
    /// The alias (the user's name for it), else BlueZ's name, else the address.
    pub name: String,
    /// freedesktop icon name (`audio-headset`, `input-gaming`, ...).
    pub icon: String,
    pub paired: bool,
    pub bonded: bool,
    pub trusted: bool,
    pub blocked: bool,
    pub connected: bool,
    /// 0..100 while BlueZ reports one (only while connected).
    pub battery: Option<u8>,
    pub rssi: Option<i16>,
    /// Pairs with a PIN instead of Secure Simple Pairing (old keyboards and headsets).
    pub legacy_pairing: bool,
    /// The profiles it offers (128-bit UUIDs).
    pub uuids: Vec<String>,
    /// A connect, disconnect or pair this service started is running.
    pub busy: bool,
}

/// What a device is, for its icon and its row ("gamepad", "audio").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Keyboard,
    Mouse,
    Gamepad,
    Phone,
    Computer,
    Watch,
    Printer,
    Other,
}

impl Device {
    /// BlueZ can leave `Connected` false after a device reconnects on its own while audio
    /// and battery reporting are live (bluez#2485). `Battery1` only exists while connected,
    /// so it counts too.
    pub fn is_connected(&self) -> bool {
        self.connected || self.battery.is_some()
    }

    /// A name that is only the address (`AA-BB-...`), sorted after real names.
    pub fn name_is_address(&self) -> bool {
        let n = self.name.replace(':', "-");
        n.len() == 17
            && n.split('-').count() == 6
            && n.split('-')
                .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
    }

    /// From BlueZ's icon name.
    pub fn kind(&self) -> Kind {
        match self.icon.as_str() {
            i if i.starts_with("audio-") => Kind::Audio,
            "input-keyboard" => Kind::Keyboard,
            "input-mouse" | "input-tablet" => Kind::Mouse,
            "input-gaming" => Kind::Gamepad,
            "phone" => Kind::Phone,
            "computer" => Kind::Computer,
            "printer" => Kind::Printer,
            i if i.contains("watch") => Kind::Watch,
            _ => Kind::Other,
        }
    }

    fn merge(&mut self, p: &Props) {
        if let Some(v) = p.str("Adapter") {
            self.adapter = v;
        }
        if let Some(v) = p.str("Address") {
            self.address = v;
        }
        let alias = p.str("Alias");
        let name = p.str("Name");
        if let Some(v) = alias.or(name) {
            self.name = v;
        }
        if let Some(v) = p.str("Icon") {
            self.icon = v;
        }
        if let Some(v) = p.bool("Paired") {
            self.paired = v;
        }
        if let Some(v) = p.bool("Bonded") {
            self.bonded = v;
        }
        if let Some(v) = p.bool("Trusted") {
            self.trusted = v;
        }
        if let Some(v) = p.bool("Blocked") {
            self.blocked = v;
        }
        if let Some(v) = p.bool("Connected") {
            self.connected = v;
        }
        if let Some(v) = p.i64("RSSI") {
            self.rssi = Some(v as i16);
        }
        if let Some(v) = p.i64("Percentage") {
            self.battery = Some(v.clamp(0, 100) as u8);
        }
        if let Some(v) = p.bool("LegacyPairing") {
            self.legacy_pairing = v;
        }
        if p.contains_key("UUIDs") {
            self.uuids = p.strs("UUIDs");
        }
    }
}

impl Adapter {
    fn merge(&mut self, p: &Props) {
        if let Some(v) = p.str("Address") {
            self.address = v;
        }
        if let Some(v) = p.str("Alias").or_else(|| p.str("Name")) {
            self.name = v;
        }
        if let Some(v) = p.bool("Powered") {
            self.powered = v;
        }
        if let Some(v) = p.bool("Discovering") {
            self.discovering = v;
        }
        if let Some(v) = p.bool("Discoverable") {
            self.discoverable = v;
        }
        if let Some(v) = p.bool("Pairable") {
            self.pairable = v;
        }
        if let Some(v) = p.i64("DiscoverableTimeout") {
            self.discoverable_timeout = v.max(0) as u32;
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub status: Status,
    pub adapters: Vec<Adapter>,
    pub devices: Vec<Device>,
    /// The last failed command, for a toast: (device or adapter path, BlueZ's message).
    pub error: Option<(String, String)>,
    /// Registered as BlueZ's pairing agent; else why not.
    pub agent: Result<(), String>,
    /// The pairing question the dialog shows.
    pub pairing: Option<Pairing>,
    /// Questions waiting behind it.
    pub pairing_queued: usize,
}

impl Default for State {
    fn default() -> State {
        State {
            status: Status::default(),
            adapters: vec![],
            devices: vec![],
            error: None,
            agent: Err("not registered yet".into()),
            pairing: None,
            pairing_queued: 0,
        }
    }
}

fn sort(list: &mut [&Device]) {
    list.sort_by(|a, b| {
        a.name_is_address()
            .cmp(&b.name_is_address())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

impl State {
    pub fn available(&self) -> bool {
        !self.adapters.is_empty()
    }

    /// The first adapter (Quickshell's `defaultAdapter`).
    pub fn adapter(&self) -> Option<&Adapter> {
        self.adapters.first()
    }

    pub fn enabled(&self) -> bool {
        self.adapter().is_some_and(|a| a.powered)
    }

    pub fn connected(&self) -> Vec<&Device> {
        let mut v: Vec<&Device> = self.devices.iter().filter(|d| d.is_connected()).collect();
        sort(&mut v);
        v
    }

    pub fn paired_not_connected(&self) -> Vec<&Device> {
        let mut v: Vec<&Device> = self
            .devices
            .iter()
            .filter(|d| d.paired && !d.is_connected())
            .collect();
        sort(&mut v);
        v
    }

    pub fn unpaired(&self) -> Vec<&Device> {
        let mut v: Vec<&Device> = self
            .devices
            .iter()
            .filter(|d| !d.paired && !d.is_connected())
            .collect();
        sort(&mut v);
        v
    }

    /// Connected, then paired, then the rest (`friendlyDeviceList`).
    pub fn friendly(&self) -> Vec<&Device> {
        let mut v = self.connected();
        v.extend(self.paired_not_connected());
        v.extend(self.unpaired());
        v
    }

    /// The device whose battery the bar shows (`primaryBatteryDevice`): the first connected
    /// one if it has a battery, else the first connected one that does.
    pub fn primary_battery(&self) -> Option<&Device> {
        let first = self.devices.iter().find(|d| d.is_connected());
        first
            .filter(|d| d.battery.is_some())
            .or_else(|| self.connected().into_iter().find(|d| d.battery.is_some()))
    }

    pub fn device(&self, path: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.path == path)
    }
}

#[derive(Debug, Clone)]
pub enum Command {
    /// The default adapter's power.
    SetPowered(bool),
    TogglePower,
    StartDiscovery,
    StopDiscovery,
    Connect(String),
    Disconnect(String),
    /// Pair, trust, then connect.
    Pair(String),
    SetTrusted(String, bool),
    /// Remove the pairing.
    Forget(String),
    /// Stop a pairing that is running.
    CancelPairing(String),
    /// Answer pairing question `serial` (a click meant for an older question does nothing).
    PairingReply {
        serial: u64,
        reply: Reply,
    },
    /// The default adapter's name.
    SetAdapterName(String),
    /// Visible to other devices; on for [`DISCOVERABLE_SECS`] when switched on.
    SetDiscoverable(bool),
    /// Accept pairings other devices start.
    SetPairable(bool),
    /// The device's alias (empty: back to its own name).
    Rename(String, String),
    /// Refuse every connection from it.
    SetBlocked(String, bool),
}

/// How long "visible to others" stays on (the Ley board's 3 minutes).
pub const DISCOVERABLE_SECS: u32 = 180;

pub struct Bluetooth;

impl Service for Bluetooth {
    const NAME: &'static str = "bluetooth";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = watch(&mut io).await {
                tracing::warn!("bluetooth: {e}");
                io.state.modify(|s| s.status = Status::Unavailable(e.to_string()));
            }
            backoff.wait().await;
        }
    }
}

type Managed = std::collections::HashMap<OwnedObjectPath, BTreeMap<String, Props>>;

#[derive(Default)]
struct Known {
    adapters: BTreeMap<String, Adapter>,
    devices: BTreeMap<String, Device>,
}

impl Known {
    fn add(&mut self, path: &str, ifaces: &BTreeMap<String, Props>) {
        if let Some(p) = ifaces.get(ADAPTER) {
            self.adapters
                .entry(path.to_owned())
                .or_insert_with(|| Adapter {
                    path: path.to_owned(),
                    ..Default::default()
                })
                .merge(p);
        }
        if let Some(p) = ifaces.get(DEVICE) {
            self.devices
                .entry(path.to_owned())
                .or_insert_with(|| Device {
                    path: path.to_owned(),
                    ..Default::default()
                })
                .merge(p);
        }
        if let Some(p) = ifaces.get(BATTERY)
            && let Some(d) = self.devices.get_mut(path)
        {
            d.merge(p);
        }
    }

    fn remove(&mut self, path: &str, ifaces: &[String]) {
        for i in ifaces {
            match i.as_str() {
                ADAPTER => {
                    self.adapters.remove(path);
                }
                DEVICE => {
                    self.devices.remove(path);
                }
                BATTERY => {
                    if let Some(d) = self.devices.get_mut(path) {
                        d.battery = None;
                    }
                }
                _ => {}
            }
        }
    }
}

fn publish(io: &Io<Bluetooth>, k: &Known) {
    io.state.modify(|s| {
        s.status = Status::Ready;
        s.adapters = k.adapters.values().cloned().collect();
        let busy: Vec<String> = s
            .devices
            .iter()
            .filter(|d| d.busy)
            .map(|d| d.path.clone())
            .collect();
        s.devices = k
            .devices
            .values()
            .cloned()
            .map(|mut d| {
                d.busy = busy.contains(&d.path);
                d
            })
            .collect();
    });
}

async fn load(conn: &Connection) -> zbus::Result<Known> {
    let managed: Managed = conn
        .call_method(
            Some(DEST),
            "/",
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .await?
        .body()
        .deserialize()?;
    let mut k = Known::default();
    for (path, ifaces) in &managed {
        k.add(path.as_str(), ifaces);
    }
    Ok(k)
}

async fn watch(io: &mut Io<Bluetooth>) -> zbus::Result<()> {
    let conn = bus::system().await?;
    let mut owner = dbus::owner_changes(&conn, DEST).await?;
    // One stream, so BlueZ's signals are handled in the order it sent them: a device's
    // PropertiesChanged after its InterfacesAdded, never before (where it would be dropped, or
    // overwritten by that signal's older values).
    let mut signals = dbus::all_signals(&conn, DEST, "/").await?;
    let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel::<Ended>();

    // The pairing agent, on a connection of its own (see `agent`).
    let (agent_tx, mut agent_rx) = tokio::sync::mpsc::unbounded_channel();
    let agent_conn = zbus::connection::Builder::system()?
        .serve_at(agent::PATH, agent::Agent::new(agent_tx))?
        .build()
        .await?;
    let mut questions = agent::Questions::default();
    // Devices this shell is pairing with (its own Pair calls).
    let mut ours: BTreeSet<String> = BTreeSet::new();

    let mut known = Known::default();
    if dbus::has_owner(&conn, DEST).await {
        known = load(&conn).await?;
        publish(io, &known);
        register(io, &agent_conn).await;
    } else {
        io.state
            .modify(|s| s.status = Status::Unavailable("bluetoothd is not running".into()));
    }
    loop {
        tokio::select! {
            Some(up) = owner.next() => {
                questions.clear();
                ours.clear();
                if up {
                    known = load(&conn).await?;
                    publish(io, &known);
                    register(io, &agent_conn).await;
                } else {
                    known = Known::default();
                    io.state.modify(|s| *s = State { status: Status::Unavailable("bluetoothd is not running".into()), ..Default::default() });
                }
            }
            Some(m) = signals.next() => {
                let iface = m.header().interface().map(|i| i.to_string()).unwrap_or_default();
                let member = m.header().member().map(|i| i.to_string()).unwrap_or_default();
                match (iface.as_str(), member.as_str()) {
                    ("org.freedesktop.DBus.Properties", "PropertiesChanged") => {
                        let Some(c) = dbus::prop_change(&m) else { continue };
                        let path = c.path.as_str();
                        match c.iface.as_str() {
                            ADAPTER => if let Some(a) = known.adapters.get_mut(path) { a.merge(&c.changed) },
                            DEVICE | BATTERY => if let Some(d) = known.devices.get_mut(path) {
                                d.merge(&c.changed);
                                questions.rename(path, &d.name);
                                // Paired: shown codes and questions about pairing it are done.
                                if c.changed.bool("Paired") == Some(true) {
                                    questions.done(path, tokio::time::Instant::now());
                                }
                            },
                            _ => continue,
                        }
                        publish(io, &known);
                    }
                    ("org.freedesktop.DBus.ObjectManager", "InterfacesAdded") => {
                        if let Ok((path, ifaces)) = m.body().deserialize::<(OwnedObjectPath, BTreeMap<String, Props>)>() {
                            known.add(path.as_str(), &ifaces);
                            publish(io, &known);
                        }
                    }
                    ("org.freedesktop.DBus.ObjectManager", "InterfacesRemoved") => {
                        if let Ok((path, ifaces)) = m.body().deserialize::<(OwnedObjectPath, Vec<String>)>() {
                            known.remove(path.as_str(), &ifaces);
                            publish(io, &known);
                        }
                    }
                    _ => {}
                }
            }
            Some(Ended { path, pairing, result }) = done_rx.recv() => {
                // a Connect that failed meanwhile says nothing about the pairing
                if pairing && ours.remove(&path) {
                    questions.done(&path, tokio::time::Instant::now());
                }
                io.state.modify(|s| {
                    if let Some(d) = s.devices.iter_mut().find(|d| d.path == path) {
                        d.busy = ours.contains(&path);
                    }
                    if let Err(e) = result {
                        s.error = Some((path, e));
                    }
                });
            }
            Some(incoming) = agent_rx.recv() => {
                let now = tokio::time::Instant::now();
                match incoming {
                    agent::Incoming::Ask { device, ask, reply } => {
                        let d = known.devices.get(&device);
                        // not `pairable`: BlueZ has it on by default, so it says nothing about the user
                        let open = known.adapters.values().any(|a| a.discoverable);
                        let cx = agent::Context {
                            name: d.map(|d| d.name.clone()).unwrap_or_else(|| agent::address_of(&device)),
                            icon: d.map(|d| d.icon.clone()).unwrap_or_default(),
                            ours: ours.contains(&device),
                            open,
                        };
                        questions.ask(device, ask, reply, cx, now);
                    }
                    agent::Incoming::Cancel => questions.cancel(now),
                    agent::Incoming::Release => {
                        questions.clear();
                        io.state.modify(|s| s.agent = Err("BlueZ released the agent".into()));
                    }
                }
            }
            () = async {
                match questions.deadline() {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                if let agent::Then::CancelPairing(device) = questions.expire(tokio::time::Instant::now()) {
                    cancel_pairing(&conn, &device).await;
                }
            }
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                match command {
                    Command::PairingReply { serial, reply } => {
                        if let agent::Then::CancelPairing(device) = questions.answer(serial, reply, tokio::time::Instant::now()) {
                            cancel_pairing(&conn, &device).await;
                        }
                    }
                    Command::Pair(ref path) if known.devices.contains_key(path) => {
                        ours.insert(path.clone());
                        command_(io, &conn, command, &done_tx).await;
                    }
                    command => command_(io, &conn, command, &done_tx).await,
                }
            }
        }
        io.state.modify(|s| {
            s.pairing = questions.current().cloned();
            s.pairing_queued = questions.waiting();
        });
    }
}

/// Register the agent with BlueZ; the state says whether it worked.
async fn register(io: &Io<Bluetooth>, agent_conn: &Connection) {
    let r = agent::register(agent_conn).await.map_err(|e| e.to_string());
    match &r {
        Ok(()) => tracing::info!("bluetooth: pairing agent registered"),
        Err(e) => tracing::warn!("bluetooth: pairing agent: {e}"),
    }
    io.state.modify(|s| s.agent = r);
}

async fn cancel_pairing(conn: &Connection, device: &str) {
    if let Err(e) = conn
        .call_method(Some(DEST), device, Some(DEVICE), "CancelPairing", &())
        .await
    {
        tracing::debug!("bluetooth: cancel pairing {device}: {e}");
    }
}

async fn command_(
    io: &Io<Bluetooth>,
    conn: &Connection,
    command: Command,
    done: &tokio::sync::mpsc::UnboundedSender<Ended>,
) {
    let state = io.state.get();
    let adapter = state.adapter().map(|a| a.path.clone());
    let set_error = |path: &str, r: zbus::Result<()>| {
        if let Err(e) = r {
            let msg = e.to_string();
            tracing::debug!("bluetooth: {path}: {msg}");
            io.state.modify(|s| s.error = Some((path.to_owned(), msg)));
        }
    };
    match command {
        Command::SetPowered(_) | Command::TogglePower if adapter.is_none() => {}
        Command::SetPowered(on) => {
            let a = adapter.unwrap_or_default();
            set_error(
                &a,
                dbus::set(conn, DEST, &a, ADAPTER, "Powered", Value::Bool(on)).await,
            );
        }
        Command::TogglePower => {
            let a = adapter.unwrap_or_default();
            let on = !state.enabled();
            set_error(
                &a,
                dbus::set(conn, DEST, &a, ADAPTER, "Powered", Value::Bool(on)).await,
            );
        }
        Command::StartDiscovery | Command::StopDiscovery => {
            if let Some(a) = adapter {
                let method = if matches!(command, Command::StartDiscovery) {
                    "StartDiscovery"
                } else {
                    "StopDiscovery"
                };
                let r = conn
                    .call_method(Some(DEST), a.as_str(), Some(ADAPTER), method, &())
                    .await
                    .map(|_| ());
                set_error(&a, r);
            }
        }
        Command::SetTrusted(path, on) => {
            set_error(
                &path,
                dbus::set(conn, DEST, &path, DEVICE, "Trusted", Value::Bool(on)).await,
            );
        }
        Command::Forget(path) => {
            let adapter = state
                .device(&path)
                .map(|d| d.adapter.clone())
                .filter(|a| !a.is_empty())
                .or(adapter);
            if let (Some(a), Ok(p)) = (adapter, OwnedObjectPath::try_from(path.as_str())) {
                let r = conn
                    .call_method(Some(DEST), a.as_str(), Some(ADAPTER), "RemoveDevice", &(p,))
                    .await
                    .map(|_| ());
                set_error(&path, r);
            }
        }
        Command::CancelPairing(path) => cancel_pairing(conn, &path).await,
        // Answered in the loop.
        Command::PairingReply { .. } => {}
        Command::SetAdapterName(name) => {
            if let Some(a) = adapter {
                set_error(
                    &a,
                    dbus::set(conn, DEST, &a, ADAPTER, "Alias", Value::from(name.trim())).await,
                );
            }
        }
        Command::SetDiscoverable(on) => {
            if let Some(a) = adapter {
                if on {
                    set_error(
                        &a,
                        dbus::set(
                            conn,
                            DEST,
                            &a,
                            ADAPTER,
                            "DiscoverableTimeout",
                            Value::U32(DISCOVERABLE_SECS),
                        )
                        .await,
                    );
                }
                set_error(
                    &a,
                    dbus::set(conn, DEST, &a, ADAPTER, "Discoverable", Value::Bool(on)).await,
                );
            }
        }
        Command::SetPairable(on) => {
            if let Some(a) = adapter {
                set_error(
                    &a,
                    dbus::set(conn, DEST, &a, ADAPTER, "Pairable", Value::Bool(on)).await,
                );
            }
        }
        Command::Rename(path, _) | Command::SetBlocked(path, _) if state.device(&path).is_none() => {}
        Command::Rename(path, name) => {
            set_error(
                &path,
                dbus::set(conn, DEST, &path, DEVICE, "Alias", Value::from(name.trim())).await,
            );
        }
        Command::SetBlocked(path, on) => {
            set_error(
                &path,
                dbus::set(conn, DEST, &path, DEVICE, "Blocked", Value::Bool(on)).await,
            );
        }
        Command::Connect(path) | Command::Disconnect(path) | Command::Pair(path)
            if state.device(&path).is_none() => {}
        Command::Connect(path) => slow(io, conn, path, &["Connect"], done),
        Command::Disconnect(path) => slow(io, conn, path, &["Disconnect"], done),
        Command::Pair(path) => slow(io, conn, path, &["Pair", "Trust", "Connect"], done),
    }
}

/// A slow call that ended.
struct Ended {
    path: String,
    /// It was `Pair`.
    pairing: bool,
    result: Result<(), String>,
}

/// Connect and pair take seconds (or a minute, waiting for the device): run them off the
/// loop, with the device marked busy until they end.
fn slow(
    io: &Io<Bluetooth>,
    conn: &Connection,
    path: String,
    steps: &'static [&'static str],
    done: &tokio::sync::mpsc::UnboundedSender<Ended>,
) {
    io.state.modify(|s| {
        if let Some(d) = s.devices.iter_mut().find(|d| d.path == path) {
            d.busy = true;
        }
        s.error = None;
    });
    let (conn, done) = (conn.clone(), done.clone());
    tokio::spawn(async move {
        let mut result = Ok(());
        for step in steps {
            let r = if *step == "Trust" {
                dbus::set(&conn, DEST, &path, DEVICE, "Trusted", Value::Bool(true)).await
            } else {
                conn.call_method(Some(DEST), path.as_str(), Some(DEVICE), *step, &())
                    .await
                    .map(|_| ())
            };
            if let Err(e) = r {
                result = Err(e.to_string());
                break;
            }
        }
        let pairing = steps.contains(&"Pair");
        let _ = done.send(Ended {
            path,
            pairing,
            result,
        });
    });
}

#[cfg(test)]
mod tests;
