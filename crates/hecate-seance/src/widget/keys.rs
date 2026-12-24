//! A key of the window, for the program: what iced says about it in the words of the terminal core,
//! which then writes it the way the program asked for (plain, application keys, the kitty protocol).

use haiiro_iced::iced::keyboard::key::{Code, NativeCode, Physical};
use haiiro_iced::iced::keyboard::{self, Key, Location, Modifiers};

use crate::vt::{self, key};

/// What happened to the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Press,
    /// It is held down.
    Repeat,
    Release,
}

/// A key, as the window heard it. Look at `key` and `mods` for a shortcut; hand the whole of it to
/// [`Term::key`](super::Term::key) when it is the program's.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyPress {
    pub action: Action,
    /// The key without shift and the like: `c` for ctrl shift c.
    pub key: Key,
    /// The key with them, except ctrl: `C`, or `+` where shift makes one.
    pub modified: Key,
    pub mods: Modifiers,
    /// Where it is on the keyboard, whatever the layout says.
    pub physical: Physical,
    pub location: Location,
    /// What it types.
    pub text: Option<String>,
}

impl KeyPress {
    pub fn from_iced(event: &keyboard::Event) -> Option<KeyPress> {
        match event {
            keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                location,
                modifiers,
                text,
                repeat,
            } => Some(KeyPress {
                action: if *repeat { Action::Repeat } else { Action::Press },
                key: key.clone(),
                modified: modified_key.clone(),
                mods: *modifiers,
                physical: *physical_key,
                location: *location,
                text: text.as_ref().map(ToString::to_string),
            }),
            keyboard::Event::KeyReleased {
                key,
                modified_key,
                physical_key,
                location,
                modifiers,
            } => Some(KeyPress {
                action: Action::Release,
                key: key.clone(),
                modified: modified_key.clone(),
                mods: *modifiers,
                physical: *physical_key,
                location: *location,
                text: None,
            }),
            keyboard::Event::ModifiersChanged(_) => None,
        }
    }

    /// It is one of the keys that only change others. Sending them is right (a program can ask to hear
    /// them), but they are nothing that was typed.
    pub fn is_modifier(&self) -> bool {
        use keyboard::key::Named as N;
        matches!(
            self.key,
            Key::Named(
                N::Shift
                    | N::Control
                    | N::Alt
                    | N::AltGraph
                    | N::Super
                    | N::Meta
                    | N::Hyper
                    | N::CapsLock
                    | N::NumLock
                    | N::ScrollLock
                    | N::Fn
                    | N::FnLock
            )
        )
    }

    pub(super) fn event(&self) -> super::VtResult<key::Event<'static>> {
        let mut event = key::Event::new()?;
        let mut mods = key::Mods::empty();
        mods.set(key::Mods::SHIFT, self.mods.shift());
        mods.set(key::Mods::CTRL, self.mods.control());
        mods.set(key::Mods::ALT, self.mods.alt());
        mods.set(key::Mods::SUPER, self.mods.logo());
        let text = self
            .text
            .as_deref()
            .filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
        // Shift that went into the letter isn't a shift the program should hear of again.
        let mut used = key::Mods::empty();
        used.set(
            key::Mods::SHIFT,
            self.mods.shift() && text.is_some() && self.modified != self.key,
        );
        event
            .set_action(match self.action {
                Action::Press => key::Action::Press,
                Action::Repeat => key::Action::Repeat,
                Action::Release => key::Action::Release,
            })
            .set_key(place(self.physical, &self.key, self.location))
            .set_mods(mods)
            .set_consumed_mods(used)
            .set_utf8(text);
        if let Key::Character(c) = &self.key
            && let Some(c) = c.chars().next()
        {
            event.set_unshifted_codepoint(c);
        }
        Ok(event)
    }
}

/// The key's place on the keyboard. A layout that moves enter, escape or the arrows somewhere else
/// wins over the place, and so does a key that has no place, as those of a virtual keyboard.
fn place(physical: Physical, key: &Key, location: Location) -> key::Key {
    use keyboard::key::Named as N;
    use vt::key::Key as K;
    if let Key::Named(named) = key
        && location != Location::Numpad
    {
        let named = match named {
            N::Enter => Some(K::Enter),
            N::Escape => Some(K::Escape),
            N::Tab => Some(K::Tab),
            N::Backspace => Some(K::Backspace),
            N::Space => Some(K::Space),
            N::Delete => Some(K::Delete),
            N::Insert => Some(K::Insert),
            N::Home => Some(K::Home),
            N::End => Some(K::End),
            N::PageUp => Some(K::PageUp),
            N::PageDown => Some(K::PageDown),
            N::ArrowUp => Some(K::ArrowUp),
            N::ArrowDown => Some(K::ArrowDown),
            N::ArrowLeft => Some(K::ArrowLeft),
            N::ArrowRight => Some(K::ArrowRight),
            N::ContextMenu => Some(K::ContextMenu),
            N::F1 => Some(K::F1),
            N::F2 => Some(K::F2),
            N::F3 => Some(K::F3),
            N::F4 => Some(K::F4),
            N::F5 => Some(K::F5),
            N::F6 => Some(K::F6),
            N::F7 => Some(K::F7),
            N::F8 => Some(K::F8),
            N::F9 => Some(K::F9),
            N::F10 => Some(K::F10),
            N::F11 => Some(K::F11),
            N::F12 => Some(K::F12),
            _ => None,
        };
        if let Some(named) = named {
            return named;
        }
    }
    match physical {
        Physical::Code(code) => {
            if location == Location::Numpad
                && let Key::Named(named) = key
                && let Some(key) = numpad(*named)
            {
                return key;
            }
            from_code(code)
        }
        Physical::Unidentified(NativeCode::Unidentified | _) => match key.as_ref() {
            Key::Character(c) => c.chars().next().map_or(K::Unidentified, letter),
            _ => K::Unidentified,
        },
    }
}

/// The number pad without num lock.
fn numpad(named: keyboard::key::Named) -> Option<key::Key> {
    use keyboard::key::Named as N;
    use vt::key::Key as K;
    Some(match named {
        N::ArrowUp => K::NumpadUp,
        N::ArrowDown => K::NumpadDown,
        N::ArrowLeft => K::NumpadLeft,
        N::ArrowRight => K::NumpadRight,
        N::Home => K::NumpadHome,
        N::End => K::NumpadEnd,
        N::PageUp => K::NumpadPageUp,
        N::PageDown => K::NumpadPageDown,
        N::Insert => K::NumpadInsert,
        N::Delete => K::NumpadDelete,
        N::Clear => K::NumpadBegin,
        _ => return None,
    })
}

fn letter(c: char) -> key::Key {
    use vt::key::Key as K;
    const LETTERS: [K; 26] = [
        K::A,
        K::B,
        K::C,
        K::D,
        K::E,
        K::F,
        K::G,
        K::H,
        K::I,
        K::J,
        K::K,
        K::L,
        K::M,
        K::N,
        K::O,
        K::P,
        K::Q,
        K::R,
        K::S,
        K::T,
        K::U,
        K::V,
        K::W,
        K::X,
        K::Y,
        K::Z,
    ];
    const DIGITS: [K; 10] = [
        K::Digit0,
        K::Digit1,
        K::Digit2,
        K::Digit3,
        K::Digit4,
        K::Digit5,
        K::Digit6,
        K::Digit7,
        K::Digit8,
        K::Digit9,
    ];
    match c {
        'a'..='z' => LETTERS[c as usize - 'a' as usize],
        '0'..='9' => DIGITS[c as usize - '0' as usize],
        ' ' => K::Space,
        '-' => K::Minus,
        '=' => K::Equal,
        '[' => K::BracketLeft,
        ']' => K::BracketRight,
        '\\' => K::Backslash,
        ';' => K::Semicolon,
        '\'' => K::Quote,
        '`' => K::Backquote,
        ',' => K::Comma,
        '.' => K::Period,
        '/' => K::Slash,
        _ => K::Unidentified,
    }
}

fn from_code(code: Code) -> key::Key {
    use vt::key::Key as K;
    macro_rules! same {
        ($($name:ident)*; $($from:ident => $to:ident)*) => {
            match code {
                $(Code::$name => K::$name,)*
                $(Code::$from => K::$to,)*
                _ => K::Unidentified,
            }
        };
    }
    same! {
        Backquote Backslash BracketLeft BracketRight Comma Digit0 Digit1 Digit2 Digit3 Digit4 Digit5
        Digit6 Digit7 Digit8 Digit9 Equal IntlBackslash IntlRo IntlYen Minus Period Quote Semicolon Slash
        AltLeft AltRight Backspace CapsLock ContextMenu ControlLeft ControlRight Enter ShiftLeft ShiftRight
        Space Tab Convert KanaMode NonConvert Delete End Help Home Insert PageDown PageUp ArrowDown ArrowLeft
        ArrowRight ArrowUp NumLock Numpad0 Numpad1 Numpad2 Numpad3 Numpad4 Numpad5 Numpad6 Numpad7 Numpad8
        Numpad9 NumpadAdd NumpadBackspace NumpadClear NumpadClearEntry NumpadComma NumpadDecimal NumpadDivide
        NumpadEnter NumpadEqual NumpadMemoryAdd NumpadMemoryClear NumpadMemoryRecall NumpadMemoryStore
        NumpadMemorySubtract NumpadMultiply NumpadParenLeft NumpadParenRight NumpadSubtract Escape F1 F2 F3 F4
        F5 F6 F7 F8 F9 F10 F11 F12 F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23 F24 F25 Fn FnLock PrintScreen
        ScrollLock Pause Copy Cut Paste;
        KeyA => A KeyB => B KeyC => C KeyD => D KeyE => E KeyF => F KeyG => G KeyH => H KeyI => I KeyJ => J
        KeyK => K KeyL => L KeyM => M KeyN => N KeyO => O KeyP => P KeyQ => Q KeyR => R KeyS => S KeyT => T
        KeyU => U KeyV => V KeyW => W KeyX => X KeyY => Y KeyZ => Z SuperLeft => MetaLeft SuperRight => MetaRight
        NumpadStar => NumpadMultiply
    }
}
