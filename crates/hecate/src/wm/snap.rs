//! Snap layouts: the picker shown while a window is dragged (or on a key), and snapped
//! neighbours that resize together.
//!
//! A slot: nothing is built yet. Edges and corners still snap by `snap_to_edge`.

use smithay::backend::renderer::gles::GlesRenderer;
use smithay::desktop::Window;
use smithay::input::keyboard::Keysym;
use smithay::output::Output;
use smithay::utils::{Logical, Point};

use super::window::ResizeEdge;
use crate::config::keys::Modifiers;
use crate::render::HecateElement;
use crate::state::{Hecate, State};

/// The picker, and the neighbours of a resize that is under way.
#[derive(Debug, Default)]
pub struct SnapLayouts {
    /// The picker was opened with a key: the keyboard is its own until it closes.
    pub picking: bool,
}

impl State {
    /// `window` is dragged and the pointer is at `at`. True while the picker decides where the
    /// window lands, so that the screen edges don't.
    pub(crate) fn snap_drag_motion(&mut self, _window: &Window, _at: Point<f64, Logical>) -> bool {
        false
    }

    /// The drag of `window` is over: dropped, or cut short by the lock. True when the picker
    /// placed it.
    pub(crate) fn snap_drag_end(&mut self, _window: &Window) -> bool {
        false
    }

    /// A resize of `window` by `edge` starts. It is still marked as snapped here.
    pub(crate) fn snap_resize_start(&mut self, _window: &Window, _edge: ResizeEdge) {}

    /// `window` was asked for its next size.
    pub(crate) fn snap_resize_motion(&mut self, _window: &Window) {}

    /// The resize is over. `window` may be gone by now.
    pub(crate) fn snap_resize_end(&mut self, _window: &Window) {}

    /// The session was locked: the picker closes.
    pub(crate) fn snap_locked(&mut self) {
        self.hecate.snap_layouts.picking = false;
    }

    /// A key pressed while `picking`; its release is swallowed. Never called while the session is
    /// locked or a dialog has the keyboard to itself.
    pub(crate) fn snap_key(&mut self, _key: Keysym, _modifiers: Modifiers) {}
}

impl Hecate {
    /// Draw the picker on `output`, over the windows and the shell's layers. Never called while
    /// the session is locked.
    pub(crate) fn push_snap_picker(
        &self,
        _renderer: &mut GlesRenderer,
        _out: &mut Vec<HecateElement>,
        _output: &Output,
    ) {
    }
}
