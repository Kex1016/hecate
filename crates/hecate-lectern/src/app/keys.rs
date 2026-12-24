//! Lectern's keys: the commands a keymap can run, typed, and the keymap itself (yazi's
//! `keymap.toml` format through `hecate-keys`, the same files and matching as Satchel and Scry).

use std::path::Path;

use haiiro_iced::iced::keyboard::{self, key::Named};
use hecate_keys::{Action, CommandSet, Diagnostic, Key, KeyCode, Keymap, Loader, Mods, Support};
use hecate_lectern::viewer::{Colour, Move};

pub const DEFAULT_KEYMAP: &str = include_str!("keys.toml");

pub const SECTIONS: &[&str] = &["read", "select", "rail", "find", "link", "note", "form"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Contents,
    Pages,
    Notes,
    Found,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrow {
    By(i64),
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goto {
    First,
    Last,
    /// The number that was typed, or the last page.
    Typed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum To {
    Page,
    Width,
    Actual,
}

/// What a chord does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    /// Close the file; the last one closes the window.
    Close,
    Quit,
    Escape,
    Help,
    /// Lines, down or up.
    Scroll(f32),
    Screen(f32),
    Pan(f32),
    Turn(i32),
    Goto(Goto),
    Back,
    Forward,
    SetMark,
    JumpMark,
    Zoom(i32),
    Fit(To),
    Continuous,
    Pairs,
    Rotate(i32),
    Dark,
    Fullscreen,
    Facts,
    Rail(Tab),
    Find,
    FindSelection,
    FindCase,
    FindWord,
    Next(i32),
    Select,
    SelectAll,
    Extend(Move),
    Anchor,
    Copy,
    Highlight,
    Note,
    Colour(Colour),
    Remove,
    Links,
    Fill,
    Field(i32),
    Tick,
    Pick,
    Print,
    Save,
    Reveal,
    OpenWith,
    /// The next or the previous open file.
    File(i32),
    Arrow(Arrow),
    Unfold(bool),
    Go {
        stay: bool,
    },
}

/// Why a command doesn't parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    Unknown,
    Invalid(String),
}

fn number(a: &Action, i: usize) -> Result<f32, CommandError> {
    a.arg(i)
        .and_then(|s| s.parse().ok())
        .filter(|n: &f32| n.is_finite() && *n != 0.)
        .ok_or_else(|| CommandError::Invalid(format!("{} needs a number", a.name)))
}

fn way(a: &Action, i: usize) -> Result<i32, CommandError> {
    Ok(number(a, i)?.signum() as i32)
}

impl Command {
    pub fn parse(a: &Action) -> Result<Command, CommandError> {
        use Command as C;
        let wrong = |says: &str| Err(CommandError::Invalid(format!("{}: {says}", a.name)));
        Ok(match a.name.as_str() {
            "close" => C::Close,
            "quit" => C::Quit,
            "escape" => C::Escape,
            "help" => C::Help,
            "scroll" => C::Scroll(number(a, 0)?),
            "screen" => C::Screen(number(a, 0)?),
            "pan" => C::Pan(number(a, 0)?),
            "turn" => C::Turn(way(a, 0)?),
            "goto" => C::Goto(match a.arg(0) {
                None => Goto::Typed,
                Some("first") => Goto::First,
                Some("last") => Goto::Last,
                Some(_) => return wrong("first or last"),
            }),
            "back" => C::Back,
            "forward" => C::Forward,
            "mark" => C::SetMark,
            "jump" => C::JumpMark,
            "zoom" => C::Zoom(way(a, 0)?),
            "fit" => C::Fit(match a.arg(0) {
                Some("page") => To::Page,
                Some("width") => To::Width,
                Some("actual") => To::Actual,
                _ => return wrong("page, width or actual"),
            }),
            "continuous" => C::Continuous,
            "pairs" => C::Pairs,
            "rotate" => C::Rotate(way(a, 0)?),
            "dark" => C::Dark,
            "fullscreen" => C::Fullscreen,
            "facts" => C::Facts,
            "rail" => C::Rail(match a.arg(0) {
                Some("contents") => Tab::Contents,
                Some("pages") => Tab::Pages,
                Some("notes") => Tab::Notes,
                Some("found") => Tab::Found,
                _ => return wrong("contents, pages, notes or found"),
            }),
            "find" if a.arg(0) == Some("selection") => C::FindSelection,
            "find" => C::Find,
            "find_case" => C::FindCase,
            "find_word" => C::FindWord,
            "next" => C::Next(way(a, 0)?),
            "select" if a.arg(0) == Some("all") => C::SelectAll,
            "select" => C::Select,
            "extend" => C::Extend(match a.arg(0) {
                Some("char") => Move::Char(way(a, 1)?),
                Some("word") => Move::Word(way(a, 1)?),
                Some("line") => Move::Line(way(a, 1)?),
                Some("start") => Move::LineStart,
                Some("end") => Move::LineEnd,
                _ => return wrong("char, word, line, start or end"),
            }),
            "anchor" => C::Anchor,
            "copy" => C::Copy,
            "highlight" => C::Highlight,
            "note" => C::Note,
            "colour" => C::Colour(match a.arg(0) {
                Some("gold") => Colour::Gold,
                Some("foam") => Colour::Foam,
                Some("rose") => Colour::Rose,
                _ => return wrong("gold, foam or rose"),
            }),
            "remove" => C::Remove,
            "links" => C::Links,
            "fill" => C::Fill,
            "field" => C::Field(way(a, 0)?),
            "tick" => C::Tick,
            "pick" => C::Pick,
            "print" => C::Print,
            "save" => C::Save,
            "reveal" => C::Reveal,
            "open_with" => C::OpenWith,
            "tab" => C::File(way(a, 0)?),
            "arrow" => C::Arrow(match a.arg(0) {
                Some("top") => Arrow::Top,
                Some("bot" | "bottom") => Arrow::Bottom,
                _ => Arrow::By(number(a, 0)? as i64),
            }),
            "unfold" => C::Unfold(way(a, 0)? > 0),
            "go" => C::Go { stay: a.flag("stay") },
            _ => return Err(CommandError::Unknown),
        })
    }

    /// Whether a held key goes on doing it. Everything else takes a new press each time.
    pub fn repeats(self) -> bool {
        use Command as C;
        matches!(
            self,
            C::Scroll(_)
                | C::Screen(_)
                | C::Pan(_)
                | C::Turn(_)
                | C::Zoom(_)
                | C::Next(_)
                | C::Extend(_)
                | C::Field(_)
                | C::Arrow(_)
        )
    }
}

struct Commands;

impl CommandSet for Commands {
    fn support(&self, section: &str, action: &Action) -> Support {
        if !SECTIONS.contains(&section) {
            return Support::Unknown;
        }
        match Command::parse(action) {
            Ok(_) => Support::Yes,
            Err(CommandError::Unknown) => Support::Unknown,
            Err(CommandError::Invalid(why)) => Support::Invalid(why),
        }
    }
}

/// The default keymap with the user's files on top: Satchel's, then Lectern's own. A missing file
/// is skipped; one that can't be read adds a diagnostic, and the keymap is still complete.
pub fn load(config: &Path) -> Keymap {
    let mut texts: Vec<(String, String)> = vec![("default".into(), DEFAULT_KEYMAP.into())];
    let mut unreadable = Vec::new();
    for app in ["hecate-satchel", "hecate-lectern"] {
        let path = config.join(app).join("keymap.toml");
        match std::fs::read_to_string(&path) {
            Ok(t) => texts.push((path.display().to_string(), t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => unreadable.push(format!("{}: {e}", path.display())),
        }
    }
    let mut loader = Loader::new(&Commands);
    for (origin, text) in &texts {
        loader.add(origin, text);
    }
    let mut km = loader.build();
    km.push_diagnostics(unreadable.into_iter().map(|message| Diagnostic {
        origin: "keymap".into(),
        section: String::new(),
        message,
    }));
    km
}

/// An iced key press as a `hecate-keys` key. `None` for a lone modifier and keys the format
/// has no name for. (The same rule as Scry's and Satchel's.)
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
        keyboard::Key::Character(plain) => {
            // the character with shift applied, so that the file's `:` matches
            let s = match modified.as_ref() {
                keyboard::Key::Character(s) => s,
                _ => plain,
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

/// A keymap key as a key cap shows it: `<Space>` is "space", `<S-Left>` "s-left".
pub fn cap(keys: &str) -> String {
    let name = |k: &str| match k.strip_prefix('<').and_then(|k| k.strip_suffix('>')) {
        Some(inner) => inner.to_lowercase(),
        None => k.to_owned(),
    };
    keys.split(' ').map(name).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use hecate_keys::{HelpState, Outcome};

    use super::*;

    #[test]
    fn the_default_keymap_binds_every_chord() {
        let km = load(Path::new("/nonexistent"));
        assert!(km.diagnostics().is_empty(), "{:?}", km.diagnostics());
        for section in SECTIONS {
            let help = km.help(section);
            assert!(!help.is_empty(), "{section}");
            for entry in help {
                assert_eq!(entry.state, HelpState::Active, "{section}: {}", entry.keys);
            }
        }
    }

    #[test]
    fn the_boards_keys_do_what_they_say() {
        let km = load(Path::new("/nonexistent"));
        let run = |section: &str, keys: &[&str]| {
            let pressed: Vec<Key> = keys.iter().map(|s| Key::parse(s).unwrap()).collect();
            match km.step(section, &pressed) {
                Outcome::Run(c) => Command::parse(&c.run[0]).unwrap(),
                other => panic!("{section} {keys:?}: {other:?}"),
            }
        };
        assert_eq!(run("read", &["j"]), Command::Scroll(1.));
        assert_eq!(run("read", &["J"]), Command::Screen(1.));
        assert_eq!(run("read", &["g", "g"]), Command::Goto(Goto::First));
        assert_eq!(run("read", &["f"]), Command::Links);
        assert_eq!(run("read", &["F"]), Command::Fullscreen);
        assert_eq!(run("read", &["D"]), Command::Dark);
        assert_eq!(run("select", &["b"]), Command::Extend(Move::Word(-1)));
        assert_eq!(run("rail", &["<Space>"]), Command::Go { stay: true });
    }

    #[test]
    fn held_keys_scroll_and_do_nothing_else_twice() {
        assert!(Command::Scroll(1.).repeats() && Command::Turn(1).repeats());
        for once in [
            Command::Print,
            Command::Save,
            Command::Close,
            Command::Dark,
            Command::Remove,
        ] {
            assert!(!once.repeats());
        }
    }

    #[test]
    fn a_users_mistake_is_said_and_the_rest_works() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("hecate-lectern")).unwrap();
        std::fs::write(
            dir.path().join("hecate-lectern/keymap.toml"),
            "[read]\nprepend_keymap = [ { on = \"x\", run = \"fit nothing\" }, { on = \"z\", run = \"dark\" } ]\n",
        )
        .unwrap();
        let km = load(dir.path());
        let z = [Key::parse("z").unwrap()];
        assert!(matches!(km.step("read", &z), Outcome::Run(_)));
        assert!(
            km.help("read")
                .iter()
                .any(|e| matches!(&e.state, HelpState::Inactive(why) if why.contains("page, width")))
        );
    }
}
