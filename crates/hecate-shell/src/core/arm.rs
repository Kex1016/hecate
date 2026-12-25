//! Consent dialogs ignore answers until the person can have read them (X2 #1).
//!
//! A program can ask the moment before a key the person was going to press anyway (Enter in a
//! chat app), so a dialog that answers on its first key answers for them. Every portal dialog
//! holds an [`Arm`]: answering keys and buttons do nothing until [`DELAY`] after the dialog is
//! first drawn, and a key that was pressed before then (or is held) never answers until it has
//! been released. Keys that only move or cancel stay live.
//!
//! The delay runs from the drawing, not from the question: a surface can come up a second or
//! more after it was asked for, and whatever was typed meanwhile was meant for something else.
//!
//! With slow keys on, a press reaches the dialog that much after the finger went down, so the
//! delay is longer by as much: a key that went down for the question before doesn't answer.
//!
//! The toolkit can't be asked whether a press is a repeat: `exwlshellev` sends the repeats of a
//! held key as fresh presses. A key that is down and hasn't been released is a repeat, whatever
//! the event says ([`Held`]).
//!
//! A dialog stops listening once it is answered, so the key that answered it is let go unheard.
//! The toolkit stops repeating a key when the keyboard moves, so the core says when it does
//! ([`keyboard_moved`]) and every hold ends there.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub use haiiro_iced::held::Held;
use haiiro_iced::iced::keyboard::key::Physical;

/// How long a new dialog ignores answers.
pub const DELAY: Duration = Duration::from_millis(500);

/// How long a key is held before hecate hands it on, in milliseconds.
static SLOW_KEYS: AtomicU32 = AtomicU32::new(0);

/// hecate says how slow its slow keys are now.
pub fn set_slow_keys(ms: u32) {
    SLOW_KEYS.store(ms, Ordering::Relaxed);
}

thread_local! {
    /// How often the keyboard has come to or left a window of the shell. All panels run on one
    /// thread.
    static MOVED: Cell<u64> = const { Cell::new(0) };
}

/// The keyboard came to a window of the shell or left one.
pub fn keyboard_moved() {
    MOVED.set(MOVED.get() + 1);
}

#[derive(Debug, Default)]
pub struct Arm {
    since: Option<Instant>,
    held: Held,
    /// [`MOVED`] at the last key: the keys in `held` went down before the keyboard moved if it
    /// has grown since.
    moved: u64,
}

impl Arm {
    /// A new question (or one released on unlock): nothing answers it until it has been drawn
    /// for [`DELAY`]. A key that is down stays known while the keyboard stays: one that answered
    /// the question before doesn't answer this one too.
    pub fn start(&mut self) {
        self.since = None;
    }

    /// The dialog is on screen ([`crate::panels::common::drawn`]): the delay runs from the
    /// first time this is said.
    pub fn drawn(&mut self) {
        self.since.get_or_insert_with(Instant::now);
    }

    /// The delay has passed.
    pub fn ready(&self) -> bool {
        self.ready_with(SLOW_KEYS.load(Ordering::Relaxed))
    }

    fn ready_with(&self, slow_keys: u32) -> bool {
        let delay = DELAY + Duration::from_millis(slow_keys.into());
        self.since.is_some_and(|t| t.elapsed() >= delay)
    }

    /// May a button's press answer? A focused button also takes Enter and Space, so not while
    /// one of them is held.
    pub fn may_click(&self) -> bool {
        self.ready() && (self.moved != MOVED.get() || !self.held.presses_buttons())
    }

    /// A key went down: may it answer? Every press goes through here, also those that don't
    /// answer, or a key held from before isn't known.
    pub fn press(&mut self, key: &Physical, repeat: bool) -> bool {
        let moved = MOVED.get();
        if std::mem::replace(&mut self.moved, moved) != moved {
            self.held.clear();
        }
        self.held.press(key, repeat) && self.ready()
    }

    /// A key went up.
    pub fn release(&mut self, key: &Physical) {
        self.held.release(key);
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

    const ENTER: Physical = Physical::Code(Code::Enter);

    #[test]
    fn waits_then_answers() {
        let mut a = Arm::default();
        assert!(!a.ready(), "not shown yet");
        a.start();
        assert!(!a.press(&ENTER, false), "at once");
        a.backdate();
        assert!(!a.press(&ENTER, true), "still the key held from before");
        a.release(&ENTER);
        assert!(a.press(&ENTER, false), "a new press after the delay");
        assert!(a.ready());
        let y = Physical::Code(Code::KeyY);
        assert!(!a.press(&y, true), "a repeat nobody saw go down");
        a.release(&y);
        assert!(a.press(&y, false));
    }

    #[test]
    fn nothing_answers_a_question_that_was_never_drawn() {
        let mut a = Arm::default();
        a.start();
        std::thread::sleep(DELAY + Duration::from_millis(50));
        assert!(!a.ready(), "asked long ago, but not on screen");
        assert!(!a.press(&ENTER, false));
        a.drawn();
        assert!(!a.ready(), "just drawn");
        assert!(
            !a.press(&ENTER, false),
            "still the press from before it was drawn"
        );
        a.backdate();
        a.drawn();
        assert!(a.ready(), "drawing it again doesn't start the wait over");
        assert!(!a.press(&ENTER, false), "that press never answers");
        // the next question waits for its own drawing
        a.start();
        assert!(!a.ready());
    }

    /// A slow key that went down for the question before arrives after this one's 500 ms.
    #[test]
    fn slow_keys_make_the_wait_longer() {
        let mut a = Arm::default();
        a.start();
        a.backdate();
        assert!(a.ready_with(0));
        assert!(!a.ready_with(1000));
        a.since = a.since.map(|t| t - Duration::from_millis(1000));
        assert!(a.ready_with(1000));
    }

    /// The toolkit's own repeats say `repeat: false`.
    #[test]
    fn a_held_key_answers_one_question_only() {
        let mut a = Arm::default();
        a.start();
        a.backdate();
        assert!(a.press(&ENTER, false), "the first question");
        // The next question comes up in the same window, with Enter still down.
        a.start();
        assert!(!a.press(&ENTER, false));
        a.backdate();
        assert!(!a.press(&ENTER, false), "past the delay, still the same press");
        assert!(!a.may_click(), "nor through a focused button");
        a.release(&ENTER);
        assert!(a.may_click());
        assert!(a.press(&ENTER, false));
    }
}
