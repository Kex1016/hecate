//! `org.freedesktop.impl.portal.Settings`: what toolkits read to match the desktop.
//!
//! | Namespace | Key | Value | From |
//! | --- | --- | --- | --- |
//! | `org.freedesktop.appearance` | `color-scheme` | `u` 1 (prefer dark) | haiiro is dark only (decided 2026-12-12) |
//! | | `accent-color` | `(ddd)` haiiro pine | the design system's accent (`theme/haiiro.nix`, GTK's `accent_bg_color`) |
//! | | `contrast` | `u` 0/1 | the shell's `accessibility.strongerContrast` |
//! | | `reduced-motion` | `u` 0/1 | the shell's `motion.reduced` |
//! | `org.gnome.desktop.interface` | `text-scaling-factor` | `d` 1.5 or 2 | the shell's `accessibility.textSize`; not listed at normal size, so the toolkit's own value stands |
//! | `moe.haiiro.hecate` | `game-mode` | `b` | the shell's Game Mode: its state file names the running hecate, whose `animations.enable` is off |
//! | | `gamepad-mode` | `b` | the shell's gamepad service is in pad mode |
//!
//! `SettingChanged` fires when one of them changes, and nothing here runs on a timer: the
//! shell's config file is watched, hecate says when its settings changed (`ConfigReloaded`, for
//! `hecate msg set` too), and the shell holds a `gamepad waitMode` call open until its mode is
//! another one. Nothing here needs the shell running: without it the values from its config
//! still stand and `gamepad-mode` is off.
//!
//! GTK's backend stays listed after ours for this interface (`hecate-portals.conf`), so its
//! `org.gnome.*` keys are still there; ours win for `org.freedesktop.appearance`.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, interface};

use crate::PortalError;
use crate::{compositor, shell};
use files::FileWatch;

mod files;

pub const APPEARANCE: &str = "org.freedesktop.appearance";
pub const HECATE: &str = "moe.haiiro.hecate";
pub const INTERFACE_NS: &str = "org.gnome.desktop.interface";
pub const TEXT_SCALE: &str = "text-scaling-factor";

/// The shell's `accessibility.textSize`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TextSize {
    #[default]
    Normal,
    Large,
    Larger,
}

impl TextSize {
    pub fn factor(self) -> f64 {
        match self {
            TextSize::Normal => 1.0,
            TextSize::Large => 1.5,
            TextSize::Larger => 2.0,
        }
    }
}

/// haiiro's accent, `color-pine` (`#31748f`), as the spec's sRGB doubles.
pub const ACCENT: (f64, f64, f64) = (0x31 as f64 / 255.0, 0x74 as f64 / 255.0, 0x8f as f64 / 255.0);

/// The settings that can change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Values {
    pub reduced_motion: bool,
    pub stronger_contrast: bool,
    pub text_size: TextSize,
    pub game_mode: bool,
    pub gamepad_mode: bool,
}

impl Values {
    /// Every key, as (namespace, key, value).
    pub fn entries(&self) -> Vec<(&'static str, &'static str, OwnedValue)> {
        let mut entries = vec![
            (APPEARANCE, "color-scheme", OwnedValue::from(1u32)),
            (APPEARANCE, "accent-color", owned(Value::from(ACCENT))),
            (
                APPEARANCE,
                "contrast",
                OwnedValue::from(u32::from(self.stronger_contrast)),
            ),
            (
                APPEARANCE,
                "reduced-motion",
                OwnedValue::from(u32::from(self.reduced_motion)),
            ),
            (HECATE, "game-mode", OwnedValue::from(self.game_mode)),
            (HECATE, "gamepad-mode", OwnedValue::from(self.gamepad_mode)),
        ];
        if self.text_size != TextSize::Normal {
            entries.push(text_scale(self.text_size));
        }
        entries
    }

    /// The keys whose values differ between `self` and `new`.
    pub fn changed(&self, new: &Values) -> Vec<(&'static str, &'static str, OwnedValue)> {
        let old = self.entries();
        let mut changed: Vec<_> = new
            .entries()
            .into_iter()
            .filter(|n| !old.iter().any(|o| o.0 == n.0 && o.1 == n.1 && o.2 == n.2))
            .collect();
        // Back to normal: the key is no longer listed, so whoever listens is told 1 once.
        if self.text_size != TextSize::Normal && new.text_size == TextSize::Normal {
            changed.push(text_scale(TextSize::Normal));
        }
        changed
    }
}

fn text_scale(size: TextSize) -> (&'static str, &'static str, OwnedValue) {
    (INTERFACE_NS, TEXT_SCALE, owned(Value::from(size.factor())))
}

fn owned(v: Value<'_>) -> OwnedValue {
    OwnedValue::try_from(v).expect("no file descriptors in settings")
}

/// Whether `namespace` is asked for by `patterns` (`ReadAll`'s rule: none or "" match all,
/// a trailing `*` matches what starts with the rest).
pub fn matches(patterns: &[String], namespace: &str) -> bool {
    if patterns.is_empty() || patterns.iter().any(|p| p.is_empty()) {
        return true;
    }
    patterns.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => namespace.starts_with(prefix),
        None => p == namespace,
    })
}

/// The settings and who to tell when they change.
pub struct Settings {
    values: Mutex<Values>,
}

impl Settings {
    pub fn new() -> Arc<Settings> {
        Arc::new(Settings {
            values: Mutex::new(Values::default()),
        })
    }

    pub fn values(&self) -> Values {
        *self.values.lock().unwrap()
    }

    pub fn read_all(&self, namespaces: &[String]) -> HashMap<String, HashMap<String, OwnedValue>> {
        let mut out: HashMap<String, HashMap<String, OwnedValue>> = HashMap::new();
        for (ns, key, value) in self.values().entries() {
            if matches(namespaces, ns) {
                out.entry(ns.to_owned())
                    .or_default()
                    .insert(key.to_owned(), value);
            }
        }
        out
    }

    pub fn read(&self, namespace: &str, key: &str) -> Option<OwnedValue> {
        self.values()
            .entries()
            .into_iter()
            .find(|(n, k, _)| *n == namespace && *k == key)
            .map(|(_, _, v)| v)
    }

    /// Change the values and send `SettingChanged` for each key that moved.
    pub async fn update(&self, conn: &Connection, f: impl FnOnce(&mut Values)) {
        let changed = {
            let mut values = self.values.lock().unwrap();
            let old = *values;
            f(&mut values);
            old.changed(&values)
        };
        if changed.is_empty() {
            return;
        }
        let Ok(emitter) = SignalEmitter::new(conn, crate::PORTAL_PATH) else {
            return;
        };
        for (ns, key, value) in changed {
            tracing::debug!("settings: {ns} {key} = {value:?}");
            if let Err(e) = Interface::setting_changed(&emitter, ns, key, Value::from(value)).await {
                tracing::warn!("settings: SettingChanged: {e}");
            }
        }
    }

    /// Keep the values current for as long as Crossroads runs.
    pub fn watch(self: Arc<Self>, conn: Connection) {
        tokio::spawn(self.clone().follow_config(conn.clone()));
        tokio::spawn(self.clone().follow_game_mode(conn.clone()));
        tokio::spawn(self.follow_gamepad_mode(conn));
    }

    /// The values from the shell's config file.
    async fn follow_config(self: Arc<Self>, conn: Connection) {
        let path = shell_config_path();
        let watch = FileWatch::new(&path);
        if let Err(e) = &watch {
            tracing::warn!("settings: can't watch {}: {e}", path.display());
        }
        let mut watch = watch.ok();
        loop {
            if let Some(text) = read_config(&path) {
                self.update(&conn, |v| {
                    v.reduced_motion = reduced_from_json(&text);
                    (v.stronger_contrast, v.text_size) = accessibility_from_json(&text);
                })
                .await;
            }
            match &mut watch {
                Some(w) => w.changed().await,
                None => return,
            }
        }
    }

    /// Game Mode, read again when hecate says its settings changed.
    async fn follow_game_mode(self: Arc<Self>, conn: Connection) {
        use tokio::sync::broadcast::error::RecvError;
        let file = game_mode_file();
        let mut events = compositor::events();
        loop {
            let on = read_game_mode(&file).await;
            self.update(&conn, |v| v.game_mode = on).await;
            loop {
                match events.recv().await {
                    Ok(update) if may_change_game_mode(&update) => break,
                    Ok(_) => {}
                    // some were missed, this one perhaps among them
                    Err(RecvError::Lagged(_)) => break,
                    Err(RecvError::Closed) => return,
                }
            }
        }
    }

    /// Whether the shell is in gamepad mode, from the call it holds open. Without a shell (or one
    /// that doesn't know the call) it is off, until a new shell makes its socket.
    async fn follow_gamepad_mode(self: Arc<Self>, conn: Connection) {
        let socket = shell::socket_path();
        // The mode the shell said last; empty when it hasn't.
        let mut last = String::new();
        // While there is no shell to wait on. Made before the call that finds none, so a socket
        // made in between is not missed.
        let mut watch: Option<FileWatch> = None;
        loop {
            let answer = shell::call("gamepad", "waitMode", vec![last.clone()]).await;
            match answer {
                Ok(shell::Answer::Ok(Some(mode))) if mode != last => {
                    watch = None;
                    self.update(&conn, |v| v.gamepad_mode = mode == "pad").await;
                    last = mode;
                    continue;
                }
                other => tracing::debug!("settings: no gamepad mode: {other:?}"),
            }
            last.clear();
            self.update(&conn, |v| v.gamepad_mode = false).await;
            match &mut watch {
                None => match FileWatch::new(&socket) {
                    Ok(w) => watch = Some(w),
                    Err(e) => {
                        tracing::warn!("settings: can't watch {}: {e}", socket.display());
                        return;
                    }
                },
                Some(w) => {
                    w.changed().await;
                    // The socket is there a moment before the shell listens on it.
                    tokio::time::sleep(SETTLE).await;
                }
            }
        }
    }
}

/// From the shell's socket showing up to asking on it.
const SETTLE: Duration = Duration::from_millis(100);

/// Whether Game Mode may be another one after `update`. The shell writes its state file before it
/// changes hecate's settings, so the file needs no watch of its own.
fn may_change_game_mode(update: &compositor::Update) -> bool {
    match update {
        compositor::Update::Connected | compositor::Update::Disconnected => true,
        compositor::Update::Event(event) => matches!(**event, hecate_ipc::Event::ConfigReloaded { .. }),
    }
}

/// The shell's config file, as the shell finds it (`crates/hecate-shell/src/config`).
pub fn shell_config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("HECATE_SHELL_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config")
        });
    home.join("illogical-impulse").join("config.json")
}

/// The shell's config file: `{}` when there is none, `None` when it can't be read or isn't JSON
/// (half written, say), so that what was in force stays.
fn read_config(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<serde::de::IgnoredAny>(&text)
            .is_ok()
            .then_some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some("{}".into()),
        Err(_) => None,
    }
}

/// `motion.reduced` in the shell's config; false when it isn't there.
pub fn reduced_from_json(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.pointer("/motion/reduced").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

/// `accessibility.strongerContrast` and `accessibility.textSize` in the shell's config; off and
/// normal when they aren't there.
pub fn accessibility_from_json(text: &str) -> (bool, TextSize) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return Default::default();
    };
    let strong = v
        .pointer("/accessibility/strongerContrast")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let size = match v
        .pointer("/accessibility/textSize")
        .and_then(serde_json::Value::as_str)
    {
        Some("large") => TextSize::Large,
        Some("larger") => TextSize::Larger,
        _ => TextSize::Normal,
    };
    (strong, size)
}

/// The shell's Game Mode state (`game_mode_file` in its `panels/quick/toggles.rs`): there while
/// Game Mode is on, holding the socket of the hecate it was turned on in.
fn game_mode_file() -> PathBuf {
    crate::runtime_dir().join("hecate-shell/game-mode")
}

/// Game Mode is on when the state `file` names a hecate that is still there and has its
/// animations off. Animations off alone doesn't say it: the config may turn them off.
pub async fn read_game_mode(file: &Path) -> bool {
    let Ok(socket) = tokio::fs::read(file).await else {
        return false;
    };
    let socket = PathBuf::from(OsString::from_vec(socket));
    compositor::get(&socket, "animations.enable")
        .await
        .is_ok_and(|v| v.as_bool() == Some(false))
}

/// The D-Bus face of [`Settings`].
pub struct Interface(pub Arc<Settings>);

#[interface(name = "org.freedesktop.impl.portal.Settings")]
impl Interface {
    fn read_all(&self, namespaces: Vec<String>) -> HashMap<String, HashMap<String, OwnedValue>> {
        self.0.read_all(&namespaces)
    }

    fn read(&self, namespace: &str, key: &str) -> Result<OwnedValue, PortalError> {
        self.0
            .read(namespace, key)
            .ok_or_else(|| PortalError::NotFound(format!("no setting {namespace} {key}")))
    }

    #[zbus(signal)]
    async fn setting_changed(
        emitter: &SignalEmitter<'_>,
        namespace: &str,
        key: &str,
        value: Value<'_>,
    ) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}
