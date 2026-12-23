//! Consent dialogs ignore answers until the person can have read them (X2 #1).
//!
//! A program can ask the moment before a key the person was going to press anyway (Enter in a
//! chat app), so a dialog that answers on its first key answers for them. Every portal dialog
//! holds an [`Arm`]: answering keys and buttons do nothing for [`DELAY`] after the dialog is
//! shown, and a key that was pressed before then (or is held) never answers until it has been
//! released. Keys that only move or cancel stay live.
//!
//! With slow keys on, a press reaches the dialog that much after the finger went down, so the
//! delay is longer by as much: a key that went down for the question before doesn't answer.

//!
//! The toolkit can't be asked whether a press is a repeat: `exwlshellev` sends the repeats of a
//! held key as fresh presses. A key that is down and hasn't been released is a repeat, whatever
//! the event says ([`Held`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use haiiro_iced::iced::keyboard::key::{Code, Physical};

/// How long a new dialog ignores answers.
pub const DELAY: Duration = Duration::from_millis(500);

/// How long a key is held before hecate hands it on, in milliseconds.
static SLOW_KEYS: AtomicU32 = AtomicU32::new(0);

/// hecate says how slow its slow keys are now.
pub fn set_slow_keys(ms: u32) {
    SLOW_KEYS.store(ms, Ordering::Relaxed);
}

/// A key that is down but hasn't been heard for this long was let go where the panel couldn't
/// see it (its window had just closed). Longer than the wait before a held key's first repeat.
const FORGET: Duration = Duration::from_secs(2);

/// The keys that are down, so that a held one is told from one pressed again.
#[derive(Debug, Default)]
pub struct Held(HashMap<Physical, Instant>);

impl Held {
    /// A key went down: is it a new press, not a held key repeating?
    pub fn press(&mut self, key: &Physical, repeat: bool) -> bool {
        let last = self.0.insert(*key, Instant::now());
        !repeat && !last.is_some_and(|t| t.elapsed() < FORGET)
    }

    /// A key went up.
    pub fn release(&mut self, key: &Physical) {
        self.0.remove(key);
    }

    /// Is a key down that presses a focused button? The press that starts the hold reaches the
    /// button before the key is known here, so a button's first press sees `false`.
    pub fn presses_buttons(&self) -> bool {
        [Code::Enter, Code::NumpadEnter, Code::Space]
            .into_iter()
            .any(|k| {
                self.0
                    .get(&Physical::Code(k))
                    .is_some_and(|t| t.elapsed() < FORGET)
            })
    }
}

#[derive(Debug, Default)]
pub struct Arm {
    since: Option<Instant>,
    held: Held,
}

impl Arm {
    /// The dialog is shown now (a new question, or one released on unlock). A key that is down
    /// stays known: one that answered the question before doesn't answer this one too.
    pub fn start(&mut self) {
        self.since = Some(Instant::now());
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
        self.ready() && !self.held.presses_buttons()
    }

    /// A key went down: may it answer? Every press goes through here, also those that don't
    /// answer, or a key held from before isn't known.
    pub fn press(&mut self, key: &Physical, repeat: bool) -> bool {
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

    /// A key let go where the panel couldn't see it doesn't stay stuck.
    #[test]
    fn a_lost_release_is_forgotten() {
        let mut held = Held::default();
        assert!(held.press(&ENTER, false));
        assert!(!held.press(&ENTER, false));
        let Some(t) = held.0.get_mut(&ENTER) else { panic!() };
        *t -= FORGET;
        assert!(held.press(&ENTER, false));
    }
}
