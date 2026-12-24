//! The line that is typed in while finding.

use haiiro_iced::edit::{next_boundary, next_word, prev_boundary, prev_word};
use haiiro_iced::iced::keyboard::key::Named;
use haiiro_iced::iced::keyboard::{Key, Modifiers};

use crate::widget::KeyPress;

/// A key the find line takes for itself: it types something, or moves in what was typed.
pub fn edits(key: &KeyPress) -> bool {
    let chord = key.mods.control() || key.mods.alt() || key.mods.logo();
    match &key.key {
        Key::Named(
            Named::Backspace
            | Named::Delete
            | Named::ArrowLeft
            | Named::ArrowRight
            | Named::Home
            | Named::End
            | Named::Space,
        ) => !key.mods.alt() && !key.mods.logo(),
        Key::Character(c) if key.mods == Modifiers::CTRL => matches!(c.as_str(), "w" | "u" | "a" | "e"),
        _ => {
            !chord
                && key
                    .text
                    .as_deref()
                    .is_some_and(|t| t.chars().any(|c| !c.is_control()))
        }
    }
}

/// The line that is typed in at the foot. It isn't a field of its own that would have to get the keys
/// first: letters typed ahead come in the order they were typed in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub at: usize,
}

impl Line {
    /// The most that is looked for.
    const MOST: usize = 1000;

    pub fn new(text: String) -> Line {
        Line { at: text.len(), text }
    }

    pub fn insert(&mut self, text: &str) {
        let room = Self::MOST.saturating_sub(self.text.chars().count());
        let text: String = text.chars().filter(|c| !c.is_control()).take(room).collect();
        self.text.insert_str(self.at, &text);
        self.at += text.len();
    }

    fn take(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        self.at = from;
    }

    /// Takes a key. `false` when nothing changed that is looked for.
    pub fn key(&mut self, key: &KeyPress) -> bool {
        let ctrl = key.mods.control();
        let before = self.text.len();
        let Line { text, at } = &*self;
        let (at, end) = (*at, text.len());
        match &key.key {
            Key::Named(Named::Backspace) if ctrl => self.take(prev_word(text, at), at),
            Key::Named(Named::Backspace) => self.take(prev_boundary(text, at), at),
            Key::Named(Named::Delete) => self.take(at, next_boundary(text, at)),
            Key::Named(Named::ArrowLeft) if ctrl => self.at = prev_word(text, at),
            Key::Named(Named::ArrowLeft) => self.at = prev_boundary(text, at),
            Key::Named(Named::ArrowRight) if ctrl => self.at = next_word(text, at),
            Key::Named(Named::ArrowRight) => self.at = next_boundary(text, at),
            Key::Named(Named::Home) => self.at = 0,
            Key::Named(Named::End) => self.at = end,
            Key::Character(c) if ctrl => match c.as_str() {
                "w" => self.take(prev_word(text, at), at),
                "u" => self.take(0, at),
                "a" => self.at = 0,
                "e" => self.at = end,
                _ => {}
            },
            _ => {
                if let Some(text) = key.text.clone().filter(|_| edits(key)) {
                    self.insert(&text);
                }
            }
        }
        self.text.len() != before
    }
}
