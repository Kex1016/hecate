//! NetworkManager's objects as a property cache, and the shell's view derived from it.

use std::collections::{BTreeSet, HashMap};

use zbus::zvariant::Value;

use crate::services::value::{self, Props, PropsExt};

pub mod iface {
    pub const NM: &str = "org.freedesktop.NetworkManager";
    pub const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
    pub const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
    pub const AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
    pub const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
    pub const IP4: &str = "org.freedesktop.NetworkManager.IP4Config";
    pub const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
    pub const CONNECTION: &str = "org.freedesktop.NetworkManager.Settings.Connection";

    /// The interfaces the cache keeps (by their static names).
    pub const ALL: [&str; 6] = [NM, DEVICE, WIRELESS, AP, ACTIVE, IP4];
}

const ROOT: &str = "/org/freedesktop/NetworkManager";

const DEVICE_ETHERNET: i64 = 1;
const DEVICE_WIFI: i64 = 2;
const STATE_UNAVAILABLE: i64 = 20;
const STATE_DISCONNECTED: i64 = 30;
const STATE_ACTIVATED: i64 = 100;
const STATE_FAILED: i64 = 120;
const REASON_NO_SECRETS: i64 = 7;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Connectivity {
    #[default]
    Unknown,
    None,
    Portal,
    Limited,
    Full,
}

impl Connectivity {
    fn from(n: i64) -> Connectivity {
        match n {
            1 => Connectivity::None,
            2 => Connectivity::Portal,
            3 => Connectivity::Limited,
            4 => Connectivity::Full,
            _ => Connectivity::Unknown,
        }
    }
}

/// `Network.qml`'s `wifiStatus`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WifiStatus {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    /// Connected, but NM's connectivity check says limited (or a captive portal).
    Limited,
    /// The radio is off or there is no wifi device.
    Disabled,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccessPoint {
    pub path: String,
    pub ssid: String,
    pub bssid: String,
    /// 0..100.
    pub strength: u8,
    /// MHz.
    pub frequency: u32,
    /// `WPA3`, `WPA2`, `WPA1`, `802.1X`, `WEP`, or empty for an open network.
    pub security: String,
    pub active: bool,
    /// Has a saved profile.
    pub known: bool,
}

/// How a connect ended, read off the wifi device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Connected(String),
    NoSecrets,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Derived {
    pub wifi_enabled: bool,
    pub wifi_hardware_enabled: bool,
    pub wifi_status: WifiStatus,
    pub ethernet: bool,
    pub connectivity: Connectivity,
    pub network_name: String,
    pub strength: u8,
    pub interface: String,
    pub ip_address: String,
    pub gateway: String,
    pub mac_address: String,
    pub access_points: Vec<AccessPoint>,
    pub wifi_outcome: Option<Outcome>,
}

/// `ay` SSID bytes as text (lossy).
pub fn ssid(v: &Value<'_>) -> String {
    let v = match v {
        Value::Value(b) => &**b,
        v => v,
    };
    match v {
        Value::Array(a) => {
            let bytes: Vec<u8> = a
                .iter()
                .filter_map(|b| match b {
                    Value::U8(b) => Some(*b),
                    _ => None,
                })
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        v => value::str(v).unwrap_or_default(),
    }
}

/// Security from the AP's flags, the way nmcli names it.
pub fn security(flags: i64, wpa: i64, rsn: i64) -> String {
    const KEY_MGMT_802_1X: i64 = 0x200;
    const KEY_MGMT_SAE: i64 = 0x400;
    const KEY_MGMT_EAP_SUITE_B: i64 = 0x2000;
    if rsn & KEY_MGMT_SAE != 0 {
        "WPA3".into()
    } else if (rsn | wpa) & (KEY_MGMT_802_1X | KEY_MGMT_EAP_SUITE_B) != 0 {
        "802.1X".into()
    } else if rsn != 0 {
        "WPA2".into()
    } else if wpa != 0 {
        "WPA1".into()
    } else if flags & 1 != 0 {
        "WEP".into()
    } else {
        String::new()
    }
}

/// Every NM object the shell reads, by path then interface.
#[derive(Debug, Clone, Default)]
pub struct Cache {
    objs: HashMap<String, HashMap<&'static str, Props>>,
}

fn static_iface(name: &str) -> Option<&'static str> {
    iface::ALL.iter().copied().find(|i| *i == name)
}

impl Cache {
    pub fn put(&mut self, path: &str, ifc: &str, props: Props) {
        if let Some(ifc) = static_iface(ifc) {
            self.objs.entry(path.to_owned()).or_default().insert(ifc, props);
        }
    }

    /// A `PropertiesChanged`: merged into what is there (unknown objects wait for
    /// [`Self::missing`]).
    pub fn merge(&mut self, path: &str, ifc: &str, changed: &Props) {
        let Some(ifc) = static_iface(ifc) else { return };
        if let Some(props) = self.objs.get_mut(path).and_then(|o| o.get_mut(ifc)) {
            for (k, v) in changed {
                if let Ok(v) = v.try_clone() {
                    props.insert(k.clone(), v);
                }
            }
        }
    }

    pub fn props(&self, path: &str, ifc: &str) -> Option<&Props> {
        self.objs.get(path)?.get(ifc)
    }

    fn path(&self, path: &str, ifc: &str, key: &str) -> Option<String> {
        self.props(path, ifc)?
            .str(key)
            .filter(|p| !p.is_empty() && p != "/")
    }

    fn paths(&self, path: &str, ifc: &str, key: &str) -> Vec<String> {
        self.props(path, ifc)
            .map(|p| p.strs(key))
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p != "/")
            .collect()
    }

    /// Everything reachable from the root, as (path, interface).
    fn referenced(&self) -> BTreeSet<(String, &'static str)> {
        let mut out = BTreeSet::new();
        out.insert((ROOT.to_owned(), iface::NM));
        for d in self.paths(ROOT, iface::NM, "Devices") {
            if let Some(ip) = self.path(&d, iface::DEVICE, "Ip4Config") {
                out.insert((ip, iface::IP4));
            }
            if let Some(a) = self.path(&d, iface::DEVICE, "ActiveConnection") {
                out.insert((a, iface::ACTIVE));
            }
            for ap in self.paths(&d, iface::WIRELESS, "AccessPoints") {
                out.insert((ap, iface::AP));
            }
            if let Some(ap) = self.path(&d, iface::WIRELESS, "ActiveAccessPoint") {
                out.insert((ap, iface::AP));
            }
            out.insert((d, iface::DEVICE));
        }
        for a in self.paths(ROOT, iface::NM, "ActiveConnections") {
            out.insert((a, iface::ACTIVE));
        }
        if let Some(p) = self.path(ROOT, iface::NM, "PrimaryConnection") {
            out.insert((p, iface::ACTIVE));
        }
        out
    }

    /// Objects the cache points at but hasn't fetched.
    pub fn missing(&self) -> Vec<(String, &'static str)> {
        self.referenced()
            .into_iter()
            .filter(|(p, i)| self.props(p, i).is_none())
            .collect()
    }

    /// Drop objects nothing points at any more (gone access points, old IP configs).
    pub fn prune(&mut self) {
        let keep: BTreeSet<String> = self.referenced().into_iter().map(|(p, _)| p).collect();
        self.objs.retain(|p, _| keep.contains(p));
    }

    fn devices(&self) -> Vec<String> {
        self.paths(ROOT, iface::NM, "Devices")
    }

    fn device_type(&self, d: &str) -> i64 {
        self.props(d, iface::DEVICE)
            .and_then(|p| p.i64("DeviceType"))
            .unwrap_or(0)
    }

    fn device_state(&self, d: &str) -> i64 {
        self.props(d, iface::DEVICE)
            .and_then(|p| p.i64("State"))
            .unwrap_or(0)
    }

    /// Active connections: (path, profile uuid, NM's state: 1 activating, 2 activated, ...).
    pub fn active_connections(&self) -> Vec<(String, String, i64)> {
        self.paths(ROOT, iface::NM, "ActiveConnections")
            .into_iter()
            .filter_map(|a| {
                let p = self.props(&a, iface::ACTIVE)?;
                Some((a.clone(), p.str("Uuid")?, p.i64("State").unwrap_or(0)))
            })
            .collect()
    }

    pub fn wifi_device(&self) -> Option<zbus::zvariant::OwnedObjectPath> {
        self.devices()
            .into_iter()
            .find(|d| self.device_type(d) == DEVICE_WIFI)
            .and_then(|d| zbus::zvariant::OwnedObjectPath::try_from(d).ok())
    }

    fn ap(&self, path: &str, active: Option<&str>, saved: &BTreeSet<String>) -> Option<AccessPoint> {
        let p = self.props(path, iface::AP)?;
        let ssid = p.get("Ssid").map(|v| ssid(v)).unwrap_or_default();
        Some(AccessPoint {
            path: path.to_owned(),
            bssid: p.str("HwAddress").unwrap_or_default(),
            strength: p.i64("Strength").unwrap_or(0).clamp(0, 100) as u8,
            frequency: p.i64("Frequency").unwrap_or(0) as u32,
            security: security(
                p.i64("Flags").unwrap_or(0),
                p.i64("WpaFlags").unwrap_or(0),
                p.i64("RsnFlags").unwrap_or(0),
            ),
            active: active == Some(path),
            known: saved.contains(&ssid),
            ssid,
        })
    }
}

/// The shell's view of NM.
pub fn derive(c: &Cache, saved: &BTreeSet<String>) -> Derived {
    let root = c.props(ROOT, iface::NM);
    let get_bool = |k: &str| root.and_then(|p| p.bool(k)).unwrap_or(false);
    let connectivity = Connectivity::from(root.and_then(|p| p.i64("Connectivity")).unwrap_or(0));
    let wifi_enabled = get_bool("WirelessEnabled");
    let devices = c.devices();
    let ethernet = devices
        .iter()
        .any(|d| c.device_type(d) == DEVICE_ETHERNET && c.device_state(d) == STATE_ACTIVATED);

    let wifi = devices.iter().find(|d| c.device_type(d) == DEVICE_WIFI);
    let active_ap = wifi.and_then(|d| c.path(d, iface::WIRELESS, "ActiveAccessPoint"));
    let wifi_state = wifi.map(|d| c.device_state(d)).unwrap_or(0);
    let wifi_status = match wifi_state {
        _ if wifi.is_none() || !wifi_enabled => WifiStatus::Disabled,
        STATE_ACTIVATED => match connectivity {
            Connectivity::Limited | Connectivity::Portal => WifiStatus::Limited,
            _ => WifiStatus::Connected,
        },
        40..=90 => WifiStatus::Connecting,
        0..=STATE_UNAVAILABLE => WifiStatus::Disabled,
        _ => WifiStatus::Disconnected,
    };

    let mut by_ssid: Vec<AccessPoint> = Vec::new();
    if let Some(d) = wifi {
        for path in c.paths(d, iface::WIRELESS, "AccessPoints") {
            let Some(ap) = c.ap(&path, active_ap.as_deref(), saved) else {
                continue;
            };
            if ap.ssid.is_empty() {
                continue;
            }
            match by_ssid.iter_mut().find(|o| o.ssid == ap.ssid) {
                None => by_ssid.push(ap),
                Some(o) => {
                    if (ap.active && !o.active) || (!o.active && !ap.active && ap.strength > o.strength) {
                        *o = ap;
                    }
                }
            }
        }
    }
    by_ssid.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)));
    let strength = by_ssid.iter().find(|a| a.active).map(|a| a.strength).unwrap_or(0);

    // The connection the details describe: the primary one's device, else the first
    // activated wifi or ethernet.
    let primary = c.path(ROOT, iface::NM, "PrimaryConnection");
    let network_name = primary
        .as_ref()
        .and_then(|p| c.props(p, iface::ACTIVE))
        .and_then(|p| p.str("Id"))
        .unwrap_or_default();
    let detail_dev = primary
        .as_ref()
        .and_then(|p| c.paths(p, iface::ACTIVE, "Devices").into_iter().next())
        .or_else(|| {
            devices
                .iter()
                .find(|d| {
                    matches!(c.device_type(d), DEVICE_ETHERNET | DEVICE_WIFI)
                        && c.device_state(d) == STATE_ACTIVATED
                })
                .cloned()
        });
    let (mut interface, mut ip_address, mut gateway, mut mac_address) =
        (String::new(), String::new(), String::new(), String::new());
    if let Some(d) = &detail_dev
        && let Some(p) = c.props(d, iface::DEVICE)
    {
        interface = p.str("Interface").unwrap_or_default();
        mac_address = p
            .str("HwAddress")
            .or_else(|| c.props(d, iface::WIRELESS).and_then(|w| w.str("HwAddress")))
            .unwrap_or_default();
        if let Some(ip) = c
            .path(d, iface::DEVICE, "Ip4Config")
            .and_then(|ip| c.props(&ip, iface::IP4).cloned())
        {
            gateway = ip.str("Gateway").unwrap_or_default();
            if let Some(Value::Array(a)) = ip.get("AddressData").map(|v| &**v) {
                ip_address = a
                    .iter()
                    .map(value::dict)
                    .find_map(|d| d.str("address"))
                    .unwrap_or_default();
            }
        }
    }

    let wifi_outcome = wifi.and_then(|d| {
        let reason = c
            .props(d, iface::DEVICE)
            .and_then(|p| p.get("StateReason"))
            .and_then(|v| match &**v {
                Value::Structure(s) => s.fields().get(1).and_then(value::i64),
                _ => None,
            })
            .unwrap_or(0);
        match c.device_state(d) {
            STATE_ACTIVATED => Some(Outcome::Connected(
                active_ap
                    .as_deref()
                    .and_then(|ap| c.ap(ap, None, saved))
                    .map(|a| a.ssid)
                    .unwrap_or_default(),
            )),
            STATE_FAILED | STATE_DISCONNECTED if reason == REASON_NO_SECRETS => Some(Outcome::NoSecrets),
            STATE_FAILED => Some(Outcome::Failed),
            _ => None,
        }
    });

    Derived {
        wifi_enabled,
        wifi_hardware_enabled: get_bool("WirelessHardwareEnabled"),
        wifi_status,
        ethernet,
        connectivity,
        network_name,
        strength,
        interface,
        ip_address,
        gateway,
        mac_address,
        access_points: by_ssid,
        wifi_outcome,
    }
}
