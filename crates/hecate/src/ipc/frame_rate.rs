//! A window's frame rate: the buffers its surface committed over the last second.
//!
//! Wisp's Game Mode overlay reads it from `window` (`WindowDetails::frame_rate`) and `gaming`
//! for the focused fullscreen window. For a game that is the game's own rate, and for
//! gamescope (a nested compositor, one window here) the rate of its output. Only commits that
//! bring a new buffer to the window's main surface count: a game drawing into a subsurface of
//! its own isn't seen. It is measured on demand, never pushed: it changes every frame, so it
//! stays out of the `Window` list the event stream diffs.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use smithay::desktop::Window;

/// The window over which commits are counted.
pub const SPAN: Duration = Duration::from_secs(1);
/// Commits remembered at most: a frame rate above this reads as this.
const MAX: usize = 2000;

#[derive(Debug)]
pub struct CommitRate {
    since: Instant,
    commits: VecDeque<Instant>,
}

impl CommitRate {
    pub fn new(now: Instant) -> Self {
        CommitRate {
            since: now,
            commits: VecDeque::new(),
        }
    }

    fn trim(&mut self, now: Instant) {
        while self
            .commits
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= SPAN)
        {
            self.commits.pop_front();
        }
    }

    pub fn note(&mut self, now: Instant) {
        self.trim(now);
        if self.commits.len() >= MAX {
            self.commits.pop_front();
        }
        self.commits.push_back(now);
    }

    /// Buffers per second, or None until a whole second has been watched.
    pub fn rate(&mut self, now: Instant) -> Option<f64> {
        if now.saturating_duration_since(self.since) < SPAN {
            return None;
        }
        self.trim(now);
        Some(self.commits.len() as f64)
    }
}

fn with<T>(window: &Window, f: impl FnOnce(&mut CommitRate) -> T) -> T {
    let cell = window
        .user_data()
        .get_or_insert(|| RefCell::new(CommitRate::new(Instant::now())));
    f(&mut cell.borrow_mut())
}

/// The window's main surface committed a new buffer.
pub fn note(window: &Window) {
    with(window, |r| r.note(Instant::now()));
}

/// The window's frame rate now.
pub fn of(window: &Window) -> Option<f64> {
    with(window, |r| r.rate(Instant::now()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_last_second() {
        let t = Instant::now();
        let mut r = CommitRate::new(t);
        for i in 0..60 {
            r.note(t + Duration::from_micros(10_000 + i * 16_667));
        }
        assert_eq!(r.rate(t + Duration::from_millis(500)), None, "not a second yet");
        assert_eq!(r.rate(t + Duration::from_millis(1000)), Some(60.0));
        // Half a second later the first half has gone.
        assert_eq!(r.rate(t + Duration::from_millis(1500)), Some(30.0));
        // A window that stopped drawing reads 0, not nothing.
        assert_eq!(r.rate(t + Duration::from_secs(5)), Some(0.0));
    }

    #[test]
    fn stays_bounded() {
        let t = Instant::now();
        let mut r = CommitRate::new(t);
        for i in 0..5000 {
            r.note(t + Duration::from_micros(i * 100));
        }
        assert_eq!(r.rate(t + Duration::from_millis(1000)), Some(MAX as f64));
    }
}
