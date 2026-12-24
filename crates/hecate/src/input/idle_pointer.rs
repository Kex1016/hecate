//! Hiding the pointer: once it has not been used for a while (`cursor.hide_after_ms`) and while
//! typing (`cursor.hide_while_typing`). Any use of it shows it again.
//!
//! Gamepad mode hides it too, by its own rules (`ipc::activity`).

use std::time::{Duration, Instant};

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use crate::state::{Hecate, State};

#[derive(Debug, Default)]
pub struct IdlePointer {
    hidden: bool,
    used: Option<Instant>,
    /// A timer is running. It starts with the pointer's first use after it was hidden.
    timer: bool,
}

impl Hecate {
    /// Whether the pointer is left out of the picture, whatever the app under it wants.
    pub fn pointer_hidden(&self) -> bool {
        self.idle_pointer.hidden || self.ipc.as_ref().is_some_and(|s| s.activity.pointer_hidden())
    }

    fn hide_pointer_after(&self) -> Option<Duration> {
        let ms = self.config.cursor.hide_after_ms.filter(|ms| *ms > 0)?;
        Some(Duration::from_millis(ms as u64))
    }
}

impl State {
    /// The pointer was used.
    pub(crate) fn show_pointer(&mut self) {
        self.hecate.idle_pointer.used = Some(Instant::now());
        if std::mem::take(&mut self.hecate.idle_pointer.hidden) {
            self.hecate.queue_redraw_all();
        }
        self.hide_pointer_later();
    }

    /// Something was typed into an app.
    pub(crate) fn pointer_typed_over(&mut self) {
        if self.hecate.config.cursor.hide_while_typing {
            self.hide_idle_pointer();
        }
    }

    /// `cursor` in the config changed.
    pub(crate) fn pointer_hiding_changed(&mut self) {
        self.show_pointer();
    }

    fn hide_idle_pointer(&mut self) {
        // Not in the middle of a drag, however long it pauses.
        let pointer = self.hecate.seat.get_pointer().unwrap();
        if self.hecate.idle_pointer.hidden || pointer.is_grabbed() {
            return;
        }
        self.hecate.idle_pointer.hidden = true;
        self.hecate.queue_redraw_all();
    }

    fn hide_pointer_later(&mut self) {
        let Some(after) = self.hecate.hide_pointer_after() else {
            return;
        };
        if std::mem::replace(&mut self.hecate.idle_pointer.timer, true) {
            return;
        }
        let timer = Timer::from_duration(after);
        let res = self.hecate.event_loop.insert_source(timer, |_, _, state| {
            let idle = state.hecate.idle_pointer.used.map(|t| t.elapsed());
            match (state.hecate.hide_pointer_after(), idle) {
                // Used since: wait for the rest.
                (Some(after), Some(idle)) if idle < after => TimeoutAction::ToDuration(after - idle),
                (Some(after), _) => {
                    state.hide_idle_pointer();
                    if state.hecate.idle_pointer.hidden {
                        state.hecate.idle_pointer.timer = false;
                        return TimeoutAction::Drop;
                    }
                    TimeoutAction::ToDuration(after)
                }
                (None, _) => {
                    state.hecate.idle_pointer.timer = false;
                    TimeoutAction::Drop
                }
            }
        });
        if let Err(err) = res {
            self.hecate.idle_pointer.timer = false;
            tracing::warn!("error arming the pointer's timer: {err}");
        }
    }
}
