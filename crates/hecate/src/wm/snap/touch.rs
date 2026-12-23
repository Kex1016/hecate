//! Fingers and the pen on the picker that is out by its key. A finger picks what it is on when it
//! lifts, so it can slide to another zone first; the pen's tip picks at once, like a button.

use smithay::utils::{Logical, Point};

use super::By;
use crate::config::keys::BTN_LEFT;
use crate::input::touch::TouchSlot;
use crate::state::State;

/// The fingers and the pen the picker took. Theirs until they lift, also when the picker is gone
/// by then: no client saw them come down.
#[derive(Default)]
pub struct Touches {
    slots: Vec<TouchSlot>,
    /// The finger that picks, of the first to come down on this picker.
    tap: Option<Tap>,
    pen: bool,
}

struct Tap {
    slot: TouchSlot,
    at: Point<f64, Logical>,
    /// It came down beside the panel.
    beside: bool,
}

impl Touches {
    /// Another picker is out, or none: a finger still down picks nothing in it.
    pub fn forget_tap(&mut self) {
        self.tap = None;
    }

    #[cfg(test)]
    pub fn none(&self) -> bool {
        self.slots.is_empty() && self.tap.is_none() && !self.pen
    }
}

impl State {
    /// A finger came down. True when the picker took it.
    pub(crate) fn snap_touch_down(&mut self, slot: TouchSlot, at: Point<f64, Logical>) -> bool {
        // A slot that was never seen lifted (its device went away) is a new finger now.
        let touches = &mut self.hecate.snap_layouts.touches;
        touches.slots.retain(|s| *s != slot);
        if touches.tap.as_ref().is_some_and(|t| t.slot == slot) {
            touches.tap = None;
        }
        let Some(p) = self.hecate.snap_layouts.open_picker() else {
            return false;
        };
        if p.by != By::Key {
            return false;
        }
        let beside = !p.geometry.panel.to_f64().contains(at);
        let touches = &mut self.hecate.snap_layouts.touches;
        touches.slots.push(slot);
        if touches.tap.is_none() {
            touches.tap = Some(Tap { slot, at, beside });
            self.snap_pick_at(at);
        }
        true
    }

    /// A finger moved. True when it is the picker's.
    pub(crate) fn snap_touch_motion(&mut self, slot: TouchSlot, at: Point<f64, Logical>) -> bool {
        let touches = &mut self.hecate.snap_layouts.touches;
        if !touches.slots.contains(&slot) {
            return false;
        }
        if let Some(tap) = touches.tap.as_mut().filter(|t| t.slot == slot) {
            tap.at = at;
            self.snap_pick_at(at);
        }
        true
    }

    /// A finger lifted. True when it was the picker's.
    pub(crate) fn snap_touch_up(&mut self, slot: TouchSlot) -> bool {
        let touches = &mut self.hecate.snap_layouts.touches;
        let Some(i) = touches.slots.iter().position(|s| *s == slot) else {
            return false;
        };
        touches.slots.swap_remove(i);
        if let Some(tap) = touches.tap.take_if(|t| t.slot == slot) {
            // Sliding from the panel to beside it, or the other way, changes nothing.
            let inside = |p: &super::Picker| p.geometry.panel.to_f64().contains(tap.at);
            let ends_beside = self.hecate.snap_layouts.open_picker().is_some_and(|p| !inside(p));
            if tap.beside && ends_beside {
                self.close_snap_picker();
            } else if !tap.beside && self.snap_pick_at(tap.at) {
                self.place_picked();
            }
        }
        true
    }

    /// The touch sequence is void: nothing is picked.
    pub(crate) fn snap_touch_cancel(&mut self) {
        let touches = &mut self.hecate.snap_layouts.touches;
        touches.slots.clear();
        touches.tap = None;
    }

    /// The pen's tip went down or up at `at`. True when the picker took it.
    pub(crate) fn snap_pen(&mut self, at: Point<f64, Logical>, down: bool) -> bool {
        if !down {
            return std::mem::take(&mut self.hecate.snap_layouts.touches.pen);
        }
        let took = self.snap_press(at, BTN_LEFT);
        self.hecate.snap_layouts.touches.pen = took;
        took
    }

    /// Pick the zone at `at` in the picker that is out by its key. False when there is none.
    fn snap_pick_at(&mut self, at: Point<f64, Logical>) -> bool {
        let picker = self.hecate.snap_layouts.picker.as_mut();
        let Some(p) = picker.filter(|p| !p.closing && p.by == By::Key) else {
            return false;
        };
        let hit = p.geometry.hit(p.layouts, at);
        if hit.is_none() {
            return false;
        }
        if hit != p.at {
            p.at = hit;
            self.hecate.queue_redraw_all();
        }
        true
    }
}
