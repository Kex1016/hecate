//! A held key presses a button once. The shell's toolkit sends the repeats of a held key as fresh
//! presses (`repeat: false`), so the kit tells them apart itself: the same key again, soon, with no
//! release in between.

use std::cell::Cell;
use std::time::{Duration, Instant};

use iced::keyboard::Key;
use iced::keyboard::key::Named;
use iced::{Event, keyboard};

/// Longer than the wait before the first repeat (hecate's is 600 ms). A release that never came,
/// because the window closed first, is forgotten after this.
const GAP: Duration = Duration::from_millis(1200);

thread_local! {
    /// The key that last pressed something, until it is let go. One for all widgets: what a press
    /// opens may put another button under the same held key.
    static DOWN: Cell<Option<(Named, Instant)>> = const { Cell::new(None) };
}

/// Whether `key` was pressed anew, and isn't the repeat of a held one.
pub(crate) fn fresh(key: &Key) -> bool {
    let Key::Named(key) = key else { return true };
    let now = Instant::now();
    let held = DOWN
        .replace(Some((*key, now)))
        .is_some_and(|(k, at)| k == *key && now.duration_since(at) < GAP);
    !held
}

/// Every widget that asks [`fresh`] hands its events here first, focused or not.
pub(crate) fn watch(event: &Event) {
    if let Event::Keyboard(keyboard::Event::KeyReleased {
        key: Key::Named(key), ..
    }) = event
        && DOWN.get().is_some_and(|(k, _)| k == *key)
    {
        DOWN.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Ui, named, release};
    use crate::{InkButton, TextInput, focus};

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

    /// A window that closed before the key came up doesn't leave the key held for ever.
    #[test]
    fn a_lost_release_is_forgotten() {
        DOWN.set(Instant::now().checked_sub(GAP).map(|t| (Named::Enter, t)));
        assert!(fresh(&Key::Named(Named::Enter)));
        assert!(!fresh(&Key::Named(Named::Enter)));
    }
}
