//! Telling a held key from one pressed again. The shell's toolkit sends the repeats of a held key as
//! fresh presses (`repeat: false`), so it can't be asked: a key that is down and hasn't been let go
//! is a repeat, whatever the event says.
//!
//! The kit's own widgets share one [`Held`]. A panel that listens for keys itself, or a dialog that
//! must not be answered by a held key, keeps one of its own.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::keyboard::key::{Code, Physical};
use iced::{Event, keyboard, window};

/// A key that is down but hasn't been heard for this long was let go where nobody could see it (its
/// window had just closed). Longer than the wait before the first repeat (hecate's is 600 ms), with
/// room for a frame that takes seconds.
const FORGET: Duration = Duration::from_secs(5);

/// The keys that are down.
pub struct Held {
    down: HashMap<Physical, Instant>,
    /// When a key that isn't let go is forgotten. Never: only a release or [`Held::clear`] ends it.
    forget: Option<Duration>,
}

impl Default for Held {
    fn default() -> Self {
        Self {
            down: HashMap::new(),
            forget: Some(FORGET),
        }
    }
}

/// Says how many, not which: they may be a password's.
impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Held({})", self.down.len())
    }
}

impl Held {
    /// Time doesn't end a hold, however long a stall lasts. For a panel that hears of the keyboard
    /// coming and going, and calls [`Held::clear`] then.
    pub fn until_released() -> Self {
        Self {
            down: HashMap::new(),
            forget: None,
        }
    }

    fn holds(&self, since: Instant) -> bool {
        self.forget.is_none_or(|f| since.elapsed() < f)
    }

    /// The keyboard went to another window or came back. The toolkit has stopped repeating, and the
    /// releases went elsewhere.
    pub fn clear(&mut self) {
        self.down.clear();
    }

    /// A key went down: is it a new press, not a held key repeating?
    pub fn press(&mut self, key: &Physical, repeat: bool) -> bool {
        let last = self.down.insert(*key, Instant::now());
        !repeat && !last.is_some_and(|t| self.holds(t))
    }

    /// A key went up.
    pub fn release(&mut self, key: &Physical) {
        self.down.remove(key);
    }

    /// Is a key down that presses a focused button? The press that starts the hold reaches the
    /// button before a panel hears of the key, so a button's first press sees `false`.
    pub fn presses_buttons(&self) -> bool {
        [Code::Enter, Code::NumpadEnter, Code::Space]
            .into_iter()
            .any(|k| self.down.get(&Physical::Code(k)).is_some_and(|t| self.holds(*t)))
    }
}

thread_local! {
    /// The keys that pressed or typed something in a widget, until they are let go. One for all
    /// widgets: what a press opens may put another button under the same held key.
    static DOWN: RefCell<Held> = RefCell::default();
}

thread_local! {
    static MOVES: Cell<u64> = const { Cell::new(0) };
}

/// Grows each time widgets see the keyboard come to a window or leave it. A dialog that keeps a
/// [`Held`] of its own and stops listening for a while ends its holds when this has changed. It is
/// counted as the events come in, so before any key that followed them is handled.
pub fn moves() -> u64 {
    MOVES.get()
}

/// Whether a widget's key was pressed anew, and isn't the repeat of a held one. A panel whose own
/// key opens a field asks too, or a held key goes on to type in that field. It must pass on the
/// release with [`released`]: its messages come after the widgets have seen a whole batch of events,
/// so a quick tap is let go here before the panel marks it as down.
pub fn fresh(key: &Physical, repeat: bool) -> bool {
    DOWN.with_borrow_mut(|d| d.press(key, repeat))
}

/// A panel that asked [`fresh`] saw the key let go.
pub fn released(key: &Physical) {
    DOWN.with_borrow_mut(|d| d.release(key));
}

/// Every widget that asks [`fresh`], or that keeps events from its content, hands its events here
/// first, focused or not.
pub(crate) fn watch(event: &Event) {
    match event {
        // The toolkit stops repeating when the keyboard goes to another window, and the release goes
        // there too.
        Event::Window(window::Event::Focused | window::Event::Unfocused) => {
            DOWN.with_borrow_mut(|d| d.clear());
            MOVES.set(MOVES.get().wrapping_add(1));
        }
        Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            DOWN.with_borrow_mut(|d| d.release(physical_key));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use iced::keyboard::key::Named;

    use super::*;
    use crate::testing::{Ui, named, release, typed};
    use crate::{InkButton, TextInput, focus};

    const ENTER: Physical = Physical::Code(Code::Enter);

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Ask,
        Forget,
        Typed(String),
        Submit,
    }

    /// The toolkit's repeats look like new presses: one held Enter asked and then answered.
    #[test]
    fn a_held_enter_does_not_answer_what_it_asked() {
        let mut ui = Ui::new(focus::walk(InkButton::new("forget").on_press(Msg::Ask)));
        ui.send(&[named(Named::Tab)]);
        assert_eq!(ui.send(&[named(Named::Enter)]), [Msg::Ask]);
        ui.view(focus::walk(InkButton::new("sure?").on_press(Msg::Forget)));
        assert_eq!(ui.send(&[named(Named::Enter), named(Named::Enter)]), []);
        assert_eq!(
            ui.send(&[release(Named::Enter), named(Named::Enter)]),
            [Msg::Forget]
        );
        // the other key is another press
        assert_eq!(ui.send(&[named(Named::Space)]), [Msg::Forget]);
    }

    #[test]
    fn a_held_enter_submits_once() {
        let field = TextInput::new("wrong")
            .id("password")
            .on_input(Msg::Typed)
            .on_submit(Msg::Submit);
        let mut ui = Ui::new(field);
        ui.focus("password");
        assert_eq!(
            ui.send(&[named(Named::Enter), named(Named::Enter)]),
            [Msg::Submit]
        );
        assert_eq!(
            ui.send(&[release(Named::Enter), named(Named::Enter)]),
            [Msg::Submit]
        );
    }

    /// Let go while a window fades out, which keeps keys from what is in it.
    #[test]
    fn a_release_during_the_fade_counts() {
        let sheet = |shown| crate::Pixelate::new(InkButton::new("ok").on_press(Msg::Ask), shown);
        assert!(fresh(&ENTER, false));
        let mut ui = Ui::new(sheet(false));
        ui.send(&[release(Named::Enter)]);
        assert!(fresh(&ENTER, false));
    }

    /// The window that took the Enter closed with the key still down.
    #[test]
    fn a_window_that_gets_the_keyboard_starts_afresh() {
        let mut ui = Ui::new(focus::walk(InkButton::new("ok").on_press(Msg::Ask)));
        ui.send(&[named(Named::Tab)]);
        assert!(fresh(&ENTER, false));
        let sent = ui.send(&[Event::Window(window::Event::Focused), named(Named::Enter)]);
        assert_eq!(sent, [Msg::Ask]);
    }

    /// One held Enter opened the list and picked from it.
    #[test]
    fn a_held_enter_opens_a_list_and_leaves_it_open() {
        let mut ui = Ui::new(focus::walk(crate::Select::new(["a", "b"], Some(1), |_| Msg::Ask)));
        ui.send(&[named(Named::Tab)]);
        assert_eq!(ui.send(&[named(Named::Enter)]), []);
        assert_eq!(ui.send_overlay(&[named(Named::Enter)]), []);
        assert_eq!(
            ui.send_overlay(&[release(Named::Enter), named(Named::Enter)]),
            [Msg::Ask]
        );
    }

    /// A window that closed before the key came up doesn't leave the key held for ever.
    #[test]
    fn a_lost_release_is_forgotten() {
        let mut held = Held::default();
        assert!(held.press(&ENTER, false));
        assert!(!held.press(&ENTER, false));
        assert!(held.presses_buttons());
        *held.down.get_mut(&ENTER).unwrap() -= FORGET;
        assert!(!held.presses_buttons());
        assert!(held.press(&ENTER, false));

        let mut held = Held::until_released();
        assert!(held.press(&ENTER, false));
        *held.down.get_mut(&ENTER).unwrap() -= FORGET * 10;
        assert!(!held.press(&ENTER, false), "a stall, however long");
        held.clear();
        assert!(held.press(&ENTER, false));
    }

    /// A tapped letter whose release comes late, because the desktop stalled, is one letter of a
    /// password. In other fields a held letter repeats, and so does Backspace in every field.
    #[test]
    fn a_password_takes_a_letter_once_per_press() {
        let field = |secret: bool, value: &str| {
            let t = TextInput::new(value).id("f").on_input(Msg::Typed);
            if secret { t.secret() } else { t }
        };
        let sent = |secret, value: &str, events: &[Event]| {
            DOWN.with_borrow_mut(|d| d.clear());
            let mut ui = Ui::new(field(secret, value));
            ui.focus("f");
            let last = ui.send(events).pop();
            match last {
                Some(Msg::Typed(t)) => t,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(sent(true, "", &[typed('s'), typed('s'), typed('s')]), "s");
        // rollover: the next letter goes down before the first comes up
        let up = |c| Event::Keyboard(crate::testing::up(iced::keyboard::Key::Character(c)));
        assert_eq!(
            sent(
                true,
                "",
                &[typed('s'), typed('t'), typed('s'), up("s".into()), typed('s')]
            ),
            "sts"
        );
        assert_eq!(sent(false, "", &[typed('s'), typed('s')]), "ss");
        // a key that opened the field, still held
        DOWN.with_borrow_mut(|d| d.clear());
        let w = typed('w');
        let Event::Keyboard(keyboard::Event::KeyPressed { physical_key, .. }) = &w else {
            unreachable!()
        };
        assert!(fresh(physical_key, false));
        let mut ui = Ui::new(field(true, ""));
        ui.focus("f");
        assert_eq!(ui.send(std::slice::from_ref(&w)), vec![]);
        // a quick tap: the widgets saw the release before the panel asked, and the panel's comes after
        released(physical_key);
        assert_eq!(ui.send(std::slice::from_ref(&w)), vec![Msg::Typed("w".into())]);
        let back = || named(Named::Backspace);
        assert_eq!(sent(true, "abcd", &[back(), back()]), "ab");
    }
}
