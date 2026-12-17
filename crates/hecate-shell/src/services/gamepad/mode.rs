//! The mode switch (plan part 3): one place decides between the desktop, gamepad mode and
//! "a game has the pad".
//!
//! | From | Event | To |
//! | --- | --- | --- |
//! | desktop | pad button or stick past the dead zone, owner is `Free` | pad |
//! | pad | pointer motion (hecate counts 8 px), touch, scroll | desktop |
//! | pad | key press while no shell text field has focus | desktop |
//! | pad | keyboard or pointer input within [`ECHO`] of pad input | pad |
//! | pad | key press into a focused shell text field | pad |
//! | pad or desktop | owner becomes `Game` or `Fullscreen` | game |
//! | game | owner becomes `Free` | desktop (the next pad press enters pad mode) |
//! | pad | the shell blocks the pad (session lock, polkit dialog) | desktop |
//!
//! While the pad is blocked a pad press never enters gamepad mode (N18 #2): the lock screen
//! and the polkit dialog are driven by the keyboard, and a pad must not reach the controller
//! home, the launcher or the session menu behind them.
//!
//! Keyboard and pointer input right after pad input is the pad's own echo, not someone at the
//! keyboard: Steam Input's desktop configuration, which Steam applies whenever its own window
//! or a Steam game isn't focused, turns the pad into a uinput keyboard and mouse (A is Enter,
//! the D-pad the arrow keys, a stick the pointer). Counting that as keyboard use left gamepad
//! mode on the very press that entered it, so with Steam running the shell never stayed in
//! gamepad mode once a workspace switch had left Steam's window.
//!
//! Pure: the service feeds it and acts on what it returns.

use std::time::{Duration, Instant};

use super::owner::Owner;

/// How long after pad input keyboard and pointer input counts as its echo.
pub const ECHO: Duration = Duration::from_millis(300);

/// Where the shell is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Mouse and keyboard; pad presses enter gamepad mode.
    #[default]
    Desktop,
    /// Gamepad mode: the shell is driven by the pad, in its pad layouts.
    Pad,
    /// A game is using the pad (or is focused): no gamepad mode, shell actions only.
    Game,
}

/// What hecate's `input-activity` event says was used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Keyboard,
    Pointer,
    Touch,
}

/// The state machine.
#[derive(Debug, Clone, Default)]
pub struct Switch {
    mode: Mode,
    /// A shell text field has keyboard focus (panels report it).
    text_field: bool,
    /// The session is locked (or locking) or a polkit dialog is up: no gamepad mode.
    blocked: bool,
    /// When the pad was last used (a button, or a stick past the dead zone).
    last_pad: Option<Instant>,
}

impl Switch {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn text_field(&self) -> bool {
        self.text_field
    }

    pub fn set_text_field(&mut self, on: bool) {
        self.text_field = on;
    }

    pub fn blocked(&self) -> bool {
        self.blocked
    }

    /// The shell blocked (or unblocked) the pad. Blocking leaves gamepad mode.
    pub fn set_blocked(&mut self, on: bool) -> Option<Mode> {
        self.blocked = on;
        if on { self.leave_pad() } else { None }
    }

    /// The owner check answered. Returns the new mode if it changed.
    pub fn owner(&mut self, owner: &Owner) -> Option<Mode> {
        let next = match (self.mode, owner.is_free()) {
            (_, false) => Mode::Game,
            (Mode::Game, true) => Mode::Desktop,
            (m, true) => m,
        };
        self.set(next)
    }

    /// A pad button went down or a stick left the dead zone. `owner` is the answer of a check
    /// made just now, so a game that opened the pad since the last periodic check still wins.
    pub fn pad_input(&mut self, owner: &Owner) -> Option<Mode> {
        if !owner.is_free() {
            return self.set(Mode::Game);
        }
        if self.blocked {
            return None;
        }
        match self.mode {
            Mode::Desktop | Mode::Game => self.set(Mode::Pad),
            Mode::Pad => None,
        }
    }

    /// The pad was used at `now`: keyboard and pointer input until [`ECHO`] later is its echo.
    pub fn pad_seen(&mut self, now: Instant) {
        self.last_pad = Some(now);
    }

    /// Whether keyboard or pointer input at `now` is the echo of pad input.
    pub fn echo(&self, now: Instant) -> bool {
        self.last_pad
            .is_some_and(|t| now.saturating_duration_since(t) < ECHO)
    }

    /// hecate saw keyboard, pointer or touch input at `now`.
    pub fn activity(&mut self, activity: Activity, now: Instant) -> Option<Mode> {
        if self.mode != Mode::Pad {
            return None;
        }
        match activity {
            Activity::Keyboard if self.text_field => None,
            Activity::Keyboard | Activity::Pointer if self.echo(now) => None,
            _ => self.set(Mode::Desktop),
        }
    }

    /// Gamepad mode switched off in the config (or the last pad went away while in it).
    pub fn leave_pad(&mut self) -> Option<Mode> {
        if self.mode == Mode::Pad {
            self.set(Mode::Desktop)
        } else {
            None
        }
    }

    fn set(&mut self, mode: Mode) -> Option<Mode> {
        if self.mode == mode {
            None
        } else {
            self.mode = mode;
            Some(mode)
        }
    }
}
