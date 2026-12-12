//! One key press: a code and the modifiers held, in yazi's spelling (`a`, `A`, `<C-a>`,
//! `<Enter>`, `<S-Tab>`, `<F1>`).
//!
//! The type does not know iced or any toolkit: an app turns its own events into a [`Key`]
//! with [`Key::new`], which normalises case and shift the same way the parser does, so a key
//! typed and a key written in a file compare equal.

use std::fmt;

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum KeyError {
    #[error("empty key")]
    Empty,
    #[error("unknown key name `<{0}>`")]
    UnknownName(String),
    #[error("unterminated `<` in `{0}`")]
    Unterminated(String),
}

/// What was pressed, without modifiers. Letters carry their case: `A` is `Char('A')`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyCode {
    Char(char),
    Esc,
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// `F(1)` to `F(24)`.
    F(u8),
}

/// The modifiers held. `shift` is only ever set on a [`KeyCode::Char`] together with another
/// modifier (`<C-S-z>`) or on a named key (`<S-Enter>`): a shifted letter is the upper-case
/// letter and nothing else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The logo / super key (`D` in the file format).
    pub logo: bool,
}

impl Mods {
    pub const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
        logo: false,
    };
    pub const CTRL: Mods = Mods {
        ctrl: true,
        ..Mods::NONE
    };
    pub const ALT: Mods = Mods {
        alt: true,
        ..Mods::NONE
    };
    pub const SHIFT: Mods = Mods {
        shift: true,
        ..Mods::NONE
    };

    fn others(self) -> bool {
        self.ctrl || self.alt || self.logo
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub code: KeyCode,
    pub mods: Mods,
}

impl Key {
    /// Builds a key and normalises it: `A` and shift+`a` are the same key, `<C-S-z>` and
    /// `<C-Z>` are the same key, and shift on a punctuation character is dropped (the
    /// character already is the shifted one).
    pub fn new(code: KeyCode, mut mods: Mods) -> Key {
        let mut code = code;
        if let KeyCode::Char(c) = code {
            if c.is_alphabetic() {
                let upper = single(c.to_uppercase());
                let lower = single(c.to_lowercase());
                if mods.others() {
                    // Ctrl+Shift+Z: the letter stays lower case, shift stays a flag.
                    if c != lower {
                        mods.shift = true;
                    }
                    code = KeyCode::Char(lower);
                } else if mods.shift || c != lower {
                    mods.shift = false;
                    code = KeyCode::Char(upper);
                }
            } else {
                mods.shift = false;
            }
        }
        Key { code, mods }
    }

    pub fn char(c: char) -> Key {
        Key::new(KeyCode::Char(c), Mods::NONE)
    }

    pub fn ctrl(c: char) -> Key {
        Key::new(KeyCode::Char(c), Mods::CTRL)
    }

    pub fn named(code: KeyCode) -> Key {
        Key::new(code, Mods::NONE)
    }

    /// Parses one key: `a`, `<C-a>`, `<Space>`.
    pub fn parse(s: &str) -> Result<Key, KeyError> {
        let mut keys = parse_sequence(s)?;
        match keys.len() {
            0 => Err(KeyError::Empty),
            1 => Ok(keys.remove(0)),
            _ => Err(KeyError::UnknownName(s.to_string())),
        }
    }
}

fn single(mut it: impl Iterator<Item = char>) -> char {
    // Case mapping that expands to several characters (ß → SS) keeps the original.
    let first = it.next().unwrap_or(' ');
    if it.next().is_some() { '\0' } else { first }
}

/// A string of keys: `"g"`, `"<C-a>"`, and leniently `"gg"` as two keys.
pub fn parse_sequence(s: &str) -> Result<Vec<Key>, KeyError> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            // `<` alone (or followed by something that never closes) is the character.
            if let Some(end) = rest.find('>')
                && end > 1
            {
                out.push(parse_bracketed(&rest[1..end])?);
                rest = &rest[end + 1..];
                continue;
            }
            if rest.len() > 1 && rest[1..].chars().all(|ch| ch.is_alphanumeric() || ch == '-') {
                return Err(KeyError::Unterminated(s.to_string()));
            }
        }
        out.push(Key::char(c));
        rest = &rest[c.len_utf8()..];
    }
    if out.is_empty() {
        return Err(KeyError::Empty);
    }
    Ok(out)
}

fn parse_bracketed(inner: &str) -> Result<Key, KeyError> {
    let mut mods = Mods::NONE;
    let mut rest = inner;
    loop {
        let b = rest.as_bytes();
        if b.len() >= 3 && b[1] == b'-' {
            match b[0].to_ascii_uppercase() {
                b'C' => mods.ctrl = true,
                b'A' | b'M' => mods.alt = true,
                b'S' => mods.shift = true,
                b'D' => mods.logo = true,
                _ => break,
            }
            rest = &rest[2..];
        } else {
            break;
        }
    }
    let code = match rest.to_ascii_lowercase().as_str() {
        "esc" | "escape" => KeyCode::Esc,
        "enter" | "return" | "cr" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backtab" => {
            mods.shift = true;
            KeyCode::Tab
        }
        "space" => KeyCode::Char(' '),
        "backspace" | "bs" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "insert" | "ins" => KeyCode::Insert,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "lt" => KeyCode::Char('<'),
        "gt" => KeyCode::Char('>'),
        n if n.len() >= 2 && n.starts_with('f') && n[1..].chars().all(|c| c.is_ascii_digit()) => {
            match n[1..].parse::<u8>() {
                Ok(i) if (1..=24).contains(&i) => KeyCode::F(i),
                _ => return Err(KeyError::UnknownName(rest.to_string())),
            }
        }
        _ => {
            let mut chars = rest.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => KeyCode::Char(c),
                _ => return Err(KeyError::UnknownName(rest.to_string())),
            }
        }
    };
    Ok(Key::new(code, mods))
}

impl fmt::Display for Key {
    /// The canonical spelling, which parses back to the same key.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self.code {
            KeyCode::Char(' ') => Some("Space".to_string()),
            KeyCode::Char(_) => None,
            KeyCode::Esc => Some("Esc".into()),
            KeyCode::Enter => Some("Enter".into()),
            KeyCode::Tab => Some("Tab".into()),
            KeyCode::Backspace => Some("Backspace".into()),
            KeyCode::Delete => Some("Delete".into()),
            KeyCode::Insert => Some("Insert".into()),
            KeyCode::Up => Some("Up".into()),
            KeyCode::Down => Some("Down".into()),
            KeyCode::Left => Some("Left".into()),
            KeyCode::Right => Some("Right".into()),
            KeyCode::Home => Some("Home".into()),
            KeyCode::End => Some("End".into()),
            KeyCode::PageUp => Some("PageUp".into()),
            KeyCode::PageDown => Some("PageDown".into()),
            KeyCode::F(n) => Some(format!("F{n}")),
        };
        if name.is_none()
            && self.mods == Mods::NONE
            && let KeyCode::Char(c) = self.code
        {
            return write!(f, "{c}");
        }
        write!(f, "<")?;
        if self.mods.ctrl {
            write!(f, "C-")?;
        }
        if self.mods.alt {
            write!(f, "A-")?;
        }
        if self.mods.logo {
            write!(f, "D-")?;
        }
        if self.mods.shift {
            write!(f, "S-")?;
        }
        match (name, self.code) {
            (Some(n), _) => write!(f, "{n}")?,
            (None, KeyCode::Char('<')) => write!(f, "lt")?,
            (None, KeyCode::Char('>')) => write!(f, "gt")?,
            (None, KeyCode::Char(c)) => write!(f, "{c}")?,
            (None, _) => {}
        }
        write!(f, ">")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_upper_case() {
        assert_eq!(Key::parse("g").unwrap(), Key::char('g'));
        assert_eq!(Key::parse("G").unwrap(), Key::char('G'));
        assert_ne!(Key::char('g'), Key::char('G'));
    }

    #[test]
    fn shift_on_a_letter_is_the_capital() {
        let typed = Key::new(KeyCode::Char('g'), Mods::SHIFT);
        assert_eq!(typed, Key::char('G'));
        assert!(!typed.mods.shift);
        assert_eq!(Key::parse("<S-g>").unwrap(), Key::char('G'));
    }

    #[test]
    fn ctrl_shift_letter_has_one_spelling() {
        let a = Key::parse("<C-S-z>").unwrap();
        let b = Key::parse("<C-Z>").unwrap();
        let c = Key::new(KeyCode::Char('Z'), Mods::CTRL);
        assert_eq!(a, b);
        assert_eq!(a, c);
        assert_eq!(a.to_string(), "<C-S-z>");
        assert_ne!(a, Key::ctrl('z'));
    }

    #[test]
    fn named_keys() {
        assert_eq!(Key::parse("<Enter>").unwrap(), Key::named(KeyCode::Enter));
        assert_eq!(Key::parse("<space>").unwrap(), Key::char(' '));
        assert_eq!(Key::parse("<Esc>").unwrap(), Key::named(KeyCode::Esc));
        assert_eq!(Key::parse("<F12>").unwrap(), Key::named(KeyCode::F(12)));
        assert_eq!(
            Key::parse("<S-Enter>").unwrap(),
            Key::new(KeyCode::Enter, Mods::SHIFT)
        );
        assert_eq!(
            Key::parse("<BackTab>").unwrap(),
            Key::new(KeyCode::Tab, Mods::SHIFT)
        );
        assert!(Key::parse("<F99>").is_err());
        assert!(Key::parse("<Nonsense>").is_err());
    }

    #[test]
    fn modified_punctuation() {
        let k = Key::parse("<C-->").unwrap();
        assert_eq!(k, Key::ctrl('-'));
        assert_eq!(Key::parse("<A-Left>").unwrap().mods, Mods::ALT);
        assert_eq!(Key::parse("<C-a>").unwrap(), Key::ctrl('a'));
    }

    #[test]
    fn angle_brackets_as_characters() {
        assert_eq!(Key::parse("<").unwrap(), Key::char('<'));
        assert_eq!(Key::parse(">").unwrap(), Key::char('>'));
        assert_eq!(Key::parse("<lt>").unwrap(), Key::char('<'));
        assert!(matches!(parse_sequence("<Esc"), Err(KeyError::Unterminated(_))));
    }

    #[test]
    fn display_round_trips() {
        for s in [
            "a",
            "G",
            "<C-a>",
            "<Space>",
            "<Enter>",
            "<S-Tab>",
            "<A-Left>",
            "<F5>",
            "<C-S-z>",
            "<C-->",
            "<C-gt>",
            "<D-a>",
            "-",
            "~",
            "'",
            "<",
            "<Backspace>",
        ] {
            let k = Key::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"));
            let again = Key::parse(&k.to_string()).unwrap();
            assert_eq!(k, again, "{s} -> {k}");
        }
    }

    #[test]
    fn lenient_multi_character_strings() {
        assert_eq!(
            parse_sequence("gg").unwrap(),
            vec![Key::char('g'), Key::char('g')]
        );
        assert_eq!(
            parse_sequence("g<Space>").unwrap(),
            vec![Key::char('g'), Key::char(' ')]
        );
        assert!(parse_sequence("").is_err());
        assert!(Key::parse("gg").is_err());
    }

    #[test]
    fn non_ascii_letters_keep_their_case_rules() {
        assert_eq!(Key::parse("é").unwrap(), Key::char('é'));
        assert_eq!(Key::parse("<S-é>").unwrap(), Key::char('É'));
    }
}
