//! `org.freedesktop.impl.portal.Settings`: what toolkits read to match the desktop.
//!
//! | Namespace | Key | Value | From |
//! | --- | --- | --- | --- |
//! | `org.freedesktop.appearance` | `color-scheme` | `u` 1 (prefer dark) | haiiro is dark only (decided 2026-12-12) |
//! | | `accent-color` | `(ddd)` haiiro pine | the design system's accent (`theme/haiiro.nix`, GTK's `accent_bg_color`) |
//! | | `contrast` | `u` 0/1 | the shell's `accessibility.strongerContrast` |
//! | | `reduced-motion` | `u` 0/1 | the shell's `motion.reduced` |
//! | `org.gnome.desktop.interface` | `text-scaling-factor` | `d` 1.5 or 2 | the shell's `accessibility.textSize`; not listed at normal size, so the toolkit's own value stands |
//! | `moe.haiiro.hecate` | `game-mode` | `b` | on while hecate's `animations.enable` is off |
//! | | `gamepad-mode` | `b` | the shell's gamepad service is in pad mode |
//!
//! `SettingChanged` fires when the shell's config file changes (watched), when hecate reloads
//! its config, and from a 2 s poll of the two that have no change event (`animations.enable`
//! set at runtime, the shell's pad mode). Nothing here needs the shell running: without it
//! `reduced-motion` still comes from its config and `gamepad-mode` is off.
//!
//! GTK's backend stays listed after ours for this interface (`hecate-portals.conf`), so its
//! `org.gnome.*` keys are still there; ours win for `org.freedesktop.appearance`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, interface};

use crate::PortalError;
use crate::compositor;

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

/// How often the values without a change event are read again.
pub const POLL: Duration = Duration::from_secs(2);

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

    /// Keep the values current: the shell's config file, hecate's events and the poll.
    pub fn watch(self: Arc<Self>, conn: Connection) {
        tokio::spawn(async move {
            let config = shell_config_path();
            let (tx, mut changed) = tokio::sync::mpsc::unbounded_channel::<()>();
            // Held for as long as the loop runs.
            let _watcher = watch_file(&config, tx);
            let mut events = compositor::events();
            let mut tick = tokio::time::interval(POLL);
            let mut config_seen: Option<SystemTime> = None;
            let mut reduced = read_reduced(&config);
            let mut access = read_accessibility(&config);
            loop {
                let game_mode = read_game_mode().await;
                let gamepad_mode = read_gamepad_mode().await;
                self.update(&conn, |v| {
                    v.reduced_motion = reduced;
                    (v.stronger_contrast, v.text_size) = access;
                    v.game_mode = game_mode;
                    v.gamepad_mode = gamepad_mode;
                })
                .await;
                tokio::select! {
                    _ = tick.tick() => {
                        // The watch can miss a file that didn't exist yet; the poll can't.
                        let mtime = std::fs::metadata(&config).and_then(|m| m.modified()).ok();
                        if mtime != config_seen {
                            config_seen = mtime;
                            reduced = read_reduced(&config);
                            access = read_accessibility(&config);
                        }
                    }
                    Some(()) = changed.recv() => {
                        while changed.try_recv().is_ok() {}
                        config_seen = std::fs::metadata(&config).and_then(|m| m.modified()).ok();
                        reduced = read_reduced(&config);
                        access = read_accessibility(&config);
                    }
                    Ok(_) = events.recv() => {}
                }
            }
        });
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

fn watch_file(
    path: &std::path::Path,
    tx: tokio::sync::mpsc::UnboundedSender<()>,
) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    let name = path.file_name()?.to_owned();
    let dir = path.parent()?.to_owned();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        if event.paths.iter().any(|p| p.file_name() == Some(&name)) {
            let _ = tx.send(());
        }
    })
    .ok()?;
    match watcher.watch(&dir, notify::RecursiveMode::NonRecursive) {
        Ok(()) => Some(watcher),
        Err(e) => {
            tracing::debug!("settings: watching {}: {e} (polling it)", dir.display());
            None
        }
    }
}

/// `motion.reduced` from the shell's config file; false when it can't be read.
pub fn read_reduced(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .map(|t| reduced_from_json(&t))
        .unwrap_or(false)
}

pub fn reduced_from_json(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.pointer("/motion/reduced").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

/// `accessibility.strongerContrast` and `accessibility.textSize` from the shell's config file;
/// off and normal when it can't be read.
pub fn read_accessibility(path: &std::path::Path) -> (bool, TextSize) {
    std::fs::read_to_string(path)
        .ok()
        .map(|t| accessibility_from_json(&t))
        .unwrap_or_default()
}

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

/// Game Mode: hecate's `animations.enable` is off. Off when hecate can't be asked.
pub async fn read_game_mode() -> bool {
    match compositor::get("animations.enable").await {
        Ok(v) => game_mode_from(&v),
        Err(_) => false,
    }
}

pub fn game_mode_from(animations_enable: &serde_json::Value) -> bool {
    animations_enable.as_bool() == Some(false)
}

/// Pad mode from the shell's `gamepad state`. Off without a shell.
pub async fn read_gamepad_mode() -> bool {
    match crate::shell::call("gamepad", "state", vec![]).await {
        Ok(crate::shell::Answer::Ok(Some(text))) => gamepad_from_state(&text),
        _ => false,
    }
}

pub fn gamepad_from_state(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.get("mode").and_then(|m| m.as_str()).map(|m| m == "pad"))
        .unwrap_or(false)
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
