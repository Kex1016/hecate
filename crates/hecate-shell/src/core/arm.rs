//! Consent dialogs ignore answers until the person can have read them (X2 #1).
//!
//! A program can ask the moment before a key the person was going to press anyway (Enter in a
//! chat app), so a dialog that answers on its first key answers for them. Every portal dialog
//! holds an [`Arm`]: answering keys and buttons do nothing for [`DELAY`] after the dialog is
//! shown, and a key that was pressed before then (or is repeating) never answers until it has
//! been released. Keys that only move or cancel stay live.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use haiiro_iced::iced::keyboard::key::Physical;

/// How long a new dialog ignores answers.
pub const DELAY: Duration = Duration::from_millis(500);

#[derive(Debug, Default)]
pub struct Arm {
    since: Option<Instant>,
    /// Keys seen down before the dialog was armed, until they are released.
    held: HashSet<Physical>,
}

impl Arm {
    /// The dialog is shown now (a new question, or one released on unlock).
    pub fn start(&mut self) {
        self.since = Some(Instant::now());
        self.held.clear();
    }

    /// The delay has passed: buttons may answer.
    pub fn ready(&self) -> bool {
        self.since.is_some_and(|t| t.elapsed() >= DELAY)
    }

    /// A key went down: may it answer?
    pub fn press(&mut self, key: &Physical, repeat: bool) -> bool {
        if !self.ready() {
            self.held.insert(*key);
            return false;
        }
        if self.held.contains(key) {
            return false;
        }
        // a repeat of a key we never saw go down was down before the dialog got the keyboard
        if repeat {
            self.held.insert(*key);
            return false;
        }
        true
    }

    /// A key went up.
    pub fn release(&mut self, key: &Physical) {
        self.held.remove(key);
    }

    /// Tests: pretend the dialog has been up for a while.
    #[cfg(test)]
    pub fn backdate(&mut self) {
        self.since = Some(Instant::now() - DELAY - Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haiiro_iced::iced::keyboard::key::Code;

    #[test]
    fn waits_then_answers() {
        let enter = Physical::Code(Code::Enter);
        let mut a = Arm::default();
        assert!(!a.ready(), "not shown yet");
        a.start();
        assert!(!a.press(&enter, false), "at once");
        a.backdate();
        assert!(!a.press(&enter, true), "still the key held from before");
        a.release(&enter);
        assert!(a.press(&enter, false), "a new press after the delay");
        assert!(a.ready());
        let y = Physical::Code(Code::KeyY);
        assert!(!a.press(&y, true), "a repeat nobody saw go down");
        a.release(&y);
        assert!(a.press(&y, false));
    }
}
