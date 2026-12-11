//! The mode switch (plan part 3): one place decides between the desktop, gamepad mode and
//! "a game has the pad".
//!
//! | From | Event | To |
//! | --- | --- | --- |
//! | desktop | pad button or stick past the dead zone, owner is `Free` | pad |
//! | pad | pointer motion (hecate counts 8 px), touch, scroll | desktop |
//! | pad | key press while no shell text field has focus | desktop |
//! | pad | key press into a focused shell text field | pad |
//! | pad or desktop | owner becomes `Game` or `Fullscreen` | game |
//! | game | owner becomes `Free` | desktop (the next pad press enters pad mode) |
//! | pad | the shell blocks the pad (session lock, polkit dialog) | desktop |
//!
//! While the pad is blocked a pad press never enters gamepad mode (N18 #2): the lock screen
//! and the polkit dialog are driven by the keyboard, and a pad must not reach the controller
//! home, the launcher or the session menu behind them.
//!
//! Pure: the service feeds it and acts on what it returns.

use super::owner::Owner;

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

    /// hecate saw keyboard, pointer or touch input.
    pub fn activity(&mut self, activity: Activity) -> Option<Mode> {
        if self.mode != Mode::Pad {
            return None;
        }
        match activity {
            Activity::Keyboard if self.text_field => None,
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
