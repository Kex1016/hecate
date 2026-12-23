//! InputCapture: when the pointer crosses an enabled barrier, this desktop's keyboard and
//! pointer go to the app's EI receiver instead of the desktop, until the app releases them,
//! the release chord (Mod+Escape) is pressed, or the session locks.
//!
//! While a capture is active the pointer stays where it crossed; keys still go through the
//! keyboard's xkb state (so modifiers stay right and the chord can be seen) but reach no
//! client. Keys already down when it began keep going to the desktop until they are released;
//! keys and buttons the app got pressed are released for it when the capture ends.

use hecate_ipc::{RemoteEvent, RemoteKind};
use reis::eis;
use smithay::backend::input::{
    Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent, KeyState, KeyboardKeyEvent,
    PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
};
use smithay::utils::Point;

use super::Active;
use super::server::DevKind;
use crate::config::keys::{KeyCombo, Modifiers, Trigger};
use crate::state::State;

impl State {
    /// The chord that ends a capture and takes RemoteDesktop sessions back: the pointer-lock
    /// release keys, Mod+Escape when those are turned off (there must always be a way back).
    pub(crate) fn remote_release_combo(&self) -> Option<KeyCombo> {
        self.release_pointer_lock_combo()
            .or_else(|| "Mod+Escape".parse().ok())
    }

    /// Physical relative motion by `delta`: when it crosses an enabled barrier the capture
    /// starts and the motion goes no further. Not while locked, while the overview is open,
    /// while a pointer constraint holds the pointer, or while something is dragged.
    pub(crate) fn capture_check(&mut self, delta: Point<f64, smithay::utils::Logical>) -> bool {
        let remote = &self.hecate.remote;
        if remote.active.is_some()
            || !remote
                .sessions
                .iter()
                .any(|s| s.enabled && !s.barriers.is_empty() && !s.links.is_empty())
        {
            return false;
        }
        if self.hecate.wm.is_locked() || self.hecate.overview.open || self.pointer_constraint_active() {
            return false;
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        if pointer.is_grabbed() {
            return false;
        }
        let from = pointer.current_location();
        let to = from + delta;
        let hit = self.hecate.remote.sessions.iter().find_map(|s| {
            if !s.enabled || s.links.is_empty() || !matches!(s.kind, RemoteKind::Capture { .. }) {
                return None;
            }
            super::barrier::crossed(&s.barriers, (from.x, from.y), (to.x, to.y)).map(|(b, at)| (s.id, b, at))
        });
        let Some((session, barrier, at)) = hit else {
            return false;
        };
        self.capture_begin(session, barrier, at);
        true
    }

    fn capture_begin(&mut self, session: u64, barrier_id: u32, at: (f64, f64)) {
        // Modifiers held down for the user would never be let go: their keys go to the app now.
        self.a11y_let_go();
        let activation_id = self.hecate.remote.next_activation();
        let local_keys: Vec<u32> = self
            .hecate
            .seat
            .get_keyboard()
            .map(|kb| kb.pressed_keys().into_iter().map(|k| k.raw()).collect())
            .unwrap_or_default();
        // the pointer stays on this side of the edge it crossed
        let here = self.clamp_to_outputs(self.hecate.pointer_location, at.into());
        self.warp_pointer(here);
        self.hecate.remote.active = Some(Active {
            session,
            activation_id,
            at: (here.x, here.y),
            local_keys,
            local_buttons: Vec::new(),
            sent_keys: Vec::new(),
            sent_buttons: Vec::new(),
        });
        if let Some(s) = self.hecate.remote.session(session) {
            tracing::info!(
                "remote: session {session} ({}) captures the input at barrier {barrier_id} ({activation_id})",
                s.app
            );
            for l in &s.links {
                for d in &l.devices {
                    d.device.start_emulating(activation_id);
                }
                l.flush();
            }
        }
        self.remote_tell(
            session,
            RemoteEvent::Activated {
                activation_id,
                barrier_id,
                x: at.0,
                y: at.1,
            },
        );
    }

    /// End the capture. `tell`: the app hears `Deactivated` (not when it released it).
    pub(crate) fn capture_end(&mut self, tell: bool) {
        let Some(a) = self.hecate.remote.active.take() else {
            return;
        };
        let time = smithay::backend::input::InputTime::now().micros();
        if let Some(s) = self.hecate.remote.session(a.session) {
            tracing::info!(
                "remote: session {} ({}): capture {} ended",
                s.id,
                s.app,
                a.activation_id
            );
            for l in &s.links {
                if let Some(kb) = l.device(DevKind::Keyboard)
                    && let Some(k) = kb.interface::<eis::Keyboard>()
                    && !a.sent_keys.is_empty()
                {
                    for key in &a.sent_keys {
                        k.key(*key, eis::keyboard::KeyState::Released);
                    }
                    kb.frame(time);
                }
                if let Some(p) = l.device(DevKind::Pointer)
                    && let Some(b) = p.interface::<eis::Button>()
                    && !a.sent_buttons.is_empty()
                {
                    for button in &a.sent_buttons {
                        b.button(*button, eis::button::ButtonState::Released);
                    }
                    p.frame(time);
                }
                for d in &l.devices {
                    d.device.stop_emulating();
                }
                l.flush();
            }
        }
        if tell {
            let p = self.hecate.pointer_location;
            self.remote_tell(
                a.session,
                RemoteEvent::Deactivated {
                    activation_id: a.activation_id,
                    x: p.x,
                    y: p.y,
                },
            );
        }
        // what is under the pointer gets it back
        let p = self.hecate.pointer_location;
        self.warp_pointer(p);
    }

    /// While a capture is active: send `event` to the app instead. Returns whether it was
    /// taken (device hotplug and the releases of keys held from before are not).
    pub(crate) fn capture_input<I: InputBackend>(&mut self, event: &InputEvent<I>) -> bool {
        let Some(active) = self.hecate.remote.active.as_ref() else {
            return false;
        };
        let session = active.session;
        let time = match event {
            InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. } => return false,
            InputEvent::Keyboard { event } => Event::time(event).micros(),
            InputEvent::PointerMotion { event } => Event::time(event).micros(),
            InputEvent::PointerButton { event } => Event::time(event).micros(),
            InputEvent::PointerAxis { event } => Event::time(event).micros(),
            // touch, tablets, gestures and absolute motion go nowhere while the input is away
            _ => return true,
        };
        match event {
            InputEvent::Keyboard { event } => {
                let code = event.key_code();
                let raw = code.raw();
                let pressed = event.state() == KeyState::Pressed;
                if !pressed
                    && let Some(a) = self.hecate.remote.active.as_mut()
                    && let Some(i) = a.local_keys.iter().position(|k| *k == raw)
                {
                    a.local_keys.remove(i);
                    return false;
                }
                let combo = self.remote_release_combo();
                let mod_key = self.hecate.mod_key;
                let keyboard = self.hecate.seat.get_keyboard().unwrap();
                let (chord, mods_changed) =
                    keyboard.input_intercept(self, code, event.state(), |_, mods, handle| {
                        let sym = handle
                            .raw_latin_sym_or_raw_current_sym()
                            .unwrap_or_else(|| handle.modified_sym());
                        combo.as_ref().is_some_and(|c| {
                            c.trigger == Trigger::Keysym(sym)
                                && c.modifiers.resolve(mod_key) == Modifiers::from_xkb(mods)
                        })
                    });
                if pressed && chord {
                    // its release stays here
                    self.hecate.suppressed_keys.push(raw);
                    self.capture_end(true);
                    return true;
                }
                let serialized = keyboard.modifier_state().serialized;
                let key = raw.saturating_sub(8);
                if let Some(a) = self.hecate.remote.active.as_mut() {
                    if pressed {
                        if !a.sent_keys.contains(&key) {
                            a.sent_keys.push(key);
                        }
                    } else {
                        a.sent_keys.retain(|k| *k != key);
                    }
                }
                self.capture_send(session, DevKind::Keyboard, time, |dev, conn| {
                    if let Some(k) = dev.interface::<eis::Keyboard>() {
                        if mods_changed {
                            conn.with_next_serial(|s| {
                                k.modifiers(
                                    s,
                                    serialized.depressed,
                                    serialized.locked,
                                    serialized.latched,
                                    serialized.layout_effective,
                                )
                            });
                        }
                        let state = if pressed {
                            eis::keyboard::KeyState::Press
                        } else {
                            eis::keyboard::KeyState::Released
                        };
                        k.key(key, state);
                    }
                });
            }
            InputEvent::PointerMotion { event } => {
                let d = event.delta();
                self.capture_send(session, DevKind::Pointer, time, |dev, _| {
                    if let Some(p) = dev.interface::<eis::Pointer>() {
                        p.motion_relative(d.x as f32, d.y as f32);
                    }
                });
            }
            InputEvent::PointerButton { event } => {
                let button = event.button_code();
                let pressed = event.state() == ButtonState::Pressed;
                if let Some(a) = self.hecate.remote.active.as_mut() {
                    if pressed {
                        a.sent_buttons.push(button);
                    } else {
                        a.sent_buttons.retain(|b| *b != button);
                    }
                }
                self.capture_send(session, DevKind::Pointer, time, |dev, _| {
                    if let Some(b) = dev.interface::<eis::Button>() {
                        let state = if pressed {
                            eis::button::ButtonState::Press
                        } else {
                            eis::button::ButtonState::Released
                        };
                        b.button(button, state);
                    }
                });
            }
            InputEvent::PointerAxis { event } => {
                let source = event.source();
                let h = event.amount(Axis::Horizontal);
                let v = event.amount(Axis::Vertical);
                let h120 = event.amount_v120(Axis::Horizontal);
                let v120 = event.amount_v120(Axis::Vertical);
                self.capture_send(session, DevKind::Pointer, time, |dev, _| {
                    let Some(s) = dev.interface::<eis::Scroll>() else {
                        return;
                    };
                    if source == AxisSource::Wheel && (h120.is_some() || v120.is_some()) {
                        s.scroll_discrete(h120.unwrap_or(0.) as i32, v120.unwrap_or(0.) as i32);
                    } else {
                        let (x, y) = (h.unwrap_or(0.), v.unwrap_or(0.));
                        if x != 0. || y != 0. {
                            s.scroll(x as f32, y as f32);
                        }
                        if source == AxisSource::Finger && (h == Some(0.) || v == Some(0.)) {
                            s.scroll_stop((h == Some(0.)) as u32, (v == Some(0.)) as u32, 0);
                        }
                    }
                });
            }
            _ => {}
        }
        true
    }

    /// Send one event to the capturing session's devices of `kind`, framed.
    fn capture_send(
        &mut self,
        session: u64,
        kind: DevKind,
        time: u64,
        f: impl Fn(&reis::request::Device, &reis::request::Connection),
    ) {
        let Some(s) = self.hecate.remote.session(session) else {
            return;
        };
        for l in &s.links {
            let (Some(dev), Some(conn)) = (l.device(kind), &l.connection) else {
                continue;
            };
            f(dev, conn);
            dev.frame(time);
            l.flush();
        }
    }
}
