//! WireGuard for Ley: keys (made and checked here, so no `wg` binary is needed) and the
//! `wg-quick` `.conf` format read into a profile for NetworkManager's own WireGuard.

use std::collections::BTreeMap;

use super::profiles::{Ip, IpMethod, Kind, Profile, Secrets, WgPeer};

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A WireGuard key: 44 characters of padded base64 that decode to 32 bytes.
pub fn decode_key(key: &str) -> Option<[u8; 32]> {
    let key = key.trim().as_bytes();
    if key.len() != 44 || key[43] != b'=' {
        return None;
    }
    let mut out = Vec::with_capacity(33);
    for (i, chunk) in key.chunks(4).enumerate() {
        let mut n = 0u32;
        let mut pad = 0;
        for &c in chunk {
            let v = match c {
                b'=' => {
                    pad += 1;
                    0
                }
                _ if pad > 0 => return None,
                _ => B64.iter().position(|&b| b == c)? as u32,
            };
            n = (n << 6) | v;
        }
        // padding ends the last group, and a group holds at least one byte
        if pad > 2 || (pad > 0 && i != 10) {
            return None;
        }
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    // `check_key` also wants the text to be the key's own spelling (zero padding bits).
    out.try_into().ok()
}

/// `Ok` for a well-formed key, else why not.
pub fn check_key(key: &str) -> Result<(), String> {
    match decode_key(key) {
        Some(k) if base64(&k) == key.trim() => Ok(()),
        _ => Err(format!("{} is not a WireGuard key", short(key))),
    }
}

fn short(key: &str) -> String {
    let k = key.trim();
    match k.char_indices().nth(8) {
        Some((end, _)) => format!("{}…", &k[..end]),
        None => k.to_owned(),
    }
}

/// A new private key and its public key, both base64.
pub fn generate() -> (String, String) {
    let mut b = [0u8; 32];
    // SAFETY: writes at most 32 bytes into `b`.
    let n = unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    assert_eq!(n, 32, "getrandom");
    let secret = x25519_dalek::StaticSecret::from(b);
    b.fill(0);
    let public = x25519_dalek::PublicKey::from(&secret);
    (base64(secret.as_bytes()), base64(public.as_bytes()))
}

/// The public key of a private key.
pub fn public_key(private: &str) -> Option<String> {
    let mut k = decode_key(private)?;
    let secret = x25519_dalek::StaticSecret::from(k);
    k.fill(0);
    Some(base64(x25519_dalek::PublicKey::from(&secret).as_bytes()))
}

/// A `wg-quick` config read for NetworkManager.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub profile: Profile,
    pub secrets: Secrets,
    /// The public key of the private key in the file.
    pub public_key: String,
    /// What the file says that the profile doesn't do (`postup`, `table`...).
    pub ignored: Vec<String>,
}

/// An interface name from a file name: at most 15 of `[A-Za-z0-9_.-]`.
pub fn interface_name(stem: &str) -> String {
    let n: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .take(15)
        .collect();
    if n.is_empty() || n == "." || n == ".." {
        "wg0".into()
    } else {
        n
    }
}

/// Read a `wg-quick` `.conf`. `name` is the profile's name (the file's stem).
pub fn parse_conf(name: &str, text: &str) -> Result<Imported, String> {
    let mut section = "";
    let mut private: Option<String> = None;
    let mut listen_port = 0u16;
    let mut mtu = 0u32;
    let mut v4 = Ip {
        method: IpMethod::Off,
        ..Ip::default()
    };
    let mut v6 = Ip {
        method: IpMethod::Off,
        ..Ip::default()
    };
    let mut dns: Vec<String> = vec![];
    let mut peers: Vec<WgPeer> = vec![];
    let mut preshared = BTreeMap::new();
    let mut ignored = std::collections::BTreeSet::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            section = match line.to_ascii_lowercase().as_str() {
                "[interface]" => "interface",
                "[peer]" => {
                    peers.push(WgPeer::default());
                    "peer"
                }
                _ => return Err(format!("line {}: unknown section {line}", n + 1)),
            };
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim()))
            .ok_or_else(|| format!("line {}: not `key = value`", n + 1))?;
        let list = || {
            value
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        match (section, key.as_str()) {
            ("interface", "privatekey") => {
                check_key(value)?;
                private = Some(value.to_owned());
            }
            ("interface", "listenport") => {
                listen_port = value.parse().map_err(|_| format!("line {}: bad port", n + 1))?;
            }
            ("interface", "mtu") => mtu = value.parse().map_err(|_| format!("line {}: bad MTU", n + 1))?,
            ("interface", "address") => {
                for a in list() {
                    let (ip, prefix) = a.split_once('/').unwrap_or((&a, ""));
                    let addr: std::net::IpAddr = ip
                        .parse()
                        .map_err(|_| format!("line {}: {a} is not an address", n + 1))?;
                    let target = if addr.is_ipv6() { &mut v6 } else { &mut v4 };
                    let full = if addr.is_ipv6() { 128 } else { 32 };
                    let prefix = if prefix.is_empty() {
                        full
                    } else {
                        prefix
                            .parse()
                            .map_err(|_| format!("line {}: bad prefix in {a}", n + 1))?
                    };
                    target.method = IpMethod::Manual;
                    target.addresses.push((addr.to_string(), prefix));
                }
            }
            ("interface", "dns") => dns.extend(list()),
            // wg-quick's own hooks and routing table: not something NM runs.
            (
                "interface",
                "table" | "preup" | "postup" | "predown" | "postdown" | "saveconfig" | "fwmark",
            ) => {
                tracing::info!("wireguard import: {key} is ignored (NetworkManager has no such setting)");
                ignored.insert(key.to_owned());
            }
            ("peer", k) => {
                let p = peers.last_mut().expect("in a peer section");
                match k {
                    "publickey" => {
                        check_key(value)?;
                        p.public_key = value.to_owned();
                    }
                    "presharedkey" => {
                        check_key(value)?;
                        preshared.insert(peers.len() - 1, value.to_owned());
                    }
                    "allowedips" => p.allowed_ips.extend(list()),
                    "endpoint" => p.endpoint = value.to_owned(),
                    "persistentkeepalive" => {
                        p.keepalive = if value == "off" {
                            0
                        } else {
                            value
                                .parse()
                                .map_err(|_| format!("line {}: bad keepalive", n + 1))?
                        }
                    }
                    _ => return Err(format!("line {}: unknown key {key}", n + 1)),
                }
            }
            _ => return Err(format!("line {}: unknown key {key}", n + 1)),
        }
    }
    let private = private.ok_or("the file has no PrivateKey")?;
    if peers.is_empty() {
        return Err("the file has no [Peer]".into());
    }
    if peers.iter().any(|p| p.public_key.is_empty()) {
        return Err("a [Peer] has no PublicKey".into());
    }
    for d in dns {
        match d.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(_)) => v4.dns.push(d),
            Ok(std::net::IpAddr::V6(_)) => v6.dns.push(d),
            // wg-quick takes search domains here too; NM keeps them elsewhere.
            Err(_) => {
                tracing::info!("wireguard import: DNS search domain {d} is ignored");
                ignored.insert("DNS search domains".to_owned());
            }
        }
    }
    let public_key = public_key(&private).ok_or("bad PrivateKey")?;
    let wireguard_preshared = preshared
        .into_iter()
        .map(|(i, k)| (peers[i].public_key.clone(), k))
        .collect();
    Ok(Imported {
        ignored: ignored.into_iter().collect(),
        profile: Profile {
            id: name.to_owned(),
            interface: interface_name(name),
            kind: Kind::WireGuard {
                listen_port,
                mtu,
                peers,
            },
            autoconnect: false,
            ipv4: v4,
            ipv6: v6,
            ..Profile::default()
        },
        secrets: Secrets::with(|s| {
            s.wireguard_private_key = Some(private);
            s.wireguard_preshared = wireguard_preshared;
        }),
        public_key,
    })
}

/// Whether a file looks like a `wg-quick` config (it has an `[Interface]`).
pub fn looks_like_conf(text: &str) -> bool {
    text.lines().any(|l| l.trim().eq_ignore_ascii_case("[interface]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_file_says_and_the_profile_does_not_is_listed() {
        let key = base64(&[7u8; 32]);
        let text = format!(
            "[Interface]\nPrivateKey = {key}\nPostUp = true\nTable = off\nDNS = 10.0.0.1, corp.example\n\n[Peer]\nPublicKey = {key}\nAllowedIPs = 0.0.0.0/0\n"
        );
        let ignored = parse_conf("work", &text).unwrap().ignored;
        assert_eq!(ignored, ["DNS search domains", "postup", "table"]);
    }

    #[test]
    fn a_misplaced_padding_is_not_a_key() {
        for key in [
            "A".repeat(40) + "====",
            "AAAA====".to_owned() + &"A".repeat(35) + "=",
            "é".repeat(22),
        ] {
            assert!(check_key(&key).is_err(), "{key}");
        }
        // 44 bytes whose eighth is inside a character
        assert!(check_key(&("abcdefg".to_owned() + &"é".repeat(18) + "=")).is_err());
    }

    // RFC 7748's test vector (Alice).
    const ALICE_PRIVATE: &str = "dwdtCnMYpX08FsFyUbJmRd9ML4frwJkqsXf7pR25LCo=";
    const ALICE_PUBLIC: &str = "hSDwCYkwp1R0i33ctD73Wg2/Og0mOBr066SpjqqbTmo=";

    #[test]
    fn keys() {
        assert_eq!(public_key(ALICE_PRIVATE).unwrap(), ALICE_PUBLIC);
        assert!(check_key(ALICE_PUBLIC).is_ok());
        for bad in [
            "",
            "abc",
            "hSDwCYkwp1R0i33ctD73Wg2/Og0mOBr066SpjqqbTmo",
            "hSDwCYkwp1R0i33ctD73Wg2/Og0mOBr066SpjqqbTm!=",
            "hSDwCYkwp1R0i33ctD73Wg2/Og0mOBr066SpjqqbTmp=",
        ] {
            assert!(check_key(bad).is_err(), "{bad}");
        }
        let (private, public) = generate();
        assert_eq!(public_key(&private).unwrap(), public);
        assert_ne!(generate().0, private);
        assert_eq!(base64(b"hi!?"), "aGkhPw==");
    }

    #[test]
    fn a_wg_quick_file() {
        let conf = format!(
            "# from the provider\n[Interface]\nPrivateKey = {ALICE_PRIVATE}\nAddress = 10.2.0.2/32, fd00::2/128\nDNS = 10.2.0.1, vpn.lan\nPostUp = iptables -A ...\n\n[Peer]\nPublicKey = {ALICE_PUBLIC}\nPresharedKey = {ALICE_PUBLIC}\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = vpn.example:51820\nPersistentKeepalive = 25\n"
        );
        let i = parse_conf("my vpn (work)", &conf).unwrap();
        assert_eq!(i.public_key, ALICE_PUBLIC);
        assert_eq!(i.profile.interface, "myvpnwork");
        assert_eq!(i.profile.ipv4.addresses, vec![("10.2.0.2".to_string(), 32)]);
        assert_eq!(i.profile.ipv4.method, IpMethod::Manual);
        assert_eq!(i.profile.ipv4.dns, vec!["10.2.0.1".to_string()]);
        assert_eq!(i.profile.ipv6.addresses, vec![("fd00::2".to_string(), 128)]);
        let Kind::WireGuard { peers, .. } = &i.profile.kind else {
            panic!()
        };
        assert_eq!(peers[0].allowed_ips, vec!["0.0.0.0/0", "::/0"]);
        assert_eq!(peers[0].keepalive, 25);
        assert_eq!(i.secrets.wireguard_preshared[ALICE_PUBLIC], ALICE_PUBLIC);
        // and NM takes it
        let s = super::super::profiles::new_settings(&i.profile, &i.secrets).unwrap();
        assert!(s["wireguard"].contains_key("private-key"));
        let back = super::super::profiles::parse("", &s);
        assert_eq!(back.kind, i.profile.kind);
    }

    #[test]
    fn broken_files_say_why() {
        assert!(
            parse_conf("x", "[Interface]\nPrivateKey = nope\n")
                .unwrap_err()
                .contains("not a WireGuard key")
        );
        assert!(
            parse_conf("x", &format!("[Interface]\nPrivateKey = {ALICE_PRIVATE}\n"))
                .unwrap_err()
                .contains("[Peer]")
        );
        assert!(parse_conf("x", "[Wat]\n").is_err());
        assert!(looks_like_conf("[Interface]\n"));
        assert!(!looks_like_conf("client\nremote vpn.example 1194\n"));
        assert_eq!(interface_name("../.."), "....");
        assert_eq!(interface_name("///"), "wg0");
    }
}
