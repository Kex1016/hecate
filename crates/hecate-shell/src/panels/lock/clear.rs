//! The timer that forgets what was typed, on the lock and the login screen alike.
//!
//! A shell can stall for longer than the timer: the key that wakes the screens is drawn while they
//! come back. Then the timer has run out by the time the other keys are read, and would take the first
//! letters of a password somebody is still typing. So when it runs out, the screen looks a moment
//! later whether a key was waiting.

use std::time::Duration;

/// How much later. The keys that waited are read at once.
pub const LOOK: Duration = Duration::from_millis(300);

#[derive(Debug, Default)]
pub struct ClearTimer {
    generation: u64,
    looked: bool,
}

/// What a timer that ran out means.
#[derive(Debug, PartialEq, Eq)]
pub enum RanOut {
    /// A key came since: another one runs.
    Before,
    /// Ask again after [`LOOK`].
    Look,
    Now,
}

impl ClearTimer {
    /// A key: what ran before doesn't count any more.
    pub fn restart(&mut self) -> u64 {
        self.generation += 1;
        self.looked = false;
        self.generation
    }

    pub fn ran_out(&mut self, generation: u64) -> RanOut {
        if generation != self.generation {
            RanOut::Before
        } else if !std::mem::replace(&mut self.looked, true) {
            RanOut::Look
        } else {
            RanOut::Now
        }
    }

    #[cfg(test)]
    pub fn generation(&self) -> u64 {
        self.generation
    }
}
