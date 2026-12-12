//! Network interfaces (`/proc/net/dev`, `/proc/net/route`, `/sys/class/net`).

use serde::{Deserialize, Serialize};

use crate::fs::{Roots, read, read_num, read_trim};

/// Byte counters of one interface.
#[derive(Debug, Clone, PartialEq)]
pub struct Counters {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
}

/// `/proc/net/dev`.
pub fn parse_dev(dev: &str) -> Vec<Counters> {
    dev.lines()
        .skip(2)
        .filter_map(|l| {
            let (name, rest) = l.trim().split_once(':')?;
            let f: Vec<u64> = rest.split_whitespace().map(|n| n.parse().unwrap_or(0)).collect();
            Some(Counters {
                name: name.trim().to_owned(),
                rx: *f.first()?,
                tx: *f.get(8)?,
            })
        })
        .collect()
}

/// The interface of the default route (`/proc/net/route`).
pub fn default_iface(route: &str) -> Option<String> {
    route
        .lines()
        .skip(1)
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .find(|f| f.len() > 2 && f[1] == "00000000")
        .map(|f| f[0].to_owned())
}

/// The default route's interface, else the busiest one that isn't `lo`, with its byte counters:
/// what the widgets' network meter shows.
pub fn net_counters(route: &str, dev: &str) -> Option<(String, u64, u64)> {
    let devs = parse_dev(dev);
    if let Some(d) = default_iface(route).and_then(|name| devs.iter().find(|d| d.name == name)) {
        return Some((d.name.clone(), d.rx, d.tx));
    }
    devs.into_iter()
        .filter(|d| d.name != "lo")
        .max_by_key(|d| d.rx + d.tx)
        .map(|d| (d.name, d.rx, d.tx))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IfaceKind {
    Loopback,
    Ethernet,
    Wireless,
    /// Bridges, veth pairs, tunnels, VPNs, docker.
    #[default]
    Virtual,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Iface {
    pub name: String,
    pub kind: IfaceKind,
    /// `operstate`: up, down, unknown.
    pub state: String,
    /// Link speed in Mbit/s, where the driver says.
    pub speed_mbit: Option<u32>,
    pub rx_total: u64,
    pub tx_total: u64,
    /// Bytes per second since the last sample.
    pub rx_bps: f64,
    pub tx_bps: f64,
    /// Carries the default route.
    pub default: bool,
}

pub(crate) fn kind(roots: &Roots, name: &str) -> IfaceKind {
    let dir = roots.sys.join("class/net").join(name);
    if name == "lo" {
        IfaceKind::Loopback
    } else if dir.join("wireless").exists() || dir.join("phy80211").exists() {
        IfaceKind::Wireless
    } else if dir.join("device").exists() && read_num::<u32>(dir.join("type")) == Some(1) {
        IfaceKind::Ethernet
    } else {
        IfaceKind::Virtual
    }
}

pub(crate) fn describe(roots: &Roots, name: &str) -> (IfaceKind, String, Option<u32>) {
    let dir = roots.sys.join("class/net").join(name);
    let state = read_trim(dir.join("operstate")).unwrap_or_else(|| "unknown".into());
    // -1 where the link has no speed
    let speed = read_num::<i64>(dir.join("speed"))
        .filter(|s| *s > 0)
        .map(|s| s as u32);
    (kind(roots, name), state, speed)
}

pub(crate) fn read_dev(roots: &Roots) -> (Vec<Counters>, Option<String>) {
    let dev = read(roots.proc.join("net/dev")).unwrap_or_default();
    let route = read(roots.proc.join("net/route")).unwrap_or_default();
    (parse_dev(&dev), default_iface(&route))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEV: &str = "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0\n  eth0: 5000 50 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n wlan0: 90000 90 0 0 0 0 0 0 1000 20 0 0 0 0 0 0\n";
    const ROUTE: &str = "Iface\tDestination\tGateway\tFlags\nwlan0\t00000000\t0100A8C0\t0003\neth0\t0000A8C0\t00000000\t0001\n";

    #[test]
    fn default_route_wins() {
        assert_eq!(net_counters(ROUTE, DEV), Some(("wlan0".into(), 90000, 1000)));
    }

    #[test]
    fn without_a_route_the_busiest_one_that_is_not_lo() {
        assert_eq!(net_counters("Iface\tDestination\n", DEV).unwrap().0, "wlan0");
        assert_eq!(net_counters("", "").map(|_| ()), None);
    }

    #[test]
    fn parses_names_with_spaces_around() {
        let d = parse_dev(DEV);
        assert_eq!(d.len(), 3);
        assert_eq!(
            d[1],
            Counters {
                name: "eth0".into(),
                rx: 5000,
                tx: 2000
            }
        );
    }
}
