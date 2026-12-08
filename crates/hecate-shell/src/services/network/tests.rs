use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::interface;
use zbus::object_server::ObjectServer;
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
    fn id(&self) -> String {
        "Home".into()
    }
    #[zbus(property)]
    fn devices(&self) -> Vec<OwnedObjectPath> {
        vec![op(DEV)]
    }
}

struct Settings;

#[interface(name = "org.freedesktop.NetworkManager.Settings")]
impl Settings {
    fn list_connections(&self) -> Vec<OwnedObjectPath> {
        vec![op(PROFILE)]
    }
}

struct Profile {
    log: Arc<Log>,
}

#[interface(name = "org.freedesktop.NetworkManager.Settings.Connection")]
impl Profile {
    fn get_settings(&self) -> HashMap<String, HashMap<String, OwnedValue>> {
        let mut wifi = HashMap::new();
        wifi.insert(
            "ssid".into(),
            OwnedValue::try_from(Value::from(b"Home".to_vec())).unwrap(),
        );
        let mut conn = HashMap::new();
        conn.insert("id".into(), OwnedValue::try_from(Value::from("Home")).unwrap());
        let mut s = HashMap::new();
        s.insert("802-11-wireless".into(), wifi);
        s.insert("connection".into(), conn);
        s
    }
    fn update(&self, settings: HashMap<String, HashMap<String, OwnedValue>>) {
        let psk = settings
            .get("802-11-wireless-security")
            .and_then(|s| s.get("psk"))
            .and_then(|v| crate::services::value::str(v));
        self.log.0.lock().unwrap().push(format!("Update {psk:?}"));
    }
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
    srv.at(SETTINGS, Settings).await.unwrap();
    srv.at(PROFILE, Profile { log: log.clone() }).await.unwrap();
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
        password: "new".into(),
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
            "Update Some(\"new\")".to_string(),
            format!("Activate {PROFILE}"),
        ]
    );
}
