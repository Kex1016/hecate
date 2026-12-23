//! Where an app's window was last time.
//!
//! A slot: nothing is built yet, and nothing is remembered.

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{Logical, Rectangle};

use crate::state::State;

impl State {
    /// Where `window` should open on `output`: its content, without the frame. Asked before its
    /// first configure, for the size, and again when it maps, for the position. Never asked for a
    /// window with a parent (a dialog). Window rules win over it, and the position is kept on the
    /// usable area.
    pub(crate) fn remembered_place(
        &self,
        _window: &Window,
        _output: &Output,
    ) -> Option<Rectangle<i32, Logical>> {
        #[cfg(test)]
        self.hecate.slot_calls.borrow_mut().push("place".into());
        None
    }

    /// The user finished moving or resizing `window`, or it is closing. After a resize this comes
    /// with the commit in which the client took the last size, so the geometry is the final one
    /// (a client that never takes it exactly is only remembered when it closes). A closing window
    /// is off its workspace already, but its data and geometry are still the last ones.
    pub(crate) fn remember_place(&mut self, _window: &Window) {
        #[cfg(test)]
        {
            let size = _window.geometry().size;
            let call = format!("remember {}x{}", size.w, size.h);
            self.hecate.slot_calls.borrow_mut().push(call);
        }
    }
}
