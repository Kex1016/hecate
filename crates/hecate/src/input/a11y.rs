//! Accessibility keys: sticky, slow and bounce keys, and moving the pointer from the keypad.
//!
//! A slot: nothing is built yet, and no key is taken.

use smithay::backend::input::{InputTime, KeyState};
use smithay::input::keyboard::Keycode;

use crate::state::State;

/// What the key helpers remember between keys.
#[derive(Debug, Default)]
pub struct A11yKeys {}

impl State {
    /// A key from a keyboard, before the binds and the client see it; the lock screen and the
    /// login screen included. Keys typed by a remote session or an input method don't come
    /// through here.
    ///
    /// True takes the key: what should come of it (later, once, or as pointer motion) goes on
    /// through `handle_key`, `pointer_motion` and `pointer_button`, which keep their own rules
    /// for the lock and for private keys. A key whose press was taken has its release taken too.
    ///
    /// While an app captures the input (`eis`), no key comes here at all. One that was taken when a
    /// capture starts never sees its release, so what is held then has to be let go.
    pub(super) fn a11y_key(&mut self, _code: Keycode, _state: KeyState, _time: InputTime) -> bool {
        false
    }
}
