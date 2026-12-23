//! Loading, include merging and validation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::action::{Action, MaybeAction};
use super::binds::{Bind, BindValue, MouseBind};
use super::defaults::{base_binds, base_gesture_binds, base_mouse_binds};
use super::gesture::Gesture;
use super::keys::{KeyCombo, Modifiers};
use super::{Config, MAX_WORKSPACES, WorkspaceKind};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("reading {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("parsing {path}: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("include cycle through {0}")]
    IncludeCycle(PathBuf),
    #[error("{0}")]
    Invalid(String),
}

/// Where the config lives when no path is given.
pub fn default_path() -> Option<PathBuf> {
    let dirs = directories::BaseDirs::new()?;
    let dir = dirs.config_dir().join("hecate");
    let toml = dir.join("config.toml");
    let json = dir.join("config.json");
    if toml.exists() {
        Some(toml)
    } else if json.exists() {
        Some(json)
    } else {
        Some(toml)
    }
}

/// What a session starts with.
#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    /// The file to watch and reload, also when it could not be read just now.
    pub path: Option<PathBuf>,
    /// What had to be left out to get a config at all.
    pub error: Option<String>,
}

/// Load the config from `path`, or from the default location, or built-in defaults if
/// nothing exists. It always gets a config: a session has to start. An include that doesn't
/// parse, or that makes the config invalid, is left out whole (so a bad `shell.toml` doesn't
/// take the binds of the main file with it), and only a broken main file means defaults.
pub fn load(path: Option<&Path>) -> Loaded {
    let path = match path {
        Some(p) => Some(p.to_path_buf()),
        None => std::env::var_os("HECATE_CONFIG")
            .map(PathBuf::from)
            .or_else(default_path),
    };
    let (config, error) = match &path {
        Some(p) if p.exists() => match load_file(p) {
            Ok(config) => (config, None),
            Err(first) => match load_without_broken_includes(p) {
                Ok((config, left_out)) => (config, Some(left_out.join("\n"))),
                Err(_) => (Config::default(), Some(first.to_string())),
            },
        },
        Some(p) => {
            tracing::info!("no config at {}, using defaults", p.display());
            (Config::default(), None)
        }
        None => (Config::default(), None),
    };
    Loaded { config, path, error }
}

pub fn load_file(path: &Path) -> Result<Config, LoadError> {
    from_value(path, read_merged(path, None, &mut Vec::new())?)
}

/// The config at `path` as it would be without its includes named `include`.
pub fn load_file_without(path: &Path, include: &str) -> Result<Config, LoadError> {
    from_value(path, read_merged(path, Some(include), &mut Vec::new())?)
}

/// The config at `path` without the includes that break it, and why each had to go. As few as
/// possible are left out, and of two that don't go together the later one: the main file may
/// need one include, so it isn't tried alone first.
fn load_without_broken_includes(path: &Path) -> Result<(Config, Vec<String>), LoadError> {
    let main = parse_file(path)?;
    let mut stack = vec![path.canonicalize().unwrap_or_else(|_| path.to_path_buf())];
    let (mut found, mut left_out) = (Vec::new(), Vec::new());
    let mut leave_out = |inc: &Path, e: &LoadError| left_out.push(format!("left out {}: {e}", inc.display()));
    for inc in includes(path, &main) {
        let depth = stack.len();
        match read_merged(&inc, None, &mut stack) {
            Ok(value) => found.push((inc, value)),
            Err(e) => leave_out(&inc, &e),
        }
        stack.truncate(depth);
    }
    // A handful of files at most: past the eighth they can't be left out.
    let is_gone = |gone: u32, i: usize| i < 8 && gone & (1 << i) != 0;
    let without = |path: &Path, gone: u32| {
        let mut value = main.clone();
        for (_, included) in found.iter().enumerate().filter(|(i, _)| !is_gone(gone, *i)) {
            merge_file(&mut value, included.1.clone());
        }
        from_value(path, value)
    };
    // every way to leave some out, the fewest and the last first
    let mut ways: Vec<u32> = (0..1 << found.len().min(8)).collect();
    ways.sort_by_key(|gone| (gone.count_ones(), std::cmp::Reverse(*gone)));
    let good = ways
        .iter()
        .find_map(|gone| Some((*gone, without(path, *gone).ok()?)));
    let Some((gone, config)) = good else {
        return without(path, 0).map(|c| (c, Vec::new()));
    };
    for (i, (inc, _)) in found.iter().enumerate().filter(|(i, _)| is_gone(gone, *i)) {
        if let Err(e) = without(inc, gone & !(1 << i)) {
            leave_out(inc, &e);
        }
    }
    Ok((config, left_out))
}

fn from_value(path: &Path, value: serde_json::Value) -> Result<Config, LoadError> {
    let config: Config = serde_json::from_value(value).map_err(|e| LoadError::Parse {
        path: path.to_path_buf(),
        message: e.to_string(),
    })?;
    validate(&config)?;
    Ok(config)
}

/// Parse a config from a string (TOML), without includes.
pub fn from_toml_str(s: &str) -> Result<Config, LoadError> {
    let config: Config = toml::from_str(s).map_err(|e| LoadError::Parse {
        path: PathBuf::from("<string>"),
        message: e.to_string(),
    })?;
    validate(&config)?;
    Ok(config)
}

fn parse_file(path: &Path) -> Result<serde_json::Value, LoadError> {
    let text = std::fs::read_to_string(path).map_err(|source| LoadError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let parse_err = |message: String| LoadError::Parse {
        path: path.to_path_buf(),
        message,
    };
    if path.extension().is_some_and(|e| e == "json") {
        serde_json::from_str(&text).map_err(|e| parse_err(e.to_string()))
    } else {
        let v: toml::Value = toml::from_str(&text).map_err(|e| parse_err(e.to_string()))?;
        serde_json::to_value(v).map_err(|e| parse_err(e.to_string()))
    }
}

fn read_merged(
    path: &Path,
    without: Option<&str>,
    stack: &mut Vec<PathBuf>,
) -> Result<serde_json::Value, LoadError> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if stack.contains(&canonical) {
        return Err(LoadError::IncludeCycle(canonical));
    }
    stack.push(canonical);

    let mut value = parse_file(path)?;
    for inc in includes(path, &value) {
        if without.is_some_and(|name| inc.file_name().is_some_and(|f| f == name)) {
            continue;
        }
        let included = read_merged(&inc, without, stack)?;
        merge_file(&mut value, included);
    }

    stack.pop();
    Ok(value)
}

/// The files `value` (read from `path`) includes, in order, without the missing ones.
fn includes(path: &Path, value: &serde_json::Value) -> Vec<PathBuf> {
    let base_dir = path.parent().unwrap_or(Path::new("."));
    let mut found = Vec::new();
    let list = value.get("include").and_then(|v| v.as_array());
    for inc in list.into_iter().flatten().filter_map(|s| s.as_str()) {
        // absolute paths replace the directory
        let inc = base_dir.join(expand_tilde(inc));
        if inc.exists() {
            found.push(inc);
        } else {
            tracing::warn!("included config {} does not exist, skipping", inc.display());
        }
    }
    found
}

fn expand_tilde(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(p)
}

/// The tables whose values are one bind or action each. Most have key combos as keys.
const BIND_TABLES: [&str; 5] = [
    "binds",
    "shell_binds",
    "mouse_binds",
    "gesture_binds",
    "hot_corners",
];

/// Merge an included file into the file that includes it. As [`merge`], but a bind replaces
/// the whole bind on the same keys, however either file spells them: merged field by field,
/// `{ spawn = ... }` and `{ workspace = 3 }` make a bind with two actions, which is an error
/// for the whole config.
fn merge_file(base: &mut serde_json::Value, mut other: serde_json::Value) {
    for table in BIND_TABLES {
        let Some(serde_json::Value::Object(theirs)) = other.get(table) else {
            continue;
        };
        let combo = |k: &String| k.parse::<KeyCombo>().ok();
        let replaced: Vec<_> = theirs.keys().filter_map(combo).collect();
        if let Some(serde_json::Value::Object(ours)) = base.get_mut(table) {
            ours.retain(|k, _| !theirs.contains_key(k) && combo(k).is_none_or(|c| !replaced.contains(&c)));
        }
    }
    if let Some(o) = other.as_object_mut() {
        o.remove("include");
    }
    merge(base, other);
}

/// Tables merge recursively, everything else (arrays included) is replaced by `other`.
pub fn merge(base: &mut serde_json::Value, other: serde_json::Value) {
    match (base, other) {
        (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
            for (k, v) in b {
                if k == "include" {
                    continue;
                }
                match a.get_mut(&k) {
                    Some(existing) => merge(existing, v),
                    None => {
                        a.insert(k, v);
                    }
                }
            }
        }
        (a, b) => *a = b,
    }
}

pub fn validate(config: &Config) -> Result<(), LoadError> {
    let mut errors = Vec::new();

    let ws = &config.workspaces;
    if ws.count == 0 || ws.count > MAX_WORKSPACES {
        errors.push(format!(
            "workspaces.count must be 1..={MAX_WORKSPACES}, got {}",
            ws.count
        ));
    }
    if ws.min > MAX_WORKSPACES {
        errors.push(format!(
            "workspaces.min must be at most {MAX_WORKSPACES}, got {}",
            ws.min
        ));
    }
    if ws.kind == WorkspaceKind::Fixed && ws.names.len() > ws.count as usize {
        errors.push(format!(
            "workspaces.names has {} entries but count is {}",
            ws.names.len(),
            ws.count
        ));
    }

    for (section, binds) in [("binds", &config.binds), ("shell_binds", &config.shell_binds)] {
        for k in binds.keys() {
            if let Err(e) = k.parse::<KeyCombo>() {
                errors.push(format!("{section}.{k:?}: {e}"));
            }
        }
    }
    let release = &config.gaming.release_pointer_lock;
    if !release.is_empty()
        && let Err(e) = release.parse::<KeyCombo>()
    {
        errors.push(format!("gaming.release_pointer_lock {release:?}: {e}"));
    }
    for k in config.mouse_binds.keys() {
        if let Err(e) = k.parse::<KeyCombo>() {
            errors.push(format!("mouse_binds.{k:?}: {e}"));
        }
    }
    for k in config.gesture_binds.keys() {
        if let Err(e) = k.parse::<Gesture>() {
            errors.push(format!("gesture_binds.{k:?}: {e}"));
        }
    }

    for (name, timing) in &config.animations.curves {
        if let super::Timing::Steps(s) = timing
            && s.steps == 0
        {
            errors.push(format!("animations.curves.{name}: steps must be at least 1"));
        }
    }
    for (name, anim) in [
        ("window_open", &config.animations.window_open),
        ("window_close", &config.animations.window_close),
        ("window_move", &config.animations.window_move),
        ("border", &config.animations.border),
        ("layer_open", &config.animations.layer_open),
        ("layer_close", &config.animations.layer_close),
        ("workspace_switch", &config.animations.workspace_switch),
    ] {
        if config.animations.timing(&anim.curve).is_none() {
            errors.push(format!("animations.{name}.curve: unknown curve {:?}", anim.curve));
        }
        if anim.cell == 0 {
            errors.push(format!("animations.{name}.cell must be at least 1"));
        }
    }
    if config.animations.slowdown <= 0. {
        errors.push("animations.slowdown must be positive".into());
    }

    errors.extend(mirror_errors(config));

    let blobs = &config.background.blobs;
    if blobs.cell == 0 {
        errors.push("background.blobs.cell must be at least 1".into());
    }
    if blobs.density.is_nan() || blobs.density <= 0. {
        errors.push("background.blobs.density must be positive".into());
    }
    if blobs.count_min > blobs.count_max || blobs.count_max as usize > crate::render::blobs::MAX_BLOBS {
        errors.push(format!(
            "background.blobs: count_min <= count_max <= {} must hold",
            crate::render::blobs::MAX_BLOBS
        ));
    }
    if blobs.radius_max.is_nan() || blobs.radius_max < crate::render::blobs::RADIUS_MIN {
        errors.push(format!(
            "background.blobs.radius_max must be at least {}",
            crate::render::blobs::RADIUS_MIN
        ));
    }
    let speeds = (blobs.speed_min, blobs.speed_max);
    if speeds.0.is_nan() || speeds.1.is_nan() || speeds.0 <= 0. || speeds.0 > speeds.1 {
        errors.push("background.blobs: 0 < speed_min <= speed_max must hold".into());
    }
    if !(1..=240).contains(&blobs.fps) {
        errors.push("background.blobs.fps must be between 1 and 240".into());
    }

    const LAYER_ANIMATIONS: &[&str] = &[
        "none",
        "fade",
        "popin",
        "pixelate",
        "slide",
        "slide_top",
        "slide_bottom",
        "slide_left",
        "slide_right",
    ];
    for (i, rule) in config.layer_rules.iter().enumerate() {
        if let Some(ns) = &rule.matches.namespace
            && let Err(e) = regex::Regex::new(ns)
        {
            errors.push(format!("layer_rules[{i}].match.namespace: {e}"));
        }
        if let Some(super::LayerAnimation::Named(name)) = &rule.animation
            && !LAYER_ANIMATIONS.contains(&name.as_str())
        {
            errors.push(format!(
                "layer_rules[{i}].animation: unknown {name:?} (one of {})",
                LAYER_ANIMATIONS.join(", ")
            ));
        }
        if let Some(a) = rule.ignore_alpha
            && !(0.0..=1.0).contains(&a)
        {
            errors.push(format!("layer_rules[{i}].ignore_alpha must be 0..=1, got {a}"));
        }
    }
    for (i, rule) in config.window_rules.iter().enumerate() {
        for (field, pat) in [("app_id", &rule.matches.app_id), ("title", &rule.matches.title)] {
            if let Some(p) = pat
                && let Err(e) = glob::Pattern::new(p)
            {
                errors.push(format!("window_rules[{i}].match.{field}: {e}"));
            }
        }
    }

    for (name, out) in &config.outputs {
        if let Some(mode) = &out.mode
            && parse_mode(mode).is_none()
        {
            errors.push(format!(
                "outputs.{name:?}.mode: invalid mode {mode:?}, expected WxH or WxH@Hz"
            ));
        }
        if let Some(scale) = out.scale
            && !(0.25..=10.0).contains(&scale)
        {
            errors.push(format!("outputs.{name:?}.scale: {scale} out of range"));
        }
    }

    if config.border.width < 0. {
        errors.push("border.width must not be negative".into());
    }
    if config.border.label.offset < 0 {
        errors.push("border.label.offset must not be negative".into());
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(LoadError::Invalid(errors.join("\n")))
    }
}

/// `WxH` or `WxH@refresh` (refresh in Hz, decimals allowed).
pub fn parse_mode(s: &str) -> Option<(i32, i32, Option<f64>)> {
    let (size, refresh) = match s.split_once('@') {
        Some((size, r)) => (size, Some(r.trim().trim_end_matches("Hz").parse::<f64>().ok()?)),
        None => (s, None),
    };
    let (w, h) = size.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?, refresh))
}

/// A bind as one layer has it, and whether its keys do that: no later layer has them too.
#[derive(Debug, Clone, PartialEq)]
pub struct Layered<T> {
    pub source: &'static str,
    pub combo: KeyCombo,
    pub value: T,
    pub active: bool,
}

/// Every bind of `layers`, lowest first. The last one on the same keys is the active one,
/// however it spells them ("Mod+q", "Mod+Q" and, where `Mod` is Super, "Super+Q" collide).
fn layered<'a, T: Clone + 'a>(
    mod_key: Modifiers,
    layers: impl IntoIterator<Item = (&'static str, &'a BTreeMap<String, T>)>,
) -> Vec<Layered<T>> {
    let mut all: Vec<Layered<T>> = Vec::new();
    for (source, binds) in layers {
        for (k, value) in binds {
            let Ok(combo) = k.parse::<KeyCombo>() else {
                continue;
            };
            for lower in all.iter_mut().filter(|b| b.combo.same_keys(&combo, mod_key)) {
                lower.active = false;
            }
            all.push(Layered {
                source,
                combo,
                value: value.clone(),
                active: true,
            });
        }
    }
    all
}

/// Base binds (unless disabled), the shell's and the user's.
pub fn bind_layers(config: &Config, mod_key: Modifiers) -> Vec<Layered<BindValue>> {
    let base = config.default_binds.then(|| ("base", base_binds()));
    layered(
        mod_key,
        base.into_iter()
            .chain([("shell", &config.shell_binds), ("config", &config.binds)]),
    )
}

/// The binds in force. A `"none"` takes its keys from the layers below and binds nothing
/// itself.
pub fn resolved_binds(config: &Config, mod_key: Modifiers) -> Vec<Bind> {
    let mut binds: Vec<Bind> = bind_layers(config, mod_key)
        .into_iter()
        .filter(|b| b.active && !b.value.is_none())
        .map(|b| Bind {
            combo: b.combo,
            source: b.source.into(),
            value: b.value,
        })
        .collect();
    binds.sort_by_cached_key(|b| b.combo.to_string());
    binds
}

/// As [`bind_layers`], for mouse binds.
pub fn mouse_bind_layers(config: &Config, mod_key: Modifiers) -> Vec<Layered<MouseBind>> {
    let base = config.default_binds.then(|| ("base", base_mouse_binds()));
    layered(mod_key, base.into_iter().chain([("config", &config.mouse_binds)]))
}

pub fn resolved_mouse_binds(config: &Config, mod_key: Modifiers) -> Vec<(KeyCombo, MouseBind)> {
    let mut binds: Vec<_> = mouse_bind_layers(config, mod_key)
        .into_iter()
        .filter(|b| b.active)
        .map(|b| (b.combo, b.value))
        .collect();
    binds.sort_by_cached_key(|(combo, _)| combo.to_string());
    binds
}

/// The base gestures (unless disabled) overlaid with the user's, without those set to `"none"`.
pub fn resolved_gesture_binds(config: &Config) -> Vec<(Gesture, Action)> {
    let base = config
        .default_binds
        .then(base_gesture_binds)
        .into_iter()
        .flatten();
    let merged: BTreeMap<&String, &MaybeAction> = base.chain(&config.gesture_binds).collect();
    merged
        .into_iter()
        .filter_map(|(k, v)| Some((k.parse().ok()?, v.0.clone()?)))
        .collect()
}

/// `outputs.*.mirror`: `false` or another output's name, and no output in a loop of mirrors.
fn mirror_errors(config: &Config) -> Vec<String> {
    let mut errors = Vec::new();
    for (name, out) in &config.outputs {
        match &out.mirror {
            Some(super::MirrorOf::Off(true)) => {
                errors.push(format!("outputs.{name:?}.mirror: an output name, or false"))
            }
            Some(super::MirrorOf::Output(src)) if src.is_empty() => {
                errors.push(format!("outputs.{name:?}.mirror: an output name, or false"))
            }
            Some(super::MirrorOf::Output(src)) if src == name => {
                errors.push(format!("outputs.{name:?}.mirror: an output can't mirror itself"))
            }
            Some(super::MirrorOf::Output(_)) => {
                let mut seen = vec![name.as_str()];
                let mut cur = name.as_str();
                while let Some(next) = config
                    .outputs
                    .get(cur)
                    .and_then(|o| o.mirror.as_ref())
                    .and_then(|m| m.source())
                {
                    if seen.contains(&next) {
                        if next == name {
                            errors.push(format!(
                                "outputs.{name:?}.mirror: a loop of mirrors ({} -> {next})",
                                seen.join(" -> ")
                            ));
                        }
                        break;
                    }
                    seen.push(next);
                    cur = next;
                }
            }
            _ => {}
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../tests/example-config.toml");

    #[test]
    fn default_config_is_valid() {
        validate(&Config::default()).unwrap();
    }

    #[test]
    fn example_parses() {
        let c = from_toml_str(EXAMPLE).unwrap();
        assert_eq!(c.workspaces.count, 9);
        assert_eq!(c.border.radius.corners().top_left, 15.);
        assert!(!c.layer_rules.is_empty());
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(from_toml_str("[border]\nwidht = 2").is_err());
        assert!(from_toml_str("bogus = 1").is_err());
    }

    #[test]
    fn overview_section_parses() {
        let c = from_toml_str("[overview]\ngap = 8\n[animations.overview]\nstyle = \"pixelate\"").unwrap();
        assert_eq!(c.overview.gap, 8);
        assert_eq!(c.animations.overview.style, crate::config::AnimStyle::Pixelate);
        assert!(from_toml_str("[overview]\nbogus = 1").is_err());
    }

    #[test]
    fn workspace_limits() {
        assert!(from_toml_str("[workspaces]\ncount = 33").is_err());
        assert!(from_toml_str("[workspaces]\ncount = 0").is_err());
        assert!(from_toml_str("[workspaces]\ncount = 32").is_ok());
    }

    #[test]
    fn modes() {
        assert_eq!(parse_mode("2560x1080@200.007"), Some((2560, 1080, Some(200.007))));
        assert_eq!(parse_mode("1920x1080"), Some((1920, 1080, None)));
        assert_eq!(parse_mode("garbage"), None);
    }

    #[test]
    fn includes_merge() {
        let dir = std::env::temp_dir().join(format!("hecate-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "include = [\"extra.toml\", \"missing.toml\"]\n[border]\nwidth = 3\n[binds]\n\"Mod+A\" = \"close\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("extra.toml"),
            "[border]\nclip_content = false\n[binds]\n\"Mod+B\" = \"close\"\n",
        )
        .unwrap();
        let c = load_file(&dir.join("config.toml")).unwrap();
        assert_eq!(c.border.width, 3.);
        assert!(!c.border.clip_content);
        assert_eq!(c.binds.len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn user_binds_override_base() {
        let c = from_toml_str("[binds]\n\"Mod+q\" = \"kill\"").unwrap();
        let binds = resolved_binds(&c, Modifiers::SUPER);
        let q: Vec<_> = binds
            .iter()
            .filter(|b| b.combo.to_string() == "Mod+q" || b.combo.to_string() == "Mod+Q")
            .collect();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].source, "config");
    }

    #[test]
    fn shell_binds_sit_between_base_and_config() {
        let c = from_toml_str(
            "[shell_binds]\n\"Mod+J\" = \"close\"\n\"Mod+K\" = \"close\"\n[binds]\n\"Mod+K\" = \"kill\"",
        )
        .unwrap();
        let binds = resolved_binds(&c, Modifiers::SUPER);
        let source = |k: &str| {
            let combo: KeyCombo = k.parse().unwrap();
            binds.iter().find(|b| b.combo == combo).map(|b| b.source.clone())
        };
        assert_eq!(source("Mod+J").as_deref(), Some("shell"), "shell overrides base");
        assert_eq!(source("Mod+K").as_deref(), Some("config"), "yours override shell");
        assert_eq!(source("Mod+Q").as_deref(), Some("base"));
        assert!(from_toml_str("[shell_binds]\n\"Mod+Nope+X\" = \"close\"").is_err());
    }

    #[test]
    fn layer_rule_animation_names_are_checked() {
        let ok = "[[layer_rules]]\nmatch = { namespace = \"bar\" }\nanimation = \"slide_left\"";
        assert!(from_toml_str(ok).is_ok());
        let popin = "[[layer_rules]]\nanimation = { popin = 0.9 }";
        assert!(from_toml_str(popin).is_ok());
        assert!(from_toml_str("[[layer_rules]]\nanimation = \"pixelate\"").is_ok());
        let typo = "[[layer_rules]]\nanimation = \"slide-left\"";
        let err = from_toml_str(typo).unwrap_err().to_string();
        assert!(err.contains("slide-left"), "{err}");
        assert!(from_toml_str("[[layer_rules]]\nignore_alpha = 1.5").is_err());
    }

    /// A config directory of its own, removed when dropped.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str, files: &[(&str, &str)]) -> Dir {
            let dir = std::env::temp_dir().join(format!("hecate-load-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            for (f, text) in files {
                std::fs::write(dir.join(f), text).unwrap();
            }
            Dir(dir)
        }

        fn main(&self) -> PathBuf {
            self.0.join("config.toml")
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn action_at(config: &Config, key: &str) -> Option<serde_json::Value> {
        let combo: KeyCombo = key.parse().unwrap();
        resolved_binds(config, Modifiers::SUPER)
            .into_iter()
            .find(|b| b.combo == combo)
            .map(|b| serde_json::to_value(b.value).unwrap())
    }

    #[test]
    fn an_included_bind_replaces_the_whole_entry() {
        let d = Dir::new(
            "replace",
            &[
                (
                    "config.toml",
                    "include = [\"shell.toml\"]\n[binds]\n\"Mod+V\" = { spawn = [\"kitty\"] }\n\"Mod+B\" = { action = \"close\", allow_when_locked = true }\n[shell_binds]\n\"Mod+G\" = { workspace = 1 }\n",
                ),
                (
                    "shell.toml",
                    "[binds]\n\"Mod+V\" = { workspace = 3 }\n\"Mod+B\" = { action = \"kill\" }\n[shell_binds]\n\"Mod+G\" = { spawn_sh = \"x\" }\n",
                ),
            ],
        );
        let c = load_file(&d.main()).unwrap();
        assert_eq!(
            action_at(&c, "Mod+V"),
            Some(serde_json::json!({ "workspace": 3 }))
        );
        assert_eq!(
            action_at(&c, "Mod+G"),
            Some(serde_json::json!({ "spawn_sh": "x" }))
        );
        assert_eq!(
            action_at(&c, "Mod+B"),
            Some(serde_json::json!("kill")),
            "the flags of the replaced bind go with it"
        );
    }

    #[test]
    fn an_included_bind_replaces_another_spelling_of_its_keys() {
        // sorted by name, `Mod+v` would come after `Mod+V` and win
        let d = Dir::new(
            "spelling",
            &[
                (
                    "config.toml",
                    "include = [\"shell.toml\"]\n[binds]\n\"shift+Mod+v\" = \"close\"\n",
                ),
                ("shell.toml", "[binds]\n\"Mod+Shift+V\" = \"kill\"\n"),
            ],
        );
        let c = load_file(&d.main()).unwrap();
        assert_eq!(c.binds.len(), 1);
        assert_eq!(action_at(&c, "Mod+Shift+V"), Some(serde_json::json!("kill")));
    }

    #[test]
    fn none_takes_the_keys_from_every_lower_layer() {
        let c = from_toml_str(
            "[shell_binds]\n\"Mod+J\" = \"close\"\n[binds]\n\"Mod+J\" = \"none\"\n\"Mod+Q\" = \"none\"",
        )
        .unwrap();
        assert_eq!(action_at(&c, "Mod+J"), None);
        assert_eq!(action_at(&c, "Mod+Q"), None, "base binds too");
    }

    #[test]
    fn a_broken_include_costs_only_itself_at_login() {
        let main = "include = [\"good.toml\", \"shell.toml\"]\n[shell_binds]\n\"Mod+J\" = \"kill\"\n";
        let good = "[border]\nwidth = 7\n";
        for (name, broken) in [
            ("syntax", "[binds\n\"Mod+J\" = \"close\"\n"),
            ("keys", "[binds]\n\"Mod+Nope\" = \"close\"\n"),
            ("action", "[binds]\n\"Mod+J\" = \"nope\"\n"),
            ("value", "[workspaces]\ncount = 0\n"),
        ] {
            let d = Dir::new(
                name,
                &[("config.toml", main), ("good.toml", good), ("shell.toml", broken)],
            );
            let l = load(Some(&d.main()));
            assert_eq!(
                action_at(&l.config, "Mod+J"),
                Some(serde_json::json!("kill")),
                "{name}"
            );
            assert_eq!(
                l.config.border.width, 7.,
                "{name}: the other include still counts"
            );
            assert_eq!(
                l.path,
                Some(d.main()),
                "{name}: still watched, so a fix is picked up"
            );
            let e = l.error.expect(name);
            assert!(e.contains("shell.toml"), "{name}: {e}");
        }
    }

    #[test]
    fn a_broken_main_config_starts_with_defaults_and_stays_watched() {
        let d = Dir::new("main", &[("config.toml", "bogus = 1\n")]);
        let l = load(Some(&d.main()));
        assert_eq!(l.config, Config::default());
        assert_eq!(l.path, Some(d.main()));
        assert!(l.error.is_some());
    }

    #[test]
    fn a_good_config_loads_without_an_error() {
        let d = Dir::new("good", &[("config.toml", "[border]\nwidth = 7\n")]);
        let l = load(Some(&d.main()));
        assert_eq!(l.config.border.width, 7.);
        assert_eq!(l.error, None);
    }

    #[test]
    fn layers_keep_the_binds_that_lose() {
        let c = from_toml_str(
            "[shell_binds]\n\"Mod+Q\" = \"close\"\n[binds]\n\"Mod+q\" = \"none\"\n[mouse_binds]\n\"mod+mouseleft\" = { action = \"resize\" }",
        )
        .unwrap();
        let q: KeyCombo = "Mod+Q".parse().unwrap();
        let on_q: Vec<_> = bind_layers(&c, Modifiers::SUPER)
            .into_iter()
            .filter(|b| b.combo == q)
            .map(|b| (b.source, b.active, b.value.is_none()))
            .collect();
        assert_eq!(
            on_q,
            [
                ("base", false, false),
                ("shell", false, false),
                ("config", true, true)
            ]
        );
        // a mouse bind spelled another way is still the same bind
        let left: KeyCombo = "Mod+BTN_LEFT".parse().unwrap();
        let mouse = resolved_mouse_binds(&c, Modifiers::SUPER);
        let on_left: Vec<_> = mouse.iter().filter(|(k, _)| *k == left).collect();
        assert_eq!(on_left.len(), 1);
        assert_eq!(on_left[0].1.action, crate::config::action::Action::Resize);
    }

    #[test]
    fn super_is_mod_where_mod_is_super() {
        let c = from_toml_str(
            "[binds]\n\"Super+Q\" = \"none\"\n[mouse_binds]\n\"Super+BTN_LEFT\" = { action = \"resize\" }",
        )
        .unwrap();
        let keys = |combo: &str, mod_key| {
            let combo: KeyCombo = combo.parse().unwrap();
            let binds = resolved_binds(&c, mod_key).into_iter().map(|b| b.combo);
            let mouse = resolved_mouse_binds(&c, mod_key).into_iter().map(|b| b.0);
            binds.chain(mouse).filter(|c| *c == combo).count()
        };
        assert_eq!(keys("Mod+Q", Modifiers::SUPER), 0);
        assert_eq!(keys("Mod+BTN_LEFT", Modifiers::SUPER), 0);
        assert_eq!(keys("Super+BTN_LEFT", Modifiers::SUPER), 1);
        // nested, Mod is Alt and these are other keys
        assert_eq!(keys("Mod+Q", Modifiers::ALT), 1);
        assert_eq!(keys("Mod+BTN_LEFT", Modifiers::ALT), 1);
    }

    #[test]
    fn a_broken_include_goes_and_one_the_main_file_needs_stays() {
        let d = Dir::new(
            "needed",
            &[
                (
                    "config.toml",
                    "include = [\"a.toml\", \"b.toml\", \"c.toml\", \"needed.toml\"]\n[border]\nwidth = -1\n",
                ),
                ("a.toml", "[binds\n"),
                ("b.toml", "[binds]\n\"Mod+J\" = \"nope\"\n"),
                ("c.toml", "[workspaces]\ncount = 0\n"),
                (
                    "needed.toml",
                    "[border]\nwidth = 7\n[binds]\n\"Mod+K\" = \"center\"\n",
                ),
            ],
        );
        let l = load(Some(&d.main()));
        assert_eq!(l.config.border.width, 7.);
        assert_eq!(action_at(&l.config, "Mod+K"), Some(serde_json::json!("center")));
        let e = l.error.unwrap();
        assert_eq!(e.matches("left out ").count(), 3, "{e}");
        for file in ["a.toml", "b.toml", "c.toml"] {
            assert!(e.contains(file), "{file}: {e}");
        }
        assert!(!e.contains("needed.toml"), "{e}");
    }

    #[test]
    fn a_config_without_one_of_its_includes() {
        let d = Dir::new(
            "without",
            &[
                (
                    "config.toml",
                    "include = [\"shell.toml\", \"more.toml\"]\n[binds]\n\"Mod+J\" = \"close\"\n",
                ),
                ("shell.toml", "[binds]\n\"Mod+J\" = \"kill\"\n"),
                ("more.toml", "[binds]\n\"Mod+K\" = \"center\"\n"),
            ],
        );
        let c = load_file_without(&d.main(), "shell.toml").unwrap();
        assert_eq!(action_at(&c, "Mod+J"), Some(serde_json::json!("close")));
        assert_eq!(action_at(&c, "Mod+K"), Some(serde_json::json!("center")));
    }
}
