//! The quick panel's toggles that no service owns yet: Game Mode, night light, VPN profiles
//! and EasyEffects. Each is what `QuickState.qml`, `Hyprsunset.qml`, `Vpn.qml` and
//! `EasyEffects.qml` did, as commands run on the services' runtime.

use super::support::{ok, out, q, run};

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

/// Pick up a Game Mode that outlived a shell restart: animations off in the compositor.
pub async fn game_mode_active() -> bool {
    ok("test \"$(hecate msg -j get animations.enable)\" = false".into()).await
}

pub async fn set_game_mode(on: bool) {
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
/// `from` and `to`. Flipping the toggle by hand wins until the next `from` or `to` passes.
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
        if let Some(set) = self.manual
            && (in_between(from, set, now) || in_between(to, set, now))
            && set != now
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

// ── VPN (NetworkManager profiles) ───────────────────────────────────────────────────────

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
    /// A command is running.
    pub busy: bool,
}

impl Vpn {
    pub fn connected(&self) -> bool {
        self.active_profile().is_some()
    }

    pub fn active_profile(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| self.active.contains(&p.uuid))
    }
}

/// `nmcli -t` escapes `:` and `\` with a backslash.
pub fn split_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ':' => fields.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    fields.push(cur);
    fields
}

pub fn parse_vpn(text: &str) -> (Vec<Profile>, Vec<String>) {
    let (profiles, active) = text.split_once(":::ACTIVE").unwrap_or((text, ""));
    let profiles = profiles
        .lines()
        .filter_map(|line| {
            let f = split_fields(line);
            if f.len() < 3 || !(f[2] == "vpn" || f[2] == "wireguard") {
                return None;
            }
            Some(Profile {
                name: f[0].clone(),
                uuid: f[1].clone(),
                wireguard: f[2] == "wireguard",
            })
        })
        .collect();
    let active = active
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    (profiles, active)
}

pub async fn vpn_list() -> (Vec<Profile>, Vec<String>) {
    out("nmcli -t -f NAME,UUID,TYPE connection show; echo :::ACTIVE; nmcli -t -f UUID connection show --active".into())
        .await
        .map(|t| parse_vpn(&t))
        .unwrap_or_default()
}

/// Bring a profile up or down; a failure goes to `notify-send` as `Vpn.qml` did.
pub async fn vpn_run(args: String) {
    let script = format!(
        "err=$(nmcli {args} 2>&1 >/dev/null) || notify-send VPN \"${{err:-Connection failed}}\" -a Shell"
    );
    run(script).await;
}

pub fn vpn_up(uuid: &str) -> String {
    format!("connection up uuid {}", q(uuid))
}

pub fn vpn_down(uuid: &str) -> String {
    format!("connection down uuid {}", q(uuid))
}

pub fn vpn_delete(uuid: &str) -> String {
    format!("connection delete uuid {}", q(uuid))
}

/// Pick a file with kdialog or zenity and import it.
pub async fn vpn_import() {
    let picked = out(
        "kdialog --getopenfilename \"$HOME\" '*.conf *.ovpn|VPN configs' 2>/dev/null || zenity --file-selection --file-filter='*.conf *.ovpn' 2>/dev/null"
            .into(),
    )
    .await
    .unwrap_or_default();
    let file = picked.trim();
    if file.is_empty() {
        return;
    }
    let kind = if file.to_lowercase().ends_with(".ovpn") {
        "openvpn"
    } else {
        "wireguard"
    };
    vpn_run(format!("connection import type {kind} file {}", q(file))).await;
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
    fn night_light_is_on_unless_it_reads_6500() {
        assert!(parse_temperature("4500\n"));
        assert!(!parse_temperature("6500\n"));
        assert!(!parse_temperature(""));
        assert!(!parse_temperature("Couldn't connect to hyprsunset"));
    }

    #[test]
    fn nmcli_fields_unescape() {
        assert_eq!(
            split_fields(r"my\:vpn:uuid-1:vpn"),
            vec!["my:vpn", "uuid-1", "vpn"]
        );
    }

    #[test]
    fn only_vpn_profiles_are_listed() {
        let text = "home:u1:wireguard\nwifi:u2:802-11-wireless\nwork:u3:vpn\n:::ACTIVE\nu3\n";
        let (profiles, active) = parse_vpn(text);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[1].name, "work");
        assert!(profiles[0].wireguard && !profiles[1].wireguard);
        let v = Vpn {
            profiles,
            active,
            busy: false,
        };
        assert_eq!(v.active_profile().map(|p| p.uuid.as_str()), Some("u3"));
    }
}
