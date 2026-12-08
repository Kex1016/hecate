use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;

fn store(v: Value) -> Store {
    Store::from_value(PathBuf::from("/nonexistent/config.json"), v)
}

#[test]
fn empty_file_is_the_defaults() {
    let s = store(json!({}));
    assert_eq!(**s.config(), Config::default());
    assert!(s.warnings().is_empty());
    assert_eq!(s.config().bar.workspaces.shown, 10);
    assert_eq!(s.config().tray.pinned_items, vec![json!("Fcitx")]);
    assert!(s.config().native_shell.panels.is_empty());
}

#[test]
fn reads_qml_keys() {
    let s = store(json!({
        "bar": { "weather": { "enableGPS": false, "useUSCS": true, "city": "Oslo" } },
        "nativeShell": { "panels": ["bar", "osd"] },
        "time": { "format": "h:mm ap" },
        "audio": { "protection": { "maxAllowed": 80 } },
    }));
    let c = s.config();
    assert!(!c.bar.weather.enable_gps);
    assert!(c.bar.weather.use_uscs);
    assert_eq!(c.bar.weather.city, "Oslo");
    assert_eq!(c.native_shell.panels, ["bar", "osd"]);
    assert_eq!(c.time.format, "h:mm ap");
    // An integer where Config.qml has a real.
    assert_eq!(c.audio.protection.max_allowed, 80.0);
}

#[test]
fn a_bad_key_costs_only_itself() {
    let s = store(json!({
        "bar": { "workspaces": { "shown": "many", "showNumberDelay": 500 } },
        "osd": { "timeout": 900 },
        "nativeShell": { "panels": "bar" },
    }));
    let c = s.config();
    assert_eq!(c.bar.workspaces.shown, 10);
    assert_eq!(c.bar.workspaces.show_number_delay, 500);
    assert_eq!(c.osd.timeout, 900);
    assert!(c.native_shell.panels.is_empty());
    let keys: Vec<&str> = s.warnings().iter().map(|w| w.key.as_str()).collect();
    assert!(keys.contains(&"bar.workspaces.shown"), "{keys:?}");
    assert!(keys.contains(&"nativeShell.panels"), "{keys:?}");
    // The file itself keeps what the user wrote.
    assert_eq!(s.raw()["bar"]["workspaces"]["shown"], "many");
}

#[test]
fn not_an_object_is_the_defaults_with_a_warning() {
    let s = store(json!([1, 2]));
    assert_eq!(**s.config(), Config::default());
    assert_eq!(s.warnings().len(), 1);
}

#[test]
fn unknown_and_legacy_keys_survive_a_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let original = json!({
        "settings": { "style": "default", "collapsedSections": ["a"] },
        "background": { "lockWall": "/x.png", "mode": "wallpaper" },
        "light": { "antiFlashbang": { "enable": true } },
        "someFutureKey": 3,
    });
    std::fs::write(&path, original.to_string()).unwrap();
    let mut s = Store::load(&path).unwrap();
    assert_eq!(s.config().background.mode, "wallpaper");
    assert_eq!(s.config().background.extra["lockWall"], "/x.png");
    s.set("osd.timeout", json!(2000)).unwrap();
    let back: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(back["settings"], original["settings"]);
    assert_eq!(back["background"]["lockWall"], "/x.png");
    assert_eq!(back["light"]["antiFlashbang"]["enable"], true);
    assert_eq!(back["someFutureKey"], 3);
    assert_eq!(back["osd"]["timeout"], 2000);
    // Only what was set was added: no defaults written out.
    assert!(back.get("bar").is_none());
}

#[test]
fn set_follows_set_nested_value() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sub").join("config.json");
    let mut s = Store::load(&path).unwrap();
    s.set("bar.autoHide.enable", json!("true")).unwrap();
    s.set("osd.timeout", json!(" 1200 ")).unwrap();
    s.set("profile.displayName", json!("cakes")).unwrap();
    s.set("nativeShell.panels", json!(["probe"])).unwrap();
    assert!(s.config().bar.auto_hide.enable);
    assert_eq!(s.config().osd.timeout, 1200);
    assert_eq!(s.config().profile.display_name, "cakes");
    assert_eq!(s.config().native_shell.panels, ["probe"]);
    let again = Store::load(&path).unwrap();
    assert_eq!(again.config(), s.config());
    assert!(s.set("bar..x", json!(1)).is_err());
}

#[test]
fn set_replaces_a_non_object_parent() {
    let mut s = store(json!({ "bar": 5 }));
    s.path = tempfile::tempdir().unwrap().keep().join("c.json");
    s.set("bar.autoHide.enable", json!(true)).unwrap();
    assert!(s.config().bar.auto_hide.enable);
}

#[test]
fn get_falls_back_to_defaults() {
    let s = store(json!({ "osd": { "timeout": 10 } }));
    assert_eq!(s.get("osd.timeout"), Some(json!(10)));
    assert_eq!(s.get("bar.workspaces.shown"), Some(json!(10)));
    assert_eq!(s.get("nope.nothing"), None);
}

#[test]
fn broken_json_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, "{ not json").unwrap();
    assert!(Store::load(&path).is_err());
    std::fs::write(&path, "  \n").unwrap();
    assert_eq!(**Store::load(&path).unwrap().config(), Config::default());
}

#[test]
fn written_text_is_four_space_json() {
    let s = store(json!({ "osd": { "timeout": 10 } }));
    assert_eq!(
        s.to_text(),
        "{\n    \"osd\": {\n        \"timeout\": 10\n    }\n}\n"
    );
}

/// The file the QML shell writes on its first start (captured from it in headless hecate,
/// with the home directory replaced).
const QML_DEFAULTS: &str = include_str!("fixtures/qml-defaults.json");

#[test]
fn the_qml_shells_own_file_reads_clean_and_writes_back_unchanged() {
    let raw: Value = serde_json::from_str(QML_DEFAULTS).unwrap();
    let s = store(raw);
    assert!(s.warnings().is_empty(), "{:?}", s.warnings());
    let mut expected = Config::default();
    expected.screen_record.save_path = "/home/alice/Videos".into();
    // Everything typed equals our defaults; the legacy keys sit in `extra`.
    let mut typed = (**s.config()).clone();
    strip_extra(&mut typed);
    assert_eq!(typed, expected);
    assert_eq!(s.to_text(), QML_DEFAULTS);
}

/// Clear every `extra` map, to compare the typed part only.
fn strip_extra(c: &mut Config) {
    let mut v = serde_json::to_value(&*c).unwrap();
    let typed = serde_json::to_value(Config::default()).unwrap();
    fn keep(v: &mut Value, shape: &Value) {
        if let (Value::Object(m), Value::Object(s)) = (v, shape) {
            m.retain(|k, _| s.contains_key(k));
            for (k, sub) in m.iter_mut() {
                keep(sub, &s[k]);
            }
        }
    }
    keep(&mut v, &typed);
    *c = serde_json::from_value(v).unwrap();
}

#[test]
fn schema_names_the_qml_keys() {
    let schema = json_schema().to_string();
    for key in [
        "enableGPS",
        "useUSCS",
        "autoHide",
        "nativeShell",
        "panels",
        "monitorWallpapers",
    ] {
        assert!(
            schema.contains(&format!("\"{key}\"")),
            "{key} missing from the schema"
        );
    }
}

// ── Config.qml itself ────────────────────────────────────────────────────────────────────

/// Config.qml's keys that this version leaves untyped on purpose (Config.qml marks them
/// "Legacy"). They stay in `extra`.
const LEGACY: &[&str] = &[
    "light.antiFlashbang.enable",
    "background.lockWall",
    "background.widgetsLocked",
    "background.showGrid",
    "lock.useHyprlock",
    "language.ui",
    "settings.style",
    "settings.collapsedSections",
    "wallpaperSelector.closeAfterSelection",
    "wallpaperSelector.sortMode",
    "windows.showTitlebar",
    "windows.centerTitle",
];

/// Config.qml's defaults that aren't literals (a path the QML shell works out at start).
const COMPUTED: &[&str] = &["screenRecord.savePath"];

fn config_qml() -> Option<String> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../shell/end4-pC/modules/common/Config.qml");
    std::fs::read_to_string(path).ok()
}

/// Read Config.qml's JsonAdapter: every `property <type> <name>: <literal>` under nested
/// `JsonObject`s, as dotted keys. Good enough for that one file, not for QML in general.
fn qml_defaults(src: &str) -> BTreeMap<String, Option<Value>> {
    let body = &src[src.find("JsonAdapter {").expect("JsonAdapter")..];
    let mut stack: Vec<String> = Vec::new();
    let mut out = BTreeMap::new();
    let mut depth = 0usize;
    // depth at which each stack entry was opened
    let mut opened: Vec<usize> = Vec::new();
    for raw in body.lines() {
        let line = raw.split(" //").next().unwrap_or("").trim();
        if line.starts_with("//") || line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("property JsonObject ") {
            let name = rest.split(':').next().unwrap().trim().to_owned();
            stack.push(name);
            depth += line.matches('{').count();
            opened.push(depth);
            depth -= line.matches('}').count();
            continue;
        }
        if let Some(rest) = line.strip_prefix("property ") {
            let (decl, value) = rest.split_once(':').expect("property with a value");
            let name = decl.split_whitespace().last().unwrap();
            let mut key = stack.clone();
            key.push(name.to_owned());
            out.insert(key.join("."), literal(value.trim()));
        }
        depth += line.matches('{').count();
        let closes = line.matches('}').count();
        for _ in 0..closes {
            if opened.last() == Some(&depth) {
                opened.pop();
                stack.pop();
            }
            depth = depth.saturating_sub(1);
        }
    }
    out
}

fn literal(v: &str) -> Option<Value> {
    let v = v.trim_end_matches(';').trim();
    if v == "({})" {
        return Some(json!({}));
    }
    if let Some(inner) = v.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
        return Some(Value::String(inner.to_owned()));
    }
    serde_json::from_str(v).ok()
}

fn leaves(v: &Value, prefix: &str, out: &mut BTreeMap<String, Value>) {
    match v {
        Value::Object(m) if !m.is_empty() => {
            for (k, v) in m {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                leaves(v, &key, out);
            }
        }
        _ => {
            out.insert(prefix.to_owned(), v.clone());
        }
    }
}

#[test]
fn defaults_match_config_qml() {
    let Some(src) = config_qml() else {
        eprintln!("Config.qml not in the build sources; skipped");
        return;
    };
    let qml = qml_defaults(&src);
    assert!(qml.len() > 100, "parsed only {} keys", qml.len());
    let mut ours = BTreeMap::new();
    leaves(&serde_json::to_value(Config::default()).unwrap(), "", &mut ours);
    // `launcher.aliases` is an empty object: a leaf on both sides.
    let mut problems = Vec::new();
    for (key, value) in &ours {
        if key.starts_with("nativeShell.") {
            continue;
        }
        match qml.get(key) {
            None => problems.push(format!("{key}: not in Config.qml")),
            Some(_) if COMPUTED.contains(&key.as_str()) => {}
            Some(None) => problems.push(format!("{key}: Config.qml's default isn't a literal")),
            Some(Some(q)) => {
                let same = match (q, value) {
                    (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
                    (a, b) => a == b,
                };
                if !same {
                    problems.push(format!("{key}: Config.qml {q}, ours {value}"));
                }
            }
        }
    }
    for key in qml.keys() {
        if !ours.contains_key(key) && !LEGACY.contains(&key.as_str()) {
            problems.push(format!(
                "{key}: in Config.qml, not typed and not listed as legacy"
            ));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn config_qml_declares_the_native_switch() {
    let Some(src) = config_qml() else {
        return;
    };
    let qml = qml_defaults(&src);
    assert_eq!(qml.get("nativeShell.panels"), Some(&Some(json!([]))));
}
