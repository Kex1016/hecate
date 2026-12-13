//! The chooser answers only once the person can have seen it (X3 #1, the X2 #1 rule).
//!
//! An app can ask the moment before a key the person was pressing anyway (Enter in a chat),
//! and an Enter that picks whatever the cursor is on hands the app a file or a folder. So
//! for [`DELAY`] after the chooser is shown, or gets the keyboard back, nothing accepts: no
//! key, button or double click. A key that went down before then, or arrives as a repeat,
//! never accepts until it has been released. Keys that move, filter or cancel stay live.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use hecate_keys::KeyCode;

/// How long the chooser ignores answers (the shell's dialogs use the same).
pub const DELAY: Duration = Duration::from_millis(500);

#[derive(Debug)]
pub struct Arm {
    since: Instant,
    /// Keys seen down before the chooser was armed (or repeating), until released.
    held: HashSet<KeyCode>,
}

impl Default for Arm {
    fn default() -> Self {
        Arm {
            since: Instant::now(),
            held: HashSet::new(),
        }
    }
}

/// Shifted letters come up as capitals: one key either way.
fn norm(code: KeyCode) -> KeyCode {
    match code {
        KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
        other => other,
    }
}

impl Arm {
    /// Shown, or the keyboard is back: wait again.
    pub fn start(&mut self) {
        self.since = Instant::now();
        self.held.clear();
    }

    /// The delay has passed: a click may answer.
    pub fn ready(&self) -> bool {
        self.since.elapsed() >= DELAY
    }

    /// A key went down: may it answer?
    pub fn press(&mut self, code: KeyCode, repeat: bool) -> bool {
        let code = norm(code);
        if !self.ready() || repeat {
            // A repeat of a key never seen going down was down before we had the keyboard.
            self.held.insert(code);
            return false;
        }
        !self.held.contains(&code)
    }

    /// A key went up.
    pub fn release(&mut self, code: KeyCode) {
        self.held.remove(&norm(code));
    }

    #[cfg(test)]
    pub fn backdate(&mut self) {
        self.since = Instant::now() - DELAY - Duration::from_millis(100);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_then_answers_on_a_fresh_press() {
        let mut a = Arm::default();
        assert!(!a.ready());
        assert!(!a.press(KeyCode::Enter, false), "at once");
        a.backdate();
        assert!(a.ready());
        assert!(
            !a.press(KeyCode::Enter, true),
            "the Enter held from before, repeating"
        );
        assert!(!a.press(KeyCode::Enter, false), "still not released");
        a.release(KeyCode::Enter);
        assert!(a.press(KeyCode::Enter, false), "a new press after the delay");
        assert!(!a.press(KeyCode::Char('l'), true), "a repeat never answers");
        a.release(KeyCode::Char('L'));
        assert!(a.press(KeyCode::Char('l'), false));
        a.start();
        assert!(
            !a.press(KeyCode::Enter, false),
            "the keyboard came back: wait again"
        );
    }
}
