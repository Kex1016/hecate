//! Frame pacing and damage bookkeeping for a cast. Pure, so it is tested without a compositor.
//!
//! The compositor sends a frame only when the source has damage, one frame in flight per
//! session. P0 found that asking for the next frame only once the cap's interval has passed
//! loses frames when the cap equals the source's rate (the request lands just after a commit
//! and waits a whole frame). So the next frame is asked for half an interval early, and a frame
//! that comes back too early is dropped (its buffer is reused at once) instead of delaying the
//! request. Delivered frames then average the cap, never more, a source at the cap's rate keeps
//! every frame, and a source faster than the cap costs the compositor at most about two
//! captures per delivered frame (a 200 Hz output cast at 60: 120 a second, not 200).
//!
//! Half an interval assumes the compositor's capture (commit to ready frame) takes less than
//! that. On llvmpipe it takes most of a 60 Hz frame, and a cap at the source's rate then adds
//! about 5 ms of latency (C1's runs: 17 ms p50 against 12 ms with a request always out). Asking
//! three quarters early would win that back but costs a 200 Hz source 160 captures a second;
//! the GPU case wins.

/// Decides when to ask for the next frame and whether a finished frame goes out.
#[derive(Debug, Clone)]
pub struct Pacer {
    interval: u64,
    /// When the next frame is due; frames up to `slack` before it are accepted.
    due: u64,
}

impl Pacer {
    /// `max_fps` of 0 means no cap.
    pub fn new(max_fps: u32) -> Pacer {
        Pacer {
            interval: if max_fps == 0 {
                0
            } else {
                1_000_000_000 / u64::from(max_fps)
            },
            due: 0,
        }
    }

    fn slack(&self) -> u64 {
        self.interval / 4
    }

    /// The earliest time (ns, CLOCK_MONOTONIC) to ask for the next frame.
    pub fn request_at(&self) -> u64 {
        self.due.saturating_sub(self.interval / 2)
    }

    /// A frame finished at `now`: deliver it (true) or drop it and capture again (false).
    pub fn accept(&mut self, now: u64) -> bool {
        if now + self.slack() < self.due {
            return false;
        }
        // Keep to the cap's grid while frames keep up, but never owe frames after a pause:
        // the next one is due one interval after the later of the two.
        self.due = (self.due + self.interval).max(now + self.interval - self.slack());
        true
    }

    /// Forget the grid (after a pause or a renegotiation): the next frame goes out at once.
    pub fn reset(&mut self) {
        self.due = 0;
    }
}

/// A damaged rectangle in buffer pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damage {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Damage {
    pub fn full(width: u32, height: u32) -> Damage {
        Damage {
            x: 0,
            y: 0,
            width: width as i32,
            height: height as i32,
        }
    }

    /// Clipped to a `width`×`height` buffer; `None` when nothing is left.
    pub fn clip(self, width: u32, height: u32) -> Option<Damage> {
        let x0 = self.x.clamp(0, width as i32);
        let y0 = self.y.clamp(0, height as i32);
        let x1 = (self.x.saturating_add(self.width)).clamp(0, width as i32);
        let y1 = (self.y.saturating_add(self.height)).clamp(0, height as i32);
        (x1 > x0 && y1 > y0).then_some(Damage {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }

    fn union(self, o: Damage) -> Damage {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.width).max(o.x + o.width);
        let y1 = (self.y + self.height).max(o.y + o.height);
        Damage {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }
}

/// Damage gathered since the last delivered frame: a dropped frame's damage is carried into the
/// next one, so a consumer that keeps a texture and updates only damaged parts stays right.
#[derive(Debug, Default, Clone)]
pub struct DamageLog {
    rects: Vec<Damage>,
    /// Everything changed (first frame, new buffers, too many rectangles).
    full: bool,
}

impl DamageLog {
    /// At most this many rectangles go into one frame's `SPA_META_VideoDamage`.
    pub const MAX: usize = 16;

    pub fn new_full() -> DamageLog {
        DamageLog {
            rects: Vec::new(),
            full: true,
        }
    }

    pub fn mark_full(&mut self) {
        self.full = true;
        self.rects.clear();
    }

    pub fn add(&mut self, d: Damage, width: u32, height: u32) {
        if self.full {
            return;
        }
        if let Some(d) = d.clip(width, height) {
            self.rects.push(d);
        }
    }

    /// The rectangles to send, and an empty log for the next frame. Above `max` rectangles
    /// they are merged into their bounding box.
    pub fn take(&mut self, width: u32, height: u32, max: usize) -> Vec<Damage> {
        let full = std::mem::take(&mut self.full);
        let mut rects = std::mem::take(&mut self.rects);
        if full || max == 0 {
            return vec![Damage::full(width, height)];
        }
        if rects.len() > max {
            let all = rects.iter().copied().reduce(Damage::union).unwrap();
            rects = vec![all];
        }
        rects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    /// Feed a source committing every `period` ns for `secs`; the capture asks for a frame at
    /// `request_at` and gets it at the first commit after that. Returns delivered frames.
    fn simulate(source_hz: f64, cap: u32, secs: f64) -> (usize, usize) {
        simulate_render(source_hz, cap, secs, 0)
    }

    /// As above, with frames ready `render` ns after the commit (the compositor's capture).
    fn simulate_render(source_hz: f64, cap: u32, secs: f64, render: u64) -> (usize, usize) {
        let period = (1e9 / source_hz) as u64;
        let mut pacer = Pacer::new(cap);
        let (mut t, mut delivered, mut dropped) = (0u64, 0, 0);
        let end = (secs * 1e9) as u64;
        while t < end {
            let ask = pacer.request_at().max(t);
            // The frame completes at the next commit at or after `ask`.
            let commit = ask.saturating_sub(render).div_ceil(period) * period;
            let ready = commit + render;
            t = ready + 1;
            if pacer.accept(ready) {
                delivered += 1;
            } else {
                dropped += 1;
            }
        }
        (delivered, dropped)
    }

    #[test]
    fn cap_at_source_rate_keeps_every_frame() {
        let (d, x) = simulate(60.0, 60, 10.0);
        assert!((598..=602).contains(&d), "delivered {d}");
        assert_eq!(x, 0);
    }

    #[test]
    fn cap_below_source_rate_holds_the_cap() {
        for (hz, cap) in [(144.0, 60), (200.0, 60), (120.0, 30), (60.0, 30)] {
            let (d, _) = simulate(hz, cap, 10.0);
            let fps = d as f64 / 10.0;
            assert!(fps <= f64::from(cap) + 0.5, "{hz} Hz cap {cap}: {fps}");
            assert!(fps >= f64::from(cap) * 0.9, "{hz} Hz cap {cap}: {fps}");
        }
    }

    #[test]
    fn slow_capture_renders_keep_every_frame() {
        // llvmpipe: 12 ms from commit to a ready frame at 60 Hz.
        let (d, x) = simulate_render(60.0, 60, 10.0, 12 * MS);
        assert!((598..=602).contains(&d), "delivered {d}");
        assert_eq!(x, 0);
    }

    #[test]
    fn fast_sources_cost_at_most_two_captures_per_frame() {
        for (hz, cap) in [(144.0, 60), (200.0, 60), (120.0, 60)] {
            let (d, x) = simulate(hz, cap, 10.0);
            assert!(x <= d + 10, "{hz} Hz cap {cap}: {d} delivered, {x} dropped");
        }
    }

    #[test]
    fn slow_source_is_not_held_back() {
        let (d, x) = simulate(50.0, 60, 10.0);
        assert!((498..=501).contains(&d), "delivered {d}");
        assert_eq!(x, 0);
    }

    #[test]
    fn no_burst_after_a_pause() {
        let mut p = Pacer::new(60);
        assert!(p.accept(0));
        // Nothing for a second (a still screen), then frames as fast as they come.
        assert!(p.accept(1000 * MS));
        assert!(!p.accept(1001 * MS));
        assert!(p.accept(1000 * MS + 17 * MS));
    }

    #[test]
    fn uncapped_takes_everything() {
        let mut p = Pacer::new(0);
        for i in 0..100 {
            assert!(p.accept(i * MS));
            assert!(p.request_at() <= i * MS);
        }
    }

    #[test]
    fn damage_is_clipped_merged_and_carried() {
        let (w, h) = (100, 50);
        assert_eq!(
            Damage {
                x: -10,
                y: 40,
                width: 30,
                height: 30
            }
            .clip(w, h),
            Some(Damage {
                x: 0,
                y: 40,
                width: 20,
                height: 10
            })
        );
        assert_eq!(
            Damage {
                x: 200,
                y: 0,
                width: 5,
                height: 5
            }
            .clip(w, h),
            None
        );

        let mut log = DamageLog::new_full();
        log.add(Damage::full(10, 10), w, h);
        assert_eq!(log.take(w, h, 16), vec![Damage::full(w, h)]);

        // A dropped frame's damage joins the next frame's.
        log.add(
            Damage {
                x: 1,
                y: 1,
                width: 2,
                height: 2,
            },
            w,
            h,
        );
        log.add(
            Damage {
                x: 10,
                y: 10,
                width: 5,
                height: 5,
            },
            w,
            h,
        );
        assert_eq!(log.take(w, h, 16).len(), 2);
        assert!(log.take(w, h, 16).is_empty());

        for i in 0..20 {
            log.add(
                Damage {
                    x: i,
                    y: i,
                    width: 1,
                    height: 1,
                },
                w,
                h,
            );
        }
        assert_eq!(
            log.take(w, h, 16),
            vec![Damage {
                x: 0,
                y: 0,
                width: 20,
                height: 20
            }]
        );
    }
}
