//! When `locked` is sent. A lock client takes it as "the desktop is hidden": the shell lets go
//! of its sleep delay on it, and a computer that suspends with the desktop still on a screen
//! shows it at resume. So it waits until every lit screen has a frame drawn after the lock.
//! Input is locked from the start (`Wm::lock`); only the word to the client waits.

use std::time::Duration;

use smithay::output::Output;
use smithay::reexports::calloop::RegistrationToken;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::wayland::session_lock::SessionLocker;

use crate::state::Hecate;

/// A screen that shows nothing new for this long is stuck: a lock screen kept waiting for it
/// would never come up, which is worse.
const DEADLINE: Duration = Duration::from_secs(1);

pub struct PendingLock {
    locker: SessionLocker,
    screens: Vec<Screen>,
    deadline: Option<RegistrationToken>,
}

struct Screen {
    output: Output,
    /// A frame drawn after the lock is on its way to it.
    drawn: bool,
}

impl Hecate {
    /// The session was just locked for `locker`: tell it once the desktop is off every screen.
    pub fn confirm_lock_when_hidden(&mut self, locker: SessionLocker) {
        self.drop_pending_lock();
        let deadline = self
            .event_loop
            .insert_source(Timer::from_duration(DEADLINE), |_, _, state| {
                if let Some(p) = &mut state.hecate.pending_lock {
                    for s in &p.screens {
                        tracing::warn!("{} still shows no locked frame", s.output.name());
                    }
                    p.deadline = None;
                    p.screens.clear();
                    state.hecate.confirm_lock();
                }
                TimeoutAction::Drop
            })
            .inspect_err(|err| tracing::warn!("no timer for the lock's deadline: {err}"))
            .ok();
        let screens = self
            .output_state
            .keys()
            // Without the timer nothing would end the wait for a stuck screen.
            .filter(|_| deadline.is_some())
            .map(|output| Screen {
                output: output.clone(),
                drawn: false,
            })
            .collect();
        self.pending_lock = Some(PendingLock {
            locker,
            screens,
            deadline,
        });
        self.queue_redraw_all();
        self.confirm_lock();
    }

    /// `output` was redrawn. `on_its_way`: the frame reaches the screen at its next vblank;
    /// otherwise there is none to wait for (nothing changed, or the output has no vblank).
    /// Not called for a frame that failed: the desktop may still be up.
    pub(crate) fn lock_frame_drawn(&mut self, output: &Output, on_its_way: bool) {
        let Some(p) = &mut self.pending_lock else {
            return;
        };
        if on_its_way {
            if let Some(s) = p.screens.iter_mut().find(|s| s.output == *output) {
                s.drawn = true;
            }
        } else {
            p.screens.retain(|s| s.output != *output);
            self.confirm_lock();
        }
    }

    /// The last frame submitted for `output` is on the screen.
    pub(crate) fn lock_frame_presented(&mut self, output: &Output) {
        if let Some(p) = &mut self.pending_lock {
            p.screens.retain(|s| s.output != *output || !s.drawn);
            self.confirm_lock();
        }
    }

    /// Confirm the pending lock if no lit screen can still show the desktop.
    pub(crate) fn confirm_lock(&mut self) {
        let Some(p) = &mut self.pending_lock else {
            return;
        };
        let lit = |o: &Output| self.output_state.get(o).is_some_and(|s| !s.powered_off);
        p.screens.retain(|s| lit(&s.output));
        if p.screens.is_empty()
            && let Some(locker) = self.drop_pending_lock()
        {
            locker.lock();
        }
    }

    /// The session is locked and the desktop is off every screen: what `locked` told the client.
    pub(crate) fn lock_confirmed(&self) -> bool {
        self.wm.is_locked() && self.pending_lock.is_none()
    }

    fn drop_pending_lock(&mut self) -> Option<SessionLocker> {
        let p = self.pending_lock.take()?;
        if let Some(token) = p.deadline {
            self.event_loop.remove(token);
        }
        Some(p.locker)
    }
}
