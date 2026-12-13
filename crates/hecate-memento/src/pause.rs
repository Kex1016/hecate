//! Pausing a recording: buffers stamped while paused are dropped, and everything after a pause
//! is moved back by the time paused, so the file plays straight through with no frozen gap.
//!
//! Pure: times are the pipeline's running time in nanoseconds. Every track goes through the
//! same [`Pauser`], so sound and picture stay together.

/// The paused spans so far.
#[derive(Debug, Default, Clone)]
pub struct Pauser {
    /// `[from, to)` spans, oldest first; the last may still be open.
    gaps: Vec<(u64, Option<u64>)>,
}

impl Pauser {
    /// Never paused: nothing to drop or move.
    pub fn untouched(&self) -> bool {
        self.gaps.is_empty()
    }

    pub fn paused(&self) -> bool {
        self.gaps.last().is_some_and(|(_, to)| to.is_none())
    }

    pub fn pause(&mut self, now: u64) {
        if !self.paused() {
            self.gaps.push((now, None));
        }
    }

    pub fn resume(&mut self, now: u64) {
        if let Some((from, to)) = self.gaps.last_mut()
            && to.is_none()
        {
            *to = Some(now.max(*from));
        }
    }

    /// Time spent paused, up to `now`.
    pub fn total(&self, now: u64) -> u64 {
        self.gaps
            .iter()
            .map(|(from, to)| to.unwrap_or(now).max(*from) - from)
            .sum()
    }

    /// Where a buffer stamped `pts` goes, or `None` to drop it (stamped inside a pause).
    pub fn map(&self, pts: u64) -> Option<u64> {
        let mut shift = 0;
        for &(from, to) in &self.gaps {
            match to {
                _ if pts < from => break,
                None => return None,
                Some(to) if pts < to => return None,
                Some(to) => shift += to - from,
            }
        }
        Some(pts - shift)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_is_cut_out() {
        let mut p = Pauser::default();
        assert_eq!(p.map(5), Some(5));
        p.pause(10);
        assert!(p.paused());
        assert_eq!(p.map(9), Some(9), "stamped before the pause");
        assert_eq!(p.map(12), None);
        p.resume(20);
        assert!(!p.paused());
        assert_eq!(p.map(15), None, "late, but stamped while paused");
        assert_eq!(p.map(20), Some(10));
        assert_eq!(p.map(25), Some(15));
        p.pause(30);
        p.pause(31);
        p.resume(40);
        assert_eq!(p.map(45), Some(25));
        assert_eq!(p.total(50), 20);
        p.pause(50);
        assert_eq!(p.total(55), 25);
        assert_eq!(p.map(56), None);
    }

    #[test]
    fn resume_without_pause_does_nothing() {
        let mut p = Pauser::default();
        p.resume(10);
        assert_eq!(p.map(15), Some(15));
        assert_eq!(p.total(20), 0);
    }
}
