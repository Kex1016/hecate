//! Touchpad gestures: the swipes and pinches in `gesture_binds` run their action, horizontal
//! swipes with the configured finger count switch workspaces, and every other gesture goes to
//! the client under the pointer (pointer-gestures).
//!
//! Which of the two gets a gesture is settled when it begins, by its number of fingers: a client
//! never sees half of one. Under the lock none is the compositor's.

use smithay::backend::input::{
    Event, GestureBeginEvent, GestureEndEvent, GesturePinchUpdateEvent as _, GestureSwipeUpdateEvent as _,
    InputBackend, InputTime,
};
use smithay::input::pointer::{
    GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
    GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent,
};
use smithay::utils::{Logical, Point, SERIAL_COUNTER};

use crate::config::action::{Action, Direction, WorkspaceRef};
use crate::config::gesture::{Gesture, Pinch};
use crate::config::load::resolved_gesture_binds;
use crate::state::State;

/// How far the fingers of a pinch come together or apart before its action runs, as a share of
/// how far apart they began.
const PINCH_IN: f64 = 0.75;
const PINCH_OUT: f64 = 1.35;

/// The gesture the compositor took for itself.
#[derive(Debug, Default)]
pub struct GestureState {
    swipe: Option<Swipe>,
    /// What a pinch still does; empty once it did it.
    pinch: Option<Vec<(Pinch, Action)>>,
}

/// A swipe, how far it has gone and what it still does.
#[derive(Debug, Default)]
struct Swipe {
    total: Point<f64, Logical>,
    binds: Vec<(Direction, Action)>,
    /// Going sideways switches workspaces when it ends.
    workspaces: bool,
}

impl crate::state::Hecate {
    /// No gesture is being taken by the compositor.
    #[cfg(test)]
    pub fn gestures_idle(&self) -> bool {
        self.gestures.swipe.is_none() && self.gestures.pinch.is_none()
    }
}

/// The direction a swipe mostly went.
fn direction(total: Point<f64, Logical>) -> Direction {
    match total.x.abs() > total.y.abs() {
        true if total.x < 0. => Direction::Left,
        true => Direction::Right,
        false if total.y < 0. => Direction::Up,
        false => Direction::Down,
    }
}

impl State {
    pub(super) fn on_swipe_begin<I: InputBackend>(&mut self, event: I::GestureSwipeBeginEvent) {
        self.swipe_begin(event.fingers(), event.time());
    }

    pub(super) fn on_swipe_update<I: InputBackend>(&mut self, event: I::GestureSwipeUpdateEvent) {
        self.swipe_update(event.delta(), event.time());
    }

    pub(super) fn on_swipe_end<I: InputBackend>(&mut self, event: I::GestureSwipeEndEvent) {
        self.swipe_end(event.cancelled(), event.time());
    }

    pub(super) fn on_pinch_begin<I: InputBackend>(&mut self, event: I::GesturePinchBeginEvent) {
        self.pinch_begin(event.fingers(), event.time());
    }

    pub(super) fn on_pinch_update<I: InputBackend>(&mut self, event: I::GesturePinchUpdateEvent) {
        self.pinch_update(event.delta(), event.scale(), event.rotation(), event.time());
    }

    pub(super) fn on_pinch_end<I: InputBackend>(&mut self, event: I::GesturePinchEndEvent) {
        self.pinch_end(event.cancelled(), event.time());
    }

    pub(super) fn on_hold_begin<I: InputBackend>(&mut self, event: I::GestureHoldBeginEvent) {
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.gesture_hold_begin(
            self,
            &GestureHoldBeginEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time: event.time(),
                fingers: event.fingers(),
            },
        );
    }

    pub(super) fn on_hold_end<I: InputBackend>(&mut self, event: I::GestureHoldEndEvent) {
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.gesture_hold_end(
            self,
            &GestureHoldEndEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time: event.time(),
                cancelled: event.cancelled(),
            },
        );
    }

    /// A gesture begins: whether hecate may take it. Not while the session is locked, and with
    /// keybinds off the app gets them all, like the keys. What an earlier gesture left behind goes:
    /// its end never comes when the touchpad goes away.
    fn takes_gestures(&mut self) -> bool {
        self.hecate.gestures = GestureState::default();
        !self.hecate.wm.is_locked() && self.hecate.keybinds_enabled
    }

    pub fn swipe_begin(&mut self, fingers: u32, time: InputTime) {
        if self.takes_gestures() {
            let ours = self.hecate.config.gestures.workspace_swipe_fingers;
            let swipe = Swipe {
                total: Point::default(),
                binds: resolved_gesture_binds(&self.hecate.config)
                    .into_iter()
                    .filter_map(|(g, action)| match g {
                        Gesture::Swipe(n, way) if n == fingers => Some((way, action)),
                        _ => None,
                    })
                    .collect(),
                workspaces: ours != 0 && fingers == ours,
            };
            if swipe.workspaces || !swipe.binds.is_empty() {
                self.hecate.gestures.swipe = Some(swipe);
                return;
            }
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.gesture_swipe_begin(
            self,
            &GestureSwipeBeginEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time,
                fingers,
            },
        );
    }

    pub fn swipe_update(&mut self, delta: Point<f64, Logical>, time: InputTime) {
        let far = self.hecate.config.gestures.swipe_distance.max(1.);
        if let Some(swipe) = &mut self.hecate.gestures.swipe {
            swipe.total += delta;
            if swipe.total.x.abs().max(swipe.total.y.abs()) < far {
                return;
            }
            let way = direction(swipe.total);
            if let Some(i) = swipe.binds.iter().position(|(w, _)| *w == way) {
                // Once a gesture, whatever the fingers do next.
                let (_, action) = swipe.binds.swap_remove(i);
                swipe.binds.clear();
                swipe.workspaces = false;
                self.gesture_action(action);
            }
            return;
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.gesture_swipe_update(self, &GestureSwipeUpdateEvent { time, delta });
    }

    pub fn swipe_end(&mut self, cancelled: bool, time: InputTime) {
        if let Some(Swipe {
            total, workspaces, ..
        }) = self.hecate.gestures.swipe.take()
        {
            let g = &self.hecate.config.gestures;
            // Mostly horizontal and far enough.
            if workspaces
                && !cancelled
                && total.x.abs() >= g.workspace_swipe_distance
                && total.x.abs() > total.y.abs()
            {
                // Fingers moving left bring in the workspace on the right, like a touch screen.
                let next = (total.x < 0.) != g.workspace_swipe_invert;
                let target = WorkspaceRef::Named(if next { "next" } else { "prev" }.into());
                self.gesture_action(Action::Workspace(target));
            }
            return;
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.gesture_swipe_end(
            self,
            &GestureSwipeEndEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time,
                cancelled,
            },
        );
    }

    pub fn pinch_begin(&mut self, fingers: u32, time: InputTime) {
        if self.takes_gestures() {
            let binds: Vec<_> = resolved_gesture_binds(&self.hecate.config)
                .into_iter()
                .filter_map(|(g, action)| match g {
                    Gesture::Pinch(n, way) if n == fingers => Some((way, action)),
                    _ => None,
                })
                .collect();
            if !binds.is_empty() {
                self.hecate.gestures.pinch = Some(binds);
                return;
            }
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.gesture_pinch_begin(
            self,
            &GesturePinchBeginEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time,
                fingers,
            },
        );
    }

    /// `scale`: how far apart the fingers are, against how they began.
    pub fn pinch_update(&mut self, delta: Point<f64, Logical>, scale: f64, rotation: f64, time: InputTime) {
        if let Some(binds) = &mut self.hecate.gestures.pinch {
            let way = match scale {
                s if s <= PINCH_IN => Pinch::In,
                s if s >= PINCH_OUT => Pinch::Out,
                _ => return,
            };
            if let Some(i) = binds.iter().position(|(w, _)| *w == way) {
                let (_, action) = binds.swap_remove(i);
                binds.clear();
                self.gesture_action(action);
            }
            return;
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.gesture_pinch_update(
            self,
            &GesturePinchUpdateEvent {
                time,
                delta,
                scale,
                rotation,
            },
        );
    }

    pub fn pinch_end(&mut self, cancelled: bool, time: InputTime) {
        if self.hecate.gestures.pinch.take().is_some() {
            return;
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.gesture_pinch_end(
            self,
            &GesturePinchEndEvent {
                serial: SERIAL_COUNTER.next_serial(),
                time,
                cancelled,
            },
        );
    }

    /// The lock may have come on since the gesture began.
    fn gesture_action(&mut self, action: Action) {
        if !self.hecate.wm.is_locked() {
            self.do_action(action, None);
        }
    }
}
