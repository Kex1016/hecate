use serde_json::{Value, json};

use super::devices::{Device, Kind};
use super::*;
use crate::panels::settings::items::{Control, Op, Setting, walk};
use crate::panels::settings::source::{Mark, Nix};

fn device(name: &str, kind: Kind) -> Device {
    Device {
        name: name.into(),
        kind,
        keyboard: false,
        direct: false,
    }
}

fn settings(effective: Value) -> (Settings, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::new(Default::default());
    let mut s = Settings::new(ctx.config.clone());
    s.hecate = hecate::Settings::new(dir.path().to_owned());
    s.hecate.load();
    s.hecate.effective = effective;
    (s, dir)
}

fn page(devices: &[Device]) -> State {
    State {
        devices: devices.to_vec(),
        ..State::default()
    }
}

fn used(state: &mut State, settings: &mut Settings, key: &str, what: Use) {
    let ctx = Ctx::new(Default::default());
    let _ = state.used(settings, key, what, &ctx);
}

fn find(cols: &[Column], id: &str) -> Setting {
    walk(cols)
        .into_iter()
        .find(|s| s.id == id)
        .unwrap_or_else(|| panic!("no row {id}"))
        .clone()
}

fn toml(s: &Settings) -> String {
    std::fs::read_to_string(s.hecate.toml_path()).unwrap()
}

#[test]
fn a_touchpad_gets_its_section_and_swipes() {
    let (s, _dir) = settings(json!({}));
    let mouse = page(&[device("G Pro", Kind::Mouse)]);
    let ids: Vec<String> = walk(&mouse.columns(&s)).iter().map(|r| r.id.clone()).collect();
    assert!(
        !ids.iter()
            .any(|i| i.starts_with("mouse:touchpad:") || i.starts_with("mouse:swipe:"))
    );
    let pad = page(&[device("Synaptics", Kind::Touchpad)]);
    let cols = pad.columns(&s);
    for id in [
        "mouse:touchpad:tap",
        "mouse:touchpad:click_method",
        "mouse:swipe:fingers",
    ] {
        find(&cols, id);
    }
}

#[test]
fn a_row_shows_what_hecate_would_merge() {
    let (s, _dir) = settings(json!({ "input": {
        "*": { "accel_profile": "flat", "natural_scroll": true },
        "type:touchpad": { "natural_scroll": false, "tap": true },
        "G Pro": { "pointer_speed": 0.4, "accel_profile": null },
    }}));
    let p = page(&[device("G Pro", Kind::Mouse), device("Synaptics", Kind::Touchpad)]);
    let cols = p.columns(&s);
    let at = |id: &str| match find(&cols, id).ctl {
        Control::Segments { labels, selected } => labels[selected].clone(),
        Control::Toggle { on, .. } => on.to_string(),
        Control::Spin { text } => text,
        _ => String::new(),
    };
    assert_eq!(at("mouse:pointer:accel_profile"), "flat");
    assert_eq!(at("mouse:pointer:natural_scroll"), "true");
    assert_eq!(at("mouse:touchpad:natural_scroll"), "false");
    assert_eq!(at("mouse:touchpad:tap"), "true");
    // the device's own, over its type and "*"
    assert_eq!(at("mouse:device:pointer_speed"), "0.4");
    assert_eq!(at("mouse:device:accel_profile"), "flat");
}

#[test]
fn rows_write_the_section_they_are_under() {
    let (mut s, _dir) = settings(json!({}));
    let mut p = page(&[device("G Pro", Kind::Mouse), device("Synaptics", Kind::Touchpad)]);
    used(&mut p, &mut s, "pointer:pointer_speed", Use::Step(1, 0));
    used(&mut p, &mut s, "pointer:scroll_factor", Use::Step(1, 0));
    used(&mut p, &mut s, "touchpad:tap", Use::Toggle(true));
    used(&mut p, &mut s, "touchpad:scroll_method", Use::Pick(1));
    used(&mut p, &mut s, "swipe:fingers", Use::Pick(2));
    used(&mut p, &mut s, "device:left_handed", Use::Toggle(true));
    assert_eq!(
        json!(s.hecate.edits),
        json!({
            "input.type:pointer.pointer_speed": 0.1,
            "input.type:pointer.scroll_factor": 1.25,
            "input.type:touchpad.tap": true,
            "input.type:touchpad.scroll_method": "edge",
            "gestures.workspace_swipe_fingers": 4,
            "input.G Pro.left_handed": true,
        })
    );
    let text = toml(&s);
    assert!(
        text.contains("[input.\"type:touchpad\"]") && text.contains("[input.\"G Pro\"]"),
        "{text}"
    );

    // taking one section back leaves the others
    used(&mut p, &mut s, "reset:pointer", Use::Press(0));
    assert!(
        !s.hecate
            .edits
            .keys()
            .any(|k| k.starts_with("input.type:pointer."))
    );
    assert!(s.hecate.edits.contains_key("input.type:touchpad.tap"));
}

#[test]
fn a_device_with_a_dot_in_its_name_keeps_one_section() {
    let (mut s, _dir) = settings(json!({ "input": { "2.4G Mouse": { "pointer_speed": 0.5 } } }));
    let mut p = page(&[device("2.4G Mouse", Kind::Mouse)]);
    match find(&p.columns(&s), "mouse:device:pointer_speed").ctl {
        Control::Spin { text } => assert_eq!(text, "0.5"),
        other => panic!("{other:?}"),
    }
    used(&mut p, &mut s, "device:natural_scroll", Use::Toggle(true));
    let text = toml(&s);
    assert!(
        text.contains("[input.\"2.4G Mouse\"]\nnatural_scroll = true"),
        "{text}"
    );
}

#[test]
fn the_last_pointer_cannot_be_switched_off() {
    let (mut s, _dir) = settings(json!({}));
    let mut p = page(&[device("G Pro", Kind::Mouse)]);
    assert!(!find(&p.columns(&s), "mouse:device:enabled").enabled);

    let mut p2 = page(&[device("G Pro", Kind::Mouse), device("Synaptics", Kind::Touchpad)]);
    let cols = p2.columns(&s);
    assert!(find(&cols, "mouse:device:enabled").enabled);
    assert!(find(&cols, "mouse:touchpad:enabled").enabled);
    // with the touchpad off, the mouse is the last again
    used(&mut p2, &mut s, "touchpad:enabled", Use::Toggle(false));
    let cols = p2.columns(&s);
    assert!(!find(&cols, "mouse:device:enabled").enabled);
    // and what is off can be turned back on
    assert!(find(&cols, "mouse:touchpad:enabled").enabled);
    used(&mut p, &mut s, "which", Use::Step(1, 0));
}

#[test]
fn the_device_spin_walks_the_pointers() {
    let (mut s, _dir) = settings(json!({}));
    let mut p = page(&[
        device("A mouse", Kind::Mouse),
        device("B screen", Kind::Touch),
        device("C pad", Kind::Touchpad),
    ]);
    assert_eq!(p.selected().unwrap().name, "A mouse");
    used(&mut p, &mut s, "which", Use::Step(1, 0));
    assert_eq!(p.selected().unwrap().name, "C pad");
    used(&mut p, &mut s, "which", Use::Step(1, 0));
    assert_eq!(p.selected().unwrap().name, "C pad");
}

#[test]
fn a_device_row_takes_back_only_its_own_change() {
    let (mut s, _dir) = settings(json!({}));
    s.hecate.nix = Nix::of("[input.\"type:pointer\"]\nnatural_scroll = false\n");
    let mut p = page(&[device("04F3:2C82 v1.0", Kind::Mouse)]);
    let row = |p: &State, s: &Settings| find(&p.columns(s), "mouse:device:natural_scroll");
    assert_eq!(row(&p, &s).mark, Some(Mark::Nix));
    // changed for all mice: the value is yours, the taking back is the wider row's
    used(&mut p, &mut s, "pointer:natural_scroll", Use::Toggle(true));
    assert_eq!(row(&p, &s).mark, Some(Mark::Yours));
    assert!(row(&p, &s).reset.is_none());
    assert!(
        find(&p.columns(&s), "mouse:pointer:natural_scroll")
            .reset
            .is_some()
    );
    // changed for this device too: now it has its own to take back
    used(&mut p, &mut s, "device:natural_scroll", Use::Toggle(false));
    let Some(Op::Slot(back)) = row(&p, &s).reset else {
        panic!("no x on its own change");
    };
    used(&mut p, &mut s, &back, Use::Press(0));
    assert_eq!(
        json!(s.hecate.edits),
        json!({ "input.type:pointer.natural_scroll": true })
    );
}

#[test]
fn a_pointer_that_types_cannot_be_switched_off() {
    let (s, _dir) = settings(json!({}));
    let typing = |name: &str, kind| Device {
        keyboard: true,
        ..device(name, kind)
    };
    // another mouse is there, so it is not the last pointer
    let p = page(&[typing("A K400", Kind::Mouse), device("B mouse", Kind::Mouse)]);
    let row = find(&p.columns(&s), "mouse:device:enabled");
    assert!(!row.enabled && row.desc.contains("types too"), "{}", row.desc);

    // the touchpad section switches every touchpad, so one that types stops it
    let p = page(&[
        typing("Keyboard touchpad", Kind::Touchpad),
        device("B mouse", Kind::Mouse),
    ]);
    assert!(!find(&p.columns(&s), "mouse:touchpad:enabled").enabled);

    // already off, from the config: it can be turned back on
    let (s, _dir) = settings(json!({ "input": { "A K400": { "enabled": false } } }));
    let p = page(&[typing("A K400", Kind::Mouse)]);
    assert!(find(&p.columns(&s), "mouse:device:enabled").enabled);
}

#[test]
fn a_row_only_nix_can_change_names_its_option() {
    let (mut s, _dir) = settings(json!({ "input": { "type:pointer": { "left_handed": true } } }));
    s.hecate.nix = super::super::source::Nix::after("[input.\"type:pointer\"]\nleft_handed = true\n");
    let p = page(&[device("G Pro", Kind::Mouse)]);
    let row = find(&p.columns(&s), "mouse:pointer:left_handed");
    assert!(!row.enabled);
    assert_eq!(row.option.as_deref(), Some("extraConfigFiles"));
    assert!(row.focusable(), "the keys reach it");
    assert_eq!(row.says(), "on", "words, not a switch");
    let row = find(&p.columns(&s), "mouse:pointer:natural_scroll");
    assert_eq!((row.enabled, row.option), (true, None));
}

#[test]
fn a_long_value_only_nix_can_change_is_cut() {
    let says = |v: &str| edit::field("a", "a", "a", v, "", false).says();
    assert_eq!(says("altwin:swap_lalt_lwin"), "altwin:swap_lalt_lwin");
    assert_eq!(
        says("altwin:swap_lalt_lwin,eurosign:e,terminate:ctrl_alt_bksp"),
        "altwin:swap_lalt_lwin,e…"
    );
    assert_eq!(says(&"é".repeat(24)), "é".repeat(24));
}
