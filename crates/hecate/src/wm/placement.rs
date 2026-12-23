//! Where an app's window was last time.
//!
//! A slot: nothing is built yet, and nothing is remembered.

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{Logical, Rectangle};

use crate::state::State;

impl State {
    /// Where `window` should open on `output`: its content, without the frame. Asked before its
    /// first configure, for the size, and again when it maps, for the position. Window rules and
    /// a dialog's parent win over it, and the position is kept on the usable area.
    pub(crate) fn remembered_place(
        &self,
        _window: &Window,
        _output: &Output,
    ) -> Option<Rectangle<i32, Logical>> {
        None
    }

    /// The user finished moving or resizing `window`, or it is closing. A closing window is off
    /// its workspace already, but its data and geometry are still the last ones.
    pub(crate) fn remember_place(&mut self, _window: &Window) {}
}
