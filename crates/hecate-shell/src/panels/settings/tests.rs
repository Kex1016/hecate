//! Tests of the settings panel: that the pages are the old QML app's (names and keys, frozen), that every key
//! exists, and that what the panel writes lands in the same files as before.

use std::collections::BTreeSet;
use std::sync::Arc;

use iced::keyboard::{self, Key, key::Named};
use serde_json::{Value, json};

use super::*;
use crate::config::Config;
use crate::core::panel::{Ctx, Panel};

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

/// The rows (`name`, `key`) of one page of the QML settings app, frozen when that app was
/// deleted (`fixtures/qml-rows.tsv`: page file stem, name, key).
fn qml_rows(stem: &str) -> BTreeSet<(String, String)> {
    include_str!("fixtures/qml-rows.tsv")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut c = l.split('\t');
            let (s, n, k) = (c.next()?, c.next()?, c.next()?);
            (s == stem).then(|| (n.to_owned(), k.to_owned()))
        })
        .collect()
}

fn file_of(id: &str) -> String {
    let mut words = id.split(' ').map(|w| {
        let mut c = w.chars();
        c.next()
            .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
            .unwrap_or_default()
    });
    words.by_ref().collect::<String>()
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
    assert_eq!(p.shortcuts(), &["settingsToggle", "tailscaleToggle"]);
    let _ = p.shortcut("settingsToggle", true, &ctx);
    assert!(p.open);
    let _ = p.shortcut("settingsToggle", false, &ctx);
    assert!(p.open, "release does nothing");
    let _ = p.shortcut("other", true, &ctx);
    assert!(p.open);
    let _ = p.shortcut("settingsToggle", true, &ctx);
    assert!(!p.open);
}

/// Mod+T (the Tailscale popup of the remote-play plan) is Ley's VPN page.
#[test]
fn tailscale_shortcut_opens_and_closes_the_vpn_page() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let _ = p.shortcut("tailscaleToggle", true, &ctx);
    assert!(p.open);
    assert_eq!(p.ley_page(), Some(LeyPage::Vpn));
    assert_eq!(p.zone, Zone::Page, "the page takes the keys");
    let _ = p.shortcut("tailscaleToggle", true, &ctx);
    assert!(!p.open);
    // Open on another page: it moves to the VPN page rather than closing.
    let _ = p.shortcut("settingsToggle", true, &ctx);
    p.page = LeyPage::Wifi.id().to_owned();
    let _ = p.shortcut("tailscaleToggle", true, &ctx);
    assert!(p.open);
    assert_eq!(p.ley_page(), Some(LeyPage::Vpn));
}

#[test]
fn the_cakeos_section_shows_only_on_cakeos() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let about = model::page_by_id("about").expect("an about page");
    let sections = |p: &Settings| -> Vec<String> {
        p.columns_of(about)
            .into_iter()
            .flatten()
            .filter_map(|e| match e {
                items::Entry::Section(s) => Some(s),
                _ => None,
            })
            .collect()
    };
    p.cakeos_installed = false;
    let off = sections(&p);
    assert!(!off.iter().any(|s| s == model::CAKEOS_SECTION), "{off:?}");
    assert!(
        off.iter().any(|s| s == "shell"),
        "the shell section stays: {off:?}"
    );
    p.cakeos_installed = true;
    assert!(sections(&p).iter().any(|s| s == model::CAKEOS_SECTION));
}

#[test]
fn open_network_lands_on_wifi_with_the_keys() {
    let ctx = ctx();
    let mut p = Settings::new(ctx.config.clone());
    let call = crate::ipc::Call::new("settings", "open", &["network"])
        .check()
        .unwrap();
    let _ = p.ipc(&call, &ctx);
    assert!(p.open && !p.home);
    assert_eq!(p.page, "wi-fi");
    assert_eq!(p.zone, Zone::Page, "Ley's pages take the keys at once");
    assert_eq!(p.ley_page(), Some(LeyPage::Wifi));
    // Esc with nothing open on the page: back to the rail, then ↓ walks the network pages
    press(&mut p, Key::Named(Named::Escape), &ctx);
    assert_eq!(p.zone, Zone::Rail);
    press(&mut p, Key::Named(Named::ArrowDown), &ctx);
    assert_eq!(p.page, "ethernet");
    press(&mut p, Key::Named(Named::Enter), &ctx);
    assert_eq!(p.zone, Zone::Page);
    // `open` with no page still just opens
    let mut q = Settings::new(ctx.config.clone());
    let call = crate::ipc::Call::new("settings", "open", &[]).check().unwrap();
    let _ = q.ipc(&call, &ctx);
    assert!(q.open);
    assert_eq!(q.zone, Zone::Rail);
}

#[test]
fn the_rail_meta_of_ley_pages_comes_from_ley() {
    let p = Settings::new(Arc::new(Config::default()));
    let bt = model::page_by_id("bluetooth").unwrap();
    assert_eq!(p.meta(bt), p.ley.meta("bluetooth"));
    assert!(model::is_network(model::page_by_id("vpn").unwrap()));
    assert!(!model::is_network(bt));
}

#[test]
fn the_recording_page_estimates_the_replay_buffer_from_its_edits() {
    let mut p = Settings::default();
    let text = p.info_text(model::Info::ReplayMemory);
    assert!(text.starts_with("about "), "{text}");
    assert!(text.ends_with("10 min would be 747 MiB"), "{text}");
    let at_30 = p.info_text(model::Info::ReplayMemory);
    p.shadow
        .insert("screenRecord.replay.seconds".into(), serde_json::json!(120));
    let at_120 = p.info_text(model::Info::ReplayMemory);
    assert_ne!(at_30, at_120);
    p.shadow
        .insert("screenRecord.codec".into(), serde_json::json!("av1"));
    assert_eq!(p.screen_record().codec, "av1");
    assert_eq!(p.meta(model::page_by_id("recording").unwrap()), "av1");
}

#[test]
fn a_held_d_is_one_d() {
    use iced::keyboard::key::{Code, Physical};
    let press = |c: &str, repeat: bool, status: event::Status| {
        super::keys(
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Character(c.into()),
                modified_key: Key::Character(c.into()),
                physical_key: Physical::Code(Code::KeyD),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::SHIFT,
                text: None,
                repeat,
            }),
            status,
            iced::window::Id::unique(),
        )
    };
    use event::Status::{Captured, Ignored};
    let release = |c: &str| {
        super::keys(
            iced::Event::Keyboard(keyboard::Event::KeyReleased {
                key: Key::Character(c.into()),
                modified_key: Key::Character(c.into()),
                physical_key: Physical::Code(Code::KeyD),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::SHIFT,
            }),
            Ignored,
            iced::window::Id::unique(),
        )
    };
    // The toolkit's own repeats say `repeat: false`.
    for repeat in [false, true] {
        let mut s = Settings::new(Arc::new(Config::default()));
        let mut new = |m: Option<Message>| {
            let Some(Message::KeyDown(key, _, captured, physical, repeat)) = m else {
                panic!("{m:?}")
            };
            s.new_press(&key, captured, &physical, repeat)
        };
        assert!(new(press("D", false, Ignored)));
        assert!(!new(press("D", repeat, Ignored)), "held ({repeat})");
        assert!(!new(press("d", repeat, Ignored)), "held, Shift let go ({repeat})");
        // In a text field it is only a letter, and moving with a held key still works.
        assert!(new(press("D", repeat, Captured)));
        assert!(new(press("j", repeat, Ignored)));
        let Some(Message::KeyUp(d)) = release("D") else {
            panic!()
        };
        s.held.release(&d);
        let Some(Message::KeyDown(key, _, captured, physical, repeat)) = press("D", false, Ignored) else {
            panic!()
        };
        assert!(s.new_press(&key, captured, &physical, repeat), "pressed again");
    }
}
