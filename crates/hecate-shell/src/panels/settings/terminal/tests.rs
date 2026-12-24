use super::super::items;
use super::*;

fn state(own: &str, nix: &str) -> (tempfile::TempDir, State) {
    let dir = tempfile::tempdir().unwrap();
    let seance = dir.path().join("hecate-seance");
    std::fs::create_dir_all(&seance).unwrap();
    std::fs::write(seance.join("config.toml"), own).unwrap();
    std::fs::write(seance.join("defaults.toml"), nix).unwrap();
    let state = State {
        facts: Facts {
            files: Files::read(seance, Path::new("/nix/store")),
            installed: true,
            ..Facts::default()
        },
        failed: None,
    };
    (dir, state)
}

fn setting(state: &State, settings: &Settings, id: &str) -> Setting {
    let id = format!("own:terminal:{id}");
    items::walk(&state.columns(settings))
        .into_iter()
        .find(|s| s.id == id)
        .cloned()
        .unwrap_or_else(|| panic!("{id}"))
}

fn using(state: &mut State, key: &str, what: Use) {
    let ctx = Ctx::new(std::sync::Arc::new(crate::config::Config::default()));
    let _ = state.used(&mut Settings::default(), key, what, &ctx);
}

fn own(state: &State) -> String {
    std::fs::read_to_string(state.facts.files.dir.join("config.toml")).unwrap()
}

#[test]
fn the_marks_say_whose_value_it_is() {
    let (_dir, state) = state(
        "cursor = \"bar\"\nbell = \"loud\"\npictures = false\n",
        "cursor = \"line\"\nbell = \"nothing\"\nscrollback = 500\n",
    );
    let settings = Settings::default();
    let mark = |id| setting(&state, &settings, id).mark;
    assert_eq!(mark("cursor"), Some(Mark::Yours));
    // a value Seance wouldn't take counts for nothing
    assert_eq!(mark("bell"), Some(Mark::Nix));
    assert_eq!(state.now(&BELL), "nothing");
    assert_eq!(mark("scrollback"), Some(Mark::Nix));
    assert_eq!((mark("pictures"), mark("text_size")), (None, None));
    assert!(setting(&state, &settings, "cursor").reset.is_some());
    assert!(setting(&state, &settings, "pictures").reset.is_none());
}

#[test]
fn taking_a_change_back_leaves_the_nix_value() {
    let (_dir, mut state) = state("cursor = \"bar\"\n", "cursor = \"line\"\n");
    using(&mut state, "back:cursor", Use::Press(0));
    assert_eq!((own(&state).as_str(), state.now(&CURSOR)), ("", "line"));
    using(&mut state, "cursor", Use::Pick(0));
    assert_eq!(own(&state), "cursor = \"block\"\n");
    // picking what Nix says is taking it back
    using(&mut state, "cursor", Use::Pick(2));
    assert_eq!((own(&state).as_str(), state.mark(&CURSOR)), ("", Some(Mark::Nix)));
}

#[test]
fn numbers_are_checked_and_seconds_stepped() {
    let (_dir, mut state) = state("toast_after = 12\n", "");
    let settings = Settings::default();
    using(&mut state, "scrollback", Use::Text("25,000".into()));
    assert_eq!(state.now(&SCROLLBACK), "25000");
    let row = setting(&state, &settings, "scrollback");
    assert!(matches!(row.ctl, Control::Text { value, .. } if value == "25,000"));
    using(&mut state, "scrollback", Use::Text("lots".into()));
    assert_eq!(state.now(&SCROLLBACK), "25000");
    assert_eq!(setting(&state, &settings, "scrollback").desc_ink, Ink::Love);

    using(&mut state, "toast_after", Use::Step(1, 0));
    assert_eq!(state.now(&TOAST_AFTER), "15");
    using(&mut state, "toast_after", Use::Step(-1, 0));
    assert_eq!(state.now(&TOAST_AFTER), "10");
    assert!(setting(&state, &settings, "toast_after").enabled);
    using(&mut state, "toast", Use::Toggle(false));
    assert!(!setting(&state, &settings, "toast_after").enabled);
}

#[test]
fn the_default_terminal_is_what_hecate_would_open() {
    let (_dir, mut state) = state("", "");
    let mut settings = Settings::default();
    let says = |state: &State, settings: &Settings| {
        let row = setting(state, settings, "default");
        (row.name.clone(), row.says(), row.option)
    };
    assert_eq!(says(&state, &settings).2, None);
    state.facts.os = Os::CakeOs;
    state.facts.user = "alice".into();
    state.facts.terminal = "/run/current-system/sw/bin/kitty".into();
    state.facts.bind = Some("Mod+Return".into());
    let env = "home-manager.users.alice.home.sessionVariables.TERMINAL";
    assert_eq!(
        says(&state, &settings),
        ("Mod+Return opens".into(), "kitty".into(), Some(env.into()))
    );
    settings.hecate.effective = serde_json::json!({ "general": { "terminal": ["foot", "-e"] } });
    assert_eq!(
        says(&state, &settings),
        ("Mod+Return opens".into(), "foot".into(), None)
    );
    settings.hecate.nix = super::super::source::Nix::of("general.terminal = [\"foot\", \"-e\"]");
    let set = "home-manager.users.alice.wayland.windowManager.hecate.settings.general.terminal";
    let (_, now, option) = says(&state, &settings);
    assert_eq!((now.as_str(), option.as_deref()), ("foot", Some(set)));
}

/// The rows offer what Seance's file takes, and what it does without one: read from the list at the
/// top of Seance's `config.rs`, which its own tests hold to.
#[test]
fn seance_has_the_same_keys_words_and_defaults() {
    let docs = include_str!("../../../../../hecate-seance/src/config.rs");
    let lines: Vec<&str> = docs
        .lines()
        .skip_while(|l| *l != "//! ```toml")
        .skip(1)
        .take_while(|l| *l != "//! ```")
        .collect();
    let mut keys: Vec<&str> = ALL.iter().copied().flatten().map(|r| r.key).collect();
    for line in lines {
        let line = line.trim_start_matches("//! ");
        let (key, rest) = line.split_once(" = ").unwrap();
        // it takes a restart, so it stays in the file
        if key == "one_process" {
            continue;
        }
        let value = rest.split('#').next().unwrap().trim().trim_matches('"');
        let row = ALL.iter().copied().flatten().find(|r| r.key == key);
        let row = row.unwrap_or_else(|| panic!("no row for {key}"));
        assert_eq!(row.fallback, value, "{key}");
        if let Kind::Pick(words) = row.kind {
            for (word, _) in words {
                assert!(rest.contains(word), "{key}: {word}");
            }
        }
        keys.retain(|k| *k != key);
    }
    assert!(keys.is_empty(), "Seance has no {keys:?}");
}
