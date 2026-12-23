//! Wisp's keys: the commands a keymap can run, typed, and the default keymap.
//!
//! The format and the matching are `hecate-keys`'. A chord's `run` is parsed into a [`Command`]
//! once, when the keymap is built; a chord whose command doesn't parse is listed in the help
//! instead of bound.

use hecate_keys::{Action, CommandSet, Diagnostic, Keymap, Loader, Support};

use crate::act::Signal;
use crate::config::Dirs;
use crate::table::{Column, Mode};

/// The keys Wisp starts with.
pub const DEFAULT_KEYMAP: &str = include_str!("default.toml");

/// The one section Wisp has commands for.
pub const SECTION: &str = "wisp";

/// How far `arrow` moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Rows(isize),
    /// A share of the rows shown: `50%` is half a page.
    Page(f32),
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sort {
    By(Column),
    Next,
    Prev,
    Reverse,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Quit,
    Escape,
    Arrow(Step),
    /// 1 overview, 2 processes; `None` is the other one.
    Tab(Option<u8>),
    /// `None` cycles.
    Mode(Option<Mode>),
    Filter,
    Follow,
    Sort(Sort),
    /// `None` opens the menu.
    Signal(Option<Signal>),
    Nice,
    Io,
    Priority,
    StopUnit,
    /// Opens the unit (`--toggle` closes it when open).
    Open {
        toggle: bool,
    },
    Close,
    Mark,
    Boxes,
    Overlay,
    /// Lists the open files in the details.
    Files,
    /// Lists the environment in the details.
    Environment,
    Help,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    Unknown,
    Invalid(String),
}

fn step(s: &str) -> Option<Step> {
    match s {
        "top" => return Some(Step::Top),
        "bottom" => return Some(Step::Bottom),
        _ => {}
    }
    if let Some(p) = s.strip_suffix('%') {
        return p.parse::<f32>().ok().map(|v| Step::Page(v / 100.));
    }
    s.parse().ok().map(Step::Rows)
}

impl Command {
    pub fn parse(a: &Action) -> Result<Command, CommandError> {
        let bad = |why: &str| CommandError::Invalid(why.to_owned());
        Ok(match a.name.as_str() {
            "quit" => Command::Quit,
            "escape" => Command::Escape,
            "arrow" => Command::Arrow(
                a.arg(0)
                    .and_then(step)
                    .ok_or_else(|| bad("arrow takes rows, a percentage, top or bottom"))?,
            ),
            "tab" => {
                if a.flag("next") {
                    Command::Tab(None)
                } else {
                    match a.arg(0) {
                        Some("1") => Command::Tab(Some(1)),
                        Some("2") => Command::Tab(Some(2)),
                        _ => return Err(bad("tab takes 1, 2 or --next")),
                    }
                }
            }
            "mode" => match a.arg(0) {
                None => Command::Mode(None),
                Some("list") => Command::Mode(Some(Mode::List)),
                Some("parent") | Some("tree") => Command::Mode(Some(Mode::Parent)),
                Some("unit") => Command::Mode(Some(Mode::Unit)),
                Some(_) => return Err(bad("mode takes list, parent or unit")),
            },
            "filter" => Command::Filter,
            "follow" => Command::Follow,
            "sort" => {
                if a.flag("next") {
                    Command::Sort(Sort::Next)
                } else if a.flag("prev") {
                    Command::Sort(Sort::Prev)
                } else if let Some(c) = a.arg(0) {
                    Command::Sort(Sort::By(Column::parse(c).ok_or_else(|| bad("not a column"))?))
                } else if a.flag("reverse") {
                    Command::Sort(Sort::Reverse)
                } else {
                    return Err(bad("sort takes a column, --next, --prev or --reverse"));
                }
            }
            "signal" => match a.arg(0) {
                None => Command::Signal(None),
                Some(s) => Command::Signal(Some(
                    Signal::parse(s).ok_or_else(|| bad("not a signal Wisp offers"))?,
                )),
            },
            "nice" => Command::Nice,
            "io" => Command::Io,
            "priority" => Command::Priority,
            "stop-unit" => Command::StopUnit,
            "open" => Command::Open {
                toggle: a.flag("toggle"),
            },
            "close" => Command::Close,
            "mark" => Command::Mark,
            "boxes" => Command::Boxes,
            "overlay" => Command::Overlay,
            "files" => Command::Files,
            "environment" => Command::Environment,
            "help" => Command::Help,
            _ => return Err(CommandError::Unknown),
        })
    }
}

/// Tells `hecate-keys` which commands Wisp has.
pub struct WispCommands;

impl CommandSet for WispCommands {
    fn support(&self, section: &str, action: &Action) -> Support {
        if section != SECTION {
            return Support::Yes;
        }
        match Command::parse(action) {
            Ok(_) => Support::Yes,
            Err(CommandError::Unknown) => Support::Unknown,
            Err(CommandError::Invalid(why)) => Support::Invalid(why),
        }
    }
}

/// The default keymap with the user's file on top. A file that is missing is skipped; one that
/// can't be read adds a diagnostic, and the keymap is still complete.
pub fn load_keymap(dirs: &Dirs) -> Keymap {
    let mut loader = Loader::new(&WispCommands);
    loader.add("default", DEFAULT_KEYMAP);
    let path = dirs.keymap_file();
    let mut unreadable = None;
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            loader.add(&path.display().to_string(), &text);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => unreadable = Some(format!("{}: {e}", path.display())),
    }
    let mut km = loader.build();
    if let Some(m) = unreadable {
        km.push_diagnostics([Diagnostic {
            origin: "keymap".into(),
            section: String::new(),
            message: m,
        }]);
    }
    km
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_keys::{Key, Outcome};

    fn defaults() -> Keymap {
        Keymap::load(&WispCommands, &[("default", DEFAULT_KEYMAP)])
    }

    fn run(km: &Keymap, keys: &str) -> Command {
        let k = hecate_keys::parse_sequence(keys).unwrap();
        match km.step(SECTION, &k) {
            Outcome::Run(c) => Command::parse(&c.run[0]).unwrap(),
            o => panic!("{keys}: {o:?}"),
        }
    }

    #[test]
    fn the_default_keymap_loads_clean() {
        let km = defaults();
        assert!(km.diagnostics().is_empty(), "{:#?}", km.diagnostics());
        assert!(!km.chords(SECTION).is_empty());
        assert!(km.inactive(SECTION).is_empty(), "{:#?}", km.inactive(SECTION));
    }

    #[test]
    fn the_keys_of_the_plan_do_what_it_says() {
        let km = defaults();
        assert_eq!(run(&km, "j"), Command::Arrow(Step::Rows(1)));
        assert_eq!(run(&km, "k"), Command::Arrow(Step::Rows(-1)));
        assert_eq!(run(&km, "K"), Command::Signal(None));
        assert_eq!(run(&km, "n"), Command::Nice);
        assert_eq!(run(&km, "t"), Command::Mode(None));
        assert_eq!(run(&km, "v"), Command::Overlay);
        assert_eq!(run(&km, "gg"), Command::Arrow(Step::Top));
        assert_eq!(run(&km, "/"), Command::Filter);
        assert_eq!(run(&km, "~"), Command::Help);
        assert_eq!(run(&km, "F"), Command::Follow);
        assert_eq!(run(&km, "<C-u>"), Command::Arrow(Step::Page(-0.5)));
        assert_eq!(run(&km, "<Delete>"), Command::Signal(Some(Signal::Term)));
    }

    #[test]
    fn a_user_file_goes_on_top() {
        let d = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            config: d.path().to_path_buf(),
            state: d.path().to_path_buf(),
        };
        std::fs::write(
            dirs.keymap_file(),
            "[[wisp.prepend_keymap]]\non = \"x\"\nrun = \"signal KILL\"\n",
        )
        .unwrap();
        let km = load_keymap(&dirs);
        assert_eq!(run(&km, "x"), Command::Signal(Some(Signal::Kill)));
        assert_eq!(run(&km, "j"), Command::Arrow(Step::Rows(1)));
    }

    #[test]
    fn bad_commands_are_listed_not_bound() {
        let km = Keymap::load(
            &WispCommands,
            &[(
                "t",
                "[wisp]\nkeymap = [{ on = \"a\", run = \"signal QUIT\" }, { on = \"b\", run = \"dance\" }, { on = \"c\", run = \"sort size\" }]",
            )],
        );
        assert!(km.chords(SECTION).is_empty());
        assert_eq!(km.inactive(SECTION).len(), 3);
    }
}
