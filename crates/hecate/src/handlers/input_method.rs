//! Input methods (input-method-v2): where the popup, an IME's candidate list, goes.

use smithay::desktop::{
    PopupKind, PopupManager, WindowSurfaceType, find_popup_root_surface, get_popup_toplevel_coords,
    layer_map_for_output, utils::bbox_from_surface_tree,
};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Size};
use smithay::wayland::input_method::{
    InputMethodHandler, InputMethodKeyboardGrab, InputMethodSeat as _, PopupSurface,
};

use crate::state::State;
use crate::wm::Wm;

/// smithay calls these with the input method locked: nothing here may ask the seat for it.
impl InputMethodHandler for State {
    fn new_popup(&mut self, surface: PopupSurface) {
        self.place_input_method_popup(&surface);
        if let Err(err) = self.hecate.popups.track_popup(PopupKind::from(surface)) {
            tracing::warn!("error tracking input method popup: {err}");
        }
    }

    fn popup_repositioned(&mut self, surface: PopupSurface) {
        self.place_input_method_popup(&surface);
        self.hecate.queue_redraw_all();
    }

    fn dismiss_popup(&mut self, surface: PopupSurface) {
        if let Some(parent) = surface.get_parent().map(|p| p.surface.clone()) {
            let _ = PopupManager::dismiss_popup(&parent, &PopupKind::from(surface));
        }
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        if let Some(window) = self.hecate.window_for_surface(parent) {
            return window.geometry();
        }
        if let Some(popup) = self.hecate.popups.find_popup(parent) {
            return popup.geometry();
        }
        let layer_size = self.hecate.wm.outputs().find_map(|o| {
            let map = layer_map_for_output(o);
            let layer = map.layer_for_surface(parent, WindowSurfaceType::TOPLEVEL)?;
            map.layer_geometry(layer).map(|g| g.size)
        });
        layer_size.map(Rectangle::from_size).unwrap_or_default()
    }
}

impl State {
    /// Who gets the next key: nothing but the lock screen while the session is locked, and not
    /// the input method in a `no_input_method` layer. What is typed there is a password. smithay
    /// grants an input method its keyboard grab without asking hecate, so `handle_key` calls
    /// this before each key.
    pub(crate) fn check_keyboard_grab(&mut self) {
        if self.hecate.wm.is_locked() {
            self.pause_input_method();
            if self.hecate.seat.get_keyboard().unwrap().is_grabbed() {
                self.end_grabs(None);
            }
        } else if self.input_method_has_keys() && self.keyboard_on_no_input_method_layer() {
            self.pause_input_method();
        } else if self.hecate.paused_input_method.is_some() && !self.keyboard_on_no_input_method_layer() {
            self.resume_input_method();
        }
    }

    /// The input method's keyboard grab, if that is the one active.
    fn input_method_grab(&self) -> Option<InputMethodKeyboardGrab> {
        let keyboard = self.hecate.seat.get_keyboard()?;
        keyboard.with_grab(|_, g| g.downcast_ref::<InputMethodKeyboardGrab>().cloned())?
    }

    pub(super) fn input_method_has_keys(&self) -> bool {
        self.input_method_grab().is_some()
    }

    /// Take the keyboard grab off the input method until
    /// [`resume_input_method`](Self::resume_input_method).
    pub(super) fn pause_input_method(&mut self) {
        if let Some(grab) = self.input_method_grab() {
            self.hecate.paused_input_method = Some(grab);
            self.hecate.seat.get_keyboard().unwrap().unset_grab(self);
        }
    }

    /// An input method that still has its grab gets the keys again. Not over a menu's grab: then
    /// it stays paused until that ends.
    fn resume_input_method(&mut self) {
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        if !self.hecate.seat.input_method().keyboard_grabbed() {
            self.hecate.paused_input_method = None;
        } else if !keyboard.is_grabbed()
            && let Some(grab) = self.hecate.paused_input_method.take()
        {
            keyboard.set_grab(self, grab, SERIAL_COUNTER.next_serial());
        }
    }

    /// Put an input method's popup at the text cursor of the surface being typed into. Runs
    /// when the cursor moves and when the popup commits, which is when its size is known.
    pub(super) fn place_input_method_popup(&self, popup: &PopupSurface) {
        let Some(origin) = self.input_method_parent_origin(popup) else {
            return;
        };
        let cursor = popup.text_input_rectangle();
        let wm = &self.hecate.wm;
        let output = wm
            .output_at((origin + cursor.loc).to_f64())
            .or_else(|| wm.output_at(origin.to_f64()));
        let Some(output) = output else {
            return;
        };
        let mut area = Wm::output_geometry(output);
        area.loc -= origin;
        let size = bbox_from_surface_tree(popup.wl_surface(), (0, 0)).size;
        popup.set_location(place(cursor, size, area));
    }

    /// Where the parent surface's (0, 0), which the text cursor is relative to, is on the
    /// desktop.
    fn input_method_parent_origin(&self, popup: &PopupSurface) -> Option<Point<i32, Logical>> {
        let parent = &popup.get_parent()?.surface;
        let kind = PopupKind::from(popup.clone());
        let root = find_popup_root_surface(&kind).ok()?;
        let root_origin = if let Some(window) = self.hecate.window_for_surface(&root) {
            // Popups count from the geometry's corner.
            Wm::render_location(&window) + window.geometry().loc
        } else {
            self.hecate.wm.outputs().find_map(|o| {
                let map = layer_map_for_output(o);
                let layer = map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)?;
                Some(Wm::output_geometry(o).loc + map.layer_geometry(layer)?.loc)
            })?
        };
        Some(root_origin + get_popup_toplevel_coords(&kind) - self.parent_geometry(parent).loc)
    }
}

/// Where a popup of `size` goes for a text cursor at `cursor`: below it, above it where that
/// doesn't fit, and always inside `area` (the output), even over the text when it is too tall
/// for either side.
fn place(
    cursor: Rectangle<i32, Logical>,
    size: Size<i32, Logical>,
    area: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let (right, bottom) = (area.loc.x + area.size.w, area.loc.y + area.size.h);
    let below = cursor.loc.y + cursor.size.h;
    let above = cursor.loc.y - size.h;
    let y = if below + size.h <= bottom || above < area.loc.y {
        below
    } else {
        above
    };
    Point::from((
        cursor.loc.x.min(right - size.w).max(area.loc.x),
        y.min(bottom - size.h).max(area.loc.y),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_popup_too_tall_for_either_side_stays_on_the_output() {
        let area = Rectangle::from_size((400, 300).into());
        let cursor = Rectangle::new((390, 150).into(), (2, 16).into());
        assert_eq!(place(cursor, (60, 200).into(), area), (340, 100).into());
        assert_eq!(place(cursor, (500, 400).into(), area), (0, 0).into());
    }
}
