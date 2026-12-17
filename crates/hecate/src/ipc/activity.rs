//! Input activity for the shell's gamepad mode, and hiding the pointer while it is on.
//!
//! The shell can't see input that goes to other clients, so hecate tells it, on connections
//! that asked with `input_activity_stream`, that a keyboard, pointer or touch device was used.
//! The event names the kind of device only: never a key code, symbol, position or target, and
//! key releases don't count, so it says no more than "someone touched the keyboard" at most
//! ten times a second per kind.
//!
//! `hide_pointer` hides the pointer until it moves at least [`MOTION_PX`], clicks, scrolls,
//! or a touch lands. Motion under that is the desk being bumped, which also doesn't count as
//! pointer activity, matching the shell's rule for leaving gamepad mode.

use std::time::{Duration, Instant};

use hecate_ipc::{Event, InputSource};
use smithay::backend::input::{InputBackend, InputEvent, KeyState, KeyboardKeyEvent, PointerMotionEvent};
use smithay::utils::{Logical, Point};

use crate::state::State;

/// At most one event per source in this window.
pub const THROTTLE: Duration = Duration::from_millis(100);
/// Pointer motion, in logical pixels, that counts as using the mouse.
pub const MOTION_PX: f64 = 8.0;

/// What an input event amounts to, without any of its content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seen {
    KeyPress,
    /// Relative motion, by this distance.
    Motion(f64),
    /// Absolute motion (tablet, VM tablet, winit): the distance is how far the pointer moved.
    AbsoluteMotion,
    /// Button, scroll, gesture or tablet tip/button.
    PointerAction,
    Touch,
}

impl Seen {
    pub fn of<I: InputBackend>(event: &InputEvent<I>) -> Option<Seen> {
        Some(match event {
            InputEvent::Keyboard { event } => {
                if event.state() != KeyState::Pressed {
                    return None;
                }
                Seen::KeyPress
            }
            InputEvent::PointerMotion { event } => {
                let d = event.delta();
                Seen::Motion(d.x.hypot(d.y))
            }
            InputEvent::PointerMotionAbsolute { .. }
            | InputEvent::TabletToolAxis { .. }
            | InputEvent::TabletToolProximity { .. } => Seen::AbsoluteMotion,
            InputEvent::PointerButton { .. }
            | InputEvent::PointerAxis { .. }
            | InputEvent::GestureSwipeBegin { .. }
            | InputEvent::GesturePinchBegin { .. }
            | InputEvent::GestureHoldBegin { .. }
            | InputEvent::TabletToolTip { .. }
            | InputEvent::TabletToolButton { .. } => Seen::PointerAction,
            InputEvent::TouchDown { .. } | InputEvent::TouchMotion { .. } => Seen::Touch,
            _ => return None,
        })
    }
}

/// Throttle and pointer-hiding state. Lives in the IPC server.
#[derive(Debug, Default)]
pub struct Activity {
    last: [Option<Instant>; 3],
    /// Pointer motion since the last pointer event (or since `hide_pointer`).
    motion: f64,
    pointer_hidden: bool,
}

/// What [`Activity::note`] decided.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub send: Option<InputSource>,
    pub reveal: bool,
}

fn slot(source: InputSource) -> usize {
    match source {
        InputSource::Keyboard => 0,
        InputSource::Pointer => 1,
        InputSource::Touch => 2,
    }
}

impl Activity {
    pub fn pointer_hidden(&self) -> bool {
        self.pointer_hidden
    }

    /// Hide the pointer and start counting afresh, so the first input after entering
    /// gamepad mode is never swallowed by the throttle.
    pub fn hide_pointer(&mut self) {
        self.pointer_hidden = true;
        self.last = [None; 3];
        self.motion = 0.0;
    }

    /// Decide what to do about one input. `moved` is how far the pointer moved for
    /// absolute motion.
    pub fn note(&mut self, seen: Seen, moved: f64, now: Instant) -> Outcome {
        let source = match seen {
            Seen::KeyPress => InputSource::Keyboard,
            Seen::Motion(_) | Seen::AbsoluteMotion => {
                self.motion += if let Seen::Motion(d) = seen { d } else { moved };
                if self.motion < MOTION_PX {
                    return Outcome::default();
                }
                InputSource::Pointer
            }
            Seen::PointerAction => InputSource::Pointer,
            Seen::Touch => InputSource::Touch,
        };
        let reveal = self.pointer_hidden && source != InputSource::Keyboard;
        if reveal {
            self.pointer_hidden = false;
        }
        if source == InputSource::Pointer {
            self.motion = 0.0;
        }
        let last = &mut self.last[slot(source)];
        let send = match last {
            Some(t) if now.duration_since(*t) < THROTTLE => None,
            _ => {
                *last = Some(now);
                Some(source)
            }
        };
        Outcome { send, reveal }
    }
}

impl State {
    /// Called for every input event after it was handled. `before` is where the pointer
    /// was before it.
    pub fn note_input_activity(&mut self, seen: Seen, before: Point<f64, Logical>) {
        if self.activity_is_private(seen) {
            return;
        }
        let after = self.hecate.pointer_location;
        let Some(server) = self.hecate.ipc.as_mut() else {
            return;
        };
        let listening = server.has_activity_streams();
        if !listening && !server.activity.pointer_hidden() {
            return;
        }
        let moved = (after.x - before.x).hypot(after.y - before.y);
        let outcome = server.activity.note(seen, moved, Instant::now());
        if outcome.reveal {
            self.hecate.queue_redraw_all();
        }
        if let Some(source) = outcome.send
            && listening
        {
            self.ipc_broadcast_activity(Event::InputActivity { source });
        }
    }

    /// A key press on the lock screen or into an exclusive-keyboard layer surface (the polkit
    /// dialog): never reported, the same rule as `key_stream`, since its timing alone would
    /// give away a password's length and rhythm. The shell's own exclusive panels see their
    /// keys directly.
    pub fn activity_is_private(&self, seen: Seen) -> bool {
        seen == Seen::KeyPress && (self.hecate.wm.is_locked() || self.keyboard_on_exclusive_layer())
    }

    /// The `notify_activity` action: input hecate doesn't see (a pad) counts as activity.
    /// Resets ext-idle-notify's timers, so the shell's idle service starts over (lock, screen
    /// off, suspend), and turns outputs that `power_off_outputs` turned off back on, as any
    /// input does. While locked it wakes the screens and does nothing else.
    ///
    /// Except while a virtual output added with every monitor off is streaming (remote play):
    /// the shell can't always tell the stream's own pad (Sunshine's uinput one, or Steam's
    /// copy of it) from one at the desk, and a wake would light the monitors and end the
    /// stream (`on_user_input` removes those outputs). A key or a click at the desk still does.
    pub fn notify_activity(&mut self) {
        self.hecate.idle_notifier_state.notify_activity(&self.hecate.seat);
        if self.hecate.virtual_outputs.iter().any(|v| v.added_dark) {
            return;
        }
        if self.hecate.wake_outputs_on_input {
            self.on_user_input(crate::input::InputOrigin::Physical);
            self.hecate.queue_redraw_all();
        }
    }

    /// `hide_pointer` from IPC.
    pub fn hide_pointer(&mut self) {
        if let Some(server) = self.hecate.ipc.as_mut() {
            server.activity.hide_pointer();
        }
        self.hecate.queue_redraw_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn throttles_per_source() {
        let mut a = Activity::default();
        let t = t0();
        assert_eq!(a.note(Seen::KeyPress, 0.0, t).send, Some(InputSource::Keyboard));
        assert_eq!(
            a.note(Seen::KeyPress, 0.0, t + Duration::from_millis(50)).send,
            None
        );
        // Another source isn't held back by the keyboard.
        assert_eq!(
            a.note(Seen::PointerAction, 0.0, t + Duration::from_millis(60))
                .send,
            Some(InputSource::Pointer)
        );
        assert_eq!(
            a.note(Seen::Touch, 0.0, t + Duration::from_millis(70)).send,
            Some(InputSource::Touch)
        );
        assert_eq!(
            a.note(Seen::KeyPress, 0.0, t + Duration::from_millis(100)).send,
            Some(InputSource::Keyboard)
        );
    }

    #[test]
    fn small_motion_is_not_activity() {
        let mut a = Activity::default();
        let t = t0();
        a.hide_pointer();
        for i in 0..3 {
            let o = a.note(Seen::Motion(2.5), 0.0, t + Duration::from_millis(i));
            assert_eq!(o, Outcome::default(), "7.5 px so far");
        }
        assert!(a.pointer_hidden());
        let o = a.note(Seen::Motion(1.0), 0.0, t + Duration::from_millis(5));
        assert_eq!(
            o,
            Outcome {
                send: Some(InputSource::Pointer),
                reveal: true
            }
        );
        assert!(!a.pointer_hidden());
        // Counting starts again after an event.
        assert_eq!(
            a.note(Seen::Motion(4.0), 0.0, t + Duration::from_millis(200))
                .send,
            None
        );
        // Absolute motion uses how far the pointer actually went.
        assert_eq!(
            a.note(Seen::AbsoluteMotion, 5.0, t + Duration::from_millis(300))
                .send,
            Some(InputSource::Pointer)
        );
    }

    #[test]
    fn keys_dont_reveal_the_pointer() {
        let mut a = Activity::default();
        a.hide_pointer();
        let o = a.note(Seen::KeyPress, 0.0, t0());
        assert_eq!(o.send, Some(InputSource::Keyboard));
        assert!(!o.reveal);
        assert!(a.pointer_hidden());
        assert!(a.note(Seen::PointerAction, 0.0, t0()).reveal);
    }

    #[test]
    fn hide_pointer_resets_the_throttle() {
        let mut a = Activity::default();
        let t = t0();
        assert!(a.note(Seen::KeyPress, 0.0, t).send.is_some());
        a.hide_pointer();
        assert!(
            a.note(Seen::KeyPress, 0.0, t + Duration::from_millis(10))
                .send
                .is_some()
        );
    }

    #[test]
    fn events_carry_no_key_data() {
        let e = Event::InputActivity {
            source: InputSource::Keyboard,
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v, serde_json::json!({"InputActivity": {"source": "keyboard"}}));
    }
}
