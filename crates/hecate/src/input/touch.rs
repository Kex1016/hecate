//! Touchscreens: touch points go to the surface under them, and a touch focuses its window.

use smithay::backend::input::{AbsolutePositionEvent, Device, Event, InputBackend, InputTime, TouchEvent};
use smithay::input::touch::{DownEvent, MotionEvent, UpEvent};
use smithay::utils::{Logical, Point, SERIAL_COUNTER};

pub use smithay::backend::input::TouchSlot;

use crate::state::State;
use crate::wm::Wm;

impl State {
    fn touch_position<I: InputBackend, E: AbsolutePositionEvent<I>>(
        &self,
        event: &E,
    ) -> Option<Point<f64, Logical>> {
        let kind = crate::config::DeviceKind {
            touch: true,
            ..Default::default()
        };
        let output = self.absolute_output(&event.device().name(), kind)?;
        let geo = Wm::output_geometry(&output);
        // A finger points at what is seen there, zoomed or not.
        let at = self.seen_to_desktop(&output, event.position_transformed(geo.size));
        Some(at + geo.loc.to_f64())
    }

    pub(super) fn on_touch_down<I: InputBackend>(&mut self, event: I::TouchDownEvent) {
        if let Some(pos) = self.touch_position::<I, _>(&event) {
            self.touch_down(event.slot(), pos, event.time());
        }
    }

    pub(super) fn on_touch_motion<I: InputBackend>(&mut self, event: I::TouchMotionEvent) {
        if let Some(pos) = self.touch_position::<I, _>(&event) {
            self.touch_motion(event.slot(), pos, event.time());
        }
    }

    pub(super) fn on_touch_up<I: InputBackend>(&mut self, event: I::TouchUpEvent) {
        self.touch_up(event.slot(), event.time());
    }

    pub fn touch_down(&mut self, slot: TouchSlot, pos: Point<f64, Logical>, time: InputTime) {
        let Some(touch) = self.hecate.seat.get_touch() else {
            return;
        };
        // The overview takes touches: a tap is a left click on release.
        if self.hecate.overview.open {
            let o = &mut self.hecate.overview;
            if !o.touches.contains(&slot) {
                o.touches.push(slot);
            }
            if o.touch.is_none_or(|t| t.slot == slot) {
                o.touch = Some(crate::overview::Tap {
                    slot,
                    start: pos,
                    moved: false,
                });
            }
            return;
        }
        if self.snap_touch_down(slot, pos) || self.window_menu_touch_down(slot, pos) {
            return;
        }
        // A slot the overview never saw lifted (its device went away) is a new touch now.
        self.hecate.overview.touches.retain(|s| *s != slot);
        let under = self.contents_under(pos);
        self.popup_grab_on_touch(under.surface.as_ref().map(|(s, _)| s));
        let root = under.surface.as_ref().map(|(s, _)| crate::utils::root_surface(s));
        self.focus_grab_on_press(root.as_ref());
        if !touch.is_grabbed() && !self.hecate.wm.is_locked() {
            if let Some(w) = &under.window {
                if self.focused_window().as_ref() != Some(w) {
                    self.focus_window(w);
                }
            } else if let Some((surface, _)) = &under.surface {
                self.focus_layer_if_wanted(surface);
            }
        }
        self.hecate.touch_points.retain(|(s, _)| *s != slot);
        self.hecate.touch_points.push((slot, pos));
        let serial = SERIAL_COUNTER.next_serial();
        self.note_press(under.surface.as_ref().map(|(s, _)| s), serial);
        touch.down(
            self,
            under.surface,
            &DownEvent {
                slot,
                location: pos,
                serial,
                time,
            },
        );
    }

    pub fn touch_motion(&mut self, slot: TouchSlot, pos: Point<f64, Logical>, time: InputTime) {
        let Some(touch) = self.hecate.seat.get_touch() else {
            return;
        };
        // The overview's own touch points; one that was down before it opened stays with
        // its client, which still has to see it lifted.
        if self.hecate.overview.touches.contains(&slot) {
            if let Some(tap) = self.hecate.overview.touch.as_mut()
                && tap.slot == slot
            {
                let moved = pos - tap.start;
                tap.moved |= moved.x.hypot(moved.y) > crate::overview::strip::DRAG_THRESHOLD;
            }
            return;
        }
        if self.snap_touch_motion(slot, pos) || self.window_menu_touch_motion(slot, pos) {
            return;
        }
        if let Some(p) = self.hecate.touch_points.iter_mut().find(|(s, _)| *s == slot) {
            p.1 = pos;
        }
        let under = self.contents_under(pos);
        touch.motion(
            self,
            under.surface,
            &MotionEvent {
                slot,
                location: pos,
                time,
            },
        );
    }

    pub fn touch_up(&mut self, slot: TouchSlot, time: InputTime) {
        let Some(touch) = self.hecate.seat.get_touch() else {
            return;
        };
        if let Some(i) = self.hecate.overview.touches.iter().position(|s| *s == slot) {
            self.hecate.overview.touches.remove(i);
            if let Some(tap) = self.hecate.overview.touch.filter(|t| t.slot == slot) {
                self.hecate.overview.touch = None;
                if self.hecate.overview.open && !tap.moved {
                    self.overview_click(tap.start, crate::config::keys::BTN_LEFT);
                }
            }
            return;
        }
        if self.snap_touch_up(slot) || self.window_menu_touch_up(slot) {
            return;
        }
        self.hecate.touch_points.retain(|(s, _)| *s != slot);
        touch.up(
            self,
            &UpEvent {
                slot,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
    }

    pub fn touch_frame(&mut self) {
        if let Some(touch) = self.hecate.seat.get_touch() {
            touch.frame(self);
        }
    }

    pub fn touch_cancel(&mut self) {
        self.hecate.overview.touches.clear();
        self.hecate.overview.touch = None;
        self.snap_touch_cancel();
        self.window_menu_touch_cancel();
        self.hecate.touch_points.clear();
        if let Some(touch) = self.hecate.seat.get_touch() {
            touch.cancel(self);
        }
    }
}
