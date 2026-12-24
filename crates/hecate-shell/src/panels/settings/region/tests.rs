use std::sync::Arc;

use iced::keyboard::{Key, Modifiers, key::Named};
use serde_json::json;

use super::facts::{Facts, Os};
use super::*;
use crate::config::Config;
use crate::core::panel::Ctx;
use crate::panels::settings::slot::Keyed;
use crate::panels::settings::source::Mark;
use crate::panels::settings::{Settings, hecate};

/// The settings with a hecate folder of their own, whose `config.toml` sets the cursor size as
/// Nix does (or not).
fn settings(dir: &std::path::Path) -> (Settings, Ctx) {
    let ctx = Ctx::new(Arc::new(Config::default()));
    let mut s = Settings::new(ctx.config.clone());
    s.hecate = hecate::Settings::new(dir.to_path_buf());
    s.hecate.load();
    (s, ctx)
}

fn press(p: &mut State, s: &mut Settings, key: Key, ctx: &Ctx) -> &'static str {
    match p.key(s, &key, Modifiers::empty(), false, ctx) {
        Keyed::Done(_) => "done",
        Keyed::Back => "back",
        Keyed::Pass => "pass",
    }
}

fn c(s: &str) -> Key {
    Key::Character(s.into())
}

const RIGHT: Key = Key::Named(Named::ArrowRight);
const LEFT: Key = Key::Named(Named::ArrowLeft);

#[test]
fn the_page_is_there_and_takes_the_keys() {
    const { assert!(!PAGE.hidden) };
    assert!(State::default().draws());
    assert!(!State::ENTRIES.is_empty());
}

#[test]
fn each_system_gets_its_own_option_names() {
    let of = |os, row| {
        State {
            facts: Facts {
                os,
                user: "cakes".into(),
                ..Facts::default()
            },
            ..State::default()
        }
        .option(row)
    };
    let some = |s: &'static str| Some(std::borrow::Cow::from(s));
    assert_eq!(of(Os::CakeOs, Row::Zone), some("cakeos.timeZone"));
    assert_eq!(of(Os::NixOs, Row::Zone), some("time.timeZone"));
    assert_eq!(of(Os::Other, Row::Zone), None);
    assert_eq!(
        of(Os::CakeOs, Row::Theme),
        some("home-manager.users.cakes.cakeos.cursor.enable")
    );
    assert_eq!(
        of(Os::NixOs, Row::Mono),
        some("fonts.fontconfig.defaultFonts.monospace")
    );
    assert_eq!(of(Os::CakeOs, Row::Clock), None, "the shell's own");
    assert_eq!(of(Os::CakeOs, Row::Interface), None, "not a setting");
}

#[test]
fn j_and_k_walk_every_row_and_stop_at_the_ends() {
    let d = tempfile::tempdir().unwrap();
    let (mut s, ctx) = settings(d.path());
    let mut p = State::default();
    press(&mut p, &mut s, c("k"), &ctx);
    assert_eq!(p.row, Row::Zone);
    for _ in 0..30 {
        press(&mut p, &mut s, c("j"), &ctx);
    }
    assert_eq!(p.row, Row::Typing);
    press(&mut p, &mut s, Key::Named(Named::ArrowUp), &ctx);
    assert_eq!(p.row, Row::Size);
}

#[test]
fn the_cursor_size_is_kept_in_hecates_file_and_goes_back() {
    let d = tempfile::tempdir().unwrap();
    let (mut s, ctx) = settings(d.path());
    let mut p = State {
        row: Row::Size,
        ..State::default()
    };
    assert_eq!(size(&s), 24, "hecate's default");
    press(&mut p, &mut s, RIGHT, &ctx);
    assert_eq!(size(&s), 32);
    let file = std::fs::read_to_string(d.path().join("shell.toml")).unwrap();
    assert!(file.contains("[cursor]\nsize = 32"), "{file}");
    press(&mut p, &mut s, c("l"), &ctx);
    press(&mut p, &mut s, c("l"), &ctx);
    assert_eq!(size(&s), 48, "the largest");
    press(&mut p, &mut s, c("h"), &ctx);
    assert_eq!(size(&s), 32);

    // what hecate reports still has the change in it until it has reloaded
    s.hecate.effective = json!({ "cursor": { "size": 32 } });
    press(&mut p, &mut s, c("x"), &ctx);
    assert!(!s.hecate.edits.contains_key("cursor.size"));
    let file = std::fs::read_to_string(d.path().join("shell.toml")).unwrap();
    assert!(!file.contains("size"), "{file}");
    assert!(
        matches!(press(&mut p, &mut s, c("x"), &ctx), "done"),
        "nothing to go back to"
    );
}

#[test]
fn a_size_only_nix_can_change_stays() {
    let d = tempfile::tempdir().unwrap();
    let (mut s, ctx) = settings(d.path());
    let mut p = State {
        row: Row::Size,
        ..State::default()
    };
    p.step_size(&mut s, 1, Some(Mark::NixOnly));
    assert_eq!(size(&s), 24);
    assert!(s.hecate.edits.is_empty());
    p.step_size(&mut s, 1, Some(Mark::Nix));
    assert_eq!(size(&s), 32);
    let _ = ctx;
}

#[test]
fn a_size_no_button_has_moves_to_the_nearest_one() {
    assert_eq!(next_size(24, 1), 32);
    assert_eq!(next_size(28, 1), 32);
    assert_eq!(next_size(28, -1), 24);
    assert_eq!(next_size(64, -1), 48);
    assert_eq!(next_size(64, 1), 64);
    assert_eq!(next_size(16, -1), 16);
}

#[test]
fn the_clock_changes_in_the_shells_config() {
    let d = tempfile::tempdir().unwrap();
    let (mut s, ctx) = settings(d.path());
    let mut p = State {
        row: Row::Clock,
        ..State::default()
    };
    assert!(!twelve(&s));
    press(&mut p, &mut s, RIGHT, &ctx);
    assert!(twelve(&s));
    assert_eq!(s.get("time.format"), "h:mm ap");
    press(&mut p, &mut s, LEFT, &ctx);
    assert_eq!(s.get("time.format"), "hh:mm");
}

#[test]
fn left_leaves_only_where_there_is_nothing_to_change() {
    let d = tempfile::tempdir().unwrap();
    let (mut s, ctx) = settings(d.path());
    let mut p = State::default();
    assert_eq!(press(&mut p, &mut s, LEFT, &ctx), "back");
    p.row = Row::Size;
    assert_eq!(press(&mut p, &mut s, LEFT, &ctx), "done");
    assert_eq!(press(&mut p, &mut s, Key::Named(Named::Escape), &ctx), "back");
    assert_eq!(press(&mut p, &mut s, c("/"), &ctx), "pass", "the search");
    assert_eq!(press(&mut p, &mut s, Key::Named(Named::Tab), &ctx), "pass");
}

#[test]
fn the_settings_list_says_the_city() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = settings(d.path());
    let mut p = State::default();
    assert_eq!(p.meta(&s), None, "nothing read yet");
    p.facts.zone = "Europe/Budapest".into();
    assert_eq!(p.meta(&s).as_deref(), Some("budapest"));
}

#[test]
fn the_last_row_of_a_column_is_scrolled_to() {
    assert_eq!([Row::Zone, Row::Serif, Row::Theme].map(Row::depth), [0., 1., 0.]);
}

#[test]
fn a_row_of_the_nix_configs_copies_its_option() {
    let d = tempfile::tempdir().unwrap();
    let (mut s, ctx) = settings(d.path());
    let mut p = State {
        facts: Facts {
            os: Os::CakeOs,
            ..Facts::default()
        },
        ..State::default()
    };
    press(&mut p, &mut s, c("y"), &ctx);
    assert_eq!(s.options.did, [["copy", "cakeos.timeZone"]]);
    // the size is the page's own to change, until Nix sets it after the page
    p.row = Row::Size;
    press(&mut p, &mut s, c("y"), &ctx);
    assert_eq!(s.options.did.len(), 1);
    s.hecate.nix = crate::panels::settings::source::Nix::after("[cursor]\nsize = 48\n");
    press(&mut p, &mut s, c("y"), &ctx);
    assert_eq!(s.options.did[1], ["copy", "extraConfigFiles"]);
}

#[test]
fn hiding_while_typing_is_kept_in_hecates_file_and_goes_back() {
    let d = tempfile::tempdir().unwrap();
    let (mut s, ctx) = settings(d.path());
    let mut p = State {
        row: Row::Typing,
        ..State::default()
    };
    let file = || std::fs::read_to_string(d.path().join("shell.toml")).unwrap();
    assert!(!hides(&s), "hecate's default");
    press(&mut p, &mut s, RIGHT, &ctx);
    assert!(hides(&s));
    assert!(
        file().contains("[cursor]\nhide_while_typing = true"),
        "{}",
        file()
    );
    press(&mut p, &mut s, LEFT, &ctx);
    assert!(!hides(&s));
    for key in [Key::Named(Named::Space), Key::Named(Named::Enter)] {
        let was = hides(&s);
        press(&mut p, &mut s, key, &ctx);
        assert_ne!(hides(&s), was);
    }
    let _ = p.update(&mut s, Msg::Typing(true), &ctx);
    assert!(hides(&s));
    press(&mut p, &mut s, c("x"), &ctx);
    assert!(!hides(&s));
    assert!(!file().contains("hide_while_typing"), "{}", file());
}

#[test]
fn hiding_that_only_nix_can_change_stays() {
    let d = tempfile::tempdir().unwrap();
    let (mut s, ctx) = settings(d.path());
    let mut p = State {
        row: Row::Typing,
        ..State::default()
    };
    // a change from before Nix set it
    s.hecate.set("cursor.hide_while_typing", json!(false));
    s.hecate.nix = crate::panels::settings::source::Nix::after("[cursor]\nhide_while_typing = true\n");
    assert!(hides(&s), "Nix's is read last");
    let before = s.hecate.edits.clone();
    for key in [LEFT, Key::Named(Named::Space)] {
        press(&mut p, &mut s, key, &ctx);
    }
    let _ = p.update(&mut s, Msg::Typing(false), &ctx);
    assert_eq!(s.hecate.edits, before);
    press(&mut p, &mut s, c("y"), &ctx);
    assert_eq!(s.options.did, [["copy", "extraConfigFiles"]]);
}
