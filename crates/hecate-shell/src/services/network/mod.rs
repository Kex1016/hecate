//! NetworkManager over D-Bus, replacing `services/Network.qml` (which ran `nmcli` a dozen
//! times per change): wifi on/off, the access points, the connection in use with its
//! addresses, connectivity, connecting with or without a password, and the public IP.
//!
//! NM's objects are kept in a cache of their properties ([`model::Cache`]), filled once and
//! then updated from `PropertiesChanged` alone; objects that a change points at for the first
//! time (a new access point, a new IP config) are fetched then. The state is derived from the
//! cache by a plain function ([`model::derive`]), which is what the tests check.

pub mod model;
mod public_ip;

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use futures::StreamExt;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, Value};

pub use model::{AccessPoint, Connectivity, WifiStatus};
use model::{Cache, iface};

use super::dbus;
use super::hub::{Backoff, Io, Service, Status, bus};
use super::value::Props;

const DEST: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const SETTINGS: &str = "/org/freedesktop/NetworkManager/Settings";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub wifi_enabled: bool,
    /// The radio switch / rfkill.
    pub wifi_hardware_enabled: bool,
    pub wifi_status: WifiStatus,
    /// An ethernet device is connected.
    pub ethernet: bool,
    pub connectivity: Connectivity,
    /// The primary connection's name.
    pub network_name: String,
    /// The access point in use, 0..100.
    pub strength: u8,
    pub interface: String,
    pub ip_address: String,
    pub gateway: String,
    pub mac_address: String,
    /// Fetched while connectivity is full; empty until then.
    pub public_ip: String,
    /// One per SSID: the active one, else the strongest. Active first, then by strength.
    pub access_points: Vec<AccessPoint>,
    pub scanning: bool,
    /// The SSID a connect is running for.
    pub connecting: Option<String>,
    /// The SSID that needs a password (a secured network with no saved secret, or a wrong one).
    pub asking_password: Option<String>,
    /// The last failure, for a toast.
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Command {
    SetWifiEnabled(bool),
    ToggleWifi,
    Rescan,
    /// Connect to an SSID: its saved profile when there is one, else a new profile (with the
    /// password, for a secured network).
    Connect {
        ssid: String,
        password: Option<String>,
    },
    /// Take the wifi connection down.
    Disconnect,
    /// Store a new password in the saved profile and connect again.
    ChangePassword {
        ssid: String,
        password: String,
    },
    /// The password prompt was dismissed.
    CancelPassword,
}

pub struct Network;

impl Service for Network {
    const NAME: &'static str = "network";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = watch(&mut io).await {
                tracing::warn!("network: {e}");
                io.state.modify(|s| s.status = Status::Unavailable(e.to_string()));
            }
            backoff.wait().await;
        }
    }
}

/// Fetch every object the cache points at that it doesn't have yet.
async fn fill(conn: &Connection, cache: &mut Cache) {
    for _ in 0..4 {
        let missing = cache.missing();
        if missing.is_empty() {
            return;
        }
        for (path, ifc) in missing {
            match dbus::get_all(conn, DEST, &path, ifc).await {
                Ok(p) => cache.put(&path, ifc, p),
                Err(e) => {
                    tracing::debug!("network: {path} {ifc}: {e}");
                    // Remember it as empty so it isn't asked again until it changes.
                    cache.put(&path, ifc, Props::new());
                }
            }
            // Devices are both a Device and maybe a Wireless.
            if ifc == iface::DEVICE
                && let Ok(p) = dbus::get_all(conn, DEST, &path, iface::WIRELESS).await
            {
                cache.put(&path, iface::WIRELESS, p);
            }
        }
    }
}

/// SSIDs with a saved profile, and the profile paths.
async fn saved(conn: &Connection) -> HashMap<String, OwnedObjectPath> {
    let mut out = HashMap::new();
    let Ok(reply) = conn
        .call_method(
            Some(DEST),
            SETTINGS,
            Some(iface::SETTINGS),
            "ListConnections",
            &(),
        )
        .await
    else {
        return out;
    };
    let Ok(paths) = reply.body().deserialize::<Vec<OwnedObjectPath>>() else {
        return out;
    };
    for p in paths {
        let Ok(r) = conn
            .call_method(
                Some(DEST),
                p.as_str(),
                Some(iface::CONNECTION),
                "GetSettings",
                &(),
            )
            .await
        else {
            continue;
        };
        let Ok(settings) = r.body().deserialize::<HashMap<String, Props>>() else {
            continue;
        };
        if let Some(ssid) = settings
            .get("802-11-wireless")
            .and_then(|w| w.get("ssid"))
            .map(|v| model::ssid(v))
        {
            out.insert(ssid, p);
        }
    }
    out
}

fn publish(io: &Io<Network>, cache: &Cache, saved: &HashMap<String, OwnedObjectPath>) {
    let d = model::derive(cache, &saved.keys().cloned().collect::<BTreeSet<String>>());
    io.state.modify(|s| {
        s.status = Status::Ready;
        s.wifi_enabled = d.wifi_enabled;
        s.wifi_hardware_enabled = d.wifi_hardware_enabled;
        s.wifi_status = d.wifi_status;
        s.ethernet = d.ethernet;
        s.connectivity = d.connectivity;
        s.network_name = d.network_name;
        s.strength = d.strength;
        s.interface = d.interface;
        s.ip_address = d.ip_address;
        s.gateway = d.gateway;
        s.mac_address = d.mac_address;
        s.access_points = d.access_points;
        if d.connectivity != Connectivity::Full {
            s.public_ip.clear();
        }
        // A connect ends when its device settles.
        if let Some(ssid) = s.connecting.clone() {
            match d.wifi_outcome {
                Some(model::Outcome::Connected(ref now)) if *now == ssid => s.connecting = None,
                Some(model::Outcome::NoSecrets) => {
                    s.connecting = None;
                    s.asking_password = Some(ssid);
                }
                Some(model::Outcome::Failed) => {
                    s.connecting = None;
                    s.error = Some(format!("Could not connect to {ssid}"));
                }
                _ => {}
            }
        }
    });
}

async fn load(conn: &Connection) -> zbus::Result<Cache> {
    let mut cache = Cache::default();
    let root = dbus::get_all(conn, DEST, ROOT, iface::NM).await?;
    cache.put(ROOT, iface::NM, root);
    fill(conn, &mut cache).await;
    Ok(cache)
}

async fn watch(io: &mut Io<Network>) -> zbus::Result<()> {
    let conn = bus::system().await?;
    let mut owner = dbus::owner_changes(&conn, DEST).await?;
    let mut changes = dbus::properties_changed(&conn, ROOT).await?;
    let mut settings_new = dbus::signals(&conn, SETTINGS, iface::SETTINGS, "NewConnection").await?;
    let mut settings_gone = dbus::signals(&conn, SETTINGS, iface::SETTINGS, "ConnectionRemoved").await?;
    let (ip_tx, mut ip_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let mut ip_task: Option<tokio::task::JoinHandle<()>> = None;

    let mut cache = Cache::default();
    let mut known = HashMap::new();
    if dbus::has_owner(&conn, DEST).await {
        cache = load(&conn).await?;
        known = saved(&conn).await;
        publish(io, &cache, &known);
    } else {
        io.state
            .modify(|s| s.status = Status::Unavailable("NetworkManager is not running".into()));
    }
    let mut scan_done: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            Some(up) = owner.next() => {
                if up {
                    cache = load(&conn).await?;
                    known = saved(&conn).await;
                    publish(io, &cache, &known);
                } else {
                    cache = Cache::default();
                    io.state.modify(|s| *s = State { status: Status::Unavailable("NetworkManager is not running".into()), ..Default::default() });
                }
            }
            Some(c) = changes.next() => {
                cache.merge(c.path.as_str(), &c.iface, &c.changed);
                // Coalesce a burst (a scan updates every access point at once).
                while let Ok(Some(c)) = tokio::time::timeout(Duration::from_millis(30), changes.next()).await {
                    cache.merge(c.path.as_str(), &c.iface, &c.changed);
                }
                fill(&conn, &mut cache).await;
                cache.prune();
                publish(io, &cache, &known);
            }
            Some(_) = settings_new.next() => {
                known = saved(&conn).await;
                publish(io, &cache, &known);
            }
            Some(_) = settings_gone.next() => {
                known = saved(&conn).await;
                publish(io, &cache, &known);
            }
            () = async {
                match scan_done {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                scan_done = None;
                io.state.modify(|s| s.scanning = false);
            }
            Some(ip) = ip_rx.recv() => io.state.modify(|s| s.public_ip = ip),
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                if matches!(command, Command::Rescan) {
                    scan_done = Some(tokio::time::Instant::now() + Duration::from_secs(4));
                }
                command_(io, &conn, &cache, &known, command).await;
            }
        }
        // The public IP: fetched when connectivity becomes full or the connection changes.
        let s = io.state.get();
        let want = s.connectivity == Connectivity::Full && s.public_ip.is_empty();
        if want && ip_task.as_ref().is_none_or(|t| t.is_finished()) {
            let tx = ip_tx.clone();
            ip_task = Some(tokio::spawn(async move {
                loop {
                    match public_ip::fetch().await {
                        Ok(ip) => {
                            let _ = tx.send(ip);
                            return;
                        }
                        Err(e) => tracing::debug!("network: public IP: {e}"),
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            }));
        } else if !want
            && s.connectivity != Connectivity::Full
            && let Some(t) = ip_task.take()
        {
            t.abort();
        }
    }
}

async fn command_(
    io: &Io<Network>,
    conn: &Connection,
    cache: &Cache,
    known: &HashMap<String, OwnedObjectPath>,
    command: Command,
) {
    let fail = |e: zbus::Error| {
        tracing::debug!("network: {e}");
        io.state.modify(|s| s.error = Some(e.to_string()));
    };
    let wifi_dev = cache.wifi_device();
    match command {
        Command::SetWifiEnabled(on) => {
            if let Err(e) = dbus::set(conn, DEST, ROOT, iface::NM, "WirelessEnabled", Value::Bool(on)).await {
                fail(e);
            }
        }
        Command::ToggleWifi => {
            let on = !io.state.get().wifi_enabled;
            if let Err(e) = dbus::set(conn, DEST, ROOT, iface::NM, "WirelessEnabled", Value::Bool(on)).await {
                fail(e);
            }
        }
        Command::Rescan => {
            io.state.modify(|s| s.scanning = true);
            if let Some(dev) = wifi_dev {
                let opts: HashMap<&str, Value<'_>> = HashMap::new();
                if let Err(e) = conn
                    .call_method(
                        Some(DEST),
                        dev.as_str(),
                        Some(iface::WIRELESS),
                        "RequestScan",
                        &(opts,),
                    )
                    .await
                {
                    // NM refuses scans more often than every few seconds; not worth a toast.
                    tracing::debug!("network: scan: {e}");
                }
            }
        }
        Command::Disconnect => {
            if let Some(dev) = wifi_dev
                && let Err(e) = conn
                    .call_method(Some(DEST), dev.as_str(), Some(iface::DEVICE), "Disconnect", &())
                    .await
            {
                fail(e);
            }
        }
        Command::CancelPassword => io.state.modify(|s| s.asking_password = None),
        Command::Connect { ssid, password } => {
            let Some(dev) = wifi_dev else {
                io.state.modify(|s| s.error = Some("No wifi device".into()));
                return;
            };
            let ap = io
                .state
                .get()
                .access_points
                .iter()
                .find(|a| a.ssid == ssid)
                .cloned();
            let secured = ap.as_ref().is_some_and(|a| !a.security.is_empty());
            io.state.modify(|s| {
                s.asking_password = None;
                s.error = None;
            });
            let root = OwnedObjectPath::try_from("/").expect("root path");
            let result = match (known.get(&ssid), password) {
                (Some(profile), None) => conn
                    .call_method(
                        Some(DEST),
                        ROOT,
                        Some(iface::NM),
                        "ActivateConnection",
                        &(profile, &dev, &root),
                    )
                    .await
                    .map(|_| ()),
                (Some(profile), Some(pw)) => match update_psk(conn, profile, &pw).await {
                    Ok(()) => conn
                        .call_method(
                            Some(DEST),
                            ROOT,
                            Some(iface::NM),
                            "ActivateConnection",
                            &(profile, &dev, &root),
                        )
                        .await
                        .map(|_| ()),
                    Err(e) => Err(e),
                },
                (None, None) if secured => {
                    // No agent to ask NM's question: ask before trying.
                    io.state.modify(|s| s.asking_password = Some(ssid.clone()));
                    return;
                }
                (None, pw) => {
                    let settings = new_profile(&ssid, pw.as_deref());
                    let ap_path = ap
                        .map(|a| OwnedObjectPath::try_from(a.path.as_str()).unwrap_or(root.clone()))
                        .unwrap_or(root.clone());
                    conn.call_method(
                        Some(DEST),
                        ROOT,
                        Some(iface::NM),
                        "AddAndActivateConnection",
                        &(settings, &dev, &ap_path),
                    )
                    .await
                    .map(|_| ())
                }
            };
            match result {
                Ok(()) => io.state.modify(|s| s.connecting = Some(ssid)),
                Err(e) => fail(e),
            }
        }
        Command::ChangePassword { ssid, password } => match known.get(&ssid) {
            Some(profile) => {
                if let Err(e) = update_psk(conn, profile, &password).await {
                    fail(e);
                    return;
                }
                if let Some(dev) = wifi_dev {
                    let root = OwnedObjectPath::try_from("/").expect("root path");
                    match conn
                        .call_method(
                            Some(DEST),
                            ROOT,
                            Some(iface::NM),
                            "ActivateConnection",
                            &(profile, &dev, &root),
                        )
                        .await
                    {
                        Ok(_) => io.state.modify(|s| {
                            s.connecting = Some(ssid);
                            s.asking_password = None;
                        }),
                        Err(e) => fail(e),
                    }
                }
            }
            None => {
                Box::pin(command_(
                    io,
                    conn,
                    cache,
                    known,
                    Command::Connect {
                        ssid,
                        password: Some(password),
                    },
                ))
                .await
            }
        },
    }
}

type Settings<'a> = HashMap<&'a str, HashMap<&'a str, Value<'a>>>;

/// A new wifi profile; WPA-PSK when there's a password.
fn new_profile<'a>(ssid: &'a str, password: Option<&'a str>) -> Settings<'a> {
    let mut s: Settings<'a> = HashMap::new();
    let mut wifi = HashMap::new();
    wifi.insert("ssid", Value::from(ssid.as_bytes().to_vec()));
    s.insert("802-11-wireless", wifi);
    if let Some(pw) = password {
        let mut sec = HashMap::new();
        sec.insert("key-mgmt", Value::from("wpa-psk"));
        sec.insert("psk", Value::from(pw));
        s.insert("802-11-wireless-security", sec);
    }
    s
}

/// Put a new PSK into a saved profile (the QML shell's `nmcli connection modify ... psk`).
async fn update_psk(conn: &Connection, profile: &OwnedObjectPath, password: &str) -> zbus::Result<()> {
    let r = conn
        .call_method(
            Some(DEST),
            profile.as_str(),
            Some(iface::CONNECTION),
            "GetSettings",
            &(),
        )
        .await?;
    let mut settings: HashMap<String, HashMap<String, zbus::zvariant::OwnedValue>> =
        r.body().deserialize()?;
    let sec = settings.entry("802-11-wireless-security".into()).or_default();
    sec.entry("key-mgmt".into())
        .or_insert_with(|| zbus::zvariant::OwnedValue::try_from(Value::from("wpa-psk")).expect("str value"));
    sec.insert(
        "psk".into(),
        zbus::zvariant::OwnedValue::try_from(Value::from(password)).expect("str value"),
    );
    // IPv6 addresses come back in a deprecated form NM refuses on Update; drop them.
    if let Some(ip6) = settings.get_mut("ipv6") {
        ip6.remove("addresses");
        ip6.remove("routes");
    }
    if let Some(ip4) = settings.get_mut("ipv4") {
        ip4.remove("addresses");
        ip4.remove("routes");
    }
    conn.call_method(
        Some(DEST),
        profile.as_str(),
        Some(iface::CONNECTION),
        "Update",
        &(settings,),
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests;
