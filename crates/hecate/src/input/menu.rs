//! The window menu: a right click on the frame, or an app that asks for it on its own title bar.
//!
//! A slot: nothing is built yet, and no menu opens.

use smithay::desktop::Window;
use smithay::utils::{Logical, Point};

use crate::state::State;

impl State {
    /// Open `window`'s menu at `at` (global). Never called while the session is locked, nor for
    /// a right click that has a mouse bind.
    ///
    /// True when it opened: the click that asked for it then goes no further.
    pub(crate) fn open_window_menu(&mut self, _window: &Window, _at: Point<f64, Logical>) -> bool {
        false
    }
}
