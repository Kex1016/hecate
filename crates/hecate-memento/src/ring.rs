//! The replay buffer's memory: encoded packets, never frames (plan part 6), per track, trimmed
//! so what's kept always starts on a video keyframe at or before "now minus the length".
//!
//! Pure: the caller hands packets in with their times; [`Ring::snapshot`] gives what a clip
//! gets. Times are nanoseconds on one clock shared by every track.

use std::collections::VecDeque;

/// One encoded packet.
#[derive(Debug, Clone, PartialEq)]
pub struct Packet<T> {
    /// Presentation time, ns.
    pub pts: u64,
    /// A video keyframe (sound packets are all `true`: any of them can start a clip).
    pub key: bool,
    pub bytes: usize,
    pub data: T,
}

/// The packets of every track.
#[derive(Debug)]
pub struct Ring<T> {
    /// How long to keep, ns.
    keep: u64,
    /// Track 0 is video; the rest are sound.
    tracks: Vec<VecDeque<Packet<T>>>,
    bytes: usize,
}

impl<T: Clone> Ring<T> {
    pub fn new(keep_ns: u64, tracks: usize) -> Ring<T> {
        Ring {
            keep: keep_ns,
            tracks: (0..tracks.max(1)).map(|_| VecDeque::new()).collect(),
            bytes: 0,
        }
    }

    /// Bytes held.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Seconds of video held.
    pub fn seconds(&self) -> f64 {
        let v = &self.tracks[0];
        match (v.front(), v.back()) {
            (Some(a), Some(b)) => (b.pts.saturating_sub(a.pts)) as f64 / 1e9,
            _ => 0.0,
        }
    }

    pub fn push(&mut self, track: usize, packet: Packet<T>) {
        let Some(t) = self.tracks.get_mut(track) else {
            return;
        };
        self.bytes += packet.bytes;
        t.push_back(packet);
        self.trim();
    }

    /// The time the kept part starts: the newest keyframe at or before `newest - keep` (so a
    /// clip is never shorter than asked for), or the oldest packet if none is that old.
    fn start(&self) -> Option<u64> {
        let v = &self.tracks[0];
        let newest = v.back()?.pts;
        let cut = newest.saturating_sub(self.keep);
        let mut start = None;
        for p in v.iter() {
            if p.pts > cut {
                break;
            }
            if p.key {
                start = Some(p.pts);
            }
        }
        start.or_else(|| v.iter().find(|p| p.key).map(|p| p.pts))
    }

    fn trim(&mut self) {
        let Some(start) = self.start() else {
            // no video keyframe yet: sound older than the length can go
            if self.tracks[0].is_empty() {
                let newest = self
                    .tracks
                    .iter()
                    .filter_map(|t| t.back())
                    .map(|p| p.pts)
                    .max()
                    .unwrap_or(0);
                let cut = newest.saturating_sub(self.keep);
                for t in self.tracks.iter_mut().skip(1) {
                    while t.front().is_some_and(|p| p.pts < cut) {
                        self.bytes -= t.pop_front().map_or(0, |p| p.bytes);
                    }
                }
            }
            return;
        };
        for t in self.tracks.iter_mut() {
            while t.front().is_some_and(|p| p.pts < start) {
                self.bytes -= t.pop_front().map_or(0, |p| p.bytes);
            }
        }
    }

    /// What a clip gets now: every track from the kept start, video starting on a keyframe.
    /// Empty when no keyframe has arrived yet.
    pub fn snapshot(&self) -> Vec<Vec<Packet<T>>> {
        let Some(start) = self.start() else {
            return self.tracks.iter().map(|_| Vec::new()).collect();
        };
        self.tracks
            .iter()
            .map(|t| t.iter().filter(|p| p.pts >= start).cloned().collect())
            .collect()
    }

    pub fn clear(&mut self) {
        for t in self.tracks.iter_mut() {
            t.clear();
        }
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000_000;

    fn p(pts: u64, key: bool) -> Packet<u64> {
        Packet {
            pts,
            key,
            bytes: 100,
            data: pts,
        }
    }

    /// 60 fps video with a keyframe each second, and a sound packet every 20 ms.
    fn feed(r: &mut Ring<u64>, from: u64, to: u64) {
        let frame = S / 60;
        let mut t = from;
        while t < to {
            r.push(0, p(t, t % S < frame));
            t += frame;
        }
        let mut a = from;
        while a < to {
            r.push(1, p(a, true));
            a += S / 50;
        }
    }

    #[test]
    fn keeps_at_least_the_length_from_a_keyframe() {
        let mut r = Ring::new(30 * S, 2);
        feed(&mut r, 0, 120 * S);
        let snap = r.snapshot();
        let v = &snap[0];
        assert!(v[0].key, "a clip starts on a keyframe");
        let held = v.last().unwrap().pts - v[0].pts;
        assert!(held >= 30 * S - S / 60, "{held}");
        assert!(held <= 31 * S, "at most one keyframe interval more: {held}");
        // sound starts with the video
        assert!(snap[1][0].pts >= v[0].pts);
        assert!(snap[1][0].pts - v[0].pts < S / 50);
        // memory is bounded by the length, not by how long it ran
        let before = r.bytes();
        feed(&mut r, 120 * S, 600 * S);
        let after = r.bytes();
        assert!(after <= before + 200 * 100, "{before} -> {after}");
    }

    #[test]
    fn shorter_than_the_length_keeps_everything_from_the_first_keyframe() {
        let mut r = Ring::new(30 * S, 1);
        r.push(0, p(0, false));
        r.push(0, p(S / 60, false));
        assert!(
            r.snapshot()[0].is_empty(),
            "nothing to cut a clip from without a keyframe"
        );
        r.push(0, p(S / 30, true));
        r.push(0, p(S / 20, false));
        let v = &r.snapshot()[0];
        assert_eq!(v.len(), 2);
        assert!(v[0].key);
    }

    #[test]
    fn a_static_screen_keeps_its_last_keyframe() {
        // a keyframe, then nothing for minutes (no damage, no frames), then one frame
        let mut r = Ring::new(30 * S, 1);
        r.push(0, p(0, true));
        r.push(0, p(S / 60, false));
        r.push(0, p(300 * S, false));
        let v = &r.snapshot()[0];
        assert_eq!(
            v.len(),
            3,
            "the only keyframe is kept, or the clip couldn't decode"
        );
        r.push(0, p(301 * S, true));
        r.push(0, p(340 * S, false));
        let v = &r.snapshot()[0];
        assert_eq!(v[0].pts, 301 * S);
        assert_eq!(r.bytes(), 200);
    }

    #[test]
    fn sound_without_video_is_still_bounded() {
        let mut r: Ring<u64> = Ring::new(5 * S, 2);
        let mut a = 0;
        while a < 60 * S {
            r.push(1, p(a, true));
            a += S / 50;
        }
        assert!(r.bytes() <= 5 * 50 * 100 + 100, "{}", r.bytes());
        r.clear();
        assert_eq!(r.bytes(), 0);
        assert_eq!(r.seconds(), 0.0);
    }
}
