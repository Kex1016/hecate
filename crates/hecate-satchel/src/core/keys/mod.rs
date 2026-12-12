//! Satchel's keys: the commands a keymap can run, typed, and the default keymap.
//!
//! The format and the matching are `hecate-keys`'. This module says which commands exist in
//! which section ([`Command::parse`]), carries the default keymap ([`DEFAULT_KEYMAP`]) and
//! loads the user's files over it ([`load_keymap`]).
//!
//! The UI never looks at strings: a chord's `run` is parsed into a [`Command`] once, when the
//! keymap is built, and a chord whose command doesn't parse is listed in the help instead of
//! bound (see `hecate_keys::Support`).

mod command;

pub use command::{
    Command, CommandError, CopyWhat, InputMove, JumpKind, KillKind, MarkOp, Move, RenameCursor, SearchVia,
    State,
};

use std::path::Path;

use hecate_keys::{Action, CommandSet, Keymap, Loader, Support};

use crate::core::config::Dirs;
use crate::core::plugin::UNSUPPORTED;

/// The keys Satchel starts with, in yazi's `keymap.toml` format.
pub const DEFAULT_KEYMAP: &str = include_str!("default.toml");

/// The sections Satchel has commands for. A keymap file may hold others (the editor's, the
/// viewer's); those are not checked here.
pub const SECTIONS: &[&str] = &["mgr", "tasks", "spot", "pick", "input", "confirm", "cmp", "help"];

/// Tells `hecate-keys` which commands Satchel has.
pub struct SatchelCommands;

impl CommandSet for SatchelCommands {
    fn support(&self, section: &str, action: &Action) -> Support {
        if !SECTIONS.contains(&section) {
            return Support::Yes;
        }
        match Command::parse(section, action) {
            Ok(_) => Support::Yes,
            Err(CommandError::Unknown) => Support::Unknown,
            Err(CommandError::Unsupported) => Support::Unsupported(UNSUPPORTED.to_string()),
            Err(CommandError::Invalid(why)) => Support::Invalid(why),
        }
    }
}

/// Where the user's keymaps are, in the order they are read (later ones win).
pub fn keymap_files(dirs: &Dirs, use_yazi_keymap: bool) -> Vec<(String, std::path::PathBuf)> {
    let mut files = Vec::new();
    if use_yazi_keymap {
        files.push(("yazi".to_string(), dirs.config.join("yazi/keymap.toml")));
    }
    files.push(("satchel".to_string(), dirs.satchel_config().join("keymap.toml")));
    files
}

/// The default keymap with the user's files on top. A file that is missing is skipped; one that
/// can't be read or parsed adds a diagnostic, and the keymap is still complete.
pub fn load_keymap(dirs: &Dirs, use_yazi_keymap: bool) -> Keymap {
    let mut texts: Vec<(String, String)> = vec![("default".into(), DEFAULT_KEYMAP.into())];
    let mut unreadable = Vec::new();
    for (origin, path) in keymap_files(dirs, use_yazi_keymap) {
        match read_text(&path) {
            Ok(Some(text)) => texts.push((path.display().to_string(), text)),
            Ok(None) => {}
            Err(e) => unreadable.push(format!("{origin}: {}: {e}", path.display())),
        }
    }
    let mut loader = Loader::new(&SatchelCommands);
    for (origin, text) in &texts {
        loader.add(origin, text);
    }
    let mut km = loader.build();
    km.push_diagnostics(unreadable.into_iter().map(|m| hecate_keys::Diagnostic {
        origin: "keymap".into(),
        section: String::new(),
        message: m,
    }));
    km
}

fn read_text(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_keys::{HelpState, Key, Outcome};

    fn k(s: &str) -> Key {
        Key::parse(s).unwrap()
    }

    fn run(km: &Keymap, section: &str, keys: &[&str]) -> Command {
        let keys: Vec<Key> = keys.iter().map(|s| k(s)).collect();
        match km.step(section, &keys) {
            Outcome::Run(c) => Command::parse(section, &c.run[0]).unwrap(),
            o => panic!("{keys:?}: {o:?}"),
        }
    }

    fn defaults() -> Keymap {
        Keymap::load(&SatchelCommands, &[("default", DEFAULT_KEYMAP)])
    }

    #[test]
    fn the_default_keymap_loads_clean() {
        let km = defaults();
        assert!(km.diagnostics().is_empty(), "{:#?}", km.diagnostics());
        for s in SECTIONS {
            assert!(!km.chords(s).is_empty(), "no chords for [{s}]");
            assert!(km.inactive(s).is_empty(), "[{s}] has chords the commands reject");
        }
    }

    #[test]
    fn no_default_chord_is_shadowed_by_another() {
        // Loading drops a chord whose keys an earlier one already has; count what the file says.
        let table: toml::Table = DEFAULT_KEYMAP.parse().unwrap();
        for (section, body) in &table {
            let list = body["keymap"].as_array().unwrap();
            assert_eq!(
                km_len(&defaults(), section),
                list.len(),
                "[{section}] has a chord on keys another one already uses"
            );
        }
    }

    fn km_len(km: &Keymap, section: &str) -> usize {
        km.chords(section).len()
    }

    #[test]
    fn yazi_s_main_keys_do_what_the_plan_says() {
        let km = defaults();
        assert_eq!(run(&km, "mgr", &["j"]), Command::Arrow(Move::By(1)));
        assert_eq!(run(&km, "mgr", &["g", "g"]), Command::Arrow(Move::Top));
        assert_eq!(run(&km, "mgr", &["G"]), Command::Arrow(Move::Bottom));
        assert_eq!(run(&km, "mgr", &["H"]), Command::Back);
        assert_eq!(run(&km, "mgr", &["y"]), Command::Yank { cut: false });
        assert_eq!(run(&km, "mgr", &["x"]), Command::Yank { cut: true });
        assert_eq!(
            run(&km, "mgr", &["p"]),
            Command::Paste {
                force: false,
                follow: false
            }
        );
        assert_eq!(
            run(&km, "mgr", &["d"]),
            Command::Remove {
                permanently: false,
                force: false
            }
        );
        assert_eq!(
            run(&km, "mgr", &["D"]),
            Command::Remove {
                permanently: true,
                force: false
            }
        );
        assert_eq!(run(&km, "mgr", &["u"]), Command::Undo);
        assert_eq!(run(&km, "mgr", &["U"]), Command::Redo);
        assert_eq!(run(&km, "mgr", &["c", "c"]), Command::Copy(CopyWhat::Path));
        assert_eq!(run(&km, "mgr", &["z"]), Command::Jump(JumpKind::Zoxide));
        assert_eq!(run(&km, "mgr", &["s"]), Command::Search { via: SearchVia::Name });
        assert_eq!(
            run(&km, "mgr", &["S"]),
            Command::Search {
                via: SearchVia::Content
            }
        );
        assert_eq!(run(&km, "mgr", &["T"]), Command::Terminal);
        assert_eq!(run(&km, "mgr", &["<Tab>"]), Command::Spot);
        assert_eq!(run(&km, "mgr", &["w"]), Command::TasksShow);
        assert_eq!(run(&km, "mgr", &["~"]), Command::Help);
        assert_eq!(
            run(&km, "mgr", &["M"]),
            Command::Mark {
                op: MarkOp::Set,
                letter: None
            }
        );
        assert_eq!(
            run(&km, "mgr", &["'"]),
            Command::Mark {
                op: MarkOp::Jump,
                letter: None
            }
        );
    }

    #[test]
    fn space_selects_then_moves_down() {
        let km = defaults();
        let Outcome::Run(c) = km.step("mgr", &[k("<Space>")]) else {
            panic!()
        };
        assert_eq!(c.run.len(), 2);
        assert_eq!(
            Command::parse("mgr", &c.run[0]).unwrap(),
            Command::Toggle(State::Toggle)
        );
        assert_eq!(
            Command::parse("mgr", &c.run[1]).unwrap(),
            Command::Arrow(Move::By(1))
        );
    }

    #[test]
    fn desktop_chords() {
        let km = defaults();
        assert_eq!(run(&km, "mgr", &["<C-c>"]), Command::Yank { cut: false });
        assert_eq!(run(&km, "mgr", &["<C-x>"]), Command::Yank { cut: true });
        assert_eq!(
            run(&km, "mgr", &["<C-v>"]),
            Command::Paste {
                force: false,
                follow: false
            }
        );
        assert_eq!(run(&km, "mgr", &["<C-z>"]), Command::Undo);
        assert_eq!(run(&km, "mgr", &["<C-S-z>"]), Command::Redo);
        assert_eq!(
            run(&km, "mgr", &["<F2>"]),
            Command::Rename {
                cursor: RenameCursor::BeforeExt,
                force: false
            }
        );
        assert_eq!(
            run(&km, "mgr", &["<Delete>"]),
            Command::Remove {
                permanently: false,
                force: false
            }
        );
        assert_eq!(
            run(&km, "mgr", &["<S-Delete>"]),
            Command::Remove {
                permanently: true,
                force: false
            }
        );
        assert_eq!(run(&km, "mgr", &["<A-Left>"]), Command::Back);
        assert_eq!(run(&km, "mgr", &["<A-Up>"]), Command::Leave);
        assert_eq!(run(&km, "mgr", &["<C-l>"]), Command::Cd(None));
    }

    #[test]
    fn which_key_hint_for_goto() {
        let km = defaults();
        let Outcome::Pending(c) = km.step("mgr", &[k("g")]) else {
            panic!()
        };
        assert!(c.len() > 10);
        assert!(c.iter().any(|c| c.next == k("h") && c.desc == "Go home"));
        assert!(c.iter().any(|c| c.next == k("t") && c.desc == "Go to the trash"));
    }

    #[test]
    fn the_context_menu_can_show_each_key() {
        let km = defaults();
        assert_eq!(km.keys_for("mgr", "yank").as_deref(), Some("y"));
        assert_eq!(km.keys_for("mgr", "remove").as_deref(), Some("d"));
        assert_eq!(km.keys_for("mgr", "undo").as_deref(), Some("u"));
    }

    fn write(p: &std::path::Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn user_files_layer_over_the_defaults() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        // yazi's file: a plugin chord, an unknown command, a rebind.
        write(
            &d.config.join("yazi/keymap.toml"),
            r#"[mgr]
prepend_keymap = [
  { on = "q", run = "close", desc = "yazi's q" },
  { on = "<C-g>", run = "plugin jump-to-char", desc = "Jump to a char" },
  { on = "<C-k>", run = "plugin zoxide" },
  { on = "<C-h>", run = "frobnicate" },
]"#,
        );
        // Satchel's own wins over yazi's.
        write(
            &d.satchel_config().join("keymap.toml"),
            "[mgr]\nprepend_keymap = [ { on = \"q\", run = \"quit --no-cwd-file\", desc = \"mine\" } ]\n",
        );
        let km = load_keymap(&d, true);
        assert_eq!(run(&km, "mgr", &["q"]), Command::Quit { no_cwd_file: true });
        assert_eq!(run(&km, "mgr", &["<C-k>"]), Command::Jump(JumpKind::Zoxide));
        // The defaults are still there.
        assert_eq!(run(&km, "mgr", &["j"]), Command::Arrow(Move::By(1)));
        // The plugin chord is listed as unsupported, quietly; the unknown one is a diagnostic.
        let help = km.help("mgr");
        let plugin = help.iter().find(|h| h.keys == "<C-g>").unwrap();
        assert_eq!(plugin.state, HelpState::Inactive(UNSUPPORTED.into()));
        assert_eq!(km.diagnostics().len(), 1, "{:#?}", km.diagnostics());
        assert!(km.diagnostics()[0].message.contains("frobnicate"));
        // Without yazi's file only Satchel's applies.
        let km = load_keymap(&d, false);
        assert!(km.help("mgr").iter().all(|h| h.keys != "<C-g>"));
        assert_eq!(run(&km, "mgr", &["q"]), Command::Quit { no_cwd_file: true });
    }

    #[test]
    fn a_full_replacement_drops_the_desktop_chords() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        write(
            &d.satchel_config().join("keymap.toml"),
            "[mgr]\nkeymap = [ { on = \"q\", run = \"quit\" } ]\n",
        );
        let km = load_keymap(&d, true);
        assert_eq!(km.chords("mgr").len(), 1);
        assert!(
            !km.chords("tasks").is_empty(),
            "other sections keep their defaults"
        );
    }

    #[test]
    fn a_broken_user_file_leaves_the_defaults_and_one_diagnostic() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        write(&d.satchel_config().join("keymap.toml"), "[mgr\n");
        let km = load_keymap(&d, true);
        assert_eq!(km.diagnostics().len(), 1);
        assert_eq!(run(&km, "mgr", &["j"]), Command::Arrow(Move::By(1)));
    }

    #[test]
    fn an_unreadable_user_file_is_a_diagnostic() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        // A directory where the file should be: reading it fails with something other than
        // "not found".
        std::fs::create_dir_all(d.satchel_config().join("keymap.toml")).unwrap();
        let km = load_keymap(&d, true);
        assert_eq!(km.diagnostics().len(), 1, "{:#?}", km.diagnostics());
    }

    #[test]
    fn other_apps_sections_pass_through() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        write(
            &d.satchel_config().join("keymap.toml"),
            "[editor]\nkeymap = [ { on = \"i\", run = \"insert_mode\" } ]\n",
        );
        let km = load_keymap(&d, true);
        assert!(km.diagnostics().is_empty());
        assert_eq!(km.chords("editor").len(), 1);
    }

    #[test]
    fn a_missing_yazi_file_is_not_a_problem() {
        let t = tempfile::tempdir().unwrap();
        let km = load_keymap(&Dirs::under(t.path()), true);
        assert!(km.diagnostics().is_empty());
    }
}
