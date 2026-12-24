//! The quick panel's toggles that no service owns yet: Game Mode, night light and
//! EasyEffects, and the VPN list's glue to Ley's network and Tailscale services. Each is what `QuickState.qml`, `Hyprsunset.qml`, `Vpn.qml` and
//! `EasyEffects.qml` did, as commands run on the services' runtime.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::support::{ok, out, run};
use crate::services::network::{self, tailscale};

// ── Game Mode ───────────────────────────────────────────────────────────────────────────

/// What Game Mode sets in hecate: set one by one, so a key a build doesn't know can't block
/// the rest.
pub const GAME_MODE_KEYS: [(&str, &str); 2] = [
    ("animations.enable", "false"),
    ("gaming.allow_tearing", "\"always\""),
];

pub fn game_mode_script(on: bool) -> String {
    GAME_MODE_KEYS
        .iter()
        .map(|(path, value)| {
            if on {
                format!("hecate msg set {path} '{value}'")
            } else {
                format!("hecate msg unset {path}")
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Says that Game Mode is on, and in which hecate. Animations off alone doesn't: the config may
/// turn them off, and Game Mode holds off the lock.
fn game_mode_file() -> Option<PathBuf> {
    let run = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(run).join("hecate-shell/game-mode"))
}

/// This hecate: its socket's name carries its pid. What Game Mode sets goes with it.
fn session() -> Option<OsString> {
    std::env::var_os("HECATE_SOCKET").filter(|s| !s.is_empty())
}

fn save_game_mode(file: &Path, session: &OsStr, on: bool) -> std::io::Result<()> {
    if on {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        return std::fs::write(file, session.as_bytes());
    }
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn game_mode_saved(file: &Path, session: &OsStr) -> bool {
    std::fs::read(file).is_ok_and(|b| b == session.as_bytes())
}

/// Pick up a Game Mode that outlived a shell restart: turned on here, in this hecate, and still
/// in effect there.
pub async fn game_mode_active() -> bool {
    let saved = game_mode_file()
        .zip(session())
        .is_some_and(|(file, session)| game_mode_saved(&file, &session));
    saved && ok("test \"$(hecate msg -j get animations.enable)\" = false".into()).await
}

pub async fn set_game_mode(on: bool) {
    if let Some((file, session)) = game_mode_file().zip(session())
        && let Err(e) = save_game_mode(&file, &session, on)
    {
        tracing::warn!("game mode: {}: {e}", file.display());
    }
    run(game_mode_script(on)).await;
}

// ── night light ─────────────────────────────────────────────────────────────────────────

/// niri and hecate warm the screen with `wlsunset` (wlr-gamma-control), as the QML shell did
/// (`WM.niriLike`); Hyprland has `hyprsunset`.
fn niri() -> bool {
    std::env::var_os("NIRI_SOCKET").is_some() || hecate()
}

fn hecate() -> bool {
    if std::env::var_os("HECATE_SOCKET").is_some() {
        return true;
    }
    ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP"]
        .iter()
        .any(|v| std::env::var(v).is_ok_and(|d| d.to_lowercase().contains("hecate")))
}

/// "HH:mm" as minutes since midnight.
pub fn minutes(hhmm: &str) -> Option<u32> {
    let (h, m) = hhmm.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Whether `t` lies between `from` and `to`, across midnight when `from` is later.
pub fn in_between(t: u32, from: u32, to: u32) -> bool {
    if from < to {
        t >= from && t <= to
    } else {
        t >= from || t <= to
    }
}

/// `light.night.automatic` (what `Hyprsunset.qml` did every minute): warm the screen between
/// `from` and `to`. Flipping the toggle by hand wins until the next change is past.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schedule {
    /// The minute of the day the toggle was flipped by hand.
    manual: Option<u32>,
}

impl Schedule {
    /// The toggle was flipped by hand at minute `now`.
    pub fn manual(&mut self, now: u32) {
        self.manual = Some(now);
    }

    /// `automatic` was turned on or off: the schedule decides again.
    pub fn reset(&mut self) {
        self.manual = None;
    }

    /// At minute `now`, with night light `on`: what it should be switched to, if anything.
    pub fn tick(&mut self, now: u32, on: bool, automatic: bool, from: &str, to: &str) -> Option<bool> {
        let (from, to) = (minutes(from)?, minutes(to)?);
        // it goes on at `from` and, `to` still being night, off the minute after that
        let changes = [from, (to + 1) % (24 * 60)];
        if let Some(set) = self.manual
            && set != now
            && changes.iter().any(|&m| m != set && in_between(m, set, now))
        {
            self.manual = None;
        }
        if !automatic || self.manual.is_some() {
            return None;
        }
        let want = in_between(now, from, to);
        (want != on).then_some(want)
    }
}

/// `hyprctl hyprsunset temperature` prints the current Kelvin, `6500` meaning off.
pub fn parse_temperature(output: &str) -> bool {
    let t = output.trim();
    !(t.is_empty() || t.starts_with("Couldn't") || t == "6500")
}

pub async fn night_active() -> bool {
    if niri() {
        return ok("pgrep -x wlsunset".into()).await;
    }
    out("hyprctl hyprsunset temperature".into())
        .await
        .is_some_and(|o| parse_temperature(&o))
}

pub async fn set_night(on: bool, kelvin: i64) {
    let script = if niri() {
        if on {
            format!(
                "pkill -x wlsunset; sleep 0.05; wlsunset -T {} -t {kelvin} -S 23:59 -s 00:00 -d 1 & disown",
                kelvin + 50
            )
        } else {
            "pkill -x wlsunset".to_owned()
        }
    } else if on {
        format!("pidof hyprsunset || hyprsunset & disown; sleep 0.3; hyprctl hyprsunset temperature {kelvin}")
    } else {
        "hyprctl hyprsunset identity".to_owned()
    };
    run(script).await;
}

pub async fn set_gamma(percent: i64) {
    if niri() {
        return;
    }
    run(format!(
        "pidof hyprsunset || hyprsunset & disown; sleep 0.3; hyprctl hyprsunset gamma {percent}"
    ))
    .await;
}

// ── EasyEffects ─────────────────────────────────────────────────────────────────────────

pub async fn easyeffects_available() -> bool {
    ok("command -v easyeffects || flatpak info com.github.wwmm.easyeffects > /dev/null 2>&1".into()).await
}

pub async fn easyeffects_active() -> bool {
    ok("pidof easyeffects || flatpak ps | grep com.github.wwmm.easyeffects > /dev/null 2>&1".into()).await
}

pub async fn set_easyeffects(on: bool) {
    run(if on {
        "easyeffects --hide-window --service-mode || flatpak run com.github.wwmm.easyeffects --hide-window --service-mode"
    } else {
        "pkill easyeffects || flatpak pkill com.github.wwmm.easyeffects"
    }
    .into())
    .await;
}

// ── VPN (Ley: NetworkManager's profiles and Tailscale) ──────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub uuid: String,
    pub wireguard: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vpn {
    pub profiles: Vec<Profile>,
    pub active: Vec<String>,
    /// The file chooser of an import is up.
    pub busy: bool,
}

impl Vpn {
    /// The VPN profiles of the network service's state (W1's, not `nmcli`'s).
    pub fn from_state(net: &network::State, busy: bool) -> Vpn {
        let mut v = Vpn {
            busy,
            ..Vpn::default()
        };
        for p in net.vpns() {
            if p.active {
                v.active.push(p.uuid.clone());
            }
            v.profiles.push(Profile {
                name: p.id.clone(),
                uuid: p.uuid.clone(),
                wireguard: matches!(p.kind, network::profiles::Kind::WireGuard { .. }),
            });
        }
        v
    }

    pub fn connected(&self) -> bool {
        self.active_profile().is_some()
    }

    pub fn active_profile(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| self.active.contains(&p.uuid))
    }
}

/// Whether Tailscale is there to show: a daemon that answers, logged in or not.
pub fn tailscale_present(ts: &tailscale::State) -> bool {
    ts.status.is_ready() && ts.backend != tailscale::Backend::NoState
}

/// Pick a WireGuard `.conf` or an OpenVPN `.ovpn` with kdialog or zenity; the network service
/// imports it.
pub async fn vpn_pick() -> Option<std::path::PathBuf> {
    let picked = out(
        "kdialog --getopenfilename \"$HOME\" '*.conf *.ovpn|VPN configs' 2>/dev/null || zenity --file-selection --file-filter='*.conf *.ovpn' 2>/dev/null"
            .into(),
    )
    .await
    .unwrap_or_default();
    let file = picked.trim();
    (!file.is_empty()).then(|| file.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_mode_sets_and_unsets_one_by_one() {
        assert_eq!(
            game_mode_script(true),
            "hecate msg set animations.enable 'false'; hecate msg set gaming.allow_tearing '\"always\"'"
        );
        assert_eq!(
            game_mode_script(false),
            "hecate msg unset animations.enable; hecate msg unset gaming.allow_tearing"
        );
    }

    #[test]
    fn game_mode_is_remembered_for_one_hecate() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hecate-shell/game-mode");
        let (now, next) = (OsStr::new("/run/hecate.1.sock"), OsStr::new("/run/hecate.2.sock"));
        assert!(!game_mode_saved(&file, now), "never turned on");
        save_game_mode(&file, now, false).unwrap();
        save_game_mode(&file, now, true).unwrap();
        assert!(game_mode_saved(&file, now), "a restarted shell finds it");
        assert!(!game_mode_saved(&file, next), "the next login starts without it");
        save_game_mode(&file, now, false).unwrap();
        assert!(!game_mode_saved(&file, now));
    }

    #[test]
    fn night_light_is_on_unless_it_reads_6500() {
        assert!(parse_temperature("4500\n"));
        assert!(!parse_temperature("6500\n"));
        assert!(!parse_temperature(""));
        assert!(!parse_temperature("Couldn't connect to hyprsunset"));
    }

    #[test]
    fn vpn_profiles_come_from_the_network_service() {
        use network::profiles::{Kind, Profile as P};
        let net = network::State {
            profiles: vec![
                P {
                    uuid: "u1".into(),
                    id: "home".into(),
                    kind: Kind::WireGuard {
                        listen_port: 0,
                        mtu: 0,
                        peers: vec![],
                    },
                    ..P::default()
                },
                P {
                    uuid: "u2".into(),
                    id: "wifi".into(),
                    kind: Kind::Wifi {
                        ssid: "wifi".into(),
                        hidden: false,
                        security: Default::default(),
                    },
                    active: true,
                    ..P::default()
                },
                P {
                    uuid: "u3".into(),
                    id: "work".into(),
                    kind: Kind::Vpn {
                        service: "org.freedesktop.NetworkManager.openvpn".into(),
                        remote: String::new(),
                    },
                    active: true,
                    ..P::default()
                },
            ],
            ..network::State::default()
        };
        let v = Vpn::from_state(&net, false);
        assert_eq!(v.profiles.len(), 2);
        assert_eq!(v.profiles[1].name, "work");
        assert!(v.profiles[0].wireguard && !v.profiles[1].wireguard);
        assert_eq!(v.active_profile().map(|p| p.uuid.as_str()), Some("u3"));
    }
}
