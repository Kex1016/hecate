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
//! A question that comes up while somebody writes takes the rest of their line, and the y, the n or
//! the Enter in it is no answer. A dialog that another program can open asks [`Arm::answer`]: no key
//! answers until nothing was typed for [`QUIET`], counted from the first frame on, since what was
//! typed before went to another window. Buttons wait after typing too.
//!
//! The toolkit can't be asked whether a press is a repeat: `exwlshellev` sends the repeats of a
//! held key as fresh presses. A key that is down and hasn't been released is a repeat, whatever
//! the event says ([`Held`]).
//!
//! A dialog stops listening once it is answered, so the key that answered it is let go unheard.
//! The toolkit stops repeating a key when the keyboard moves, so every hold ends there: the
//! dialog's widgets count the moves as the events come in ([`haiiro_iced::held::moves`]), before
//! any later key is handled.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

pub use haiiro_iced::held::Held;
use haiiro_iced::held::moves;
use haiiro_iced::iced::keyboard::{
    Key,
    key::{Named, Physical},
};

/// How long a new dialog ignores answers.
pub const DELAY: Duration = Duration::from_millis(500);

/// How long nothing may have been typed before a key answers. A pause between two words is shorter.
pub const QUIET: Duration = Duration::from_secs(1);

/// How long a key is held before hecate hands it on, in milliseconds.
static SLOW_KEYS: AtomicU32 = AtomicU32::new(0);

/// hecate says how slow its slow keys are now.
pub fn set_slow_keys(ms: u32) {
    SLOW_KEYS.store(ms, Ordering::Relaxed);
}

#[derive(Debug, Default)]
pub struct Arm {
    since: Option<Instant>,
    held: Held,
    /// [`moves`] at the last key: the keys in `held` went down before the keyboard moved if it
    /// has changed since.
    moved: u64,
    /// When something was last typed that was no answer ([`Arm::answer`]).
    typed: Option<Instant>,
}

/// What a key that went down may say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct May {
    /// A yes, or anything else that can't be taken back.
    pub yes: bool,
    /// A no. It doesn't wait for the dialog to be read, only for the typing to stop.
    pub no: bool,
}

fn arrow(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(Named::ArrowUp | Named::ArrowDown | Named::ArrowLeft | Named::ArrowRight)
    )
}

/// The other keys write nothing, so they are no sign that somebody types on. An arrow is one: it
/// gets an earlier command back in a terminal.
fn writes(key: &Key) -> bool {
    !matches!(
        key,
        Key::Named(
            Named::Escape
                | Named::Tab
                | Named::Shift
                | Named::Control
                | Named::Alt
                | Named::AltGraph
                | Named::Super
                | Named::Meta
                | Named::Hyper
                | Named::CapsLock
                | Named::NumLock
        )
    )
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
        self.drawn_for(DELAY, slow_keys) && self.quiet()
    }

    fn drawn_for(&self, delay: Duration, slow_keys: u32) -> bool {
        let delay = delay + Duration::from_millis(slow_keys.into());
        self.since.is_some_and(|t| t.elapsed() >= delay)
    }

    /// Nothing was typed for a while.
    fn quiet(&self) -> bool {
        self.typed.is_none_or(|t| t.elapsed() >= QUIET)
    }

    /// May a button's press answer? A focused button also takes Enter and Space, so not while
    /// one of them is held.
    pub fn may_click(&self) -> bool {
        self.ready() && (self.moved != moves() || !self.held.presses_buttons())
    }

    /// A key went down: may it answer? Every press goes through here, also those that don't
    /// answer, or a key held from before isn't known.
    pub fn press(&mut self, key: &Physical, repeat: bool) -> bool {
        let moved = moves();
        if std::mem::replace(&mut self.moved, moved) != moved {
            self.held.clear();
        }
        self.held.press(key, repeat) && self.ready()
    }

    /// [`Arm::press`] for a dialog that can come up while somebody writes. `answers`: this key is one
    /// of the dialog's yes or no keys. Any other key that writes, and an answer that comes too
    /// early, starts the wait for quiet again. Not for a key that a button or a field took.
    ///
    /// An arrow starts it only in the dialog's first second: later it picks something here. In a
    /// dialog with nothing to pick, ask [`Arm::answer_without_arrows`].
    pub fn answer(&mut self, key: &Key, physical: &Physical, repeat: bool, answers: bool) -> May {
        let picks = arrow(key) && self.drawn_for(QUIET, SLOW_KEYS.load(Ordering::Relaxed));
        self.answer_if(key, physical, repeat, answers, !picks)
    }

    /// [`Arm::answer`] for a dialog where the arrows do nothing, so that they were always meant
    /// for something else.
    pub fn answer_without_arrows(
        &mut self,
        key: &Key,
        physical: &Physical,
        repeat: bool,
        answers: bool,
    ) -> May {
        self.answer_if(key, physical, repeat, answers, true)
    }

    fn answer_if(&mut self, key: &Key, physical: &Physical, repeat: bool, answers: bool, types: bool) -> May {
        let fresh = self.press(physical, repeat);
        let may = May {
            yes: fresh && self.drawn_for(QUIET, SLOW_KEYS.load(Ordering::Relaxed)),
            no: self.quiet(),
        };
        if types && writes(key) && !(answers && may.yes) {
            self.typed = Some(Instant::now());
        }
        may
    }

    /// A key went up.
    pub fn release(&mut self, key: &Physical) {
        self.held.release(key);
    }

    /// Tests: pretend the dialog has been up for a while.
    #[cfg(test)]
    pub fn backdate(&mut self) {
        self.since = Some(Instant::now() - QUIET - Duration::from_millis(100));
        self.typed = None;
    }

    /// Tests: this much time goes by.
    #[cfg(test)]
    pub fn age(&mut self, by: Duration) {
        self.since = self.since.map(|t| t - by);
        self.typed = self.typed.map(|t| t - by);
    }
}

/// Tests: a line somebody writes as a question comes up, with every key that answers one in it.
#[cfg(test)]
pub fn line() -> impl Iterator<Item = (haiiro_iced::iced::keyboard::Key, Physical)> {
    use haiiro_iced::iced::keyboard::{Key, key::Code, key::Named};
    "any way, type y or n here\n".chars().map(|c| match c {
        '\n' => (Key::Named(Named::Enter), Physical::Code(Code::Enter)),
        ' ' => (Key::Named(Named::Space), Physical::Code(Code::Space)),
        'y' => (Key::Character("y".into()), Physical::Code(Code::KeyY)),
        'n' => (Key::Character("n".into()), Physical::Code(Code::KeyN)),
        'r' => (Key::Character("r".into()), Physical::Code(Code::KeyR)),
        c => (Key::Character(c.to_string().into()), Physical::Code(Code::KeyA)),
    })
}

/// Tests: somebody runs an earlier command again in a terminal: Up every 300 ms. Their Enter comes 1.2 s
/// after the first frame.
#[cfg(test)]
pub fn recall() -> [(Duration, Key, Physical); 4] {
    use haiiro_iced::iced::keyboard::key::Code;
    [300, 300, 300, 300].map(|ms| {
        (
            Duration::from_millis(ms),
            Key::Named(Named::ArrowUp),
            Physical::Code(Code::ArrowUp),
        )
    })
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

    #[test]
    fn typing_starts_the_wait_again() {
        let y = (Key::Character("y".into()), Physical::Code(Code::KeyY));
        let a = (Key::Character("a".into()), Physical::Code(Code::KeyA));
        let down = (Key::Named(Named::ArrowDown), Physical::Code(Code::ArrowDown));
        let tap = |arm: &mut Arm, k: &(Key, Physical), answers| {
            let may = arm.answer(&k.0, &k.1, false, answers);
            arm.release(&k.1);
            may
        };
        let (yes, no, wait) = (
            May { yes: true, no: true },
            May { yes: false, no: true },
            May {
                yes: false,
                no: false,
            },
        );
        let mut arm = Arm::default();
        arm.start();
        arm.drawn();
        assert_eq!(tap(&mut arm, &y, true), no, "just drawn");
        arm.age(Duration::from_millis(700));
        assert!(!arm.ready(), "nor a button, after typing");
        assert_eq!(tap(&mut arm, &y, true), wait, "too early counts as typing");
        arm.age(Duration::from_millis(700));
        assert_eq!(tap(&mut arm, &a, false), wait);
        arm.age(Duration::from_millis(1000));
        assert!(arm.ready());
        assert_eq!(tap(&mut arm, &down, false), yes);
        assert_eq!(tap(&mut arm, &y, true), yes, "a later arrow picks");
        // the next question comes up while the line goes on
        tap(&mut arm, &a, false);
        arm.start();
        arm.drawn();
        arm.age(Duration::from_millis(600));
        assert!(!arm.ready());
    }
}
