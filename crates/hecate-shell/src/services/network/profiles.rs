//! Saved connections (NetworkManager's settings profiles) as the Ley pages edit them, and
//! back: [`parse`] reads a `GetSettings` reply into a [`Profile`], [`apply`] writes an edited
//! one over the settings it came from (so fields Ley doesn't know survive an edit), and
//! [`new_settings`] builds a new profile. All three are plain functions, which is what the
//! tests check.
//!
//! Secrets (Wi-Fi passwords, 802.1X passwords, WireGuard keys, VPN passwords) never sit in a
//! [`Profile`], which is published to every panel: they travel in [`Secrets`], whose `Debug`
//! prints no values, and are stored by NetworkManager as system secrets (flags 0, in its
//! root-only keyfiles), as the quick panel's Wi-Fi passwords already are.

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use zbus::zvariant::{OwnedValue, Value};

use crate::services::value::{self, Props, PropsExt};

/// A `GetSettings` reply: setting name → property → value.
pub type Settings = HashMap<String, HashMap<String, OwnedValue>>;

/// One saved connection.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profile {
    /// Its object path (empty for a new one).
    pub path: String,
    /// Empty for a new one (then one is made).
    pub uuid: String,
    /// Its name.
    pub id: String,
    pub kind: Kind,
    /// `connection.interface-name`: tied to one device (WireGuard's own interface).
    pub interface: String,
    pub autoconnect: bool,
    /// Higher wins when several could connect.
    pub priority: i32,
    pub metered: Metered,
    pub mac: Mac,
    pub ipv4: Ip,
    pub ipv6: Ip,
    pub proxy: Proxy,
    /// VPN profiles (uuids) that come up with this one: "on with this Wi-Fi".
    pub secondaries: Vec<String>,
    /// Active now.
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Kind {
    Wifi {
        ssid: String,
        hidden: bool,
        security: WifiSecurity,
    },
    #[default]
    Ethernet,
    WireGuard {
        listen_port: u16,
        mtu: u32,
        peers: Vec<WgPeer>,
    },
    /// An NM VPN plugin's profile (OpenVPN and the rest).
    Vpn {
        /// `org.freedesktop.NetworkManager.openvpn`.
        service: String,
        /// The server, from the plugin's `remote` key (OpenVPN, most others).
        remote: String,
    },
    /// Bridges, bonds, loopback...: listed, not edited.
    Other(String),
}

impl Kind {
    /// NM's `connection.type`.
    pub fn nm_type(&self) -> &str {
        match self {
            Kind::Wifi { .. } => "802-11-wireless",
            Kind::Ethernet => "802-3-ethernet",
            Kind::WireGuard { .. } => "wireguard",
            Kind::Vpn { .. } => "vpn",
            Kind::Other(t) => t,
        }
    }

    /// WireGuard or a VPN plugin: the VPN page's rows.
    pub fn is_vpn(&self) -> bool {
        matches!(self, Kind::WireGuard { .. } | Kind::Vpn { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WifiSecurity {
    #[default]
    Open,
    /// Opportunistic wireless encryption ("enhanced open").
    Owe,
    Wep,
    /// WPA2 personal (a password).
    Personal,
    /// WPA3 personal (SAE).
    Wpa3,
    /// WPA2/3 enterprise (802.1X).
    Enterprise(Eap),
}

/// 802.1X: the fields of the board's enterprise rows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Eap {
    pub method: EapMethod,
    /// The inner (phase 2) method: `mschapv2`, `pap`, `gtc`, `md5`.
    pub inner: String,
    pub identity: String,
    /// What the network sees before the tunnel is up.
    pub anonymous_identity: String,
    /// A file path; empty: no CA check (the page warns), unless `ca_embedded`.
    pub ca_cert: String,
    /// A CA certificate is stored that is no file (a blob, a `pkcs11:` URI): an edit keeps it.
    pub ca_embedded: bool,
    /// The RADIUS server's name (`domain-suffix-match`).
    pub server_name: String,
    /// TLS only: the client certificate and its key, as file paths.
    pub client_cert: String,
    pub private_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EapMethod {
    #[default]
    Peap,
    Ttls,
    Tls,
}

impl EapMethod {
    pub fn nm(self) -> &'static str {
        match self {
            EapMethod::Peap => "peap",
            EapMethod::Ttls => "ttls",
            EapMethod::Tls => "tls",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Metered {
    /// NM guesses (a phone's hotspot counts as metered).
    #[default]
    Guess,
    Yes,
    No,
}

/// The MAC address the connection uses (`cloned-mac-address`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mac {
    /// Whatever NM's global default says.
    #[default]
    Default,
    /// The device's own.
    Real,
    /// A new random one every time.
    Random,
    /// One random address per network, kept.
    Stable,
}

impl Mac {
    fn nm(self) -> Option<&'static str> {
        match self {
            Mac::Default => None,
            Mac::Real => Some("permanent"),
            Mac::Random => Some("random"),
            Mac::Stable => Some("stable"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IpMethod {
    #[default]
    Auto,
    Manual,
    /// Off (`disabled` for IPv4, `disabled`/`ignore` for IPv6).
    Off,
    LinkLocal,
    /// Shared to other computers (`shared`); shown, never offered (no hotspot).
    Shared,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ip {
    pub method: IpMethod,
    /// `address/prefix` pairs.
    pub addresses: Vec<(String, u32)>,
    pub gateway: String,
    /// Your own DNS servers; with `Auto`, they replace the network's (`ignore-auto-dns`).
    pub dns: Vec<String>,
    pub routes: Vec<Route>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Route {
    pub dest: String,
    pub prefix: u32,
    /// Empty: on the link.
    pub next_hop: String,
    pub metric: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Proxy {
    #[default]
    None,
    /// A PAC file's URL (empty: WPAD).
    Auto { pac_url: String },
    /// One HTTP proxy for everything. NM only knows PAC, so it is kept as a one-line PAC
    /// script that [`parse`] recognises.
    Manual { host: String, port: u16 },
}

/// A WireGuard peer, without its preshared key (a secret).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WgPeer {
    pub public_key: String,
    /// `host:port`.
    pub endpoint: String,
    pub allowed_ips: Vec<String>,
    /// Seconds, 0 off.
    pub keepalive: u32,
}

/// Secrets for a save, or read back for "copy the password". Values never print, and every
/// byte is zeroed when it is dropped ([`Secrets::wipe`] does it sooner).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secrets {
    /// Wi-Fi password (WPA personal, WPA3, WEP key 0).
    pub psk: Option<String>,
    /// 802.1X password.
    pub eap_password: Option<String>,
    /// 802.1X TLS: the private key's password.
    pub private_key_password: Option<String>,
    /// WireGuard: this end's private key (base64). A new tunnel without one gets one made.
    pub wireguard_private_key: Option<String>,
    /// WireGuard: preshared keys by peer public key.
    pub wireguard_preshared: BTreeMap<String, String>,
    /// VPN plugin secrets (`password`, `cert-pass`, ...).
    pub vpn: BTreeMap<String, String>,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let has = |o: &Option<String>| o.is_some();
        f.debug_struct("Secrets")
            .field("psk", &has(&self.psk))
            .field("eap_password", &has(&self.eap_password))
            .field("private_key_password", &has(&self.private_key_password))
            .field("wireguard_private_key", &has(&self.wireguard_private_key))
            .field("wireguard_preshared", &self.wireguard_preshared.len())
            .field("vpn", &self.vpn.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Drop for Secrets {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl Secrets {
    /// The secrets `fill` sets, the rest empty.
    pub fn with(fill: impl FnOnce(&mut Secrets)) -> Secrets {
        let mut s = Secrets::default();
        fill(&mut s);
        s
    }

    pub fn is_empty(&self) -> bool {
        *self == Secrets::default()
    }

    /// Overwrite every byte before the memory goes back.
    pub fn wipe(&mut self) {
        use zeroize::Zeroize;
        for s in [
            &mut self.psk,
            &mut self.eap_password,
            &mut self.private_key_password,
            &mut self.wireguard_private_key,
        ]
        .into_iter()
        .flatten()
        {
            s.zeroize();
        }
        for v in self.wireguard_preshared.values_mut().chain(self.vpn.values_mut()) {
            v.zeroize();
        }
    }

    /// Fill what this one lacks from `other` (the stored secrets, kept across an edit).
    pub fn or(mut self, other: &Secrets) -> Secrets {
        let fill = |a: &mut Option<String>, b: &Option<String>| {
            if a.is_none() {
                a.clone_from(b);
            }
        };
        fill(&mut self.psk, &other.psk);
        fill(&mut self.eap_password, &other.eap_password);
        fill(&mut self.private_key_password, &other.private_key_password);
        fill(&mut self.wireguard_private_key, &other.wireguard_private_key);
        for (k, v) in &other.wireguard_preshared {
            self.wireguard_preshared
                .entry(k.clone())
                .or_insert_with(|| v.clone());
        }
        for (k, v) in &other.vpn {
            self.vpn.entry(k.clone()).or_insert_with(|| v.clone());
        }
        self
    }
}

// ── reading ─────────────────────────────────────────────────────────────────────────────

fn bytes(v: &Value<'_>) -> Vec<u8> {
    match v {
        Value::Value(b) => bytes(b),
        Value::Array(a) => a
            .iter()
            .filter_map(|b| match b {
                Value::U8(b) => Some(*b),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

fn list(v: &Value<'_>) -> Vec<Value<'static>> {
    match v {
        Value::Value(b) => list(b),
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.try_to_owned().ok().map(Value::from))
            .collect(),
        _ => vec![],
    }
}

/// A path out of NM's `file://...\0` blob (certificates and keys).
fn blob_path(v: &Value<'_>) -> String {
    let b = bytes(v);
    let s = String::from_utf8_lossy(&b);
    s.trim_end_matches('\0')
        .strip_prefix("file://")
        .unwrap_or_default()
        .to_owned()
}

fn props<'a>(s: &'a Settings, name: &str) -> Option<&'a Props> {
    s.get(name)
}

fn ip(s: &Settings, name: &str) -> Ip {
    let Some(p) = props(s, name) else {
        return Ip::default();
    };
    let method = match p.str("method").as_deref() {
        Some("manual") => IpMethod::Manual,
        Some("disabled" | "ignore") => IpMethod::Off,
        Some("link-local") => IpMethod::LinkLocal,
        Some("shared") => IpMethod::Shared,
        _ => IpMethod::Auto,
    };
    let addresses = p
        .get("address-data")
        .map(|v| list(v))
        .unwrap_or_default()
        .iter()
        .map(value::dict)
        .filter_map(|d| Some((d.str("address")?, d.i64("prefix").unwrap_or(0) as u32)))
        .collect();
    let routes = p
        .get("route-data")
        .map(|v| list(v))
        .unwrap_or_default()
        .iter()
        .map(value::dict)
        .filter_map(|d| {
            Some(Route {
                dest: d.str("dest")?,
                prefix: d.i64("prefix").unwrap_or(0) as u32,
                next_hop: d.str("next-hop").unwrap_or_default(),
                metric: d.i64("metric").map(|m| m as u32),
            })
        })
        .collect();
    let dns = match p.get("dns") {
        Some(v) if name == "ipv4" => list(v)
            .iter()
            .filter_map(value::i64)
            .map(|n| Ipv4Addr::from((n as u32).to_ne_bytes()).to_string())
            .collect(),
        Some(v) => list(v)
            .iter()
            .filter_map(|b| <[u8; 16]>::try_from(bytes(b)).ok())
            .map(|b| Ipv6Addr::from(b).to_string())
            .collect(),
        None => vec![],
    };
    Ip {
        method,
        addresses,
        gateway: p.str("gateway").unwrap_or_default(),
        dns,
        routes,
    }
}

fn eap(s: &Settings) -> Eap {
    let Some(p) = props(s, "802-1x") else {
        return Eap::default();
    };
    let method = match p.strs("eap").first().map(String::as_str) {
        Some("ttls") => EapMethod::Ttls,
        Some("tls") => EapMethod::Tls,
        _ => EapMethod::Peap,
    };
    let path = |k: &str| p.get(k).map(|v| blob_path(v)).unwrap_or_default();
    Eap {
        ca_embedded: p.get("ca-cert").is_some() && path("ca-cert").is_empty(),
        method,
        inner: p.str("phase2-auth").unwrap_or_default(),
        identity: p.str("identity").unwrap_or_default(),
        anonymous_identity: p.str("anonymous-identity").unwrap_or_default(),
        ca_cert: path("ca-cert"),
        server_name: p.str("domain-suffix-match").unwrap_or_default(),
        client_cert: path("client-cert"),
        private_key: path("private-key"),
    }
}

/// The marker [`Proxy::Manual`]'s PAC script starts with.
const PAC_MARK: &str = "// hecate: manual proxy\n";

fn pac(host: &str, port: u16) -> String {
    format!("{PAC_MARK}function FindProxyForURL(url, host) {{ return \"PROXY {host}:{port}; DIRECT\"; }}\n")
}

fn proxy(s: &Settings) -> Proxy {
    let Some(p) = props(s, "proxy") else {
        return Proxy::None;
    };
    if p.i64("method").unwrap_or(0) != 1 {
        return Proxy::None;
    }
    if let Some(script) = p.str("pac-script")
        && let Some(rest) = script.strip_prefix(PAC_MARK)
        && let Some(target) = rest.split("\"PROXY ").nth(1).and_then(|t| t.split(';').next())
        && let Some((host, port)) = target.rsplit_once(':')
        && let Ok(port) = port.parse()
    {
        return Proxy::Manual {
            host: host.to_owned(),
            port,
        };
    }
    Proxy::Auto {
        pac_url: p.str("pac-url").unwrap_or_default(),
    }
}

/// A `GetSettings` reply as a profile.
pub fn parse(path: &str, s: &Settings) -> Profile {
    let c = props(s, "connection").cloned().unwrap_or_default();
    let ty = c.str("type").unwrap_or_default();
    let kind = match ty.as_str() {
        "802-11-wireless" => {
            let w = props(s, "802-11-wireless").cloned().unwrap_or_default();
            let sec = props(s, "802-11-wireless-security");
            let security = match sec.and_then(|p| p.str("key-mgmt")).as_deref() {
                None => WifiSecurity::Open,
                Some("owe") => WifiSecurity::Owe,
                Some("none" | "ieee8021x") => WifiSecurity::Wep,
                Some("sae") => WifiSecurity::Wpa3,
                Some("wpa-eap" | "wpa-eap-suite-b-192") => WifiSecurity::Enterprise(eap(s)),
                Some(_) => WifiSecurity::Personal,
            };
            Kind::Wifi {
                ssid: w.get("ssid").map(|v| super::model::ssid(v)).unwrap_or_default(),
                hidden: w.bool("hidden").unwrap_or(false),
                security,
            }
        }
        "802-3-ethernet" => Kind::Ethernet,
        "wireguard" => {
            let w = props(s, "wireguard").cloned().unwrap_or_default();
            let peers = w
                .get("peers")
                .map(|v| list(v))
                .unwrap_or_default()
                .iter()
                .map(value::dict)
                .map(|d| WgPeer {
                    public_key: d.str("public-key").unwrap_or_default(),
                    endpoint: d.str("endpoint").unwrap_or_default(),
                    allowed_ips: d.strs("allowed-ips"),
                    keepalive: d.i64("persistent-keepalive").unwrap_or(0) as u32,
                })
                .collect();
            Kind::WireGuard {
                listen_port: w.i64("listen-port").unwrap_or(0) as u16,
                mtu: w.i64("mtu").unwrap_or(0) as u32,
                peers,
            }
        }
        "vpn" => {
            let v = props(s, "vpn").cloned().unwrap_or_default();
            let data = v.get("data").map(|d| string_map(d)).unwrap_or_default();
            Kind::Vpn {
                service: v.str("service-type").unwrap_or_default(),
                remote: data.get("remote").cloned().unwrap_or_default(),
            }
        }
        t => Kind::Other(t.to_owned()),
    };
    let mac_of = |setting: &str| match props(s, setting)
        .and_then(|p| {
            p.str("cloned-mac-address")
                .or_else(|| p.str("assigned-mac-address"))
        })
        .as_deref()
    {
        Some("permanent") => Mac::Real,
        Some("random") => Mac::Random,
        Some("stable") => Mac::Stable,
        _ => Mac::Default,
    };
    let mac = match &kind {
        Kind::Wifi { .. } => mac_of("802-11-wireless"),
        Kind::Ethernet => mac_of("802-3-ethernet"),
        _ => Mac::Default,
    };
    Profile {
        path: path.to_owned(),
        uuid: c.str("uuid").unwrap_or_default(),
        id: c.str("id").unwrap_or_default(),
        kind,
        interface: c.str("interface-name").unwrap_or_default(),
        autoconnect: c.bool("autoconnect").unwrap_or(true),
        priority: c.i64("autoconnect-priority").unwrap_or(0) as i32,
        metered: match c.i64("metered").unwrap_or(0) {
            1 | 3 => Metered::Yes,
            2 | 4 => Metered::No,
            _ => Metered::Guess,
        },
        mac,
        ipv4: ip(s, "ipv4"),
        ipv6: ip(s, "ipv6"),
        proxy: proxy(s),
        secondaries: c.strs("secondaries"),
        active: false,
    }
}

fn string_map(v: &Value<'_>) -> BTreeMap<String, String> {
    match v {
        Value::Value(b) => string_map(b),
        Value::Dict(d) => d
            .iter()
            .filter_map(|(k, v)| Some((value::str(k)?, value::str(v)?)))
            .collect(),
        _ => BTreeMap::new(),
    }
}

/// Secrets out of a `GetSecrets` reply (any setting's).
pub fn parse_secrets(s: &Settings) -> Secrets {
    let get = |setting: &str, key: &str| props(s, setting).and_then(|p| p.str(key));
    let mut out = Secrets::with(|s| {
        s.psk =
            get("802-11-wireless-security", "psk").or_else(|| get("802-11-wireless-security", "wep-key0"));
        s.eap_password = get("802-1x", "password");
        s.private_key_password = get("802-1x", "private-key-password");
        s.wireguard_private_key = get("wireguard", "private-key");
    });
    if let Some(w) = props(s, "wireguard")
        && let Some(peers) = w.get("peers")
    {
        for d in list(peers).iter().map(value::dict) {
            if let (Some(k), Some(psk)) = (d.str("public-key"), d.str("preshared-key")) {
                out.wireguard_preshared.insert(k, psk);
            }
        }
    }
    if let Some(v) = props(s, "vpn").and_then(|p| p.get("secrets")) {
        out.vpn = string_map(v);
    }
    out
}

// ── writing ─────────────────────────────────────────────────────────────────────────────

fn ov<'a>(v: impl Into<Value<'a>>) -> OwnedValue {
    OwnedValue::try_from(v.into()).expect("a value without file descriptors")
}

fn dicts(items: Vec<HashMap<String, Value<'static>>>) -> OwnedValue {
    ov(Value::from(items))
}

fn check_ip(addr: &str, v6: bool) -> Result<IpAddr, String> {
    let ip: IpAddr = addr
        .trim()
        .parse()
        .map_err(|_| format!("{addr} is not an IP address"))?;
    if ip.is_ipv6() != v6 {
        return Err(format!("{addr} is not an IPv{} address", if v6 { 6 } else { 4 }));
    }
    Ok(ip)
}

/// Writes what differs from `old`, what [`ip`] read: the rest stays as it is stored, with
/// what Ley reads in a narrower form (`ignore`, `dhcp`, a route's table).
fn write_ip(s: &mut Settings, name: &str, ip: &Ip, old: Option<&Ip>) -> Result<(), String> {
    let v6 = name == "ipv6";
    let max = if v6 { 128 } else { 32 };
    let p = s.entry(name.to_owned()).or_default();
    // The deprecated forms win over the new ones if both are sent: drop them.
    p.remove("addresses");
    p.remove("routes");
    let method = match (ip.method, v6) {
        (IpMethod::Auto, _) => "auto",
        (IpMethod::Manual, _) => "manual",
        (IpMethod::Off, false) => "disabled",
        (IpMethod::Off, true) => "disabled",
        (IpMethod::LinkLocal, _) => "link-local",
        (IpMethod::Shared, _) => "shared",
    };
    if ip.method == IpMethod::Manual && ip.addresses.is_empty() {
        return Err(format!(
            "a manual {} needs an address",
            if v6 { "IPv6" } else { "IPv4" }
        ));
    }
    let mut addrs = vec![];
    for (a, prefix) in &ip.addresses {
        let a = check_ip(a, v6)?;
        if *prefix == 0 || *prefix > max {
            return Err(format!("/{prefix} is not a prefix for {a}"));
        }
        addrs.push(HashMap::from([
            ("address".to_owned(), Value::from(a.to_string())),
            ("prefix".to_owned(), Value::U32(*prefix)),
        ]));
    }
    let mut routes = vec![];
    for r in &ip.routes {
        let dest = check_ip(&r.dest, v6)?;
        if r.prefix > max {
            return Err(format!("/{} is not a prefix for {dest}", r.prefix));
        }
        let mut d = HashMap::from([
            ("dest".to_owned(), Value::from(dest.to_string())),
            ("prefix".to_owned(), Value::U32(r.prefix)),
        ]);
        if !r.next_hop.trim().is_empty() {
            d.insert(
                "next-hop".into(),
                Value::from(check_ip(&r.next_hop, v6)?.to_string()),
            );
        }
        if let Some(m) = r.metric {
            d.insert("metric".into(), Value::U32(m));
        }
        routes.push(d);
    }
    let gateway = if ip.gateway.trim().is_empty() {
        None
    } else {
        Some(check_ip(&ip.gateway, v6)?.to_string())
    };
    let mut dns4 = vec![];
    let mut dns6 = vec![];
    for d in &ip.dns {
        match check_ip(d, v6)? {
            IpAddr::V4(a) => dns4.push(u32::from_ne_bytes(a.octets())),
            IpAddr::V6(a) => dns6.push(a.octets().to_vec()),
        }
    }
    let method_new = old.is_none_or(|o| o.method != ip.method);
    if method_new {
        p.insert("method".into(), ov(method));
    }
    if old.is_none_or(|o| o.addresses != ip.addresses) {
        p.insert("address-data".into(), dicts(addrs));
    }
    if old.is_none_or(|o| o.routes != ip.routes) {
        p.insert("route-data".into(), dicts(routes));
    }
    if old.is_none_or(|o| o.gateway != ip.gateway) {
        match gateway {
            Some(g) => p.insert("gateway".into(), ov(g)),
            None => p.remove("gateway"),
        };
    }
    let dns_new = old.is_none_or(|o| o.dns != ip.dns);
    if dns_new {
        if p.contains_key("dns-data") {
            let stored = p.strs("dns-data");
            p.insert("dns-data".into(), ov(dns_data(&stored, &ip.dns)));
        } else if v6 {
            p.insert("dns".into(), ov(dns6));
        } else {
            p.insert("dns".into(), ov(dns4));
        }
    }
    if p.contains_key("dns-data") {
        p.remove("dns");
    }
    // Servers of your own with an automatic address replace the network's.
    if dns_new || method_new {
        p.insert(
            "ignore-auto-dns".into(),
            ov(!ip.dns.is_empty() && ip.method == IpMethod::Auto),
        );
    }
    Ok(())
}

fn file_blob(path: &str) -> Value<'static> {
    let mut b = format!("file://{path}").into_bytes();
    b.push(0);
    Value::from(b)
}

fn write_eap(s: &mut Settings, e: &Eap, old: Option<&Eap>, secrets: &Secrets) -> Result<(), String> {
    if e.identity.trim().is_empty() {
        return Err("802.1X needs an identity".into());
    }
    let p = s.entry("802-1x".into()).or_default();
    // Only what differs from what was read is written: an EAP method Ley doesn't know reads
    // as PEAP, and a certificate that is no file reads as no path.
    let method_new = old.is_none_or(|o| o.method != e.method);
    if method_new {
        p.insert("eap".into(), ov(vec![e.method.nm()]));
    }
    p.insert("identity".into(), ov(e.identity.trim()));
    let opt = |p: &mut HashMap<String, OwnedValue>, k: &str, v: &str| {
        if v.trim().is_empty() {
            p.remove(k);
        } else {
            p.insert(k.into(), ov(v.trim()));
        }
    };
    if old.is_none_or(|o| o.anonymous_identity != e.anonymous_identity) {
        opt(p, "anonymous-identity", &e.anonymous_identity);
    }
    if old.is_none_or(|o| o.server_name != e.server_name) {
        opt(p, "domain-suffix-match", &e.server_name);
    }
    for path in [&e.ca_cert, &e.client_cert, &e.private_key] {
        if path.contains('\0') || (!path.is_empty() && !path.starts_with('/')) {
            return Err(format!("{path} is not an absolute path"));
        }
    }
    let file = |p: &mut HashMap<String, OwnedValue>, k: &str, v: &str, was: Option<&String>| {
        if was.is_some_and(|was| was == v) {
            return;
        }
        if v.is_empty() {
            p.remove(k);
        } else {
            p.insert(k.into(), ov(file_blob(v)));
        }
    };
    if e.method == EapMethod::Tls {
        if method_new {
            p.remove("phase2-auth");
            p.remove("phase2-autheap");
        }
        if !p.contains_key("client-cert") && e.client_cert.is_empty()
            || !p.contains_key("private-key") && e.private_key.is_empty()
        {
            return Err("TLS needs a certificate and a key".into());
        }
        file(p, "client-cert", &e.client_cert, old.map(|o| &o.client_cert));
        file(p, "private-key", &e.private_key, old.map(|o| &o.private_key));
        if let Some(pw) = &secrets.private_key_password {
            p.insert("private-key-password".into(), ov(pw.as_str()));
            p.insert("private-key-password-flags".into(), ov(0u32));
        }
    } else {
        if method_new || old.is_none_or(|o| o.inner != e.inner) {
            let inner = if e.inner.is_empty() {
                "mschapv2"
            } else {
                e.inner.as_str()
            };
            p.remove("phase2-autheap");
            p.insert("phase2-auth".into(), ov(inner));
        }
        if method_new {
            p.remove("client-cert");
            p.remove("private-key");
        }
        if let Some(pw) = &secrets.eap_password {
            p.insert("password".into(), ov(pw.as_str()));
            p.insert("password-flags".into(), ov(0u32));
        }
    }
    file(p, "ca-cert", &e.ca_cert, old.map(|o| &o.ca_cert));
    Ok(())
}

/// A WPA passphrase NM takes: 8 to 63 characters, or 64 hex digits.
pub fn valid_psk(psk: &str) -> bool {
    (8..=63).contains(&psk.len()) || (psk.len() == 64 && psk.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The `key-mgmt` a security is written as.
fn key_mgmt(security: &WifiSecurity) -> Option<&'static str> {
    match security {
        WifiSecurity::Open => None,
        WifiSecurity::Owe => Some("owe"),
        WifiSecurity::Wep => Some("none"),
        WifiSecurity::Personal => Some("wpa-psk"),
        WifiSecurity::Wpa3 => Some("sae"),
        WifiSecurity::Enterprise(_) => Some("wpa-eap"),
    }
}

fn write_kind(s: &mut Settings, p: &Profile, old: Option<&Profile>, secrets: &Secrets) -> Result<(), String> {
    let mac_new = old.is_none_or(|o| o.mac != p.mac);
    match &p.kind {
        Kind::Wifi {
            ssid,
            hidden,
            security,
        } => {
            if ssid.is_empty() || ssid.len() > 32 {
                return Err("an SSID is 1 to 32 bytes".into());
            }
            let (old_ssid, old_security) = match old.map(|o| &o.kind) {
                Some(Kind::Wifi { ssid, security, .. }) => (Some(ssid), Some(security)),
                _ => (None, None),
            };
            let w = s.entry("802-11-wireless".into()).or_default();
            // the text is a lossy reading of the stored bytes: the same text keeps them
            if old_ssid != Some(ssid) {
                w.insert("ssid".into(), ov(ssid.as_bytes().to_vec()));
            }
            w.insert("hidden".into(), ov(*hidden));
            w.entry("mode".into()).or_insert_with(|| ov("infrastructure"));
            if mac_new {
                write_mac(w, p.mac);
            }
            // the same kind of security keeps its stored `key-mgmt` (`ieee8021x`, suite B)
            let same = old_security.is_some_and(|o| key_mgmt(o) == key_mgmt(security));
            match key_mgmt(security) {
                None => {
                    s.remove("802-11-wireless-security");
                    s.remove("802-1x");
                }
                Some(k) => {
                    let sec = s.entry("802-11-wireless-security".into()).or_default();
                    if !same {
                        sec.insert("key-mgmt".into(), ov(k));
                    }
                    if let Some(psk) = &secrets.psk {
                        match security {
                            WifiSecurity::Wep => {
                                sec.insert("wep-key0".into(), ov(psk.as_str()));
                                sec.insert("wep-key-flags".into(), ov(0u32));
                            }
                            WifiSecurity::Personal | WifiSecurity::Wpa3 => {
                                if !valid_psk(psk) {
                                    return Err("a Wi-Fi password is 8 to 63 characters".into());
                                }
                                sec.insert("psk".into(), ov(psk.as_str()));
                                sec.insert("psk-flags".into(), ov(0u32));
                            }
                            _ => {}
                        }
                    }
                    if let WifiSecurity::Enterprise(e) = security {
                        let old = match old_security {
                            Some(WifiSecurity::Enterprise(o)) => Some(o),
                            _ => None,
                        };
                        write_eap(s, e, old, secrets)?;
                    } else if !same {
                        s.remove("802-1x");
                    }
                }
            }
        }
        Kind::Ethernet => {
            let e = s.entry("802-3-ethernet".into()).or_default();
            if mac_new {
                write_mac(e, p.mac);
            }
        }
        Kind::WireGuard {
            listen_port,
            mtu,
            peers,
        } => {
            let w = s.entry("wireguard".into()).or_default();
            if let Some(key) = &secrets.wireguard_private_key {
                super::wireguard::check_key(key)?;
                w.insert("private-key".into(), ov(key.as_str()));
                w.insert("private-key-flags".into(), ov(0u32));
            }
            if *listen_port == 0 {
                w.remove("listen-port");
            } else {
                w.insert("listen-port".into(), ov(u32::from(*listen_port)));
            }
            if *mtu == 0 {
                w.remove("mtu");
            } else {
                w.insert("mtu".into(), ov(*mtu));
            }
            let mut list = vec![];
            for peer in peers {
                super::wireguard::check_key(&peer.public_key)?;
                let mut d: HashMap<String, Value<'static>> = HashMap::from([
                    ("public-key".to_owned(), Value::from(peer.public_key.clone())),
                    ("allowed-ips".to_owned(), Value::from(peer.allowed_ips.clone())),
                ]);
                if !peer.endpoint.trim().is_empty() {
                    d.insert("endpoint".into(), Value::from(peer.endpoint.trim().to_owned()));
                }
                if peer.keepalive > 0 {
                    d.insert("persistent-keepalive".into(), Value::U32(peer.keepalive));
                }
                if let Some(psk) = secrets.wireguard_preshared.get(&peer.public_key) {
                    super::wireguard::check_key(psk)?;
                    d.insert("preshared-key".into(), Value::from(psk.clone()));
                    d.insert("preshared-key-flags".into(), Value::U32(0));
                }
                list.push(d);
            }
            w.insert("peers".into(), dicts(list));
        }
        Kind::Vpn { service, .. } => {
            let v = s.entry("vpn".into()).or_default();
            v.insert("service-type".into(), ov(service.as_str()));
            if !secrets.vpn.is_empty() {
                let mut data = v.get("data").map(|d| string_map(d)).unwrap_or_default();
                for k in secrets.vpn.keys() {
                    // Stored by NM, not asked from an agent.
                    data.insert(format!("{k}-flags"), "0".into());
                }
                v.insert(
                    "data".into(),
                    ov(data.into_iter().collect::<HashMap<String, String>>()),
                );
                v.insert(
                    "secrets".into(),
                    ov(secrets
                        .vpn
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect::<HashMap<String, String>>()),
                );
            }
        }
        Kind::Other(_) => {}
    }
    Ok(())
}

fn write_mac(p: &mut HashMap<String, OwnedValue>, mac: Mac) {
    p.remove("assigned-mac-address");
    match mac.nm() {
        Some(m) => p.insert("cloned-mac-address".into(), ov(m)),
        None => p.remove("cloned-mac-address"),
    };
}

/// Write `p` over `s`, the settings it was read from. Settings Ley doesn't show are kept.
pub fn apply(s: &mut Settings, p: &Profile, secrets: &Secrets) -> Result<(), String> {
    if p.id.trim().is_empty() {
        return Err("a connection needs a name".into());
    }
    // what the stored settings read as: none for a new connection
    let old = s.contains_key("connection").then(|| parse("", s));
    let old = old.as_ref();
    {
        let c = s.entry("connection".into()).or_default();
        c.insert("id".into(), ov(p.id.trim()));
        c.insert("type".into(), ov(p.kind.nm_type()));
        if !p.uuid.is_empty() {
            c.insert("uuid".into(), ov(p.uuid.as_str()));
        }
        if old.is_none_or(|o| o.autoconnect != p.autoconnect) {
            c.insert("autoconnect".into(), ov(p.autoconnect));
        }
        if old.is_none_or(|o| o.priority != p.priority) {
            c.insert("autoconnect-priority".into(), ov(p.priority));
        }
        if old.is_none_or(|o| o.metered != p.metered) {
            c.insert(
                "metered".into(),
                ov(match p.metered {
                    Metered::Guess => 0i32,
                    Metered::Yes => 1,
                    Metered::No => 2,
                }),
            );
        }
        if old.is_none_or(|o| o.secondaries != p.secondaries) {
            c.insert("secondaries".into(), ov(p.secondaries.clone()));
        }
        if p.interface.is_empty() {
            c.remove("interface-name");
        } else {
            c.insert("interface-name".into(), ov(p.interface.as_str()));
        }
    }
    write_kind(s, p, old, secrets)?;
    if !matches!(p.kind, Kind::Other(_)) {
        write_ip(s, "ipv4", &p.ipv4, old.map(|o| &o.ipv4))?;
        write_ip(s, "ipv6", &p.ipv6, old.map(|o| &o.ipv6))?;
        if old.is_some_and(|o| o.proxy == p.proxy) {
            return Ok(());
        }
        let px = s.entry("proxy".into()).or_default();
        match &p.proxy {
            Proxy::None => {
                px.insert("method".into(), ov(0i32));
                px.remove("pac-url");
                px.remove("pac-script");
            }
            Proxy::Auto { pac_url } => {
                px.insert("method".into(), ov(1i32));
                px.remove("pac-script");
                if pac_url.is_empty() {
                    px.remove("pac-url");
                } else {
                    px.insert("pac-url".into(), ov(pac_url.as_str()));
                }
            }
            Proxy::Manual { host, port } => {
                let host = host.trim();
                if host.is_empty()
                    || *port == 0
                    || !host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
                {
                    return Err("a proxy needs a host name and a port".into());
                }
                px.insert("method".into(), ov(1i32));
                px.remove("pac-url");
                px.insert("pac-script".into(), ov(pac(host, *port)));
            }
        }
    }
    Ok(())
}

/// The settings of a Wi-Fi profile that hold secrets.
pub const WIFI_SECRETS: [&str; 2] = ["802-11-wireless-security", "802-1x"];

/// An `Update` replaces the profile: puts the stored secrets (a `GetSecrets` reply) back into
/// the settings that are still there, where nothing else was written.
pub fn keep_secrets(s: &mut Settings, stored: Settings) {
    for (setting, values) in stored {
        if let Some(p) = s
            .get_mut(&setting)
            .filter(|_| WIFI_SECRETS.contains(&setting.as_str()))
        {
            for (k, v) in values {
                p.entry(k).or_insert(v);
            }
        }
    }
}

/// Writes a password typed into the prompt where the profile's security reads it.
pub fn set_password(s: &mut Settings, password: &str) {
    let text = |setting: &str, key: &str| props(s, setting).and_then(|p| p.str(key));
    let key_mgmt = text("802-11-wireless-security", "key-mgmt");
    let leap = text("802-11-wireless-security", "auth-alg").as_deref() == Some("leap");
    let tls = props(s, "802-1x").is_some_and(|p| p.strs("eap").first().is_some_and(|m| m == "tls"));
    let (setting, key, flags) = match key_mgmt.as_deref() {
        Some("ieee8021x") if leap => ("802-11-wireless-security", "leap-password", "leap-password-flags"),
        Some("wpa-eap" | "wpa-eap-suite-b-192" | "ieee8021x") if tls => {
            ("802-1x", "private-key-password", "private-key-password-flags")
        }
        Some("wpa-eap" | "wpa-eap-suite-b-192" | "ieee8021x") => ("802-1x", "password", "password-flags"),
        Some("none") => {
            let index = props(s, "802-11-wireless-security").and_then(|p| p.i64("wep-tx-keyidx"));
            let key = match index {
                Some(1) => "wep-key1",
                Some(2) => "wep-key2",
                Some(3) => "wep-key3",
                _ => "wep-key0",
            };
            ("802-11-wireless-security", key, "wep-key-flags")
        }
        _ => ("802-11-wireless-security", "psk", "psk-flags"),
    };
    let p = s.entry(setting.to_owned()).or_default();
    p.insert(key.to_owned(), ov(password));
    p.insert(flags.to_owned(), ov(0u32));
    if setting == "802-11-wireless-security" {
        p.entry("key-mgmt".to_owned()).or_insert_with(|| ov("wpa-psk"));
    }
}

/// `GetSettings` gives addresses, routes and DNS servers twice, and NM takes the old form over
/// the new one: it loses what the new one alone can say (a DNS server's name, a route's table),
/// and NM refuses some of it. Drop it before an `Update`.
pub fn drop_old_forms(s: &mut Settings) {
    for ip in ["ipv4", "ipv6"] {
        if let Some(ip) = s.get_mut(ip) {
            ip.remove("addresses");
            ip.remove("routes");
            if ip.contains_key("dns-data") {
                ip.remove("dns");
            }
        }
    }
}

/// The `dns-data` of an edited server list: a server that stays keeps its stored spelling,
/// with its name (`1.1.1.1#one.example`).
fn dns_data(stored: &[String], servers: &[String]) -> Vec<String> {
    let address = |s: &str| s.split('#').next().unwrap_or(s).trim().parse::<IpAddr>().ok();
    servers
        .iter()
        .map(|new| {
            let wanted = address(new);
            let old = stored
                .iter()
                .find(|old| wanted.is_some() && address(old) == wanted);
            old.unwrap_or(new).trim().to_owned()
        })
        .collect()
}

/// A random version 4 UUID.
pub fn new_uuid() -> String {
    let mut b = [0u8; 16];
    // SAFETY: writes at most 16 bytes into `b`.
    let n = unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    assert_eq!(n, 16, "getrandom");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// Settings for a new profile (with a new UUID).
pub fn new_settings(p: &Profile, secrets: &Secrets) -> Result<Settings, String> {
    let mut p = p.clone();
    if p.uuid.is_empty() {
        p.uuid = new_uuid();
    }
    let mut s = Settings::new();
    apply(&mut s, &p, secrets)?;
    Ok(s)
}

/// The settings that carry secrets for a profile, for `GetSecrets`.
pub fn secret_settings(kind: &Kind) -> &'static [&'static str] {
    match kind {
        Kind::Wifi {
            security: WifiSecurity::Enterprise(_),
            ..
        } => &["802-1x"],
        Kind::Wifi { .. } => &["802-11-wireless-security"],
        Kind::WireGuard { .. } => &["wireguard"],
        Kind::Vpn { .. } => &["vpn"],
        _ => &[],
    }
}

/// The text of a "share as a code" QR code (the `WIFI:` scheme phones read).
pub fn wifi_qr(ssid: &str, security: &WifiSecurity, password: Option<&str>, hidden: bool) -> Option<String> {
    fn esc(s: &str) -> String {
        let mut o = String::with_capacity(s.len());
        for c in s.chars() {
            if matches!(c, '\\' | ';' | ',' | ':' | '"') {
                o.push('\\');
            }
            o.push(c);
        }
        o
    }
    let t = match security {
        WifiSecurity::Open | WifiSecurity::Owe => "nopass",
        WifiSecurity::Wep => "WEP",
        WifiSecurity::Personal => "WPA",
        WifiSecurity::Wpa3 => "SAE",
        // Phones can't join 802.1X from a code.
        WifiSecurity::Enterprise(_) => return None,
    };
    let mut out = format!("WIFI:T:{t};S:{};", esc(ssid));
    if t != "nopass" {
        out.push_str(&format!("P:{};", esc(password?)));
    }
    if hidden {
        out.push_str("H:true;");
    }
    out.push(';');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(s: &'a Settings, a: &str, b: &str) -> &'a OwnedValue {
        s.get(a)
            .and_then(|p| p.get(b))
            .unwrap_or_else(|| panic!("{a}.{b}"))
    }

    fn wifi(security: WifiSecurity) -> Profile {
        Profile {
            id: "Home".into(),
            kind: Kind::Wifi {
                ssid: "Home".into(),
                hidden: false,
                security,
            },
            autoconnect: true,
            ..Profile::default()
        }
    }

    #[test]
    fn a_wifi_profile_round_trips() {
        let mut p = wifi(WifiSecurity::Personal);
        p.priority = 5;
        p.metered = Metered::Yes;
        p.mac = Mac::Stable;
        p.ipv4 = Ip {
            method: IpMethod::Manual,
            addresses: vec![("192.168.1.20".into(), 24)],
            gateway: "192.168.1.1".into(),
            dns: vec!["1.1.1.1".into(), "9.9.9.9".into()],
            routes: vec![Route {
                dest: "10.0.0.0".into(),
                prefix: 8,
                next_hop: "192.168.1.2".into(),
                metric: Some(50),
            }],
        };
        p.ipv6 = Ip {
            method: IpMethod::Auto,
            dns: vec!["2606:4700:4700::1111".into()],
            ..Ip::default()
        };
        p.proxy = Proxy::Manual {
            host: "proxy.lan".into(),
            port: 3128,
        };
        p.secondaries = vec!["vpn-uuid".into()];
        let secrets = Secrets::with(|s| s.psk = Some("correct horse".into()));
        let s = new_settings(&p, &secrets).unwrap();
        assert_eq!(
            value::str(get(&s, "802-11-wireless-security", "psk")).unwrap(),
            "correct horse"
        );
        assert_eq!(
            value::i64(get(&s, "802-11-wireless-security", "psk-flags")),
            Some(0)
        );
        // 1.1.1.1 as NM's network-order u32
        let dns: Vec<u32> = list(get(&s, "ipv4", "dns"))
            .iter()
            .filter_map(value::i64)
            .map(|n| n as u32)
            .collect();
        assert_eq!(dns[0], u32::from_ne_bytes([1, 1, 1, 1]));
        assert_eq!(value::bool(get(&s, "ipv6", "ignore-auto-dns")), Some(true));
        assert_eq!(value::bool(get(&s, "ipv4", "ignore-auto-dns")), Some(false));
        let back = parse("/p", &s);
        let mut want = p.clone();
        want.path = "/p".into();
        want.uuid = back.uuid.clone();
        assert_eq!(back, want);
        assert_eq!(back.uuid.len(), 36);
        assert_eq!(&back.uuid[14..15], "4");
    }

    #[test]
    fn an_edit_keeps_what_ley_does_not_show() {
        let mut s = new_settings(&wifi(WifiSecurity::Personal), &Secrets::default()).unwrap();
        s.get_mut("802-11-wireless")
            .unwrap()
            .insert("powersave".into(), ov(2u32));
        s.get_mut("ipv4")
            .unwrap()
            .insert("addresses".into(), ov(vec![vec![1u32, 24, 0]]));
        let mut p = parse("/p", &s);
        p.autoconnect = false;
        apply(&mut s, &p, &Secrets::default()).unwrap();
        assert_eq!(value::i64(get(&s, "802-11-wireless", "powersave")), Some(2));
        assert!(!s["ipv4"].contains_key("addresses"), "the deprecated form goes");
        assert_eq!(value::bool(get(&s, "connection", "autoconnect")), Some(false));
        // no new password: none written (NM keeps the stored one, or the merge puts it back)
        assert!(!s["802-11-wireless-security"].contains_key("psk"));
    }

    #[test]
    fn enterprise_wifi() {
        let e = Eap {
            method: EapMethod::Peap,
            inner: "mschapv2".into(),
            identity: "cakes@uni.example".into(),
            anonymous_identity: "anonymous@uni.example".into(),
            ca_cert: "/home/cakes/documents/uni-ca.pem".into(),
            server_name: "radius.uni.example".into(),
            ..Eap::default()
        };
        let secrets = Secrets::with(|s| s.eap_password = Some("hunter2".into()));
        let s = new_settings(&wifi(WifiSecurity::Enterprise(e.clone())), &secrets).unwrap();
        assert_eq!(
            value::str(get(&s, "802-11-wireless-security", "key-mgmt")).unwrap(),
            "wpa-eap"
        );
        assert_eq!(value::str(get(&s, "802-1x", "password")).unwrap(), "hunter2");
        assert_eq!(
            bytes(get(&s, "802-1x", "ca-cert")),
            b"file:///home/cakes/documents/uni-ca.pem\0"
        );
        let back = parse("", &s);
        assert_eq!(back.kind, wifi(WifiSecurity::Enterprise(e.clone())).kind);
        // TLS wants files; relative paths are refused
        let tls = Eap {
            method: EapMethod::Tls,
            client_cert: "me.pem".into(),
            private_key: "/k.pem".into(),
            ..e
        };
        assert!(new_settings(&wifi(WifiSecurity::Enterprise(tls)), &Secrets::default()).is_err());
        assert!(
            new_settings(
                &wifi(WifiSecurity::Enterprise(Eap {
                    identity: " ".into(),
                    ..Eap::default()
                })),
                &Secrets::default()
            )
            .is_err()
        );
    }

    #[test]
    fn bad_values_are_refused() {
        let bad_psk = Secrets::with(|s| s.psk = Some("short".into()));
        assert!(new_settings(&wifi(WifiSecurity::Personal), &bad_psk).is_err());
        let mut p = wifi(WifiSecurity::Open);
        p.ipv4.method = IpMethod::Manual;
        assert!(
            new_settings(&p, &Secrets::default()).is_err(),
            "manual with no address"
        );
        p.ipv4.addresses = vec![("fe80::1".into(), 64)];
        assert!(
            new_settings(&p, &Secrets::default()).is_err(),
            "a v6 address in ipv4"
        );
        p.ipv4.addresses = vec![("10.0.0.2".into(), 33)];
        assert!(new_settings(&p, &Secrets::default()).is_err());
        p.ipv4.addresses = vec![("10.0.0.2".into(), 8)];
        p.ipv4.dns = vec!["one.one.one.one".into()];
        assert!(new_settings(&p, &Secrets::default()).is_err());
        p.ipv4.dns.clear();
        assert!(new_settings(&p, &Secrets::default()).is_ok());
        p.proxy = Proxy::Manual {
            host: "x\"; evil".into(),
            port: 1,
        };
        assert!(
            new_settings(&p, &Secrets::default()).is_err(),
            "nothing gets into the PAC script"
        );
        let mut long = wifi(WifiSecurity::Open);
        long.kind = Kind::Wifi {
            ssid: "x".repeat(33),
            hidden: false,
            security: WifiSecurity::Open,
        };
        assert!(new_settings(&long, &Secrets::default()).is_err());
    }

    #[test]
    fn vpn_secrets_are_stored_by_nm() {
        let p = Profile {
            id: "work".into(),
            kind: Kind::Vpn {
                service: "org.freedesktop.NetworkManager.openvpn".into(),
                remote: String::new(),
            },
            ..Profile::default()
        };
        let mut s = Settings::new();
        s.entry("vpn".into()).or_default().insert(
            "data".into(),
            ov(HashMap::from([(
                "remote".to_string(),
                "vpn.example:1194".to_string(),
            )])),
        );
        let secrets = Secrets::with(|s| s.vpn = BTreeMap::from([("password".into(), "pw".into())]));
        apply(&mut s, &p, &secrets).unwrap();
        let data = string_map(get(&s, "vpn", "data"));
        assert_eq!(data["password-flags"], "0");
        assert_eq!(data["remote"], "vpn.example:1194");
        assert_eq!(parse_secrets(&s).vpn["password"], "pw");
        assert_eq!(
            parse("", &s).kind,
            Kind::Vpn {
                service: "org.freedesktop.NetworkManager.openvpn".into(),
                remote: "vpn.example:1194".into()
            }
        );
    }

    #[test]
    fn secrets_are_zeroed_before_their_memory_goes_back() {
        let mut s = Secrets::with(|s| {
            s.psk = Some("hunter22".into());
            s.vpn = BTreeMap::from([("password".into(), "hunter23".into())]);
        });
        let at = [s.psk.as_ref().unwrap().as_ptr(), s.vpn["password"].as_ptr()];
        // What `Drop` does; the strings keep their buffers, so they can still be read here.
        s.wipe();
        for p in at {
            // SAFETY: within the allocation, which `wipe` keeps.
            assert_eq!(unsafe { std::slice::from_raw_parts(p, 8) }, [0; 8]);
        }
        assert!(std::mem::needs_drop::<Secrets>());
    }

    #[test]
    fn secrets_never_print_and_merge() {
        let a = Secrets::with(|s| s.psk = Some("hunter22".into()));
        assert!(!format!("{a:?}").contains("hunter22"));
        let b = Secrets::default().or(&a);
        assert_eq!(b.psk.as_deref(), Some("hunter22"));
        let c = Secrets::with(|s| s.psk = Some("new-pass".into())).or(&a);
        assert_eq!(c.psk.as_deref(), Some("new-pass"));
    }

    #[test]
    fn qr_text() {
        assert_eq!(
            wifi_qr("Ca;fe", &WifiSecurity::Personal, Some("p:w"), false).unwrap(),
            "WIFI:T:WPA;S:Ca\\;fe;P:p\\:w;;"
        );
        assert_eq!(
            wifi_qr("Open", &WifiSecurity::Open, None, true).unwrap(),
            "WIFI:T:nopass;S:Open;H:true;;"
        );
        assert!(wifi_qr("Uni", &WifiSecurity::Enterprise(Eap::default()), Some("x"), false).is_none());
        assert!(wifi_qr("Home", &WifiSecurity::Personal, None, false).is_none());
    }

    #[test]
    fn an_edit_leaves_what_ley_cannot_show() {
        let text = |v: &str| OwnedValue::try_from(Value::from(v)).unwrap();
        let mut s = Settings::new();
        let mut set = |a: &str, b: &str, v: OwnedValue| {
            s.entry(a.to_owned()).or_default().insert(b.to_owned(), v);
        };
        set("connection", "id", text("corp"));
        set("connection", "uuid", text("u1"));
        set("connection", "type", text("802-11-wireless"));
        // "Kávézó" in ISO 8859-2: not UTF-8
        set("802-11-wireless", "ssid", ov(b"K\xe1v\xe9z\xf3".to_vec()));
        set(
            "802-11-wireless-security",
            "key-mgmt",
            text("wpa-eap-suite-b-192"),
        );
        set("802-1x", "eap", ov(vec!["fast"]));
        set("802-1x", "identity", text("me"));
        set("802-1x", "phase2-autheap", text("gtc"));
        set("802-1x", "ca-cert", ov(vec![0x30u8, 0x82, 1, 2]));
        set("ipv4", "method", text("auto"));
        set("ipv4", "ignore-auto-dns", ov(false));
        set("ipv4", "dns", ov(vec![u32::from_ne_bytes([1, 1, 1, 1])]));
        set(
            "ipv4",
            "route-data",
            dicts(vec![HashMap::from([
                ("dest".to_owned(), Value::from("10.0.0.0")),
                ("prefix".to_owned(), Value::U32(8)),
                ("table".to_owned(), Value::U32(100)),
            ])]),
        );
        set("ipv6", "method", text("ignore"));
        let before: Settings = s
            .iter()
            .map(|(k, v)| {
                let v = v.iter().map(|(k, v)| (k.clone(), v.try_clone().unwrap()));
                (k.clone(), v.collect())
            })
            .collect();

        let mut p = parse("/x", &s);
        p.metered = Metered::Yes;
        apply(&mut s, &p, &Secrets::default()).unwrap();

        for (setting, values) in &before {
            for (key, value) in values {
                assert_eq!(s[setting].get(key), Some(value), "{setting}.{key}");
            }
        }
        assert_eq!(get(&s, "connection", "metered"), &OwnedValue::from(1i32));
    }

    #[test]
    fn a_typed_password_goes_where_the_security_reads_it() {
        let text = |v: &str| OwnedValue::try_from(Value::from(v)).unwrap();
        let profile = |key_mgmt: &str, eap: Option<&str>| {
            let mut s = Settings::new();
            s.entry("802-11-wireless-security".into())
                .or_default()
                .insert("key-mgmt".into(), text(key_mgmt));
            if let Some(m) = eap {
                s.entry("802-1x".into())
                    .or_default()
                    .insert("eap".into(), ov(vec![m]));
            }
            s
        };
        for (key_mgmt, eap, setting, key) in [
            ("wpa-psk", None, "802-11-wireless-security", "psk"),
            ("sae", None, "802-11-wireless-security", "psk"),
            ("none", None, "802-11-wireless-security", "wep-key0"),
            ("wpa-eap", Some("peap"), "802-1x", "password"),
            ("wpa-eap", Some("tls"), "802-1x", "private-key-password"),
        ] {
            let mut s = profile(key_mgmt, eap);
            set_password(&mut s, "typed");
            assert_eq!(get(&s, setting, key), &text("typed"), "{key_mgmt} {eap:?}");
            // the stored ones come back beside it, never over it
            let mut stored = Settings::new();
            let kept = stored.entry(setting.into()).or_default();
            kept.insert(key.into(), text("old"));
            kept.insert("pin".into(), text("1234"));
            keep_secrets(&mut s, stored);
            assert_eq!(get(&s, setting, key), &text("typed"));
            assert_eq!(get(&s, setting, "pin"), &text("1234"));
        }
    }

    #[test]
    fn a_dns_server_keeps_its_name() {
        let stored = || {
            let mut s = Settings::new();
            let mut set = |a: &str, b: &str, v: OwnedValue| {
                s.entry(a.to_owned()).or_default().insert(b.to_owned(), v);
            };
            let text = |v: &str| OwnedValue::try_from(Value::from(v)).unwrap();
            set("connection", "id", text("wired"));
            set("connection", "uuid", text("u1"));
            set("connection", "type", text("802-3-ethernet"));
            // as NM gives them: twice, and the old form has no name
            set("ipv4", "dns", ov(vec![u32::from_ne_bytes([1, 1, 1, 1])]));
            set("ipv4", "dns-data", ov(vec!["1.1.1.1#one.example"]));
            s
        };
        let names = |s: &Settings| {
            assert!(!s["ipv4"].contains_key("dns"), "NM would take the old form");
            s["ipv4"]["dns-data"].try_clone().unwrap()
        };

        let mut s = stored();
        let mut p = parse("/x", &s);
        p.priority = 3;
        apply(&mut s, &p, &Secrets::default()).unwrap();
        assert_eq!(names(&s), ov(vec!["1.1.1.1#one.example"]));

        let mut s = stored();
        p.ipv4.dns.push("9.9.9.9".into());
        apply(&mut s, &p, &Secrets::default()).unwrap();
        assert_eq!(names(&s), ov(vec!["1.1.1.1#one.example", "9.9.9.9"]));

        let mut s = stored();
        drop_old_forms(&mut s);
        assert_eq!(names(&s), ov(vec!["1.1.1.1#one.example"]));
    }

    #[test]
    fn a_wep_password_goes_to_the_key_in_use() {
        let text = |v: &str| OwnedValue::try_from(Value::from(v)).unwrap();
        let mut s = Settings::new();
        let sec = s.entry("802-11-wireless-security".into()).or_default();
        sec.insert("key-mgmt".into(), text("none"));
        sec.insert("wep-tx-keyidx".into(), OwnedValue::from(2u32));
        set_password(&mut s, "typed");
        assert_eq!(get(&s, "802-11-wireless-security", "wep-key2"), &text("typed"));
        assert!(!s["802-11-wireless-security"].contains_key("wep-key0"));
    }
}
