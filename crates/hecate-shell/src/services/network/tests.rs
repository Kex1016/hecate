use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::interface;
use zbus::object_server::{ObjectServer, SignalEmitter};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::model::{Cache, Connectivity, WifiStatus, derive, iface, security};
use super::*;
use crate::services::hub::Handle;
use crate::services::testing;

fn op(p: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(p).unwrap()
}

const DEV: &str = "/org/freedesktop/NetworkManager/Devices/1";
const AP_HOME: &str = "/org/freedesktop/NetworkManager/AccessPoint/1";
const AP_HOME_5G: &str = "/org/freedesktop/NetworkManager/AccessPoint/2";
const AP_CAFE: &str = "/org/freedesktop/NetworkManager/AccessPoint/3";
const AP_LOCKED: &str = "/org/freedesktop/NetworkManager/AccessPoint/4";
const IP4: &str = "/org/freedesktop/NetworkManager/IP4Config/1";
const ACTIVE: &str = "/org/freedesktop/NetworkManager/ActiveConnection/1";
const PROFILE: &str = "/org/freedesktop/NetworkManager/Settings/1";

#[derive(Default)]
struct Log(Mutex<Vec<String>>);

struct Nm {
    wifi: bool,
    connectivity: u32,
    primary: OwnedObjectPath,
    log: Arc<Log>,
}

/// Point the fake device at an AP (or fail it with a reason) and tell the bus.
async fn settle(server: &ObjectServer, ap: Option<&str>, state: u32, reason: u32) {
    let dev = server.interface::<_, Device>(DEV).await.unwrap();
    {
        let mut d = dev.get_mut().await;
        d.state = state;
        d.reason = reason;
    }
    dev.get().await.state_changed(dev.signal_emitter()).await.unwrap();
    dev.get()
        .await
        .state_reason_changed(dev.signal_emitter())
        .await
        .unwrap();
    let w = server.interface::<_, Wireless>(DEV).await.unwrap();
    w.get_mut().await.active = op(ap.unwrap_or("/"));
    w.get()
        .await
        .active_access_point_changed(w.signal_emitter())
        .await
        .unwrap();
}

#[interface(name = "org.freedesktop.NetworkManager")]
impl Nm {
    #[zbus(property)]
    fn devices(&self) -> Vec<OwnedObjectPath> {
        vec![op(DEV)]
    }
    #[zbus(property)]
    fn wireless_enabled(&self) -> bool {
        self.wifi
    }
    #[zbus(property)]
    fn set_wireless_enabled(&mut self, on: bool) {
        self.wifi = on;
    }
    #[zbus(property)]
    fn wireless_hardware_enabled(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn connectivity(&self) -> u32 {
        self.connectivity
    }
    #[zbus(property)]
    fn primary_connection(&self) -> OwnedObjectPath {
        self.primary.clone()
    }
    #[zbus(property)]
    fn active_connections(&self) -> Vec<OwnedObjectPath> {
        vec![op(ACTIVE)]
    }
    async fn activate_connection(
        &self,
        profile: OwnedObjectPath,
        _dev: OwnedObjectPath,
        _ap: OwnedObjectPath,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> OwnedObjectPath {
        self.log.0.lock().unwrap().push(format!("Activate {profile}"));
        settle(server, Some(AP_HOME), 100, 0).await;
        op(ACTIVE)
    }
    fn deactivate_connection(&self, active: OwnedObjectPath) {
        self.log.0.lock().unwrap().push(format!("Deactivate {active}"));
    }
    async fn add_and_activate_connection(
        &self,
        settings: HashMap<String, HashMap<String, OwnedValue>>,
        _dev: OwnedObjectPath,
        ap: OwnedObjectPath,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> (OwnedObjectPath, OwnedObjectPath) {
        let psk = settings
            .get("802-11-wireless-security")
            .and_then(|s| s.get("psk"))
            .and_then(|v| crate::services::value::str(v));
        self.log
            .0
            .lock()
            .unwrap()
            .push(format!("AddAndActivate {ap} {psk:?}"));
        match psk.as_deref() {
            Some("right") | None => settle(server, Some(ap.as_str()), 100, 0).await,
            // A wrong password: NM gives up asking for secrets.
            _ => settle(server, None, 120, 7).await,
        }
        (op(PROFILE), op(ACTIVE))
    }
}

struct Device {
    state: u32,
    reason: u32,
}

#[interface(name = "org.freedesktop.NetworkManager.Device")]
impl Device {
    #[zbus(property)]
    fn interface(&self) -> String {
        "wlan0".into()
    }
    #[zbus(property)]
    fn device_type(&self) -> u32 {
        2
    }
    #[zbus(property)]
    fn state(&self) -> u32 {
        self.state
    }
    #[zbus(property)]
    fn state_reason(&self) -> (u32, u32) {
        (self.state, self.reason)
    }
    #[zbus(property)]
    fn hw_address(&self) -> String {
        "AA:BB:CC:00:11:22".into()
    }
    #[zbus(property)]
    fn ip4_config(&self) -> OwnedObjectPath {
        op(IP4)
    }
    #[zbus(property)]
    fn active_connection(&self) -> OwnedObjectPath {
        op(ACTIVE)
    }
}

struct Wireless {
    aps: Vec<OwnedObjectPath>,
    active: OwnedObjectPath,
    log: Arc<Log>,
}

#[interface(name = "org.freedesktop.NetworkManager.Device.Wireless")]
impl Wireless {
    #[zbus(property)]
    fn access_points(&self) -> Vec<OwnedObjectPath> {
        self.aps.clone()
    }
    #[zbus(property)]
    fn active_access_point(&self) -> OwnedObjectPath {
        self.active.clone()
    }
    fn request_scan(&self, _opts: HashMap<String, OwnedValue>) {
        self.log.0.lock().unwrap().push("RequestScan".into());
    }
}

struct Ap {
    ssid: &'static str,
    strength: u8,
    rsn: u32,
}

#[interface(name = "org.freedesktop.NetworkManager.AccessPoint")]
impl Ap {
    #[zbus(property)]
    fn ssid(&self) -> Vec<u8> {
        self.ssid.as_bytes().to_vec()
    }
    #[zbus(property)]
    fn strength(&self) -> u8 {
        self.strength
    }
    #[zbus(property)]
    fn frequency(&self) -> u32 {
        2412
    }
    #[zbus(property)]
    fn hw_address(&self) -> String {
        format!("00:00:00:00:00:{:02X}", self.strength)
    }
    #[zbus(property)]
    fn flags(&self) -> u32 {
        u32::from(self.rsn != 0)
    }
    #[zbus(property)]
    fn wpa_flags(&self) -> u32 {
        0
    }
    #[zbus(property)]
    fn rsn_flags(&self) -> u32 {
        self.rsn
    }
}

struct Ip4;

#[interface(name = "org.freedesktop.NetworkManager.IP4Config")]
impl Ip4 {
    #[zbus(property)]
    fn address_data(&self) -> Vec<HashMap<String, OwnedValue>> {
        let mut a = HashMap::new();
        a.insert(
            "address".into(),
            OwnedValue::try_from(Value::from("192.168.1.20")).unwrap(),
        );
        a.insert("prefix".into(), OwnedValue::from(24u32));
        vec![a]
    }
    #[zbus(property)]
    fn gateway(&self) -> String {
        "192.168.1.1".into()
    }
}

struct Active;

#[interface(name = "org.freedesktop.NetworkManager.Connection.Active")]
impl Active {
    #[zbus(property)]
    fn uuid(&self) -> String {
        HOME_UUID.into()
    }
    #[zbus(property)]
    fn state(&self) -> u32 {
        2
    }
    #[zbus(property)]
    fn id(&self) -> String {
        "Home".into()
    }
    #[zbus(property)]
    fn devices(&self) -> Vec<OwnedObjectPath> {
        vec![op(DEV)]
    }
}

const HOME_UUID: &str = "0b0a0000-0000-4000-8000-000000000001";

type Nested = HashMap<String, HashMap<String, OwnedValue>>;

fn ovs(v: impl Into<Value<'static>>) -> OwnedValue {
    OwnedValue::try_from(v.into()).unwrap()
}

struct Settings {
    /// Every profile's path, the saved Wi-Fi first.
    paths: Arc<Mutex<Vec<String>>>,
    log: Arc<Log>,
}

#[interface(name = "org.freedesktop.NetworkManager.Settings")]
impl Settings {
    fn list_connections(&self) -> Vec<OwnedObjectPath> {
        self.paths.lock().unwrap().iter().map(|p| op(p)).collect()
    }
    async fn add_connection(
        &self,
        settings: Nested,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(signal_emitter)] e: SignalEmitter<'_>,
    ) -> OwnedObjectPath {
        let c = &settings["connection"];
        let ty = crate::services::value::str(&c["type"]).unwrap();
        let id = crate::services::value::str(&c["id"]).unwrap();
        self.log.0.lock().unwrap().push(format!("Add {ty} {id}"));
        let path = {
            let mut paths = self.paths.lock().unwrap();
            let path = format!("{SETTINGS}/{}", paths.len() + 1);
            paths.push(path.clone());
            path
        };
        // NM keeps secrets apart from the settings it hands out.
        let mut public = settings.clone();
        let secrets = split_secrets(&mut public);
        server
            .at(
                path.as_str(),
                Stored {
                    log: self.log.clone(),
                    settings: Mutex::new(public),
                    secrets: Mutex::new(secrets),
                    paths: self.paths.clone(),
                },
            )
            .await
            .unwrap();
        Settings::new_connection(&e, op(&path)).await.unwrap();
        op(&path)
    }
    #[zbus(signal)]
    async fn new_connection(e: &SignalEmitter<'_>, path: OwnedObjectPath) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn connection_removed(e: &SignalEmitter<'_>, path: OwnedObjectPath) -> zbus::Result<()>;
}

/// Take the secrets out of settings, as NM stores them apart.
fn split_secrets(s: &mut Nested) -> Nested {
    let mut out = Nested::new();
    for (setting, keys) in [
        ("802-11-wireless-security", &["psk", "wep-key0"][..]),
        ("802-1x", &["password", "private-key-password"][..]),
        ("wireguard", &["private-key"][..]),
        ("vpn", &["secrets"][..]),
    ] {
        if let Some(p) = s.get_mut(setting) {
            for k in keys {
                if let Some(v) = p.remove(*k) {
                    out.entry(setting.into()).or_default().insert((*k).into(), v);
                }
            }
        }
    }
    out
}

struct Stored {
    log: Arc<Log>,
    settings: Mutex<Nested>,
    secrets: Mutex<Nested>,
    paths: Arc<Mutex<Vec<String>>>,
}

fn home() -> Nested {
    let mut s = Nested::new();
    s.insert(
        "802-11-wireless".into(),
        HashMap::from([("ssid".into(), ovs(b"Home".to_vec()))]),
    );
    s.insert(
        "802-11-wireless-security".into(),
        HashMap::from([("key-mgmt".into(), ovs("wpa-psk"))]),
    );
    s.insert(
        "connection".into(),
        HashMap::from([
            ("id".into(), ovs("Home")),
            ("uuid".into(), ovs(HOME_UUID)),
            ("type".into(), ovs("802-11-wireless")),
        ]),
    );
    s
}

#[interface(name = "org.freedesktop.NetworkManager.Settings.Connection")]
impl Stored {
    fn get_settings(&self) -> Nested {
        self.settings
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.iter()
                        .map(|(k, v)| (k.clone(), v.try_clone().unwrap()))
                        .collect(),
                )
            })
            .collect()
    }
    fn get_secrets(&self, setting: String) -> zbus::fdo::Result<Nested> {
        let all = self.secrets.lock().unwrap();
        if all.contains_key("deny") {
            return Err(zbus::fdo::Error::AccessDenied("not yours".into()));
        }
        Ok(all
            .get(&setting)
            .map(|p| {
                HashMap::from([(
                    setting.clone(),
                    p.iter()
                        .map(|(k, v)| (k.clone(), v.try_clone().unwrap()))
                        .collect(),
                )])
            })
            .unwrap_or_default())
    }
    async fn update(&self, mut settings: Nested, #[zbus(signal_emitter)] e: SignalEmitter<'_>) {
        let psk = settings
            .get("802-11-wireless-security")
            .and_then(|s| s.get("psk"))
            .and_then(|v| crate::services::value::str(v));
        let eap = settings
            .get("802-1x")
            .and_then(|s| s.get("password"))
            .and_then(|v| crate::services::value::str(v));
        let eap = eap.map(|p| format!(" eap {p}")).unwrap_or_default();
        self.log.0.lock().unwrap().push(format!("Update {psk:?}{eap}"));
        let secrets = split_secrets(&mut settings);
        *self.settings.lock().unwrap() = settings;
        self.secrets.lock().unwrap().extend(secrets);
        Stored::updated(&e).await.unwrap();
    }
    async fn delete(
        &self,
        #[zbus(header)] h: zbus::message::Header<'_>,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] conn: &zbus::Connection,
    ) {
        let path = h.path().unwrap().to_string();
        self.log.0.lock().unwrap().push(format!("Delete {path}"));
        self.paths.lock().unwrap().retain(|p| *p != path);
        let e = SignalEmitter::new(conn, SETTINGS).unwrap();
        Settings::connection_removed(&e, op(&path)).await.unwrap();
        let _ = server.remove::<Stored, _>(path.as_str()).await;
    }
    #[zbus(signal)]
    async fn updated(e: &SignalEmitter<'_>) -> zbus::Result<()>;
}

#[test]
fn security_names() {
    assert_eq!(security(0, 0, 0), "");
    assert_eq!(security(1, 0, 0), "WEP");
    assert_eq!(security(1, 0x100, 0), "WPA1");
    assert_eq!(security(1, 0, 0x100), "WPA2");
    assert_eq!(security(1, 0, 0x400), "WPA3");
    assert_eq!(security(1, 0, 0x200), "802.1X");
}

#[test]
fn one_access_point_per_ssid() {
    let mut c = Cache::default();
    let mut root = Props::new();
    root.insert(
        "Devices".into(),
        OwnedValue::try_from(Value::from(vec![op(DEV)])).unwrap(),
    );
    root.insert("WirelessEnabled".into(), OwnedValue::from(true));
    c.put("/org/freedesktop/NetworkManager", iface::NM, root);
    let mut dev = Props::new();
    dev.insert("DeviceType".into(), OwnedValue::from(2u32));
    dev.insert("State".into(), OwnedValue::from(30u32));
    c.put(DEV, iface::DEVICE, dev);
    let mut w = Props::new();
    w.insert(
        "AccessPoints".into(),
        OwnedValue::try_from(Value::from(vec![op(AP_HOME), op(AP_HOME_5G), op(AP_CAFE)])).unwrap(),
    );
    c.put(DEV, iface::WIRELESS, w);
    for (p, ssid, strength) in [
        (AP_HOME, "Home", 40u8),
        (AP_HOME_5G, "Home", 70),
        (AP_CAFE, "Cafe", 90),
    ] {
        let mut a = Props::new();
        a.insert(
            "Ssid".into(),
            OwnedValue::try_from(Value::from(ssid.as_bytes().to_vec())).unwrap(),
        );
        a.insert("Strength".into(), OwnedValue::from(strength));
        c.put(p, iface::AP, a);
    }
    assert!(c.missing().is_empty());
    let d = derive(&c, &BTreeSet::from(["Home".to_string()]));
    let aps: Vec<(&str, u8, bool)> = d
        .access_points
        .iter()
        .map(|a| (a.ssid.as_str(), a.strength, a.known))
        .collect();
    assert_eq!(aps, vec![("Cafe", 90, false), ("Home", 70, true)]);
    assert_eq!(d.wifi_status, WifiStatus::Disconnected);
}

#[tokio::test(flavor = "multi_thread")]
async fn follows_network_manager() {
    let Some(bus) = testing::bus() else { return };
    let t = Duration::from_secs(5);
    let log = Arc::new(Log::default());
    let conn = testing::client(bus).await;
    let srv = conn.object_server();
    srv.at(
        ROOT,
        Nm {
            wifi: true,
            connectivity: 4,
            primary: op(ACTIVE),
            log: log.clone(),
        },
    )
    .await
    .unwrap();
    srv.at(
        DEV,
        Device {
            state: 100,
            reason: 0,
        },
    )
    .await
    .unwrap();
    srv.at(
        DEV,
        Wireless {
            aps: vec![op(AP_HOME), op(AP_HOME_5G), op(AP_CAFE), op(AP_LOCKED)],
            active: op(AP_HOME),
            log: log.clone(),
        },
    )
    .await
    .unwrap();
    srv.at(
        AP_HOME,
        Ap {
            ssid: "Home",
            strength: 50,
            rsn: 0x100,
        },
    )
    .await
    .unwrap();
    srv.at(
        AP_HOME_5G,
        Ap {
            ssid: "Home",
            strength: 80,
            rsn: 0x100,
        },
    )
    .await
    .unwrap();
    srv.at(
        AP_CAFE,
        Ap {
            ssid: "Cafe",
            strength: 60,
            rsn: 0,
        },
    )
    .await
    .unwrap();
    srv.at(
        AP_LOCKED,
        Ap {
            ssid: "Locked",
            strength: 30,
            rsn: 0x100,
        },
    )
    .await
    .unwrap();
    srv.at(IP4, Ip4).await.unwrap();
    srv.at(ACTIVE, Active).await.unwrap();
    let paths = Arc::new(Mutex::new(vec![PROFILE.to_string()]));
    srv.at(
        SETTINGS,
        Settings {
            paths: paths.clone(),
            log: log.clone(),
        },
    )
    .await
    .unwrap();
    srv.at(
        PROFILE,
        Stored {
            log: log.clone(),
            settings: Mutex::new(home()),
            secrets: Mutex::new(HashMap::from([(
                "802-11-wireless-security".to_string(),
                HashMap::from([("psk".to_string(), ovs("stored-psk"))]),
            )])),
            paths: paths.clone(),
        },
    )
    .await
    .unwrap();
    // A VPN plugin, and an nmcli that imports what it's given.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("nm-openvpn-service.name"),
        "[VPN Connection]\nname=openvpn\nservice=org.freedesktop.NetworkManager.openvpn\n",
    )
    .unwrap();
    let nmcli = dir.path().join("nmcli");
    let nmcli_log = dir.path().join("nmcli.log");
    crate::services::testing::write_script(
        &nmcli,
        &format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\necho \"Connection 'office' (5a1d2c3b-0000-4000-8000-0123456789ab) successfully added.\"\n",
            nmcli_log.display()
        ),
    );
    vpn::set_test_paths(dir.path().to_owned(), nmcli.clone());
    conn.request_name(DEST).await.unwrap();

    let h = Handle::<Network>::get();
    let s = h
        .wait_for(t, |s| s.status.is_ready() && !s.access_points.is_empty())
        .await
        .expect("loaded");
    assert_eq!(s.wifi_status, WifiStatus::Connected);
    assert_eq!(s.connectivity, Connectivity::Full);
    assert_eq!(s.network_name, "Home");
    assert_eq!(
        (s.interface.as_str(), s.ip_address.as_str(), s.gateway.as_str()),
        ("wlan0", "192.168.1.20", "192.168.1.1")
    );
    assert_eq!(s.mac_address, "AA:BB:CC:00:11:22");
    // The active AP wins its SSID over a stronger one of the same name.
    let names: Vec<(&str, bool, bool)> = s
        .access_points
        .iter()
        .map(|a| (a.ssid.as_str(), a.active, a.known))
        .collect();
    assert_eq!(
        names,
        vec![
            ("Home", true, true),
            ("Cafe", false, false),
            ("Locked", false, false)
        ]
    );
    assert_eq!(s.strength, 50);
    assert_eq!(s.access_points[0].security, "WPA2");

    // A strength change arrives as a PropertiesChanged alone.
    let ap = srv.interface::<_, Ap>(AP_HOME).await.unwrap();
    ap.get_mut().await.strength = 55;
    ap.get()
        .await
        .strength_changed(ap.signal_emitter())
        .await
        .unwrap();
    assert!(h.wait_for(t, |s| s.strength == 55).await.is_some());

    // Radio off.
    h.send(Command::ToggleWifi);
    assert!(
        h.wait_for(t, |s| !s.wifi_enabled && s.wifi_status == WifiStatus::Disabled)
            .await
            .is_some()
    );
    h.send(Command::SetWifiEnabled(true));
    assert!(h.wait_for(t, |s| s.wifi_enabled).await.is_some());

    h.send(Command::Rescan);
    assert!(h.wait_for(t, |s| s.scanning).await.is_some());

    // An open network: a new profile, no password.
    h.send(Command::Connect {
        ssid: "Cafe".into(),
        password: None,
    });
    assert!(
        h.wait_for(t, |s| s.connecting.is_none()
            && s.access_points.iter().any(|a| a.ssid == "Cafe" && a.active))
            .await
            .is_some()
    );

    // A secured one with no profile: the password is asked for before anything is tried.
    h.send(Command::Connect {
        ssid: "Locked".into(),
        password: None,
    });
    assert!(
        h.wait_for(t, |s| s.asking_password.as_deref() == Some("Locked"))
            .await
            .is_some()
    );
    // A wrong one: NM fails for lack of secrets, and it is asked again.
    h.send(Command::Connect {
        ssid: "Locked".into(),
        password: Some("wrong".into()),
    });
    assert!(h.wait_for(t, |s| s.asking_password.is_none()).await.is_some());
    assert!(
        h.wait_for(t, |s| s.asking_password.as_deref() == Some("Locked")
            && s.connecting.is_none())
            .await
            .is_some(),
        "asked again after the wrong password"
    );
    h.send(Command::Connect {
        ssid: "Locked".into(),
        password: Some("right".into()),
    });
    assert!(
        h.wait_for(t, |s| s.connecting.is_none()
            && s.access_points.iter().any(|a| a.ssid == "Locked" && a.active))
            .await
            .is_some()
    );

    // A saved one: its profile is activated, and a new password updates it first.
    h.send(Command::ChangePassword {
        ssid: "Home".into(),
        password: "new-password".into(),
    });
    assert!(
        h.wait_for(t, |s| s
            .access_points
            .iter()
            .any(|a| a.ssid == "Home" && a.active))
            .await
            .is_some()
    );

    let calls = log.0.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            "RequestScan".to_string(),
            format!("AddAndActivate {AP_CAFE} None"),
            format!("AddAndActivate {AP_LOCKED} Some(\"wrong\")"),
            format!("AddAndActivate {AP_LOCKED} Some(\"right\")"),
            "Update Some(\"new-password\")".to_string(),
            format!("Activate {PROFILE}"),
        ]
    );

    // ── Ley: saved profiles ──
    log.0.lock().unwrap().clear();
    let s = h
        .wait_for(t, |s| s.profile(HOME_UUID).is_some_and(|p| p.active))
        .await
        .expect("the saved Wi-Fi, active");
    assert_eq!(s.vpn_plugins.len(), 1);
    let mut home = s.profile(HOME_UUID).unwrap().clone();
    assert_eq!(
        home.kind,
        profiles::Kind::Wifi {
            ssid: "Home".into(),
            hidden: false,
            security: profiles::WifiSecurity::Personal
        }
    );

    // An edit keeps the stored password (NM's Update replaces everything): "new-password",
    // which the quick panel's ChangePassword stored above.
    home.ipv4 = profiles::Ip {
        method: profiles::IpMethod::Manual,
        addresses: vec![("192.168.1.50".into(), 24)],
        gateway: "192.168.1.1".into(),
        dns: vec!["1.1.1.1".into()],
        routes: vec![],
    };
    home.metered = profiles::Metered::Yes;
    h.send(Command::SaveProfile {
        profile: Box::new(home.clone()),
        secrets: Box::default(),
        activate: false,
    });
    let s = h
        .wait_for(t, |s| {
            s.profile(HOME_UUID).is_some_and(|p| {
                p.ipv4.method == profiles::IpMethod::Manual && p.metered == profiles::Metered::Yes
            })
        })
        .await
        .unwrap_or_else(|| {
            panic!(
                "saved and read back: {:?} {:?}",
                h.state().error,
                log.0.lock().unwrap()
            )
        });

    assert_eq!(
        s.profile(HOME_UUID).unwrap().ipv4.addresses,
        vec![("192.168.1.50".to_string(), 24)]
    );
    assert_eq!(s.saved.as_deref(), Some(HOME_UUID));

    // "copy the password"
    let (tx, rx) = tokio::sync::oneshot::channel();
    h.send(Command::Secrets {
        uuid: HOME_UUID.into(),
        reply: tx,
    });
    // (the password the quick panel's ChangePassword stored above)
    assert_eq!(rx.await.unwrap().unwrap().psk.as_deref(), Some("new-password"));
    assert!(
        !format!("{:?}", h.state()).contains("new-password"),
        "never in the state"
    );

    // A bad password is refused before NM sees it.
    let mut bad = home.clone();
    bad.uuid.clear();
    bad.id = "Bad".into();
    h.send(Command::SaveProfile {
        profile: Box::new(bad),
        secrets: Box::new(Secrets::with(|s| s.psk = Some("short".into()))),
        activate: false,
    });
    let s = h
        .wait_for(t, |s| s.error.is_some() && !s.saving)
        .await
        .expect("refused");
    assert!(s.error.as_ref().unwrap().contains("8 to 63"));

    // A WireGuard file.
    let conf = dir.path().join("work.conf");
    std::fs::write(
        &conf,
        "[Interface]\nPrivateKey = dwdtCnMYpX08FsFyUbJmRd9ML4frwJkqsXf7pR25LCo=\nAddress = 10.2.0.2/32\n\n[Peer]\nPublicKey = hSDwCYkwp1R0i33ctD73Wg2/Og0mOBr066SpjqqbTmo=\nAllowedIPs = 0.0.0.0/0\nEndpoint = vpn.example:51820\n",
    )
    .unwrap();
    h.send(Command::ImportVpn(conf));
    let s = h
        .wait_for(t, |s| !s.saving && s.vpns().any(|p| p.id == "work"))
        .await
        .expect("imported");
    let work = s.vpns().find(|p| p.id == "work").unwrap().clone();
    assert_eq!(s.saved.as_deref(), Some(work.uuid.as_str()));
    assert_eq!(
        s.wireguard_keys[&work.uuid],
        "hSDwCYkwp1R0i33ctD73Wg2/Og0mOBr066SpjqqbTmo="
    );
    assert_eq!(work.interface, "work");

    // An OpenVPN file goes to nmcli and the plugin.
    let ovpn = dir.path().join("office.ovpn");
    std::fs::write(&ovpn, "client\nremote vpn.example 1194\n").unwrap();
    h.send(Command::ImportVpn(ovpn.clone()));
    let s = h
        .wait_for(t, |s| {
            !s.saving && s.saved.as_deref() == Some("5a1d2c3b-0000-4000-8000-0123456789ab")
        })
        .await
        .expect("imported by nmcli");
    assert!(s.error.is_none(), "{:?}", s.error);
    assert_eq!(
        std::fs::read_to_string(&nmcli_log).unwrap().trim(),
        format!("--terse connection import type openvpn file {}", ovpn.display())
    );

    // A new tunnel gets keys made here.
    h.send(Command::SaveProfile {
        profile: Box::new(Profile {
            id: "home-lab".into(),
            interface: "wg-lab".into(),
            kind: profiles::Kind::WireGuard {
                listen_port: 51820,
                mtu: 0,
                peers: vec![profiles::WgPeer {
                    public_key: "hSDwCYkwp1R0i33ctD73Wg2/Og0mOBr066SpjqqbTmo=".into(),
                    endpoint: "lab.example:51820".into(),
                    allowed_ips: vec!["10.9.0.0/24".into()],
                    keepalive: 25,
                }],
            },
            ipv4: profiles::Ip {
                method: profiles::IpMethod::Manual,
                addresses: vec![("10.9.0.2".into(), 24)],
                ..profiles::Ip::default()
            },
            ..Profile::default()
        }),
        secrets: Box::default(),
        activate: true,
    });
    let s = h
        .wait_for(t, |s| s.vpns().any(|p| p.id == "home-lab"))
        .await
        .expect("made");
    let lab = s.vpns().find(|p| p.id == "home-lab").unwrap().clone();
    let public = s.wireguard_keys[&lab.uuid].clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    h.send(Command::Secrets {
        uuid: lab.uuid.clone(),
        reply: tx,
    });
    let private = rx.await.unwrap().unwrap().wireguard_private_key.clone().unwrap();
    assert_eq!(
        wireguard::public_key(&private).unwrap(),
        public,
        "the key shown is the stored key's"
    );

    // A hidden enterprise network.
    h.send(Command::SaveProfile {
        profile: Box::new(Profile {
            id: "Uni".into(),
            kind: profiles::Kind::Wifi {
                ssid: "Uni".into(),
                hidden: true,
                security: profiles::WifiSecurity::Enterprise(profiles::Eap {
                    identity: "cakes@uni.example".into(),
                    ..profiles::Eap::default()
                }),
            },
            autoconnect: true,
            ..Profile::default()
        }),
        secrets: Box::new(Secrets::with(|s| s.eap_password = Some("hunter2".into()))),
        activate: false,
    });
    assert!(
        h.wait_for(t, |s| s.profiles.iter().any(
            |p| p.id == "Uni" && matches!(&p.kind, profiles::Kind::Wifi { hidden: true, .. })
        ))
        .await
        .is_some()
    );

    // A new password for an enterprise network is its 802.1X password, not a PSK.
    let before = log.0.lock().unwrap().len();
    h.send(Command::ChangePassword {
        ssid: "Uni".into(),
        password: "hunter3".into(),
    });
    for _ in 0..500 {
        if log.0.lock().unwrap().len() > before + 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    {
        let mut calls = log.0.lock().unwrap();
        assert_eq!(calls[before], "Update None eap hunter3");
        calls.truncate(before);
    }

    // Secrets that can't be read back stop the change: an Update without them drops them.
    let uni = h
        .state()
        .profiles
        .iter()
        .find(|p| p.id == "Uni")
        .unwrap()
        .path
        .clone();
    let stored = srv.interface::<_, Stored>(uni.as_str()).await.unwrap();
    let deny = |on: bool| {
        let stored = stored.clone();
        async move {
            let stored = stored.get().await;
            let mut secrets = stored.secrets.lock().unwrap();
            if on {
                secrets.insert("deny".into(), HashMap::new());
            } else {
                secrets.remove("deny");
            }
        }
    };
    deny(true).await;
    let before = log.0.lock().unwrap().len();
    h.send(Command::ChangePassword {
        ssid: "Uni".into(),
        password: "hunter4".into(),
    });
    assert!(
        h.wait_for(t, |s| s.error.as_ref().is_some_and(|e| e.contains("not yours")))
            .await
            .is_some(),
        "said"
    );
    assert_eq!(log.0.lock().unwrap().len(), before, "nothing was written");
    deny(false).await;

    // Down, and forget the imported tunnel.
    h.send(Command::Deactivate(HOME_UUID.into()));
    h.send(Command::Forget(work.uuid.clone()));
    assert!(h.wait_for(t, |s| s.profile(&work.uuid).is_none()).await.is_some());

    let calls = log.0.lock().unwrap().clone();
    let work_path = work.path.clone();
    let lab_path = lab.path.clone();
    assert_eq!(
        calls,
        vec![
            "Update Some(\"new-password\")".to_string(),
            "Add wireguard work".to_string(),
            "Add wireguard home-lab".to_string(),
            format!("Activate {lab_path}"),
            "Add 802-11-wireless Uni".to_string(),
            format!("Deactivate {ACTIVE}"),
            format!("Delete {work_path}"),
        ]
    );
}

#[test]
fn a_new_way_out_makes_the_public_address_stale() {
    let mut s = State {
        connectivity: Connectivity::Full,
        interface: "wlan0".into(),
        profiles: vec![Profile {
            uuid: "tunnel".into(),
            ..Profile::default()
        }],
        ..State::default()
    };
    let before = super::Route::of(&s);
    s.profiles[0].active = true;
    assert_ne!(super::Route::of(&s), before, "a tunnel came up");
    s.profiles[0].active = false;
    s.strength = 40;
    assert_eq!(
        super::Route::of(&s),
        before,
        "a weaker signal is the same way out"
    );
}

#[test]
fn a_vpn_file_is_read_only_when_it_is_a_small_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.conf");
    std::fs::write(&file, "[Interface]\n").unwrap();
    assert_eq!(super::read_vpn_file(&file).unwrap().as_str(), "[Interface]\n");
    std::fs::write(&file, vec![b'a'; (1 << 20) + 1]).unwrap();
    assert!(super::read_vpn_file(&file).is_err(), "too large");
    // a pipe with no writer, and a file that says it is empty and never ends
    let pipe = dir.path().join("pipe.conf");
    let c = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
    // SAFETY: a path that ends in a zero byte.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert!(super::read_vpn_file(&pipe).is_err(), "a pipe");
    assert!(super::read_vpn_file(std::path::Path::new("/dev/zero")).is_err());
}
