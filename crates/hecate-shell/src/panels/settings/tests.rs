//! Tests of the settings panel: that the pages are the QML's (names and keys), that every key
//! exists, and that what the panel writes lands in the same files as before.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use iced::keyboard::{self, Key, key::Named};
use serde_json::{Value, json};

use super::*;
use crate::config::Config;
use crate::core::panel::{Ctx, Panel};

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn qml_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../shell/end4-pC/modules/ii/settings/pages")
}

/// `(name, key)` of every `Set*` block with a `key:` or `hecateKey:` in a QML page.
fn qml_rows(file: &str) -> BTreeSet<(String, String)> {
    let text = std::fs::read_to_string(qml_dir().join(file)).expect("qml page");
    let mut out = BTreeSet::new();
    let (mut name, mut key) = (None::<String>, None::<String>);
    let flush = |name: &mut Option<String>, key: &mut Option<String>, out: &mut BTreeSet<_>| {
        if let (Some(n), Some(k)) = (name.take(), key.take()) {
            out.insert((n, k));
        }
        *name = None;
        *key = None;
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Set") && t.ends_with('{') {
            flush(&mut name, &mut key, &mut out);
        }
        let quoted = |prefix: &str| {
            t.strip_prefix(prefix)
                .and_then(|r| r.trim().strip_prefix('"'))
                .and_then(|r| r.strip_suffix('"'))
                .map(str::to_owned)
        };
        if let Some(n) = quoted("name:") {
            name = Some(n);
        }
        if let Some(k) = quoted("key:").or_else(|| quoted("hecateKey:")) {
            key = Some(k);
        }
    }
    flush(&mut name, &mut key, &mut out);
    out
}

fn file_of(id: &str) -> String {
    let mut words = id.split(' ').map(|w| {
        let mut c = w.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    });
    format!("{}Page.qml", words.by_ref().collect::<String>())
}

fn src_key(r: &model::Row) -> Option<&'static str> {
    match r.src {
        model::Src::Config(k) | model::Src::Hecate(k, _) => Some(k),
        model::Src::Own => None,
    }
}

#[test]
fn pages_match_the_qml_names_and_keys() {
    for page in model::PAGES {
        if !matches!(page.body, model::Body::Columns(_)) {
            continue;
        }
        let ours: BTreeSet<(String, String)> = model::rows_of(page)
            .into_iter()
            .filter_map(|(_, r)| src_key(&r).map(|k| (r.name.to_owned(), k.to_owned())))
            .collect();
        let theirs = qml_rows(&file_of(page.id));
        let missing: Vec<_> = theirs.difference(&ours).collect();
        let extra: Vec<_> = ours.difference(&theirs).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "page {}: missing from the port {missing:?}, not in the QML {extra:?}",
            page.id
        );
    }
}

#[test]
fn every_config_key_has_a_default() {
    let defaults = serde_json::to_value(Config::default()).unwrap();
    for page in model::PAGES {
        for (_, r) in model::rows_of(page) {
            if let model::Src::Config(k) = r.src {
                let found = hecate::lookup(&defaults, k);
                assert!(found.is_some(), "{} / {}: no default for {k}", page.id, r.name);
            }
        }
    }
}

#[test]
fn page_ids_are_unique_and_the_rail_hides_hecate_off_hecate() {
    let ids: BTreeSet<_> = model::PAGES.iter().map(|p| p.id).collect();
    assert_eq!(ids.len(), model::PAGES.len());
    assert!(
        model::pages(false)
            .iter()
            .all(|p| p.group != model::Group::Hecate)
    );
    assert!(model::pages(true).len() > model::pages(false).len());
}

#[test]
fn search_ranks_names_before_descriptions() {
    let hits = search::search("wallpaper", true, 10);
    assert!(!hits.is_empty());
    assert!(hits.windows(2).all(|w| w[0].score >= w[1].score));
    assert!(search::search("", true, 10).is_empty());
    assert!(search::search("zzzzqqqq", true, 10).is_empty());
}

#[test]
fn hecate_toml_never_writes_the_forbidden_tables() {
    let mut edits = std::collections::BTreeMap::new();
    edits.insert("mouse.sensitivity".to_owned(), json!(0.5));
    edits.insert("focus.followMouse".to_owned(), json!(true));
    let text = hecate::to_toml(&edits);
    assert!(text.contains("sensitivity"));
    assert!(text.contains("followMouse") || text.contains("follow"));
    for banned in ["border.", "animations.", "blur."] {
        assert!(
            !hecate::allowed(&format!("{banned}x")),
            "{banned} must stay hecate's"
        );
    }
}

#[test]
fn hecate_settings_roundtrip_through_files() {
    let dir = std::env::temp_dir().join(format!("hecate-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = hecate::Settings::new(dir.clone());
    s.loaded = true;
    assert!(s.set("mouse.sensitivity", json!(0.25)));
    assert!(!s.set("mouse.sensitivity", json!(0.25)), "no change, no write");
    assert!(!s.set("border.width", json!(3)), "the frame is not ours");
    let json: Value = serde_json::from_str(&std::fs::read_to_string(s.json_path()).unwrap()).unwrap();
    assert_eq!(json["mouse.sensitivity"], json!(0.25));
    assert!(s.toml_path().exists());
    assert!(s.unset("mouse.sensitivity"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn calendars_toml_roundtrips() {
    let accounts = vec![calendars::Account {
        id: "caldav-1".into(),
        kind: "caldav".into(),
        name: "work".into(),
        user: "me".into(),
        url: "https://dav.example/".into(),
        home: "https://dav.example/me/".into(),
        refresh: 15,
        calendars: vec![calendars::Calendar {
            href: "https://dav.example/me/cal/".into(),
            name: "events".into(),
            color: "#aabbcc".into(),
            shown: true,
            writable: true,
            components: vec!["VEVENT".into()],
        }],
    }];
    let text = calendars::to_toml(&accounts);
    assert_eq!(calendars::parse(&text), accounts);
    assert!(calendars::parse("").is_empty());
}

#[test]
fn caldav_calendar_list_is_read() {
    let xml = r#"<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="http://apple.com/ns/ical/">
<d:response><d:href>/me/cal/</d:href><d:propstat><d:prop>
<d:displayname>events</d:displayname>
<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
<a:calendar-color>#112233FF</a:calendar-color>
<c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set>
</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
<d:response><d:href>/me/</d:href><d:propstat><d:prop><d:displayname>home</d:displayname>
<d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
    let found = calendars::parse_calendars(xml, "https://dav.example/me/");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "events");
    assert_eq!(found[0].href, "https://dav.example/me/cal/");
    assert!(!found[0].reminders());
    assert_eq!(
        calendars::resolve("https://dav.example/me/", "/x/"),
        "https://dav.example/x/"
    );
}

#[test]
fn passwords_go_to_curl_on_stdin_not_the_command_line() {
    let cfg = calendars::curl_config(&[("user", Some("me:pa\"ss")), ("silent", None)]);
    assert!(cfg.contains("user = "));
    assert!(cfg.contains("\\\""));
    assert!(cfg.contains("silent"));
}

fn press(p: &mut Settings, key: Key, ctx: &Ctx) {
    let _ = p.key(key, keyboard::Modifiers::empty(), false, ctx);
}

#[test]
fn keys_walk_the_rail_into_a_page_and_back() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.set_open(true, &ctx);
    assert!(p.open);
    // Tab swaps the home screen for the settings pages.
    press(&mut p, Key::Named(Named::Tab), &ctx);
    assert!(!p.home);
    assert_eq!(p.zone, Zone::Rail);
    let first = p.page.clone();
    press(&mut p, Key::Named(Named::ArrowDown), &ctx);
    assert_ne!(p.page, first);
    press(&mut p, Key::Named(Named::ArrowRight), &ctx);
    assert_eq!(p.zone, Zone::Page);
    press(&mut p, Key::Named(Named::ArrowLeft), &ctx);
    assert_eq!(p.zone, Zone::Rail);
    // Typing starts the search; Escape ends it, then closes.
    press(&mut p, Key::Character("b".into()), &ctx);
    assert_eq!(p.zone, Zone::Search);
    press(&mut p, Key::Named(Named::Escape), &ctx);
    assert_ne!(p.zone, Zone::Search);
}

#[test]
fn ipc_and_shortcut_toggle_the_panel() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    assert_eq!(p.targets(), &["settings"]);
    assert_eq!(p.shortcuts(), &["settingsToggle"]);
    let _ = p.shortcut("settingsToggle", true, &ctx);
    assert!(p.open);
    let _ = p.shortcut("settingsToggle", false, &ctx);
    assert!(p.open, "release does nothing");
    let _ = p.shortcut("other", true, &ctx);
    assert!(p.open);
    let _ = p.shortcut("settingsToggle", true, &ctx);
    assert!(!p.open);
}
