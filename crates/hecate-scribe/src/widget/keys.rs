//! The editor's keys: its commands, the default `[editor]` / `[editor-insert]` keymap, the
//! settings that live in the same `[editor]` table, and iced key presses as `hecate-keys` keys.
//!
//! Keymaps are yazi's format through `hecate-keys`, the same file as Satchel's, so a key means
//! the same thing in the file manager and the editor.

use haiiro_iced::iced::keyboard::{self, key::Named};
use hecate_keys::{Action, CommandSet, Diagnostic, Key, KeyCode, Keymap, Loader, Mods, Support};

/// The keys Scribe starts with.
pub const DEFAULT_KEYMAP: &str = include_str!("default.toml");
/// Normal and visual mode.
pub const NORMAL: &str = "editor";
/// Insert mode, and the only mode when `modal = false`.
pub const INSERT: &str = "editor-insert";

/// Commands an app around the widget runs (the widget hands them over as
/// [`super::Event::Command`]). A host that lacks one gets the chord listed as inactive.
pub const APP_COMMANDS: &[&str] = &[
    "command",
    "write",
    "quit",
    "goto-line",
    "help",
    "tab-create",
    "tab-close",
    "tab-switch",
    "edit",
    // Scribe's bars (E2): the line a check marked, the CakeOS source of a store file, a draft.
    "goto-error",
    "nix-source",
    "draft",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Horizontal {
    By(i64),
    LineStart,
    FirstChar,
    LineEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vertical {
    By(i64),
    /// Percent of the visible rows (`-50%` is half a page up).
    Page(i64),
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertAt {
    Before,
    After,
    LineStart,
    LineEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kill {
    LineStart,
    LineEnd,
    WordBack,
}

/// A command the widget runs, parsed from a chord's `run` once when the keymap loads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Escape,
    Move(Horizontal),
    Arrow(Vertical),
    Forward {
        end: bool,
    },
    Backward,
    Scroll(i64),
    Bracket,
    Visual {
        line: bool,
    },
    SelectAll,
    Yank {
        line: bool,
    },
    Find {
        backwards: bool,
    },
    FindNext,
    FindPrev,
    FindWord,
    Insert(InsertAt),
    OpenLine {
        above: bool,
    },
    /// The selection, else the character under the cursor.
    Delete,
    /// The selection (or the line) into the register.
    Cut {
        line: bool,
    },
    Kill(Kill),
    Change {
        line: bool,
    },
    Paste {
        before: bool,
    },
    Join,
    Indent,
    Outdent,
    Undo,
    Redo,
    Newline,
    Tab,
    Backspace,
    /// The app's command, passed through as it was written.
    App(Action),
}

impl Cmd {
    /// Whether the command changes the text. None of these run on a read-only document.
    pub fn edits(&self) -> bool {
        matches!(
            self,
            Cmd::Insert(_)
                | Cmd::OpenLine { .. }
                | Cmd::Delete
                | Cmd::Cut { .. }
                | Cmd::Kill(_)
                | Cmd::Change { .. }
                | Cmd::Paste { .. }
                | Cmd::Join
                | Cmd::Indent
                | Cmd::Outdent
                | Cmd::Undo
                | Cmd::Redo
                | Cmd::Newline
                | Cmd::Tab
                | Cmd::Backspace
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    Unknown,
    Invalid(String),
}

fn int(a: &Action, i: usize) -> Result<i64, ParseError> {
    a.arg(i)
        .ok_or_else(|| ParseError::Invalid(format!("`{}` needs a number", a.name)))?
        .parse()
        .map_err(|_| ParseError::Invalid(format!("`{}`: not a number", a.name)))
}

/// Parses a chord's command (both sections share the names).
pub fn parse(a: &Action) -> Result<Cmd, ParseError> {
    Ok(match a.name.as_str() {
        "escape" => Cmd::Escape,
        "move" => Cmd::Move(match a.arg(0) {
            Some("bol") => Horizontal::LineStart,
            Some("eol") => Horizontal::LineEnd,
            Some("first") => Horizontal::FirstChar,
            _ => Horizontal::By(int(a, 0)?),
        }),
        "arrow" => Cmd::Arrow(match a.arg(0) {
            Some("top") => Vertical::Top,
            Some("bot") | Some("bottom") => Vertical::Bottom,
            Some(p) if p.ends_with('%') => Vertical::Page(
                p.trim_end_matches('%')
                    .parse()
                    .map_err(|_| ParseError::Invalid("`arrow`: not a percentage".into()))?,
            ),
            _ => Vertical::By(int(a, 0)?),
        }),
        "forward" => Cmd::Forward { end: a.flag("end") },
        "backward" => Cmd::Backward,
        "scroll" => Cmd::Scroll(int(a, 0)?),
        "bracket" => Cmd::Bracket,
        "visual" => Cmd::Visual { line: a.flag("line") },
        "select-all" => Cmd::SelectAll,
        "yank" => Cmd::Yank { line: a.flag("line") },
        "find" => Cmd::Find {
            backwards: a.flag("previous"),
        },
        "find-next" => Cmd::FindNext,
        "find-prev" => Cmd::FindPrev,
        "find-word" => Cmd::FindWord,
        "insert" => Cmd::Insert(if a.flag("append") {
            InsertAt::After
        } else if a.flag("bol") {
            InsertAt::LineStart
        } else if a.flag("eol") {
            InsertAt::LineEnd
        } else {
            InsertAt::Before
        }),
        "open-line" => Cmd::OpenLine {
            above: a.flag("above"),
        },
        "delete" => Cmd::Delete,
        "cut" => Cmd::Cut { line: a.flag("line") },
        "kill" => Cmd::Kill(match a.arg(0) {
            Some("bol") => Kill::LineStart,
            Some("eol") => Kill::LineEnd,
            Some("backward") => Kill::WordBack,
            _ => return Err(ParseError::Invalid("`kill` takes bol, eol or backward".into())),
        }),
        "change" => Cmd::Change { line: a.flag("line") },
        "paste" => Cmd::Paste {
            before: a.flag("before"),
        },
        "join" => Cmd::Join,
        "indent" => Cmd::Indent,
        "outdent" => Cmd::Outdent,
        "undo" => Cmd::Undo,
        "redo" => Cmd::Redo,
        "newline" => Cmd::Newline,
        "tab" => Cmd::Tab,
        "backspace" => Cmd::Backspace,
        n if APP_COMMANDS.contains(&n) => Cmd::App(a.clone()),
        _ => return Err(ParseError::Unknown),
    })
}

/// Tells `hecate-keys` which commands an editor has: the widget's, minus the editing ones when
/// read-only, plus those of [`APP_COMMANDS`] the host runs.
pub struct EditorCommands<'a> {
    pub read_only: bool,
    pub host: &'a [&'a str],
}

impl CommandSet for EditorCommands<'_> {
    fn support(&self, section: &str, action: &Action) -> Support {
        if section != NORMAL && section != INSERT {
            return Support::Yes;
        }
        match parse(action) {
            Ok(Cmd::App(a)) if self.host.contains(&a.name.as_str()) => Support::Yes,
            Ok(Cmd::App(_)) => Support::Unsupported("not in this view".into()),
            Ok(c) if self.read_only && c.edits() => Support::Unsupported("read-only".into()),
            Ok(_) => Support::Yes,
            Err(ParseError::Unknown) => Support::Unknown,
            Err(ParseError::Invalid(why)) => Support::Invalid(why),
        }
    }
}

/// Which whitespace gets a mark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Whitespace {
    None,
    #[default]
    Trailing,
    All,
}

/// The settings in `[editor]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub modal: bool,
    pub wrap: bool,
    pub whitespace: Whitespace,
    pub line_numbers: bool,
    pub scrolloff: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            modal: true,
            wrap: false,
            whitespace: Whitespace::Trailing,
            line_numbers: true,
            scrolloff: 3,
        }
    }
}

const SETTINGS: &[&str] = &["modal", "wrap", "whitespace", "line_numbers", "scrolloff"];

impl Settings {
    /// Reads the settings from keymap files (later ones win); problems are diagnostics.
    pub fn read(sources: &[(&str, &str)]) -> (Settings, Vec<Diagnostic>) {
        let mut s = Settings::default();
        let mut diags = Vec::new();
        for (origin, text) in sources {
            let Ok(table) = text.parse::<toml::Table>() else {
                continue; // the keymap loader reports it
            };
            let Some(editor) = table.get(NORMAL).and_then(|v| v.as_table()) else {
                continue;
            };
            let mut bad = |key: &str, want: &str| {
                diags.push(Diagnostic {
                    origin: origin.to_string(),
                    section: NORMAL.into(),
                    message: format!("`{key}` must be {want}, ignored"),
                })
            };
            for (k, v) in editor {
                match k.as_str() {
                    "modal" => match v.as_bool() {
                        Some(b) => s.modal = b,
                        None => bad(k, "true or false"),
                    },
                    "wrap" => match v.as_bool() {
                        Some(b) => s.wrap = b,
                        None => bad(k, "true or false"),
                    },
                    "line_numbers" => match v.as_bool() {
                        Some(b) => s.line_numbers = b,
                        None => bad(k, "true or false"),
                    },
                    "whitespace" => match v.as_str() {
                        Some("none") => s.whitespace = Whitespace::None,
                        Some("trailing") => s.whitespace = Whitespace::Trailing,
                        Some("all") => s.whitespace = Whitespace::All,
                        _ => bad(k, "\"none\", \"trailing\" or \"all\""),
                    },
                    "scrolloff" => match v.as_integer() {
                        Some(n) if (0..=100).contains(&n) => s.scrolloff = n as usize,
                        _ => bad(k, "a number from 0 to 100"),
                    },
                    _ => {}
                }
            }
        }
        (s, diags)
    }
}

/// Loads the default keymap with the user's files on top, for an editor that is read-only or
/// not and whose host runs `host` of the [`APP_COMMANDS`]. The settings in `[editor]` are read
/// here and taken out before the keymap loader sees the file, so they aren't reported as
/// unknown keys.
pub fn load(user: &[(&str, &str)], read_only: bool, host: &[&str]) -> (Keymap, Settings) {
    let commands = EditorCommands { read_only, host };
    let mut loader = Loader::new(&commands);
    loader.add("default", DEFAULT_KEYMAP);
    for (origin, text) in user {
        loader.add(origin, &without_settings(text));
    }
    let mut km = loader.build();
    let (settings, diags) = Settings::read(user);
    km.push_diagnostics(diags);
    (km, settings)
}

/// The file with the settings keys taken out of `[editor]` (unchanged if it isn't TOML: the
/// loader reports that).
fn without_settings(text: &str) -> String {
    let Ok(mut table) = text.parse::<toml::Table>() else {
        return text.to_string();
    };
    let Some(editor) = table.get_mut(NORMAL).and_then(|v| v.as_table_mut()) else {
        return text.to_string();
    };
    for k in SETTINGS {
        editor.remove(*k);
    }
    toml::to_string(&table).unwrap_or_else(|_| text.to_string())
}

/// An iced key press as a `hecate-keys` key. `None` for a lone modifier and keys the format
/// has no name for.
pub fn from_iced(key: &keyboard::Key, modified: &keyboard::Key, m: keyboard::Modifiers) -> Option<Key> {
    let mods = Mods {
        ctrl: m.control(),
        alt: m.alt(),
        shift: m.shift(),
        logo: m.logo(),
    };
    let code = match key.as_ref() {
        keyboard::Key::Named(n) => match n {
            Named::Escape => KeyCode::Esc,
            Named::Enter => KeyCode::Enter,
            Named::Tab => KeyCode::Tab,
            Named::Backspace => KeyCode::Backspace,
            Named::Delete => KeyCode::Delete,
            Named::Insert => KeyCode::Insert,
            Named::ArrowUp => KeyCode::Up,
            Named::ArrowDown => KeyCode::Down,
            Named::ArrowLeft => KeyCode::Left,
            Named::ArrowRight => KeyCode::Right,
            Named::Home => KeyCode::Home,
            Named::End => KeyCode::End,
            Named::PageUp => KeyCode::PageUp,
            Named::PageDown => KeyCode::PageDown,
            Named::Space => KeyCode::Char(' '),
            Named::F1 => KeyCode::F(1),
            Named::F2 => KeyCode::F(2),
            Named::F3 => KeyCode::F(3),
            Named::F4 => KeyCode::F(4),
            Named::F5 => KeyCode::F(5),
            Named::F6 => KeyCode::F(6),
            Named::F7 => KeyCode::F(7),
            Named::F8 => KeyCode::F(8),
            Named::F9 => KeyCode::F(9),
            Named::F10 => KeyCode::F(10),
            Named::F11 => KeyCode::F(11),
            Named::F12 => KeyCode::F(12),
            _ => return None,
        },
        keyboard::Key::Character(_) => {
            // The character with shift applied (`:` for shift+;), so the file's `:` matches.
            let s = match modified.as_ref() {
                keyboard::Key::Character(s) => s,
                _ => match key.as_ref() {
                    keyboard::Key::Character(s) => s,
                    _ => return None,
                },
            };
            let mut chars = s.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            KeyCode::Char(c)
        }
        keyboard::Key::Unidentified => return None,
    };
    Some(Key::new(code, mods))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_keys::{HelpState, Outcome};

    fn k(s: &str) -> Key {
        Key::parse(s).unwrap()
    }

    #[test]
    fn the_default_keymap_loads_clean() {
        let all: Vec<&str> = APP_COMMANDS.to_vec();
        let (km, s) = load(&[], false, &all);
        assert!(km.diagnostics().is_empty(), "{:#?}", km.diagnostics());
        assert!(km.inactive(NORMAL).is_empty(), "{:#?}", km.inactive(NORMAL));
        assert!(km.inactive(INSERT).is_empty());
        assert_eq!(s, Settings::default());
        assert!(matches!(km.step(NORMAL, &[k("g")]), Outcome::Pending(_)));
        match km.step(NORMAL, &[k("g"), k("g")]) {
            Outcome::Run(c) => assert_eq!(parse(&c.run[0]).unwrap(), Cmd::Arrow(Vertical::Top)),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn read_only_lists_editing_keys_as_inactive() {
        let (km, _) = load(&[], true, &[]);
        assert!(km.diagnostics().is_empty(), "{:#?}", km.diagnostics());
        for c in km.chords(NORMAL).iter().chain(km.chords(INSERT)) {
            let cmd = parse(&c.run[0]).unwrap();
            assert!(!cmd.edits(), "{} is active in a read-only view", c.keys_text());
            assert!(!matches!(cmd, Cmd::App(_)), "{} reaches the app", c.keys_text());
        }
        let help = km.help(NORMAL);
        let x = help.iter().find(|h| h.keys == "x").unwrap();
        assert_eq!(x.state, HelpState::Inactive("read-only".into()));
    }

    #[test]
    fn settings_and_user_chords_from_the_satchel_file() {
        let user = r#"
[mgr]
prepend_keymap = [ { on = "T", run = "shell --orphan kitty", desc = "terminal here" } ]

[editor]
modal = true
wrap = true
whitespace = "all"
scrolloff = "lots"
prepend_keymap = [
    { on = "<C-s>", run = "write", desc = "save" },
    { on = "<Space>", run = "find-next", desc = "next match" },
    { on = "Q", run = "frobnicate" },
]
"#;
        let (km, s) = load(&[("keymap.toml", user)], false, &["write"]);
        assert!(s.wrap);
        assert_eq!(s.whitespace, Whitespace::All);
        assert_eq!(s.scrolloff, 3);
        let msgs: Vec<String> = km.diagnostics().iter().map(|d| d.message.clone()).collect();
        assert!(msgs.iter().any(|m| m.contains("scrolloff")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("frobnicate")), "{msgs:?}");
        assert!(
            !msgs.iter().any(|m| m.contains("`modal`") || m.contains("`wrap`")),
            "{msgs:?}"
        );
        match km.step(NORMAL, &[k("<Space>")]) {
            Outcome::Run(c) => assert_eq!(parse(&c.run[0]).unwrap(), Cmd::FindNext),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn iced_keys() {
        use keyboard::Modifiers as M;
        let ch = |s: &str| keyboard::Key::Character(s.into());
        assert_eq!(from_iced(&ch(";"), &ch(":"), M::SHIFT), Some(k(":")));
        assert_eq!(from_iced(&ch("g"), &ch("G"), M::SHIFT), Some(k("G")));
        assert_eq!(from_iced(&ch("r"), &ch("r"), M::CTRL), Some(k("<C-r>")));
        assert_eq!(
            from_iced(&ch("z"), &ch("Z"), M::CTRL | M::SHIFT),
            Some(k("<C-S-z>"))
        );
        let named = keyboard::Key::Named(Named::Escape);
        assert_eq!(from_iced(&named, &named, M::empty()), Some(k("<Esc>")));
        let sp = keyboard::Key::Named(Named::Space);
        assert_eq!(from_iced(&sp, &sp, M::empty()), Some(k("<Space>")));
        let shift = keyboard::Key::Named(Named::Shift);
        assert_eq!(from_iced(&shift, &shift, M::SHIFT), None);
    }
}
