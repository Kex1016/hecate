//! When a question may be answered.
//!
//! A program chooses the moment it asks, so it can ask right under a key that was on its way to
//! somewhere else. A yes therefore counts only once the question was on the screen for a while, and
//! only from a key or a button that went down after that. Somebody who types on doesn't look at the
//! question, so every other key begins the wait again, and it is longer then.

use std::time::{Duration, Instant};

use haiiro_iced::held::Held;
use haiiro_iced::iced::keyboard::key::Physical;

/// How long a question is on the screen before it takes a yes.
pub const DELAY: Duration = Duration::from_millis(500);
/// How long no key may have gone down before a yes, when somebody was typing as the question came up. A
/// pause between two words is shorter than that.
pub const TYPING: Duration = Duration::from_secs(1);

/// Whether a question takes its answer yet. Keep one for the window, not one for each question: a key
/// that answered the last one is still down when the next comes up.
///
/// - every key that goes down goes through [`Arm::press`], and every one that comes up through
///   [`Arm::release`], also while nothing is asked
/// - [`Arm::ask`] when a question comes up, or [`Arm::asked`] when a program chose the moment, and
///   [`Arm::drawn`] when it is on the screen
/// - [`Arm::asked`] too for a question that was up before and comes back into sight
/// - [`Arm::again`] for every key that is no answer, held ones too
/// - a "no" doesn't wait, but asks [`Arm::press`] too, or a held escape says no to a row of questions
/// - [`Arm::left_window`] when the window loses the keyboard
#[derive(Debug)]
pub struct Arm {
    held: Held,
    /// Longer than [`DELAY`] with slow keys on: a key arrives that much later than it was pressed.
    delay: Duration,
    since: Option<Instant>,
    /// When a key went down last.
    last: Option<Instant>,
    /// Somebody is typing.
    typing: bool,
}

impl Default for Arm {
    fn default() -> Self {
        Arm {
            // a program can keep the window busy, so time alone doesn't end a hold
            held: Held::until_released(),
            delay: DELAY,
            since: None,
            last: None,
            typing: false,
        }
    }
}

impl Arm {
    /// There is a new question, or the words of this one changed.
    pub fn ask(&mut self) {
        self.since = None;
        self.typing = false;
    }

    /// A program asks, which can be in the middle of a line.
    pub fn asked(&mut self) {
        self.since = None;
        self.typing = self.last.is_some_and(|last| last.elapsed() < TYPING);
    }

    /// When a key went down last.
    pub fn last(&self) -> Option<Instant> {
        self.last
    }

    /// A key went down then, somewhere else in the window.
    pub fn typed(&mut self, at: Option<Instant>) {
        self.last = self.last.max(at);
    }

    /// A key that is no answer: the wait begins again.
    pub fn again(&mut self) {
        self.typing = true;
        if self.since.take().is_some() {
            self.drawn();
        }
    }

    /// The question is on the screen. The wait begins with the first time this is said.
    pub fn drawn(&mut self) {
        if self.since.is_none() {
            let delay = if self.typing { TYPING } else { DELAY };
            self.delay = delay + hecate_ipc::slow_keys_delay();
            self.since = Some(Instant::now());
        }
    }

    /// It was on the screen, however short.
    pub fn was_drawn(&self) -> bool {
        self.since.is_some()
    }

    /// How much of the wait is over, from 0 to 1.
    pub fn part(&self) -> f32 {
        self.since.map_or(0., |since| {
            (since.elapsed().as_secs_f32() / self.delay.as_secs_f32()).min(1.)
        })
    }

    /// How long it still takes, `None` when the question isn't on the screen.
    pub fn left(&self) -> Option<Duration> {
        Some(self.delay.saturating_sub(self.since?.elapsed()))
    }

    /// A yes counts now. For a button: a held key doesn't press it.
    pub fn ready(&self) -> bool {
        self.left() == Some(Duration::ZERO) && !self.held.presses_buttons()
    }

    /// A key went down. `true` when it was up before, so it can be an answer; whether a yes counts yet
    /// is [`Arm::waited`].
    pub fn press(&mut self, key: &Physical, repeat: bool) -> bool {
        self.last = Some(Instant::now());
        self.held.press(key, repeat)
    }

    /// The wait is over. For a key that [`Arm::press`] called new.
    pub fn waited(&self) -> bool {
        self.left() == Some(Duration::ZERO)
    }

    pub fn release(&mut self, key: &Physical) {
        self.held.release(key);
    }

    /// The window lost the keyboard: keys come up elsewhere now.
    pub fn left_window(&mut self) {
        self.held.clear();
    }

    /// Tests: the question has been up for long enough.
    #[cfg(test)]
    pub fn backdate(&mut self) {
        self.drawn();
        self.since = Instant::now().checked_sub(self.delay + Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haiiro_iced::iced::keyboard::key::Code;

    const ENTER: Physical = Physical::Code(Code::Enter);

    #[test]
    fn a_question_waits_until_it_was_seen() {
        let mut arm = Arm::default();
        arm.ask();
        assert!(!arm.waited(), "nobody saw it");
        arm.drawn();
        assert!(!arm.waited(), "nobody can have read it");
        assert!(arm.press(&ENTER, false));
        arm.backdate();
        assert!(arm.waited());
        assert!(!arm.press(&ENTER, false), "still the press from before");
        assert!(!arm.ready(), "nor through a button");
        arm.release(&ENTER);
        assert!(arm.ready());
        assert!(arm.press(&ENTER, false));
        arm.ask();
        assert!(!arm.waited(), "the next question waits for itself");
    }
    #[test]
    fn typing_on_begins_the_wait_again() {
        let mut arm = Arm::default();
        arm.asked();
        arm.drawn();
        assert_eq!(arm.delay, DELAY, "nobody typed");
        arm.press(&ENTER, false);
        arm.ask();
        arm.drawn();
        assert_eq!(arm.delay, DELAY, "the key that asked");
        arm.asked();
        arm.drawn();
        assert_eq!(arm.delay, TYPING, "in the middle of a line");
        arm.ask();
        arm.again();
        assert!(arm.left().is_none(), "nobody saw it yet");
        arm.drawn();
        assert_eq!(arm.delay, TYPING);
        arm.backdate();
        assert!(arm.waited());
        arm.again();
        assert!(!arm.waited());
    }
}
