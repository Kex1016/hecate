use serde_json::json;

use super::*;
use crate::panels::settings::hecate;
use crate::panels::settings::items::{Control, Entry, Op, Setting, walk};
use crate::panels::settings::source::{Mark, Nix};

const LIST: &str = "\
! model
  pc105           Generic 105-key PC
! layout
  us              English (US)
  de              German
  hu              Hungarian
  gb              English (UK)
  custom          A user-defined custom Layout
! variant
  dvorak          us: English (Dvorak)
  colemak         us: English (Colemak)
  qwerty          hu: Hungarian (QWERTY)
! option
  caps:escape          Make Caps Lock an additional Esc
";

/// The page over hecate settings in a folder of its own, with what hecate reports.
fn page(effective: serde_json::Value) -> (State, Settings, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::new(Default::default());
    let mut settings = Settings::new(ctx.config.clone());
    settings.hecate = hecate::Settings::new(dir.path().to_owned());
    settings.hecate.load();
    settings.hecate.effective = effective;
    let state = State {
        rules: xkb::parse(LIST),
        ..State::default()
    };
    (state, settings, dir)
}

fn hecate_with(keyboard: serde_json::Value) -> serde_json::Value {
    json!({ "keyboard": keyboard })
}

fn ctx() -> Ctx {
    Ctx::new(Default::default())
}

fn used(state: &mut State, settings: &mut Settings, key: &str, what: Use) {
    let _ = state.used(settings, key, what, &ctx());
}

fn edits(settings: &Settings) -> serde_json::Value {
    json!(settings.hecate.edits)
}

fn texts(state: &State, settings: &Settings) -> Vec<(String, String)> {
    let cols = state.columns(settings);
    walk(&cols)
        .iter()
        .map(|s| {
            let text = match &s.ctl {
                Control::Spin { text } => text.clone(),
                Control::Segments { labels, selected } => labels[*selected].clone(),
                Control::Toggle { on, .. } => on.to_string(),
                Control::Text { value, .. } => value.clone(),
                Control::Buttons { buttons, .. } => buttons
                    .iter()
                    .map(|b| b.label.clone())
                    .collect::<Vec<_>>()
                    .join("/"),
                _ => String::new(),
            };
            (s.name.clone(), text)
        })
        .collect()
}

#[test]
fn the_rules_list_is_read() {
    let r = xkb::parse(LIST);
    assert_eq!(
        r.layouts.iter().map(|l| l.code.as_str()).collect::<Vec<_>>(),
        ["us", "de", "hu", "gb"]
    );
    assert_eq!(r.layout("us").unwrap().variants.len(), 2);
    assert_eq!(
        r.by_name("English (Dvorak)"),
        Some(("us".into(), "dvorak".into()))
    );
    assert_eq!(r.find_typed("DE").unwrap().0, "de");
    assert_eq!(r.find_typed("german").unwrap().0, "de");
    assert_eq!(r.find_typed("hung").unwrap().0, "hu");
    assert!(r.find_typed("english").unwrap_err().contains("English (UK)"));
    assert!(r.find_typed("klingon").is_err());
}

/// The list on this machine, or the one the package is built with, parses.
#[test]
fn the_installed_list_parses() {
    let Some(path) = xkb::find() else { return };
    let r = xkb::load(&path);
    assert!(r.layouts.len() > 50, "{}: {}", path.display(), r.layouts.len());
    assert!(r.layout("us").is_some_and(|l| !l.variants.is_empty()));
}

#[test]
fn layouts_are_added_ordered_and_removed_with_their_variants() {
    let (mut p, mut s, _dir) = page(hecate_with(json!({ "layout": "us,hu", "variant": ",qwerty" })));
    used(&mut p, &mut s, "add", Use::Text("german".into()));
    assert_eq!(
        edits(&s),
        json!({ "keyboard.layout": "us,hu,de", "keyboard.variant": ",qwerty," })
    );
    // "up" on the second row
    used(&mut p, &mut s, "layout:1", Use::Press(0));
    assert_eq!(s.hecate.edits["keyboard.layout"], "hu,us,de");
    assert_eq!(s.hecate.edits["keyboard.variant"], "qwerty,,");
    // the first row only has "remove"
    used(&mut p, &mut s, "layout:0", Use::Press(0));
    assert_eq!(s.hecate.edits["keyboard.layout"], "us,de");
    assert_eq!(s.hecate.edits["keyboard.variant"], ",");
    // variants: "standard", then the list's, and no further
    for want in ["dvorak", "colemak", "colemak"] {
        used(&mut p, &mut s, "variant:0", Use::Step(1, 0));
        assert_eq!(s.hecate.edits["keyboard.variant"], format!("{want},"));
    }
    used(&mut p, &mut s, "reset:layouts", Use::Press(0));
    assert_eq!(edits(&s), json!({}));
}

#[test]
fn a_layout_that_cannot_be_added_says_why() {
    let (mut p, mut s, _dir) = page(hecate_with(json!({ "layout": "us,de,hu,gb" })));
    used(&mut p, &mut s, "add", Use::Text("de".into()));
    assert_eq!(p.error.as_deref(), Some("It is in the list already."));
    used(&mut p, &mut s, "add", Use::Text("us".into()));
    assert!(p.error.as_deref().unwrap().contains("already"));
    used(&mut p, &mut s, "add", Use::Text("nonsense".into()));
    assert!(p.error.as_deref().unwrap().contains("No layout"));
    assert_eq!(edits(&s), json!({}));
    // a full keyboard has no add row
    assert!(!texts(&p, &s).iter().any(|(n, _)| n == "add layout"));
}

#[test]
fn an_unset_layout_shows_what_hecate_loaded() {
    let (mut p, mut s, _dir) = page(hecate_with(json!({ "layout": "" })));
    p.loaded = vec!["Hungarian (QWERTY)".into()];
    assert_eq!(p.layouts(&s), [("hu".to_owned(), "qwerty".to_owned())]);
    used(&mut p, &mut s, "add", Use::Text("de".into()));
    assert_eq!(s.hecate.edits["keyboard.layout"], "hu,de");
    assert_eq!(s.hecate.edits["keyboard.variant"], "qwerty,");
}

#[test]
fn an_option_row_keeps_the_other_options() {
    let (mut p, mut s, _dir) = page(hecate_with(
        json!({ "options": "compose:ralt,altwin:swap_lalt_lwin" }),
    ));
    used(&mut p, &mut s, "caps", Use::Step(1, 0));
    assert_eq!(
        s.hecate.edits["keyboard.options"],
        "compose:ralt,altwin:swap_lalt_lwin,caps:escape"
    );
    used(&mut p, &mut s, "switch", Use::Step(1, 0));
    assert!(edit::text(&s, "keyboard.options").ends_with(",grp:alt_shift_toggle"));
    used(
        &mut p,
        &mut s,
        "other",
        Use::Text("terminate:ctrl_alt_bksp".into()),
    );
    assert_eq!(
        s.hecate.edits["keyboard.options"],
        "compose:ralt,caps:escape,grp:alt_shift_toggle,terminate:ctrl_alt_bksp"
    );
    // an option with a row of its own doesn't go in by the back door
    used(&mut p, &mut s, "other", Use::Text("caps:super".into()));
    assert!(p.error.is_some());
    used(&mut p, &mut s, "reset:keys", Use::Press(0));
    assert_eq!(edits(&s), json!({}));
}

#[test]
fn caps_lock_has_one_job() {
    assert_eq!(
        picked("caps:escape", Kind::Compose, "compose:caps"),
        "compose:caps"
    );
    assert_eq!(picked("compose:caps", Kind::Caps, "ctrl:nocaps"), "ctrl:nocaps");
    assert_eq!(picked("grp:caps_toggle", Kind::Caps, "caps:none"), "caps:none");
    // leaving Caps Lock alone takes nothing from the others
    assert_eq!(picked("compose:caps", Kind::Caps, ""), "compose:caps");
}

#[test]
fn a_value_from_the_config_that_the_page_has_no_name_for_stays() {
    let (p, s, _dir) = page(hecate_with(json!({ "layout": "us", "options": "caps:hyper" })));
    assert!(texts(&p, &s).contains(&("caps lock is".into(), "caps:hyper".into())));
}

#[test]
fn typing_rows_write_hecates_keys() {
    let (mut p, mut s, _dir) = page(hecate_with(
        json!({ "layout": "us", "repeat_rate": 25, "repeat_delay": 600, "layout_scope": "global" }),
    ));
    used(&mut p, &mut s, "rate", Use::Step(1, 0));
    used(&mut p, &mut s, "delay", Use::Step(-1, 0));
    used(&mut p, &mut s, "numlock", Use::Toggle(true));
    used(&mut p, &mut s, "scope", Use::Pick(1));
    assert_eq!(
        edits(&s),
        json!({
            "keyboard.repeat_rate": 30,
            "keyboard.repeat_delay": 550,
            "keyboard.numlock": true,
            "keyboard.layout_scope": "window",
        })
    );
    let toml = std::fs::read_to_string(s.hecate.toml_path()).unwrap();
    assert!(
        toml.contains("[keyboard]") && toml.contains("layout_scope = \"window\""),
        "{toml}"
    );
}

/// The page over a Nix config that sets `keyboard`, as hecate reports it.
fn page_over_nix(nix: &str) -> (State, Settings, tempfile::TempDir) {
    let (p, mut s, dir) = page(hecate_with(json!({ "layout": "us", "repeat_rate": 30 })));
    s.hecate.nix = Nix::of(nix);
    (p, s, dir)
}

fn row(state: &State, settings: &Settings, id: &str) -> Setting {
    let cols = state.columns(settings);
    walk(&cols)
        .into_iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("no row {id}"))
        .clone()
}

#[test]
fn a_row_says_where_its_value_comes_from_and_x_takes_it_back() {
    let (mut p, mut s, _dir) = page_over_nix("[keyboard]\nlayout = \"us\"\nrepeat_rate = 30\n");
    assert_eq!(row(&p, &s, "keyboard:rate").mark, Some(Mark::Nix));
    assert_eq!(row(&p, &s, "keyboard:delay").mark, None);
    // changed, but Nix sets nothing to go back to
    used(&mut p, &mut s, "delay", Use::Step(1, 0));
    assert_eq!(row(&p, &s, "keyboard:delay").mark, None);

    used(&mut p, &mut s, "rate", Use::Step(1, 0));
    used(&mut p, &mut s, "add", Use::Text("de".into()));
    let rate = row(&p, &s, "keyboard:rate");
    assert_eq!(rate.mark, Some(Mark::Yours));
    let Some(Op::Slot(back)) = rate.reset else {
        panic!("no x on a changed row");
    };
    used(&mut p, &mut s, &back, Use::Press(0));
    assert!(!s.hecate.edits.contains_key("keyboard.repeat_rate"));

    // the layouts and their variants go back together
    let Some(Op::Slot(back)) = row(&p, &s, "keyboard:layout:0").reset else {
        panic!("no x on a changed layout");
    };
    used(&mut p, &mut s, &back, Use::Press(0));
    assert_eq!(edits(&s), json!({ "keyboard.repeat_delay": 650 }));
}

#[test]
fn going_back_to_nix_by_hand_leaves_no_change() {
    // Nix names no variant, and its options in its own order
    let (mut p, mut s, _dir) = page(hecate_with(
        json!({ "layout": "us", "options": "caps:escape,grp:alt_shift_toggle" }),
    ));
    s.hecate.nix = Nix::of("[keyboard]\nlayout = \"us\"\noptions = \"caps:escape,grp:alt_shift_toggle\"\n");
    used(&mut p, &mut s, "add", Use::Text("de".into()));
    assert!(!s.hecate.edits.is_empty());
    used(&mut p, &mut s, "layout:1", Use::Press(1));
    assert_eq!(edits(&s), json!({}));

    used(&mut p, &mut s, "caps", Use::Step(1, 0));
    assert!(!s.hecate.edits.is_empty());
    used(&mut p, &mut s, "caps", Use::Step(-1, 0));
    assert_eq!(edits(&s), json!({}));
}

#[test]
fn a_list_with_no_latin_layout_says_so() {
    let warned = |layout: &str, variant: &str| {
        let (p, s, _dir) = page(hecate_with(json!({ "layout": layout, "variant": variant })));
        p.columns(&s)
            .iter()
            .flatten()
            .any(|e| matches!(e, Entry::Note { text, .. } if text.contains("a to z")))
    };
    assert!(warned("ru", ""));
    assert!(warned("ru,gr", ","));
    assert!(warned("eg", ""));
    assert!(warned("us", "rus"));
    assert!(!warned("ru,us", ","));
    assert!(!warned("rs", "latin"));
    assert!(!warned("iq", "ku"));
    assert!(!warned("de", ""));
}
