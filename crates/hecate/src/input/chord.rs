//! Reading one key combination for a keybind editor (`hecate msg chord`).
//!
//! While a request waits, no bind fires and no window hears the keys pressed, so any
//! combination can be read, also one that would switch workspaces or close the editor. That
//! hands key presses to a program, so it is kept narrow: it is one combination for one
//! connection to hecate's own socket, told to everyone on the event stream while it lasts, it
//! never starts or goes on under the lock or over another program's exclusive dialog (a
//! password prompt), and it ends by itself. VT switches keep working.

use std::time::Duration;

use hecate_ipc::{self as ipc, Event, Payload, Reply};
use smithay::input::keyboard::Keysym;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use crate::config::keys::{KeyCombo, Modifiers, Trigger};
use crate::state::State;

/// How long a request waits for its keys.
pub const WAIT: Duration = Duration::from_secs(20);

/// The request that is waiting.
#[derive(Debug)]
pub struct Waiting {
    /// The IPC connection to answer.
    pub conn: u64,
    /// Which request this is, for its timer.
    serial: u64,
    /// What had the keyboard when it started; anything else getting it ends the wait.
    focus: Option<WlSurface>,
    /// Modifiers held since before it started: they don't count until they are let go.
    before: Modifiers,
    /// Keys pressed since it started and still down.
    down: Vec<u32>,
    /// The last key pressed that isn't a modifier, with the modifiers held then.
    combo: Option<KeyCombo>,
}

impl Waiting {
    /// A key went down (`combo` is it with the modifiers held) or up. The combination once
    /// everything is up again.
    fn key(&mut self, code: u32, pressed: bool, combo: KeyCombo) -> Option<KeyCombo> {
        if pressed {
            self.down.push(code);
            let modifier = matches!(combo.trigger, Trigger::Keysym(s) if s.is_modifier_key());
            if !modifier {
                self.combo = Some(KeyCombo {
                    modifiers: combo.modifiers - self.before,
                    ..combo
                });
            }
            return None;
        }
        self.down.retain(|c| *c != code);
        if self.down.is_empty() {
            self.combo.take()
        } else {
            None
        }
    }
}

/// The same keys with the real modifier spelled `Mod`, as the binds are written.
fn as_bind(mut combo: KeyCombo, mod_key: Modifiers) -> KeyCombo {
    if combo.modifiers.contains(mod_key) {
        combo.modifiers = (combo.modifiers - mod_key) | Modifiers::MOD;
    }
    combo
}

/// Whether the program `asker` may read keys while a surface of `owner`'s has the keyboard
/// to itself: only its own.
fn may_read(owner: Option<i32>, asker: Option<i32>) -> bool {
    owner.is_some() && owner == asker
}

impl State {
    fn chord(&mut self) -> Option<&mut Waiting> {
        self.hecate.ipc.as_mut()?.chord.as_mut()
    }

    /// A `chord` request: `None` when it now waits, else why it can't.
    pub fn chord_start(&mut self, conn: u64) -> Option<Reply> {
        if self.hecate.wm.is_locked() {
            return Some(Reply::error("the session is locked"));
        }
        // one that lost the keyboard since its last key doesn't stand in the way
        self.chord_check();
        if self.chord().is_some() {
            return Some(Reply::error("another program is already waiting for keys"));
        }
        let keyboard = self.hecate.seat.get_keyboard()?;
        let focus = keyboard.current_focus();
        let asker = self.hecate.ipc.as_ref().and_then(|s| s.peer_pid(conn));
        if self.keyboard_on_exclusive_layer() {
            let owner = focus
                .as_ref()
                .and_then(|s| s.client())
                .and_then(|c| c.get_credentials(&self.hecate.display_handle).ok())
                .map(|c| c.pid);
            if !may_read(owner, asker) {
                return Some(Reply::error("a dialog of another program has the keyboard"));
            }
        }
        let before = Modifiers::from_xkb(&keyboard.modifier_state());
        let server = self.hecate.ipc.as_mut()?;
        server.chord_serial += 1;
        let serial = server.chord_serial;
        server.chord = Some(Waiting {
            conn,
            serial,
            focus,
            before,
            down: Vec::new(),
            combo: None,
        });
        let timer = self
            .hecate
            .event_loop
            .insert_source(Timer::from_duration(WAIT), move |_, _, state| {
                state.chord_timeout(serial);
                TimeoutAction::Drop
            });
        if let Err(e) = timer {
            tracing::warn!("chord: no timer: {e}");
            self.hecate.ipc.as_mut()?.chord = None;
            return Some(Reply::error("no timer"));
        }
        self.hecate.pending_mod_tap = None;
        self.ipc_broadcast_event(self.chord_event());
        None
    }

    /// Whether a request waits, and whose it is.
    pub fn chord_event(&self) -> Event {
        let server = self.hecate.ipc.as_ref();
        let waiting = server.and_then(|s| s.chord.as_ref());
        Event::ChordChanged {
            waiting: waiting.is_some(),
            pid: waiting.and_then(|w| server?.peer_pid(w.conn)),
        }
    }

    /// The time of request `serial` is up.
    pub(crate) fn chord_timeout(&mut self, serial: u64) {
        if self.chord().is_some_and(|w| w.serial == serial) {
            self.chord_end(ipc::Chord::TimedOut);
        }
    }

    /// End the wait if the session locked or something else has the keyboard now.
    pub fn chord_check(&mut self) {
        let locked = self.hecate.wm.is_locked();
        let focus = self.hecate.seat.get_keyboard().and_then(|k| k.current_focus());
        if self.chord().is_some_and(|w| locked || w.focus != focus) {
            self.chord_end(ipc::Chord::Interrupted);
        }
    }

    /// Whether this key press or release is the waiting request's. The release of a key that
    /// went down before it is still whoever got the press's.
    pub fn chord_takes(&mut self, code: u32, pressed: bool) -> bool {
        self.chord_check();
        let keyboard = self.hecate.seat.get_keyboard();
        let held = keyboard.map(|k| Modifiers::from_xkb(&k.modifier_state()));
        let Some(w) = self.chord() else {
            return false;
        };
        w.before &= held.unwrap_or_default();
        pressed || w.down.contains(&code)
    }

    /// A key [`State::chord_takes`] said yes to.
    pub fn chord_key(&mut self, code: u32, pressed: bool, combo: KeyCombo) {
        // Swallowed on its way up too, also when the wait ends before that.
        self.hecate.suppressed_keys.retain(|k| *k != code);
        if pressed {
            self.hecate.suppressed_keys.push(code);
        }
        self.hecate.pending_mod_tap = None;
        let mod_key = self.hecate.mod_key;
        let Some(combo) = self.chord().and_then(|w| w.key(code, pressed, combo)) else {
            return;
        };
        let cancel = combo.modifiers.is_empty() && combo.trigger == Trigger::Keysym(Keysym::Escape);
        self.chord_end(if cancel {
            ipc::Chord::Cancelled
        } else {
            ipc::Chord::Keys(as_bind(combo, mod_key).to_string())
        });
    }

    /// Connection `conn` closed.
    pub fn chord_connection_closed(&mut self, conn: u64) {
        if self.chord().is_some_and(|w| w.conn == conn) {
            self.chord_end(ipc::Chord::Cancelled);
        }
    }

    fn chord_end(&mut self, chord: ipc::Chord) {
        let Some(w) = self.hecate.ipc.as_mut().and_then(|s| s.chord.take()) else {
            return;
        };
        self.ipc_send_to(w.conn, &Reply::ok(Payload::Chord { chord }));
        self.ipc_broadcast_event(self.chord_event());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_program_whose_dialog_it_is_may_read_over_it() {
        assert!(may_read(Some(7), Some(7)));
        assert!(!may_read(Some(7), Some(8)));
        assert!(!may_read(None, None), "unknown is no");
    }

    #[test]
    fn the_real_modifier_is_spelled_mod() {
        let c: KeyCombo = "Super+Shift+q".parse().unwrap();
        assert_eq!(as_bind(c, Modifiers::SUPER).to_string(), "Mod+Shift+q");
        assert_eq!(as_bind(c, Modifiers::ALT).to_string(), "Super+Shift+q");
    }
}
