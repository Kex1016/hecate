//! Hot corners.
//!
//! A slot: nothing is built yet, and no corner does anything.

use smithay::utils::{Logical, Point};

use crate::state::State;

/// Which corner the pointer is in, so that one visit counts once.
#[derive(Debug, Default)]
pub struct Corners {}

impl State {
    /// The pointer moved to `at`. `push` is how far it was asked to go, which is more than it
    /// went when a screen edge stopped it.
    ///
    /// Never called while the session is locked, a button is held or something is dragged, or a
    /// game holds the pointer.
    pub(super) fn corner_motion(&mut self, _at: Point<f64, Logical>, _push: Point<f64, Logical>) {
        #[cfg(test)]
        self.hecate.slot_calls.borrow_mut().push("corner".into());
    }
}
