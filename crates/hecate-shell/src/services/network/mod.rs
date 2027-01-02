//! NetworkManager over D-Bus, replacing `services/Network.qml` (which ran `nmcli` a dozen
//! times per change): wifi on/off, the access points, the connection in use with its
//! addresses, connectivity, connecting with or without a password, and the public IP.
//!
//! NM's objects are kept in a cache of their properties ([`model::Cache`]), filled once and
//! then updated from `PropertiesChanged` alone; objects that a change points at for the first
//! time (a new access point, a new IP config) are fetched then. The state is derived from the
//! cache by a plain function ([`model::derive`]), which is what the tests check.
//!
//! For Ley (Settings › network, plan part 10c) it also lists the saved connections
//! ([`profiles`]) and edits them: addresses, DNS, routes, 802.1X, metered, MAC address,
//! proxy, autoconnect, VPNs that come up with a Wi-Fi; adds hidden and enterprise Wi-Fi;
//! imports WireGuard files ([`wireguard`]) and other VPN plugins' files ([`vpn`]), and makes
//! new WireGuard tunnels. Tailscale is its own service ([`tailscale`]), on tailscaled's
//! LocalAPI. There is no hotspot (decided 2026-12-12).

pub mod model;
pub mod profiles;
mod public_ip;
pub mod tailscale;
pub mod vpn;
pub mod wireguard;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, Value};

pub use model::{AccessPoint, Connectivity, WifiStatus};
use model::{Cache, iface};
pub use profiles::{Profile, Secrets};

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
    /// Saved connections, by name.
    pub profiles: Vec<Profile>,
    /// Installed VPN plugins (OpenVPN when cakeos adds it).
    pub vpn_plugins: Vec<vpn::Plugin>,
    /// WireGuard public keys by profile uuid, for tunnels made or imported here and ones
    /// asked for with [`Command::WireGuardPublicKey`]. Public: fine to show and copy.
    pub wireguard_keys: BTreeMap<String, String>,
    /// A save, import or delete is running.
    pub saving: bool,
    /// The uuid of the profile the last save or import made or changed.
    pub saved: Option<String>,
    /// Something the last import left out, in words for the page.
    pub notice: Option<String>,
}

impl State {
    pub fn profile(&self, uuid: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.uuid == uuid)
    }

    /// WireGuard and VPN plugin profiles (the VPN page's rows).
    pub fn vpns(&self) -> impl Iterator<Item = &Profile> {
        self.profiles.iter().filter(|p| p.kind.is_vpn())
    }
}

#[derive(Debug)]
pub enum Command {
    SetWifiEnabled(bool),
    ToggleWifi,
    Rescan,
    /// Connect to an SSID: its saved profile when there is one, else a new profile (with the
    /// password, for a secured network).
    Connect {
        ssid: String,
        password: Option<haiiro_iced::Typed>,
    },
    /// Take the wifi connection down.
    Disconnect,
    /// Store a new password in the saved profile and connect again.
    ChangePassword {
        ssid: String,
        password: haiiro_iced::Typed,
    },
    /// The password prompt was dismissed.
    CancelPassword,
    /// Save a profile: a new one when its uuid is empty (hidden or enterprise Wi-Fi, a new
    /// WireGuard tunnel, which gets keys made when it has none), else an edit of the saved
    /// one, keeping its stored secrets unless new ones are given. Then bring it up if asked.
    SaveProfile {
        profile: Box<Profile>,
        secrets: Box<Secrets>,
        activate: bool,
    },
    /// Delete a saved profile.
    Forget(String),
    /// Bring a profile up (VPNs, a Wi-Fi in reach, ethernet).
    Activate(String),
    /// Take a profile down.
    Deactivate(String),
    /// Import a VPN file: a WireGuard `.conf`, else through `nmcli` and the plugin.
    ImportVpn(PathBuf),
    /// Work out a WireGuard profile's public key into [`State::wireguard_keys`].
    WireGuardPublicKey(String),
    /// Ask for the public address while it is shown: `true` asks anew, `false` stops.
    WatchPublicIp(bool),
    /// A profile's stored secrets, for "copy the password" and "share as a code". The answer
    /// goes to `reply` only, never into the state.
    Secrets {
        uuid: String,
        reply: tokio::sync::oneshot::Sender<Result<Secrets, String>>,
    },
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

/// The saved profiles, read whole.
async fn load_profiles(conn: &Connection) -> Vec<Profile> {
    let mut out = vec![];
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
        if let Ok(settings) = get_settings(conn, p.as_str()).await {
            out.push(profiles::parse(p.as_str(), &settings));
        }
    }
    out.sort_by_key(|p| p.id.to_lowercase());
    out
}

async fn get_settings(conn: &Connection, path: &str) -> zbus::Result<profiles::Settings> {
    conn.call_method(Some(DEST), path, Some(iface::CONNECTION), "GetSettings", &())
        .await?
        .body()
        .deserialize()
}

/// SSIDs with a saved profile, and the profile paths.
fn saved(profiles: &[Profile]) -> HashMap<String, OwnedObjectPath> {
    profiles
        .iter()
        .filter_map(|p| match &p.kind {
            profiles::Kind::Wifi { ssid, .. } => {
                Some((ssid.clone(), OwnedObjectPath::try_from(p.path.as_str()).ok()?))
            }
            _ => None,
        })
        .collect()
}

fn publish(io: &Io<Network>, cache: &Cache, saved: &HashMap<String, OwnedObjectPath>, list: &[Profile]) {
    let d = model::derive(cache, &saved.keys().cloned().collect::<BTreeSet<String>>());
    let active: BTreeSet<String> = cache
        .active_connections()
        .into_iter()
        .filter(|(_, _, state)| (1..=2).contains(state))
        .map(|(_, uuid, _)| uuid)
        .collect();
    io.state.modify(|s| {
        s.status = Status::Ready;
        s.profiles = list
            .iter()
            .cloned()
            .map(|mut p| {
                p.active = active.contains(&p.uuid);
                p
            })
            .collect();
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
    let mut changes = dbus::properties_changed_from(&conn, DEST, ROOT, DEST).await?;
    let settings_new = dbus::signals_from(&conn, DEST, SETTINGS, iface::SETTINGS, "NewConnection").await?;
    let settings_gone =
        dbus::signals_from(&conn, DEST, SETTINGS, iface::SETTINGS, "ConnectionRemoved").await?;
    let settings_updated = dbus::signals_from(&conn, DEST, SETTINGS, iface::CONNECTION, "Updated").await?;
    let mut settings_changed = futures::stream::select(
        settings_new,
        futures::stream::select(settings_gone, settings_updated),
    );
    let (ip_tx, mut ip_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let mut ip_task: Option<tokio::task::JoinHandle<()>> = None;

    let mut cache = Cache::default();
    let mut known = HashMap::new();
    let mut list: Vec<Profile> = vec![];
    io.state.modify(|s| s.vpn_plugins = vpn::plugins());
    if dbus::has_owner(&conn, DEST).await {
        cache = load(&conn).await?;
        list = load_profiles(&conn).await;
        known = saved(&list);
        publish(io, &cache, &known, &list);
    } else {
        io.state
            .modify(|s| s.status = Status::Unavailable("NetworkManager is not running".into()));
    }
    let mut scan_done: Option<tokio::time::Instant> = None;
    let mut ip_wanted = false;
    let mut route = Route::default();
    loop {
        tokio::select! {
            Some(up) = owner.next() => {
                if up {
                    cache = load(&conn).await?;
                    list = load_profiles(&conn).await;
                    known = saved(&list);
                    publish(io, &cache, &known, &list);
                } else {
                    cache = Cache::default();
                    // The plugins are files and a public key stays right: neither went with NM.
                    io.state.modify(|s| *s = State {
                        status: Status::Unavailable("NetworkManager is not running".into()),
                        vpn_plugins: std::mem::take(&mut s.vpn_plugins),
                        wireguard_keys: std::mem::take(&mut s.wireguard_keys),
                        ..Default::default()
                    });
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
                publish(io, &cache, &known, &list);
            }
            Some(_) = settings_changed.next() => {
                // A save touches several at once.
                tokio::time::sleep(Duration::from_millis(30)).await;
                list = load_profiles(&conn).await;
                known = saved(&list);
                publish(io, &cache, &known, &list);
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
                if let Command::WatchPublicIp(on) = command {
                    ip_wanted = on;
                    // ask anew: forget the answer and the tries already made
                    route = Route::default();
                }
                if matches!(command, Command::Rescan) {
                    scan_done = Some(tokio::time::Instant::now() + Duration::from_secs(4));
                }
                command_(io, &conn, &cache, &known, &list, command).await;
            }
        }
        // The public IP: fetched while it is shown, and again when the way out changes.
        let s = io.state.get();
        let now = Route::of(&s);
        if now != route {
            route = now;
            if let Some(t) = ip_task.take() {
                t.abort();
                let _ = t.await;
            }
            // an answer that was already on its way is about the old route
            while ip_rx.try_recv().is_ok() {}
            if !s.public_ip.is_empty() {
                io.state.modify(|s| s.public_ip.clear());
            }
        }
        let s = io.state.get();
        if ip_wanted && ip_task.is_none() && s.connectivity == Connectivity::Full && s.public_ip.is_empty() {
            let tx = ip_tx.clone();
            ip_task = Some(tokio::spawn(async move {
                // a few tries, further apart each time, then no more until something changes
                for wait in [5, 15, 45, 135, 0] {
                    match public_ip::fetch().await {
                        Ok(ip) => {
                            let _ = tx.send(ip);
                            return;
                        }
                        Err(e) => tracing::debug!("network: public IP: {e}"),
                    }
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                }
            }));
        }
    }
}

/// What the traffic's way out is made of: the public address may differ when any of it does.
#[derive(Debug, Default, PartialEq)]
struct Route {
    online: bool,
    interface: String,
    address: String,
    gateway: String,
    active: Vec<String>,
}

impl Route {
    fn of(s: &State) -> Route {
        Route {
            online: s.connectivity == Connectivity::Full,
            interface: s.interface.clone(),
            address: s.ip_address.clone(),
            gateway: s.gateway.clone(),
            active: s
                .profiles
                .iter()
                .filter(|p| p.active)
                .map(|p| p.uuid.clone())
                .collect(),
        }
    }
}

async fn command_(
    io: &Io<Network>,
    conn: &Connection,
    cache: &Cache,
    known: &HashMap<String, OwnedObjectPath>,
    list: &[Profile],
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
        // handled where the fetch runs
        Command::WatchPublicIp(_) => {}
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
        Command::SaveProfile {
            profile,
            secrets,
            activate,
        } => {
            io.state.modify(|s| {
                s.saving = true;
                s.error = None;
            });
            let wifi = match &profile.kind {
                profiles::Kind::Wifi { ssid, .. } => Some(ssid.clone()),
                _ => None,
            };
            let r = save(io, conn, list, *profile, *secrets).await;
            io.state.modify(|s| s.saving = false);
            match r {
                Ok((path, uuid)) => {
                    io.state.modify(|s| s.saved = Some(uuid));
                    if activate {
                        // so that a wrong password is asked for again, and a failure said
                        if wifi.is_some() {
                            io.state.modify(|s| s.connecting = wifi);
                        }
                        activate_path(io, conn, cache, &path).await;
                    }
                }
                Err(e) => io.state.modify(|s| s.error = Some(e)),
            }
        }
        Command::Forget(uuid) => match list.iter().find(|p| p.uuid == uuid) {
            Some(p) => {
                if let Err(e) = conn
                    .call_method(
                        Some(DEST),
                        p.path.as_str(),
                        Some(iface::CONNECTION),
                        "Delete",
                        &(),
                    )
                    .await
                {
                    fail(e);
                }
            }
            None => io.state.modify(|s| s.error = Some("No such connection".into())),
        },
        Command::Activate(uuid) => match list.iter().find(|p| p.uuid == uuid) {
            Some(p) => {
                let Ok(path) = OwnedObjectPath::try_from(p.path.as_str()) else {
                    return;
                };
                if let profiles::Kind::Wifi { ssid, .. } = &p.kind {
                    let ssid = ssid.clone();
                    io.state.modify(|s| s.connecting = Some(ssid));
                }
                activate_path(io, conn, cache, &path).await;
            }
            None => io.state.modify(|s| s.error = Some("No such connection".into())),
        },
        Command::Deactivate(uuid) => {
            for (active, _, _) in cache
                .active_connections()
                .into_iter()
                .filter(|(_, u, _)| *u == uuid)
            {
                let Ok(active) = OwnedObjectPath::try_from(active) else {
                    continue;
                };
                if let Err(e) = conn
                    .call_method(
                        Some(DEST),
                        ROOT,
                        Some(iface::NM),
                        "DeactivateConnection",
                        &(active,),
                    )
                    .await
                {
                    fail(e);
                }
            }
        }
        Command::ImportVpn(path) => {
            io.state.modify(|s| {
                s.saving = true;
                s.error = None;
                s.notice = None;
            });
            let r = import(io, conn, &path).await;
            io.state.modify(|s| {
                s.saving = false;
                match r {
                    Ok(uuid) => s.saved = Some(uuid),
                    Err(e) => s.error = Some(e),
                }
            });
        }
        Command::WireGuardPublicKey(uuid) => {
            let r = secrets_of(conn, list, &uuid).await.and_then(|s| {
                s.wireguard_private_key
                    .as_deref()
                    .and_then(wireguard::public_key)
                    .ok_or_else(|| "No private key stored".to_string())
            });
            match r {
                Ok(key) => io.state.modify(|s| {
                    s.wireguard_keys.insert(uuid, key);
                }),
                Err(e) => io.state.modify(|s| s.error = Some(e)),
            }
        }
        Command::Secrets { uuid, reply } => {
            let _ = reply.send(secrets_of(conn, list, &uuid).await);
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
                    list,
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

/// Put a new password into a saved profile (the QML shell's `nmcli connection modify`), where
/// its security reads it, and keep the other secrets it stores.
async fn update_psk(conn: &Connection, profile: &OwnedObjectPath, password: &str) -> zbus::Result<()> {
    let mut settings = get_settings(conn, profile.as_str()).await?;
    profiles::set_password(&mut settings, password);
    let stored = stored_secrets(conn, profile.as_str(), &settings).await?;
    profiles::keep_secrets(&mut settings, stored);
    profiles::drop_old_forms(&mut settings);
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

/// Whether an error says the secrets are there and not ours to read. Any other says there are
/// none to keep.
fn refused(e: &zbus::Error) -> bool {
    let zbus::Error::MethodError(name, _, _) = e else {
        return false;
    };
    ["AccessDenied", "PermissionDenied", "NotAuthorized"]
        .iter()
        .any(|end| name.ends_with(end))
}

/// Every secret NM stores for a Wi-Fi profile's settings, as it gives them.
/// An error when NM refuses to say: the caller must not write the profile without them.
async fn stored_secrets(
    conn: &Connection,
    path: &str,
    settings: &profiles::Settings,
) -> zbus::Result<profiles::Settings> {
    let mut out = profiles::Settings::new();
    for setting in profiles::WIFI_SECRETS {
        if !settings.contains_key(setting) {
            continue;
        }
        match conn
            .call_method(
                Some(DEST),
                path,
                Some(iface::CONNECTION),
                "GetSecrets",
                &(setting,),
            )
            .await
            .and_then(|r| r.body().deserialize::<profiles::Settings>())
        {
            Ok(s) => out.extend(s),
            Err(e) if refused(&e) => return Err(e),
            Err(e) => tracing::debug!("network: secrets of {path}: {e}"),
        }
    }
    Ok(out)
}

/// Save a profile (see [`Command::SaveProfile`]): its path and uuid.
async fn save(
    io: &Io<Network>,
    conn: &Connection,
    list: &[Profile],
    mut profile: Profile,
    mut secrets: Secrets,
) -> Result<(OwnedObjectPath, String), String> {
    let existing = list
        .iter()
        .find(|p| !profile.uuid.is_empty() && p.uuid == profile.uuid);
    let Some(old) = existing else {
        // A new one.
        if profile.uuid.is_empty() {
            profile.uuid = profiles::new_uuid();
        }
        let mut public = None;
        if matches!(profile.kind, profiles::Kind::WireGuard { .. }) {
            if secrets.wireguard_private_key.is_none() {
                let (private, p) = wireguard::generate();
                secrets.wireguard_private_key = Some(private);
                public = Some(p);
            } else {
                public = secrets
                    .wireguard_private_key
                    .as_deref()
                    .and_then(wireguard::public_key);
            }
        }
        let settings = profiles::new_settings(&profile, &secrets);
        secrets.wipe();
        let settings = settings?;
        let path: OwnedObjectPath = conn
            .call_method(
                Some(DEST),
                SETTINGS,
                Some(iface::SETTINGS),
                "AddConnection",
                &(settings,),
            )
            .await
            .and_then(|r| r.body().deserialize())
            .map_err(|e| e.to_string())?;
        if let Some(key) = public {
            io.state.modify(|s| {
                s.wireguard_keys.insert(profile.uuid.clone(), key);
            });
        }
        return Ok((path, profile.uuid));
    };
    let path = OwnedObjectPath::try_from(old.path.as_str()).map_err(|e| e.to_string())?;
    if let Some(key) = secrets
        .wireguard_private_key
        .as_deref()
        .and_then(wireguard::public_key)
    {
        io.state.modify(|s| {
            s.wireguard_keys.insert(profile.uuid.clone(), key);
        });
    }
    let mut settings = get_settings(conn, path.as_str())
        .await
        .map_err(|e| e.to_string())?;
    // An Update replaces everything: the stored secrets go back in unless replaced.
    let stored = secrets_at(conn, path.as_str(), &old.kind)
        .await
        .map_err(|e| e.to_string())?;
    let mut merged = secrets.clone().or(&stored);
    let applied = profiles::apply(&mut settings, &profile, &merged);
    // the ones Ley doesn't show (a phase 2 password, a PIN) too
    let rest = stored_secrets(conn, path.as_str(), &settings)
        .await
        .map_err(|e| e.to_string())?;
    profiles::keep_secrets(&mut settings, rest);
    merged.wipe();
    secrets.wipe();
    applied?;
    conn.call_method(
        Some(DEST),
        path.as_str(),
        Some(iface::CONNECTION),
        "Update",
        &(settings,),
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok((path, profile.uuid))
}

/// A profile's stored secrets; empty where NM has none, an error where it refuses to say.
async fn secrets_at(conn: &Connection, path: &str, kind: &profiles::Kind) -> zbus::Result<Secrets> {
    let mut out = Secrets::default();
    for setting in profiles::secret_settings(kind) {
        match conn
            .call_method(
                Some(DEST),
                path,
                Some(iface::CONNECTION),
                "GetSecrets",
                &(*setting,),
            )
            .await
            .and_then(|r| r.body().deserialize::<profiles::Settings>())
        {
            Ok(s) => out = profiles::parse_secrets(&s).or(&out),
            Err(e) if refused(&e) => return Err(e),
            Err(e) => tracing::debug!("network: secrets of {path}: {e}"),
        }
    }
    Ok(out)
}

async fn secrets_of(conn: &Connection, list: &[Profile], uuid: &str) -> Result<Secrets, String> {
    let p = list.iter().find(|p| p.uuid == uuid).ok_or("No such connection")?;
    let mut last = Err("This connection keeps no secrets".to_string());
    for setting in profiles::secret_settings(&p.kind) {
        match conn
            .call_method(
                Some(DEST),
                p.path.as_str(),
                Some(iface::CONNECTION),
                "GetSecrets",
                &(*setting,),
            )
            .await
            .and_then(|r| r.body().deserialize::<profiles::Settings>())
        {
            Ok(s) => return Ok(profiles::parse_secrets(&s)),
            Err(e) => last = Err(e.to_string()),
        }
    }
    last
}

async fn activate_path(io: &Io<Network>, conn: &Connection, cache: &Cache, path: &OwnedObjectPath) {
    let root = OwnedObjectPath::try_from("/").expect("root path");
    // A Wi-Fi profile on the Wi-Fi device; NM picks the device for the rest.
    let wifi = io
        .state
        .get()
        .profiles
        .iter()
        .any(|p| p.path == path.as_str() && matches!(p.kind, profiles::Kind::Wifi { .. }));
    let dev = if wifi {
        cache.wifi_device().unwrap_or(root.clone())
    } else {
        root.clone()
    };
    if let Err(e) = conn
        .call_method(
            Some(DEST),
            ROOT,
            Some(iface::NM),
            "ActivateConnection",
            &(path, &dev, &root),
        )
        .await
    {
        tracing::debug!("network: activate {path}: {e}");
        io.state.modify(|s| {
            s.connecting = None;
            s.error = Some(e.to_string());
        });
    }
}

/// A VPN config's text: a few KiB (an .ovpn with inline certificates tens); refuse anything
/// huge. One descriptor is looked at and read, opened without waiting on a pipe's writer.
fn read_vpn_file(path: &std::path::Path) -> Result<zeroize::Zeroizing<String>, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    const LIMIT: u64 = 1 << 20;
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    let refused = || format!("{} is not a VPN file", path.display());
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(fail)?;
    if !file.metadata().map_err(fail)?.is_file() {
        return Err(refused());
    }
    let mut text = zeroize::Zeroizing::new(String::new());
    file.take(LIMIT + 1).read_to_string(&mut text).map_err(fail)?;
    if text.len() as u64 > LIMIT {
        return Err(refused());
    }
    Ok(text)
}

/// Import a VPN file; the new profile's uuid.
async fn import(io: &Io<Network>, conn: &Connection, path: &std::path::Path) -> Result<String, String> {
    let file = path.to_owned();
    let text = tokio::task::spawn_blocking(move || read_vpn_file(&file))
        .await
        .map_err(|e| e.to_string())??;
    let kind = vpn::guess_kind(path, &text);
    if kind != "wireguard" {
        return tokio::time::timeout(Duration::from_secs(30), vpn::nmcli_import(&kind, path))
            .await
            .map_err(|_| "nmcli took too long".to_string())?;
    }
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "wireguard".into());
    let imported = wireguard::parse_conf(&name, &text)?;
    let mut profile = imported.profile;
    profile.uuid = profiles::new_uuid();
    let settings = profiles::new_settings(&profile, &imported.secrets)?;
    conn.call_method(
        Some(DEST),
        SETTINGS,
        Some(iface::SETTINGS),
        "AddConnection",
        &(settings,),
    )
    .await
    .map_err(|e| e.to_string())?;
    io.state.modify(|s| {
        s.wireguard_keys
            .insert(profile.uuid.clone(), imported.public_key.clone());
        if !imported.ignored.is_empty() {
            s.notice = Some(format!(
                "imported {}, without: {}",
                profile.id,
                imported.ignored.join(", ")
            ));
        }
    });
    Ok(profile.uuid)
}

#[cfg(test)]
mod tests;
