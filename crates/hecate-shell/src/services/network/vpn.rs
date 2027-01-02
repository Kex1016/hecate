//! VPN plugins and importing their files. WireGuard files are read here
//! ([`super::wireguard`]); every other kind goes through `nmcli connection import`, which runs
//! the plugin's own importer (OpenVPN's knows hundreds of `.ovpn` options and inline
//! certificates, so it isn't rewritten here).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// An NM VPN plugin installed on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    /// `openvpn`: what `nmcli connection import type` takes.
    pub name: String,
    /// `org.freedesktop.NetworkManager.openvpn`.
    pub service: String,
}

/// Where NM looks for plugins (NixOS links `networking.networkmanager.plugins` there).
const PLUGIN_DIRS: [&str; 2] = ["/etc/NetworkManager/VPN", "/usr/lib/NetworkManager/VPN"];

static TEST_PLUGIN_DIR: OnceLock<PathBuf> = OnceLock::new();
static TEST_NMCLI: OnceLock<PathBuf> = OnceLock::new();

#[cfg(test)]
pub fn set_test_paths(plugins: PathBuf, nmcli: PathBuf) {
    let _ = TEST_PLUGIN_DIR.set(plugins);
    let _ = TEST_NMCLI.set(nmcli);
}

fn nmcli() -> PathBuf {
    TEST_NMCLI.get().cloned().unwrap_or_else(|| "nmcli".into())
}

/// A plugin's `.name` file.
pub fn parse_plugin(text: &str) -> Option<Plugin> {
    let mut in_section = false;
    let (mut name, mut service) = (None, None);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_section = line == "[VPN Connection]";
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "name" => name = Some(v.trim().to_owned()),
                "service" => service = Some(v.trim().to_owned()),
                _ => {}
            }
        }
    }
    Some(Plugin {
        name: name?,
        service: service?,
    })
}

/// The installed plugins, by name.
pub fn plugins() -> Vec<Plugin> {
    let dirs: Vec<PathBuf> = match TEST_PLUGIN_DIR.get() {
        Some(d) => vec![d.clone()],
        None => PLUGIN_DIRS.iter().map(PathBuf::from).collect(),
    };
    let mut out: Vec<Plugin> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "name"))
        .filter_map(|e| parse_plugin(&std::fs::read_to_string(e.path()).ok()?))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// What kind of file this is, for import: `wireguard`, else the plugin to use.
pub fn guess_kind(path: &Path, text: &str) -> String {
    if super::wireguard::looks_like_conf(text) {
        return "wireguard".into();
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some("pcf") => "vpnc".into(),
        Some("sswan") => "strongswan".into(),
        _ => "openvpn".into(),
    }
}

/// `nmcli connection import type <kind> file <path>`; NM's new profile's UUID.
pub async fn nmcli_import(kind: &str, path: &Path) -> Result<String, String> {
    if !kind
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!("{kind} is not a VPN type"));
    }
    let out = tokio::process::Command::new(nmcli())
        .args(["--terse", "connection", "import", "type", kind, "file"])
        .arg(path)
        .stdin(std::process::Stdio::null())
        // when the caller stops waiting, so does nmcli
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("nmcli: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim().strip_prefix("Error: ").unwrap_or(err.trim());
        return Err(if err.is_empty() {
            format!("nmcli failed ({})", out.status)
        } else {
            err.to_owned()
        });
    }
    imported_uuid(&text).ok_or_else(|| format!("nmcli said: {}", text.trim()))
}

/// The UUID out of "Connection 'work' (5a1d...) successfully added."
pub fn imported_uuid(text: &str) -> Option<String> {
    let start = text.rfind('(')? + 1;
    let end = start + text[start..].find(')')?;
    let uuid = &text[start..end];
    (uuid.len() == 36 && uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')).then(|| uuid.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_files() {
        let p = parse_plugin(
            "[VPN Connection]\nname=openvpn\nservice=org.freedesktop.NetworkManager.openvpn\nprogram=/x\n\n[GNOME]\nauth-dialog=y\n",
        )
        .unwrap();
        assert_eq!(p.name, "openvpn");
        assert_eq!(p.service, "org.freedesktop.NetworkManager.openvpn");
        assert!(parse_plugin("[GNOME]\nname=x\n").is_none());
    }

    #[test]
    fn kinds_and_uuids() {
        assert_eq!(guess_kind(Path::new("a.conf"), "[Interface]\n"), "wireguard");
        assert_eq!(guess_kind(Path::new("a.conf"), "client\n"), "openvpn");
        assert_eq!(guess_kind(Path::new("a.ovpn"), "client\n"), "openvpn");
        assert_eq!(
            imported_uuid(
                "Connection 'my (work)' (5a1d2c3b-0000-4000-8000-0123456789ab) successfully added.\n"
            )
            .as_deref(),
            Some("5a1d2c3b-0000-4000-8000-0123456789ab")
        );
        assert!(imported_uuid("nothing").is_none());
    }
}
