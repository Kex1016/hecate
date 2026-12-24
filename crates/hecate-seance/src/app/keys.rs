//! Seance's keys: the keymap (yazi's `keymap.toml` format through `hecate-keys`, the same files and
//! matching as Satchel and Scribe) and which key of it a press is.
//!
//! At the prompt every key is the program's but for the chords in `[term]`. Those are looked up by the
//! key without shift first, then by what shift makes of it: `ctrl shift 1` is the first tab whether the
//! layout has `!` there or needs shift for the digit.

use std::path::Path;

use haiiro_iced::iced::keyboard::key::{Code, Named, Physical};
use haiiro_iced::iced::keyboard::{self, Modifiers};
use hecate_keys::{Action, CommandSet, Diagnostic, Key, KeyCode, Keymap, Loader, Mods, Support};
use hecate_seance::widget::KeyPress;

use super::hand;

pub const DEFAULT_KEYMAP: &str = include_str!("keys.toml");

/// The prompt, then the modes of the terminal's own.
pub const TERM: &str = "term";
pub const SECTIONS: [&str; 4] = [TERM, "scroll", "select", "find"];

/// What a chord does.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    TabNew,
    WindowNew,
    /// The tab, and the window with its last one.
    Close,
    /// The next or the previous tab.
    Tab(i32),
    /// By number, from 1.
    TabAt(usize),
    TabMove(i32),
    /// Larger, smaller, or 0 for the size in the settings.
    Size(i32),
    Help,
    /// The terminal's: scrolling, finding, selecting, copying and pasting.
    Hand(hand::Command),
}

/// Why a command doesn't parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    Unknown,
    Invalid(String),
}

fn way(a: &Action) -> Result<i32, CommandError> {
    a.arg(0)
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|n| *n != 0)
        .map(i32::signum)
        .ok_or_else(|| CommandError::Invalid(format!("{} needs 1 or -1", a.name)))
}

impl Command {
    pub fn parse(a: &Action) -> Result<Command, CommandError> {
        use Command as C;
        let wrong = |says: &str| Err(CommandError::Invalid(format!("{}: {says}", a.name)));
        Ok(match a.name.as_str() {
            "tab_new" => C::TabNew,
            "window_new" => C::WindowNew,
            "close" => C::Close,
            "tab" => C::Tab(way(a)?),
            "tab_at" => match a.arg(0).and_then(|s| s.parse().ok()) {
                Some(n) if n > 0 => C::TabAt(n),
                _ => return wrong("a number from 1"),
            },
            "tab_move" => C::TabMove(way(a)?),
            "size" if a.arg(0) == Some("0") => C::Size(0),
            "size" => C::Size(way(a)?),
            "help" => C::Help,
            _ => return hand::Command::parse(a).map(C::Hand),
        })
    }

    /// Whether a held key goes on doing it. Everything else takes a new press each time.
    pub fn repeats(&self) -> bool {
        match self {
            Command::Tab(_) | Command::TabMove(_) => true,
            Command::Hand(command) => command.repeats(),
            _ => false,
        }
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

    fn chord(&self, section: &str, keys: &[Key]) -> Support {
        let free = |k: &Key| {
            let mods = k.mods.ctrl || k.mods.alt || k.mods.logo;
            mods || k.mods.shift && !matches!(k.code, KeyCode::Char(_))
        };
        if section != TERM {
            Support::Yes
        } else if keys.len() > 1 {
            Support::Invalid("one key at a time: a second would be the program's".into())
        } else if keys.iter().all(free) {
            Support::Yes
        } else {
            Support::Invalid("needs ctrl, alt or super: this key is the program's".into())
        }
    }
}

/// The default keymap with the user's file on top. A missing file is skipped; one that can't be read
/// adds a diagnostic, and the keymap is still complete.
pub fn load(config: &Path) -> Keymap {
    let path = config.join("hecate-seance/keymap.toml");
    let mut unreadable = None;
    let user = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            unreadable = Some(format!("{}: {e}", path.display()));
            None
        }
    };
    let mut loader = Loader::new(&Commands);
    loader.add("default", DEFAULT_KEYMAP);
    if let Some(text) = user {
        loader.add(&path.display().to_string(), &text);
    }
    let mut keymap = loader.build();
    keymap.push_diagnostics(unreadable.into_iter().map(|message| Diagnostic {
        origin: "keymap".into(),
        section: String::new(),
        message,
    }));
    keymap
}

fn mods(m: Modifiers) -> Mods {
    Mods {
        ctrl: m.control(),
        alt: m.alt(),
        shift: m.shift(),
        logo: m.logo(),
    }
}

fn code(key: &keyboard::Key) -> Option<KeyCode> {
    Some(match key.as_ref() {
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
        keyboard::Key::Character(s) => {
            let mut chars = s.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            KeyCode::Char(c)
        }
        keyboard::Key::Unidentified => return None,
    })
}

/// The Latin letter on a key, for a layout that has another there.
fn latin(physical: Physical) -> Option<char> {
    use Code::*;
    let Physical::Code(code) = physical else {
        return None;
    };
    const LETTERS: [Code; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ,
        KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    let at = LETTERS.iter().position(|l| *l == code)?;
    Some(char::from(b'a' + at as u8))
}

/// A press as the keymap has it, with shift in the character: `:` and not shift and `;`.
pub fn plain(key: &KeyPress) -> Option<Key> {
    let of = match (&key.key, &key.modified) {
        (keyboard::Key::Character(_), modified @ keyboard::Key::Character(_)) => modified,
        (key, _) => key,
    };
    Some(Key::new(code(of)?, mods(key.mods)))
}

/// What a press may be called in `[term]`, the best first.
fn chords(key: &KeyPress) -> Vec<Key> {
    let held = mods(key.mods);
    let mut names = vec![code(&key.key), code(&key.modified)];
    let foreign =
        |c: &Option<KeyCode>| matches!(c, Some(KeyCode::Char(c)) if c.is_alphabetic() && !c.is_ascii());
    if names.iter().any(foreign) {
        names.push(latin(key.physical).map(KeyCode::Char));
    }
    let sign = |c: &KeyCode| matches!(c, KeyCode::Char(c) if !c.is_alphabetic());
    names
        .into_iter()
        .flatten()
        // the format has no shift with a sign, and ctrl with one alone is the program's
        .filter(|c| !(sign(c) && held.ctrl && !held.shift))
        .map(|c| Key::new(c, held))
        .collect()
}

/// The command of a press at the prompt, if it isn't the program's.
pub fn at_prompt(keymap: &Keymap, key: &KeyPress) -> Option<Command> {
    chords(key)
        .into_iter()
        .find_map(|key| match keymap.step(TERM, &[key]) {
            hecate_keys::Outcome::Run(chord) => chord.run.first().and_then(|a| Command::parse(a).ok()),
            _ => None,
        })
}

/// A chord as key caps show it: `<C-S-Left>` is "ctrl shift ←", and `[term]`'s `<C-1>` "ctrl shift 1".
pub fn cap(section: &str, key: &Key) -> String {
    let mut out = String::new();
    let sign = matches!(key.code, KeyCode::Char(c) if !c.is_alphabetic());
    let shift = key.mods.shift || section == TERM && key.mods.ctrl && sign;
    for (on, word) in [
        (key.mods.ctrl, "ctrl "),
        (key.mods.alt, "alt "),
        (key.mods.logo, "super "),
        (shift, "shift "),
    ] {
        if on {
            out.push_str(word);
        }
    }
    match key.code {
        KeyCode::Char(' ') => out.push_str("space"),
        KeyCode::Char(c) => out.push(c),
        KeyCode::Up => out.push('↑'),
        KeyCode::Down => out.push('↓'),
        KeyCode::Left => out.push('←'),
        KeyCode::Right => out.push('→'),
        KeyCode::Delete => out.push_str("del"),
        KeyCode::F(n) => out.push_str(&format!("f{n}")),
        code => out.push_str(&format!("{code:?}").to_lowercase()),
    }
    out
}

/// The keys that run `run`, the first way there is.
pub fn cap_of(keymap: &Keymap, section: &str, run: &str) -> Option<String> {
    let want = Action::parse(run).ok()?;
    let chords = keymap.chords(section);
    let chord = chords.iter().find(|c| c.run.first() == Some(&want))?;
    let caps: Vec<String> = chord.keys.iter().map(|k| cap(section, k)).collect();
    Some(caps.join(" "))
}

#[cfg(test)]
pub mod tests {
    use haiiro_iced::iced::keyboard::{Location, key::Code};
    use hecate_keys::HelpState;
    use hecate_seance::widget;

    use super::*;

    /// A press of the key at `at`, which has `key` on it and makes `modified` now.
    pub fn press(at: Code, key: &str, modified: &str, mods: Modifiers) -> KeyPress {
        KeyPress {
            action: widget::Action::Press,
            key: keyboard::Key::Character(key.into()),
            modified: keyboard::Key::Character(modified.into()),
            mods,
            physical: Physical::Code(at),
            location: Location::Standard,
            text: (!mods.control()).then(|| modified.to_owned()),
        }
    }

    pub fn named(key: Named, mods: Modifiers) -> KeyPress {
        let key = keyboard::Key::Named(key);
        KeyPress {
            modified: key.clone(),
            key,
            ..press(Code::F24, "", "", mods)
        }
    }

    const BOTH: Modifiers = Modifiers::CTRL.union(Modifiers::SHIFT);

    fn default() -> Keymap {
        load(Path::new("/nonexistent"))
    }

    #[test]
    fn the_default_keymap_binds_every_chord() {
        let keymap = default();
        assert!(keymap.diagnostics().is_empty(), "{:?}", keymap.diagnostics());
        for section in SECTIONS {
            let help = keymap.help(section);
            assert!(!help.is_empty(), "{section}");
            for entry in help {
                assert_eq!(entry.state, HelpState::Active, "{section}: {}", entry.keys);
            }
        }
    }

    #[test]
    fn a_program_keeps_every_key_without_shift() {
        let keymap = default();
        let keys = [
            press(Code::KeyC, "c", "c", Modifiers::CTRL),
            press(Code::KeyC, "c", "C", Modifiers::SHIFT),
            press(Code::Digit1, "1", "1", Modifiers::CTRL),
            press(Code::Slash, "/", "/", Modifiers::CTRL),
            press(Code::Slash, "/", "?", Modifiers::SHIFT),
            press(Code::Minus, "-", "-", Modifiers::CTRL),
            named(Named::PageUp, Modifiers::empty()),
            named(Named::ArrowLeft, Modifiers::CTRL),
            named(Named::Space, Modifiers::CTRL),
            named(Named::F1, Modifiers::empty()),
        ];
        for key in keys {
            assert_eq!(at_prompt(&keymap, &key), None, "{key:?}");
        }
    }

    #[test]
    fn chords_work_on_every_layout() {
        let keymap = default();
        let run = |key: KeyPress| at_prompt(&keymap, &key);
        // English
        assert_eq!(run(press(Code::KeyT, "t", "T", BOTH)), Some(Command::TabNew));
        assert_eq!(run(press(Code::Digit3, "3", "#", BOTH)), Some(Command::TabAt(3)));
        assert_eq!(run(press(Code::Slash, "/", "?", BOTH)), Some(Command::Help));
        assert_eq!(run(press(Code::Equal, "=", "+", BOTH)), Some(Command::Size(1)));
        assert_eq!(run(press(Code::Minus, "-", "_", BOTH)), Some(Command::Size(-1)));
        assert_eq!(
            run(press(Code::Comma, ",", "<", BOTH)),
            Some(Command::TabMove(-1))
        );
        assert_eq!(run(named(Named::ArrowRight, BOTH)), Some(Command::Tab(1)));
        // French has the digits on shift, Hungarian the slash on the 6
        assert_eq!(run(press(Code::Digit1, "&", "1", BOTH)), Some(Command::TabAt(1)));
        assert_eq!(run(press(Code::Digit6, "6", "/", BOTH)), Some(Command::TabAt(6)));
        assert_eq!(run(named(Named::F1, BOTH)), Some(Command::Help));
        // Russian has other letters
        assert_eq!(run(press(Code::KeyT, "е", "Е", BOTH)), Some(Command::TabNew));
    }

    #[test]
    fn a_users_mistake_is_said_and_the_rest_works() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("hecate-seance")).unwrap();
        std::fs::write(
            dir.path().join("hecate-seance/keymap.toml"),
            "[term]\nprepend_keymap = [\n{ on = \"x\", run = \"close\" },\n{ on = \"<A-t>\", run = \"tab_new\" },\n\
             { on = \"<A-u>\", run = \"tab_at none\" },\n{ on = [\"<A-a>\", \"b\"], run = \"help\" } ]\n",
        )
        .unwrap();
        let keymap = load(dir.path());
        assert_eq!(
            at_prompt(&keymap, &press(Code::KeyX, "x", "x", Modifiers::empty())),
            None
        );
        let alt = press(Code::KeyT, "t", "t", Modifiers::ALT);
        assert_eq!(at_prompt(&keymap, &alt), Some(Command::TabNew));
        assert_eq!(keymap.diagnostics().len(), 3, "{:?}", keymap.diagnostics());
    }

    #[test]
    fn caps_say_what_to_press() {
        let keymap = default();
        let cap = |section: &str, run: &str| cap_of(&keymap, section, run).unwrap();
        assert_eq!(cap(TERM, "tab_new"), "ctrl shift t");
        assert_eq!(cap(TERM, "tab_at 1"), "ctrl shift 1");
        assert_eq!(cap(TERM, "tab -1"), "ctrl shift ←");
        assert_eq!(cap(TERM, "paste primary"), "shift insert");
        assert_eq!(cap("scroll", "move top"), "g g");
        assert_eq!(cap("scroll", "move page 1"), "J");
    }
}
