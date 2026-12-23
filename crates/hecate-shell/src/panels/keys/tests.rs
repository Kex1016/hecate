//! The bind model against hecate's own tables, and every change the editor can make.

use std::collections::{BTreeMap, BTreeSet};

use hecate_ipc::{BindLayers, LayerBind};
use serde_json::{Value, json};

use super::binds::*;
use super::names::{self, Group};

/// The base binds as hecate ships them, read from its source.
pub fn base() -> Vec<(String, Value)> {
    let src = include_str!("../../../../hecate/src/config/defaults.rs");
    let toml = src
        .split("[binds]\n")
        .nth(1)
        .and_then(|s| s.split("[mouse_binds]").next())
        .expect("the base table");
    toml.lines()
        .filter_map(|l| l.split_once("\" = "))
        .map(|(k, v)| (k.trim_start_matches('"').to_owned(), inline_toml(v)))
        .collect()
}

/// One TOML value of the base table as JSON: `{ a = 1 }` is `{"a": 1}`.
fn inline_toml(v: &str) -> Value {
    let mut out = String::new();
    let mut word = String::new();
    let mut quoted = false;
    for c in v.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                out.push(c);
            }
            c if quoted => out.push(c),
            '=' => {
                out.push_str(&format!("\"{word}\":"));
                word.clear();
            }
            c if c.is_ascii_lowercase() || c == '_' => word.push(c),
            c => {
                if matches!(c, '}' | ',') {
                    out.push_str(&word);
                    word.clear();
                }
                out.push(c);
            }
        }
    }
    out.push_str(&word);
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{v} -> {out}: {e}"))
}

pub fn shell_bind(name: &str) -> Value {
    json!({ "spawn": ["/nix/store/abc-hecate-shell/bin/hecate-shell", "msg", "shortcut", "trigger", name] })
}

fn layer(source: &str, binds: &[(&str, Value)]) -> Vec<LayerBind> {
    binds
        .iter()
        .map(|(key, action)| LayerBind {
            key: (*key).into(),
            source: source.into(),
            action: action.clone(),
            description: action
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_owned),
            active: true,
        })
        .collect()
}

/// hecate with its base binds, a small shell set, `nix` binds and `apps` shortcuts.
pub fn layers(nix: &[(&str, Value)], apps: &[(&str, &str)]) -> Layers {
    let base = base();
    let base: Vec<(&str, Value)> = base.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let mut all = layer("base", &base);
    all.extend(layer(
        "shell",
        &[
            ("Mod+A", shell_bind("searchToggle")),
            ("Mod+V", shell_bind("overviewClipboardToggle")),
            ("Mod+Escape", shell_bind("settingsToggle")),
            ("Ctrl+Alt+Delete", shell_bind("sessionToggle")),
            ("Mod+F", json!("toggle_fullscreen")),
            ("Mod+D", json!("toggle_maximize")),
            (
                "Mod+Shift+P",
                json!({ "spawn_sh": "/nix/store/x-playerctl/bin/playerctl play-pause" }),
            ),
            ("Alt_L", json!({ "on_release": { "signal": "alt-tab-commit" }, "transparent": true })),
            (
                "Super_L",
                json!({
                    "on_press": { "spawn": ["/nix/store/s/bin/hecate-shell", "msg", "shortcut", "press", "workspaceNumber"] },
                    "on_release": { "spawn": ["/nix/store/s/bin/hecate-shell", "msg", "shortcut", "release", "workspaceNumber"] },
                    "transparent": true,
                }),
            ),
        ],
    ));
    all.extend(layer("config", nix));
    all.extend(apps.iter().map(|(key, does)| LayerBind {
        key: (*key).into(),
        source: "client".into(),
        action: json!({ "shortcut": { "owner": "discord", "id": does } }),
        description: Some((*does).into()),
        active: true,
    }));
    let now = BindLayers {
        mod_key: "Super".into(),
        layers: all,
        mouse: vec![],
    };
    Layers::new(
        &now,
        None,
        &Edits::new(),
        |owner, _| Some(owner.to_owned()),
        |p| !p.contains("missing"),
    )
}

pub fn row<'a>(rows: &'a [Row], name: &str) -> &'a Row {
    rows.iter().find(|r| r.name == name).unwrap_or_else(|| {
        panic!(
            "no row {name}: {:?}",
            rows.iter().map(|r| &r.name).collect::<Vec<_>>()
        )
    })
}

fn rows(l: &Layers, e: &Edits) -> Vec<Row> {
    l.rows(e, &BTreeSet::new())
}

/// The keys an action has, by its name.
fn keys_of(l: &Layers, e: &Edits, name: &str) -> Vec<String> {
    row(&rows(l, e), name)
        .sets
        .iter()
        .map(|s| s.keys.clone())
        .collect()
}

/// The edits as they go into the file.
fn written(e: &Edits) -> BTreeMap<String, Value> {
    e.values().cloned().collect()
}

// the table

#[test]
fn every_action_of_hecate_has_a_name() {
    let src = include_str!("../../../../hecate/src/config/action.rs");
    let body = src.split("pub enum Action {").nth(1).unwrap();
    let body = body.split("\n}").next().unwrap();
    let mut named: BTreeSet<String> = names::UNLISTED.iter().map(|s| (*s).to_owned()).collect();
    for n in names::all() {
        match &n.value {
            Value::String(s) => named.insert(s.clone()),
            v => named.insert(v.as_object().unwrap().keys().next().unwrap().clone()),
        };
    }
    let actions: Vec<String> = body
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(|c: char| c.is_ascii_uppercase()))
        .map(|l| {
            let name: String = l.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            let mut snake = String::new();
            for (i, c) in name.chars().enumerate() {
                if c.is_ascii_uppercase() && i > 0 {
                    snake.push('_');
                }
                snake.push(c.to_ascii_lowercase());
            }
            snake
        })
        .collect();
    assert!(actions.len() > 40, "{actions:?}");
    let missing: Vec<&String> = actions.iter().filter(|a| !named.contains(*a)).collect();
    assert!(
        missing.is_empty(),
        "no name in keys/names.rs (or an UNLISTED line) for {missing:?}"
    );
}

#[test]
fn every_default_bind_has_a_name() {
    let base = base();
    assert!(base.len() > 60);
    let missing: Vec<&String> = base
        .iter()
        .filter(|(_, v)| names::find(&What::of(v)).is_none())
        .map(|(k, _)| k)
        .collect();
    assert!(missing.is_empty(), "no name in keys/names.rs for {missing:?}");
}

#[test]
fn the_table_lists_each_action_once_and_only_shortcuts_the_shell_has() {
    let whats: BTreeSet<_> = names::all().iter().map(|n| n.what.clone()).collect();
    assert_eq!(whats.len(), names::all().len());
    let panels = crate::panels::all();
    let known: BTreeSet<&str> = panels
        .iter()
        .flat_map(|p| p.shortcuts().iter().copied())
        .collect();
    for (id, _, _) in names::SHORTCUTS {
        assert!(known.contains(id), "the shell has no shortcut {id}");
    }
}

// what a bind is

#[test]
fn one_action_is_the_same_however_it_is_written() {
    let same = [
        json!({ "spawn": ["playerctl", "next"] }),
        json!({ "spawn_sh": "playerctl next" }),
        json!({ "spawn": ["/nix/store/abc-playerctl/bin/playerctl", "next"], "allow_when_locked": true }),
        json!({ "action": { "spawn": ["playerctl", "next"] }, "description": "Next" }),
    ];
    for v in &same {
        assert_eq!(What::of(v), What::of(&same[0]), "{v}");
    }
    assert_ne!(
        What::of(&json!({ "spawn_sh": "a | b" })),
        What::of(&json!({ "spawn": ["a", "|", "b"] }))
    );
    // hecate writes the unset half of a size as null
    assert_eq!(
        What::of(&json!({ "resize_relative": { "width": "10%", "height": null } })),
        What::of(&json!({ "resize_relative": { "width": "10%" } }))
    );
    // held, it is another thing than pressed
    assert_ne!(
        What::of(&json!({ "on_press": "close" })),
        What::of(&json!("close"))
    );
}

#[test]
fn a_name_is_the_configs_words_then_the_tables_then_what_it_runs() {
    let name = |v: Value| name_of(&v);
    assert_eq!(name(json!({ "spawn": ["btop"], "description": "Load" })), "load");
    assert_eq!(name(json!("close")), "close");
    assert_eq!(name(shell_bind("settingsToggle")), "settings");
    assert_eq!(name(shell_bind("eqToggle")), "eq");
    assert_eq!(
        name(json!({ "spawn": ["/nix/store/x-kitty/bin/kitty"] })),
        "terminal (kitty)"
    );
    assert_eq!(name(json!({ "spawn": ["kitty", "-e", "htop"] })), "kitty -e htop");
    assert_eq!(name(json!({ "spawn_sh": "a | b" })), "a | b");
}

#[test]
fn keys_typed_alone_are_refused_and_function_keys_are_not() {
    for keys in ["q", "Shift+q", "space", "Return", "Tab", "Left"] {
        assert!(Combo::parse(keys).types(), "{keys}");
    }
    for keys in [
        "F5",
        "Shift+F5",
        "XF86Tools",
        "Print",
        "Mod+q",
        "Ctrl+Alt+Delete",
        "Alt+Tab",
    ] {
        assert!(!Combo::parse(keys).types(), "{keys}");
    }
}

// the list

#[test]
fn a_row_lists_every_set_of_keys_with_the_layer_that_wins() {
    let l = layers(&[("Mod+Return", json!({ "spawn": ["kitty"] }))], &[]);
    let rows = rows(&l, &Edits::new());
    let close = row(&rows, "close");
    assert_eq!(close.keys(), "Alt+F4 , Mod+Q");
    assert_eq!(
        (close.layer, close.yours(), &close.trouble),
        (Layer::Base, false, &None)
    );
    // the shell's Mod+F took the base maximize's keys
    assert_eq!(row(&rows, "maximize").keys(), "Mod+Ctrl+Up , Mod+D");
    assert_eq!(row(&rows, "fullscreen").keys(), "Mod+F , Mod+Shift+F");
    let term = row(&rows, "terminal (kitty)");
    assert_eq!(
        (term.layer, term.group, term.yours()),
        (Layer::Nix, Group::Session, true)
    );
    assert_eq!(term.kept, Some(Kept::Terminal));
    // the switcher's own release bind is no row
    assert!(!rows.iter().any(|r| r.name.contains("commit")));
    assert!(row(&rows, "show the workspace numbers").held);
}

#[test]
fn a_run_of_workspaces_is_one_row_until_it_is_opened_or_differs() {
    let l = layers(&[], &[]);
    let folded = rows(&l, &Edits::new());
    let run = row(&folded, "go to workspace 1 to 10");
    assert_eq!((run.keys().as_str(), run.run.len()), ("Mod+1 .. 0", 10));
    let open = l.rows(&Edits::new(), &BTreeSet::from([run.run[0].clone()]));
    assert_eq!(row(&open, "go to workspace 10").keys(), "Mod+0");
    let e = l
        .give(&Edits::new(), &json!({ "workspace": 3 }), None, "Mod+F3")
        .unwrap();
    assert_eq!(row(&rows(&l, &e), "go to workspace 3").keys(), "Mod+3 , Mod+F3");
}

#[test]
fn an_apps_shortcut_on_taken_keys_is_a_clash() {
    let l = layers(&[], &[("Mod+Shift+M", "Mute"), ("Mod+Q", "Quit")]);
    let rows = rows(&l, &Edits::new());
    assert_eq!(row(&rows, "discord: mute").trouble, None);
    assert_eq!(
        row(&rows, "discord: quit").trouble,
        Some(Trouble::Beaten {
            keys: "Mod+Q".into(),
            by: "close".into()
        })
    );
    let on = l.holders(&Edits::new(), "Mod+Q");
    assert_eq!(
        on.iter().map(|h| (h.name.as_str(), h.wins)).collect::<Vec<_>>(),
        [("close", true), ("discord: quit", false)]
    );
}

#[test]
fn the_real_modifier_next_to_mod_is_a_clash() {
    let l = layers(&[("Super+V", json!({ "spawn": ["x"] }))], &[]);
    let rows = rows(&l, &Edits::new());
    // hecate takes the first by name: Mod+V
    assert_eq!(
        row(&rows, "x").trouble,
        Some(Trouble::Beaten {
            keys: "Super+V".into(),
            by: "clipboard".into()
        })
    );
}

#[test]
fn a_program_that_is_gone_is_said() {
    let l = layers(
        &[("Mod+B", json!({ "spawn": ["/nix/store/missing/bin/btop"] }))],
        &[],
    );
    assert!(matches!(
        row(&rows(&l, &Edits::new()), "btop").trouble,
        Some(Trouble::Gone(_))
    ));
}

#[test]
fn what_only_the_nix_store_has_cannot_be_written() {
    let l = layers(&[], &[]);
    let only = |v: Value| l.store_only(&v);
    for (value, program) in [
        // what `writeShellScript` gives
        (
            json!({ "spawn": ["/nix/store/0abc-missing-script"] }),
            "0abc-missing-script",
        ),
        (
            json!({ "spawn": ["/nix/store/0abc-tools/bin/missing", "-x"] }),
            "missing",
        ),
        (
            json!({ "spawn_sh": "sleep 1; /nix/store/0abc-tools/bin/missing" }),
            "missing",
        ),
        (
            json!({ "action": { "spawn": ["/nix/store/0abc-missing"] } }),
            "0abc-missing",
        ),
        // an argument stays a path, and the path goes away
        (
            json!({ "spawn": ["kitty", "-e", "/nix/store/0abc-x/bin/htop"] }),
            "htop",
        ),
        (
            json!({ "spawn_sh": "x --file=/nix/store/0abc-x/a.conf" }),
            "a.conf",
        ),
    ] {
        assert_eq!(only(value.clone()).as_deref(), Some(program), "{value}");
    }
    for value in [
        shell_bind("searchToggle"),
        json!({ "spawn_sh": "timeout 1 /nix/store/0abc-x/bin/hecate-shell msg a || wpctl b" }),
        json!({ "spawn": ["missing"] }),
        json!("close"),
    ] {
        assert_eq!(only(value.clone()), None, "{value}");
    }
}

#[test]
fn a_moved_command_line_with_store_paths_is_still_the_same_action() {
    let volume = json!({ "spawn_sh": "timeout 1 /nix/store/0abc-x/bin/hecate-shell msg a || wpctl b" });
    let l = layers(&[("Mod+F7", volume.clone())], &[]);
    let away = l.give(&Edits::new(), &volume, Some("Mod+F7"), "Mod+F8").unwrap();
    let moved = json!({ "spawn_sh": "timeout 1 hecate-shell msg a || wpctl b" });
    assert_eq!(What::of(&moved), What::of(&volume));
    // and moving it back by hand leaves nothing changed
    let back = l.give(&away, &moved, Some("Mod+F8"), "Mod+F7").unwrap();
    assert!(back.is_empty(), "{back:?}");
}

#[test]
fn searching_matches_name_keys_and_layer() {
    let l = layers(&[("Mod+B", json!({ "spawn": ["btop"] }))], &[]);
    let rows = rows(&l, &Edits::new());
    let found = |q: &str| {
        rows.iter()
            .filter(|r| r.matches(q))
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(found("snap left"), ["snap to the left half"]);
    assert_eq!(found("mod+escape"), ["settings"]);
    assert_eq!(found("btop yours"), ["btop"]);
}

// changes

#[test]
fn giving_new_keys_moves_a_bind_and_frees_the_old_ones() {
    let l = layers(&[], &[]);
    let maximize = json!("toggle_maximize");
    let e = l
        .give(&Edits::new(), &maximize, Some("Mod+D"), "Mod+Ctrl+M")
        .unwrap();
    assert_eq!(keys_of(&l, &e, "maximize"), ["Mod+Ctrl+M", "Mod+Ctrl+Up"]);
    assert_eq!(
        written(&e),
        BTreeMap::from([
            ("Mod+D".into(), json!("none")),
            ("Mod+Ctrl+M".into(), maximize.clone())
        ])
    );
    // and back: nothing of ours is left
    let e = l.give(&e, &maximize, Some("Mod+Ctrl+M"), "Mod+D").unwrap();
    assert_eq!(e, Edits::new());
}

#[test]
fn a_second_set_is_added_and_taken_away_on_its_own() {
    let l = layers(&[], &[]);
    let e = l.give(&Edits::new(), &json!("close"), None, "Mod+F9").unwrap();
    assert_eq!(keys_of(&l, &e, "close"), ["Alt+F4", "Mod+F9", "Mod+Q"]);
    let e = l.take_away(&e, "Mod+Q").unwrap();
    assert_eq!(keys_of(&l, &e, "close"), ["Alt+F4", "Mod+F9"]);
    assert_eq!(written(&e)["Mod+Q"], json!("none"));
}

#[test]
fn taking_keys_leaves_the_loser_without_any_and_says_so() {
    let l = layers(&[], &[]);
    let e = l
        .give(&Edits::new(), &json!("toggle_maximize"), Some("Mod+D"), "Mod+V")
        .unwrap();
    let r = rows(&l, &e);
    let clip = row(&r, "clipboard");
    assert_eq!(clip.keys(), "no keys");
    assert_eq!(
        clip.trouble,
        Some(Trouble::NoKeys {
            keys: "Mod+V".into(),
            by: "maximize".into()
        })
    );
    // taken away on purpose, no keys is no clash
    let e = l.take_away(&Edits::new(), "Mod+V").unwrap();
    assert_eq!(row(&rows(&l, &e), "clipboard").trouble, None);
}

#[test]
fn taking_a_twice_spelled_set_frees_the_other_spelling() {
    let l = layers(&[("Super+B", json!({ "spawn": ["btop"] }))], &[]);
    let e = l.give(&Edits::new(), &json!("close"), None, "Mod+B").unwrap();
    assert_eq!(written(&e)["Super+B"], json!("none"));
    assert_eq!(row(&rows(&l, &e), "close").trouble, None);
}

#[test]
fn reset_gives_the_default_keys_back() {
    let l = layers(&[], &[]);
    let max = json!("toggle_maximize");
    let e = l.give(&Edits::new(), &max, Some("Mod+D"), "Mod+Ctrl+M").unwrap();
    let e = l.give(&e, &json!({ "spawn": ["btop"] }), None, "Mod+D").unwrap();
    let r = rows(&l, &e);
    let r = row(&r, "maximize");
    assert!(r.changed());
    assert_eq!(l.in_the_way(&e, r), Some(("Mod+D".into(), "btop".into())));
    let e = l.reset(&e, r).unwrap();
    assert_eq!(e, Edits::new());
}

#[test]
fn a_nix_bind_is_the_default_of_what_it_replaces() {
    let l = layers(&[("Mod+Return", json!({ "spawn": ["kitty"] }))], &[]);
    let kitty = json!({ "spawn": ["kitty"] });
    let e = l
        .give(&Edits::new(), &kitty, Some("Mod+Return"), "Mod+Ctrl+Return")
        .unwrap();
    // the base's own terminal doesn't come back on Mod+Return
    assert_eq!(written(&e)["Mod+Return"], json!("none"));
    let r = rows(&l, &e);
    assert_eq!(row(&r, "terminal (kitty)").defaults[0].keys, "Mod+Return");
}

#[test]
fn a_program_is_written_by_name_so_it_outlives_an_update() {
    let l = layers(&[], &[]);
    let e = l
        .give(
            &Edits::new(),
            &shell_bind("searchToggle"),
            Some("Mod+A"),
            "Mod+Space",
        )
        .unwrap();
    assert_eq!(
        written(&e)["Mod+Space"],
        json!({ "spawn": ["hecate-shell", "msg", "shortcut", "trigger", "searchToggle"] })
    );
    // flags stay with it
    let mute = json!({ "spawn": ["wpctl"], "allow_when_locked": true });
    let e = l.give(&Edits::new(), &mute, None, "Mod+F8").unwrap();
    assert_eq!(written(&e)["Mod+F8"], mute);
}

// no way to lock yourself out

#[test]
fn the_terminal_settings_and_session_menu_keep_a_set_of_keys() {
    let l = layers(&[], &[]);
    let none = Edits::new();
    for (keys, kept) in [
        ("Mod+Return", Kept::Terminal),
        ("Mod+Escape", Kept::Settings),
        ("Ctrl+Alt+Delete", Kept::Session),
    ] {
        assert_eq!(l.take_away(&none, keys), Err(kept), "taken away");
        assert_eq!(
            l.give(&none, &json!("close"), None, keys),
            Err(kept),
            "given away"
        );
    }
    // moved is fine, and then the old keys are free to take
    let e = l
        .give(
            &none,
            &shell_bind("settingsToggle"),
            Some("Mod+Escape"),
            "Mod+Comma",
        )
        .unwrap();
    assert!(l.give(&e, &json!("close"), None, "Mod+Escape").is_ok());
    assert_eq!(l.take_away(&e, "Mod+Comma"), Err(Kept::Settings));
}

#[test]
fn a_reset_cannot_take_the_last_keys_of_a_kept_action_either() {
    let l = layers(&[], &[]);
    // settings moved to Mod+D, whose maximize went away; resetting maximize would take it back
    let e = l
        .give(
            &Edits::new(),
            &shell_bind("settingsToggle"),
            Some("Mod+Escape"),
            "Mod+D",
        )
        .unwrap();
    let r = rows(&l, &e);
    assert_eq!(l.reset(&e, row(&r, "maximize")), Err(Kept::Settings));
}

#[test]
fn keys_that_another_bind_beats_dont_count_as_kept() {
    // Super+Escape by hand beats nothing: Mod+Escape sorts first and stays the settings' own
    let l = layers(&[("Alt+Escape", json!({ "spawn": ["x"] }))], &[]);
    assert!(l.take_away(&Edits::new(), "Alt+Escape").is_ok());
    assert_eq!(l.take_away(&Edits::new(), "Mod+Escape"), Err(Kept::Settings));
}

#[test]
fn a_terminal_that_is_gone_is_no_way_back() {
    let gone = json!({ "spawn": ["/nix/store/missing/bin/foot"] });
    let l = layers(&[("Mod+F9", gone)], &[]);
    assert_eq!(l.take_away(&Edits::new(), "Mod+Return"), Err(Kept::Terminal));
    // the one that starts nothing can go
    assert!(l.take_away(&Edits::new(), "Mod+F9").is_ok());
}

#[test]
fn an_edit_that_a_later_config_file_overrules_is_said() {
    let l = layers(&[], &[]);
    let e = l.give(&Edits::new(), &json!("close"), None, "Mod+F9").unwrap();
    // hecate's config layer, as read here, doesn't have it
    assert_eq!(l.overruled(&e), ["Mod+F9"]);
}

// the cheat sheet

mod sheet_tests {
    use hecate_ipc::Chord;
    use iced::keyboard::{Key, Modifiers, key::Named};
    use std::sync::Arc;

    use super::super::sheet::{Line, sections};
    use super::super::{Keys, Message};
    use super::*;
    use crate::config::Config;
    use crate::core::panel::{Ctx, Event, Panel};

    fn lines(l: &Layers) -> Vec<(String, String)> {
        sections(l)
            .into_iter()
            .flat_map(|(_, l)| l)
            .map(|l: Line| (l.name, l.keys))
            .collect()
    }

    fn keys<'a>(lines: &'a [(String, String)], name: &str) -> &'a str {
        let l = lines.iter().find(|(n, _)| n == name);
        &l.unwrap_or_else(|| panic!("no {name} in {lines:?}")).1
    }

    #[test]
    fn what_belongs_together_is_one_line() {
        let l = lines(&layers(&[], &[]));
        for (name, want) in [
            ("focus that way", "Mod+arrows"),
            ("snap to a half", "Mod+Ctrl+left right"),
            ("next, previous", "Mod+U, I"),
            ("go to workspace", "Mod+1 .. 0"),
            ("take the window there", "Mod+Shift+1 .. 0"),
            ("close", "Mod+Q, Alt+F4"),
            ("show the workspace numbers", "hold Mod"),
        ] {
            assert_eq!(keys(&l, name), want, "{name}");
        }
        assert!(!l.iter().any(|(n, _)| n == "focus to the left"));
        assert!(
            !l.iter().any(|(n, _)| n == "louder"),
            "it is printed on the keyboard"
        );
        assert_eq!(keys(&l, "play or pause"), "Mod+Shift+P");
    }

    #[test]
    fn a_family_whose_keys_were_changed_is_shown_one_by_one() {
        let moved = [
            ("Mod+Left", json!("none")),
            ("Mod+J", json!("none")),
            ("Mod+F9", json!({ "focus_direction": "left" })),
        ];
        let l = lines(&layers(&moved, &[]));
        assert_eq!(keys(&l, "focus to the left"), "Mod+F9");
        assert!(!l.iter().any(|(n, _)| n == "focus that way"));
    }

    #[test]
    fn a_search_finds_a_line_by_keys_it_doesnt_show() {
        let all = sections(&layers(&[], &[]));
        let found = |q: &str| -> Vec<String> {
            let lines = all.iter().flat_map(|(_, l)| l);
            lines.filter(|l| l.matches(q)).map(|l| l.name.clone()).collect()
        };
        assert_eq!(found("alt+f4"), ["close"]);
        assert_eq!(found("previous workspace"), ["next, previous"]);
        assert!(found("page_up").contains(&"next, previous".to_owned()));
    }

    fn open(ctx: &Ctx) -> Keys {
        let mut k = Keys::default();
        let _ = k.shortcut("keysToggle", true, ctx);
        let _ = k.update(Message::Loaded(Ok(Arc::new(layers(&[], &[])))), ctx);
        k
    }

    fn press(k: &mut Keys, key: Named, ctx: &Ctx) {
        let _ = k.update(Message::Key(Key::Named(key), Modifiers::empty(), false), ctx);
    }

    #[test]
    fn it_opens_filters_finds_by_key_and_closes() {
        let ctx = Ctx::new(Arc::new(Config::default()));
        let mut k = open(&ctx);
        assert_eq!(k.surfaces(&ctx).len(), 1);
        let _ = k.update(Message::Input("clip".into()), &ctx);
        assert_eq!(k.matching(), 1);
        press(&mut k, Named::Tab, &ctx);
        assert_eq!(k.find, Some(None));
        let _ = k.update(Message::Chord(k.waits, Ok(Chord::Keys("Mod+V".into()))), &ctx);
        assert!(matches!(&k.find, Some(Some(Ok((_, on)))) if on[0].name == "clipboard"));
        // esc goes back one step at a time
        press(&mut k, Named::Escape, &ctx);
        press(&mut k, Named::Escape, &ctx);
        assert!(k.open && k.query.is_empty() && k.find.is_none());
        press(&mut k, Named::Escape, &ctx);
        assert!(!k.open);
    }

    #[test]
    fn a_search_goes_to_the_first_line_it_finds() {
        let ctx = Ctx::new(Arc::new(Config::default()));
        let mut k = open(&ctx);
        let mut at = |q: &str| {
            let _ = k.update(Message::Input(q.into()), &ctx);
            super::super::view::first_match(&k)
        };
        assert_eq!(at(""), 0.);
        assert_eq!(at("no such thing"), 0.);
        assert_eq!(at("launcher"), 0., "the top of its column");
        assert!(at("go to workspace") > 400., "under all of the windows group");
    }

    #[test]
    fn every_letter_can_start_a_search() {
        let ctx = Ctx::new(Arc::new(Config::default()));
        for c in 'a'..='z' {
            let mut k = open(&ctx);
            let _ = k.update(Message::Input(c.into()), &ctx);
            assert!(k.open && k.query == c.to_string(), "{c}");
        }
    }

    #[test]
    fn nothing_of_it_is_up_under_the_lock() {
        let mut ctx = Ctx::new(Arc::new(Config::default()));
        let mut k = open(&ctx);
        press(&mut k, Named::Tab, &ctx);
        ctx.locking = true;
        assert!(k.surfaces(&ctx).is_empty());
        let _ = k.event(&Event::Config, &ctx);
        assert!(!k.open && !k.mapped && k.find.is_none());
        let _ = k.shortcut("keysToggle", true, &ctx);
        assert!(!k.open);
        let call = crate::ipc::Call::new("keys", "open", &[]).check().unwrap();
        assert!(matches!(
            k.ipc(&call, &ctx),
            crate::core::panel::Answer::Done(Err(_), _)
        ));
    }

    #[test]
    fn another_program_reading_the_keyboard_is_said_and_the_shell_is_not() {
        let ctx = Ctx::new(Arc::new(Config::default()));
        let mut k = Keys::default();
        let mut tell = |waiting, pid| {
            let e = hecate_ipc::Event::ChordChanged { waiting, pid };
            let _ = k.event(&Event::Compositor(Arc::new(e)), &ctx);
            k.surfaces(&ctx).len()
        };
        assert_eq!(tell(true, Some(1)), 1);
        assert_eq!(tell(false, None), 0);
        assert_eq!(tell(true, Some(std::process::id() as i32)), 0);
        assert_eq!(tell(true, None), 1, "nobody knows who: still said");
    }
}
