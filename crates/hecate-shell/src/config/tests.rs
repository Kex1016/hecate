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
}

#[test]
fn reads_qml_keys() {
    let s = store(json!({
        "bar": { "weather": { "useUSCS": true, "city": "Oslo" } },
        "time": { "format": "h:mm ap" },
        "audio": { "protection": { "maxAllowed": 80 } },
    }));
    let c = s.config();
    assert!(c.bar.weather.use_uscs);
    assert_eq!(c.bar.weather.city, "Oslo");
    assert_eq!(c.time.format, "h:mm ap");
    // An integer where Config.qml has a real.
    assert_eq!(c.audio.protection.max_allowed, 80.0);
}

#[test]
fn a_bad_key_costs_only_itself() {
    let s = store(json!({
        "bar": { "workspaces": { "shown": "many", "showNumberDelay": 500 } },
        "osd": { "timeout": 900 },
    }));
    let c = s.config();
    assert_eq!(c.bar.workspaces.shown, 10);
    assert_eq!(c.bar.workspaces.show_number_delay, 500);
    assert_eq!(c.osd.timeout, 900);
    let keys: Vec<&str> = s.warnings().iter().map(|w| w.key.as_str()).collect();
    assert!(keys.contains(&"bar.workspaces.shown"), "{keys:?}");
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
    s.set("bar.weather.enable", json!("true")).unwrap();
    s.set("osd.timeout", json!(" 1200 ")).unwrap();
    s.set("profile.displayName", json!("cakes")).unwrap();
    assert!(s.config().bar.weather.enable);
    assert_eq!(s.config().osd.timeout, 1200);
    assert_eq!(s.config().profile.display_name, "cakes");
    let again = Store::load(&path).unwrap();
    assert_eq!(again.config(), s.config());
    assert!(s.set("bar..x", json!(1)).is_err());
}

#[test]
fn set_replaces_a_non_object_parent() {
    let mut s = store(json!({ "bar": 5 }));
    s.path = tempfile::tempdir().unwrap().keep().join("c.json");
    s.set("bar.weather.enable", json!(true)).unwrap();
    assert!(s.config().bar.weather.enable);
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
    // empty is broken too: a file caught mid-write must not read as the defaults
    for empty in ["", "  \n"] {
        std::fs::write(&path, empty).unwrap();
        assert!(Store::load(&path).is_err(), "{empty:?}");
    }
}

#[test]
fn whole_numbers_are_written_without_a_point() {
    let s = store(json!({ "a": 1.0, "b": -2.0, "c": 0.35, "d": [3.0], "e": 7 }));
    assert_eq!(
        s.to_text(),
        "{\n    \"a\": 1,\n    \"b\": -2,\n    \"c\": 0.35,\n    \"d\": [\n        3\n    ],\n    \"e\": 7\n}\n"
    );
}

#[test]
fn a_write_replaces_the_file_whole_and_keeps_links_and_modes() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.json");
    let link = dir.path().join("config.json");
    std::fs::write(&real, "{}").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let before = std::fs::metadata(&real).unwrap().ino();
    let mut s = Store::load(&link).unwrap();
    s.set("osd.timeout", json!(900)).unwrap();
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    let after = std::fs::metadata(&real).unwrap();
    assert_ne!(after.ino(), before, "a new file renamed over the old one");
    assert_eq!(after.permissions().mode() & 0o777, 0o600);
    assert_eq!(Store::load(&real).unwrap().config().osd.timeout, 900);
    // nothing left beside it
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn the_qml_mixer_script_reads_as_the_sound_page() {
    let dead = "~/.config/hypr/hyprland/scripts/launch_first_available.sh \"pavucontrol-qt\" \"pavucontrol\"";
    let s = store(json!({ "apps": { "volumeMixer": dead } }));
    assert_eq!(s.config().apps.volume_mixer, "");
    assert_eq!(s.raw()["apps"]["volumeMixer"], dead, "the file is left as it is");
    let s = store(json!({ "apps": { "volumeMixer": "pwvucontrol" } }));
    assert_eq!(s.config().apps.volume_mixer, "pwvucontrol");
}

#[test]
fn the_qml_terminal_reads_as_seance() {
    let s = store(json!({ "apps": { "terminal": "kitty -1" } }));
    assert_eq!(s.config().apps.terminal, "hecate-seance");
    assert_eq!(
        s.raw()["apps"]["terminal"],
        "kitty -1",
        "the file is left as it is"
    );
    let s = store(json!({ "apps": { "terminal": "kitty" } }));
    assert_eq!(
        s.config().apps.terminal,
        "kitty",
        "a terminal somebody chose stays"
    );
}

#[test]
fn written_text_is_four_space_json() {
    let s = store(json!({ "osd": { "timeout": 10 } }));
    assert_eq!(
        s.to_text(),
        "{\n    \"osd\": {\n        \"timeout\": 10\n    }\n}\n"
    );
}

/// The file the old QML shell wrote on its first start (captured from it in headless hecate,
/// with the home directory replaced), frozen: every key it knew, with its default. The typed
/// config must read it with no warning, equal our defaults, and write it back unchanged, so a
/// default that drifts from a user's existing file fails here.
const QML_DEFAULTS: &str = include_str!("fixtures/qml-defaults.json");

#[test]
fn the_frozen_qml_era_file_reads_clean_and_writes_back_unchanged() {
    let raw: Value = serde_json::from_str(QML_DEFAULTS).unwrap();
    let s = store(raw);
    assert!(s.warnings().is_empty(), "{:?}", s.warnings());
    let mut expected = Config::default();
    expected.screen_record.save_path = "/home/alice/Videos".into();
    // changed since on purpose: a new install names the apps, an old file keeps its count
    expected.lock.notifications = "count".into();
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
    for key in ["useUSCS", "showNumberDelay", "monitorWallpapers"] {
        assert!(
            schema.contains(&format!("\"{key}\"")),
            "{key} missing from the schema"
        );
    }
}
