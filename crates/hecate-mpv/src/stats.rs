//! Counters for tests and the harness: how a route kept up.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

#[derive(Default, Debug)]
pub struct Stats {
    pub frames: AtomicU64,
    pub geometry_changes: AtomicU64,
    /// Size changes whose frame at the new size swapped more than one output frame after iced
    /// asked for it (whether or not iced waited; on software GL it never does).
    pub late: AtomicU64,
    waits_us: Mutex<Vec<u64>>,
    resize_us: Mutex<Vec<u64>>,
    render_us: Mutex<Vec<u64>>,
}

/// A copy of the counters.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub frames: u64,
    pub geometry_changes: u64,
    pub late: u64,
    pub wait_p50_ms: f64,
    pub wait_max_ms: f64,
    /// From iced asking for a size to mpv's frame at that size being swapped.
    pub resize_p50_ms: f64,
    pub resize_max_ms: f64,
    pub render_p50_ms: f64,
    pub render_p95_ms: f64,
}

fn pct(v: &[u64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut v = v.to_vec();
    v.sort_unstable();
    v[((v.len() - 1) as f64 * p).round() as usize] as f64 / 1000.0
}

impl Stats {
    pub(crate) fn wait(&self, d: Duration) {
        self.waits_us.lock().unwrap().push(d.as_micros() as u64);
    }
    pub(crate) fn resized(&self, latency: Duration, frame: Duration) {
        if latency > frame {
            self.late.fetch_add(1, Relaxed);
        }
        self.resize_us.lock().unwrap().push(latency.as_micros() as u64);
    }
    pub(crate) fn frame(&self, render: Duration) {
        self.frames.fetch_add(1, Relaxed);
        self.render_us.lock().unwrap().push(render.as_micros() as u64);
    }
    pub fn snapshot(&self) -> Snapshot {
        let w = self.waits_us.lock().unwrap();
        let r = self.render_us.lock().unwrap();
        let z = self.resize_us.lock().unwrap();
        Snapshot {
            frames: self.frames.load(Relaxed),
            geometry_changes: self.geometry_changes.load(Relaxed),
            late: self.late.load(Relaxed),
            wait_p50_ms: pct(&w, 0.5),
            wait_max_ms: pct(&w, 1.0),
            resize_p50_ms: pct(&z, 0.5),
            resize_max_ms: pct(&z, 1.0),
            render_p50_ms: pct(&r, 0.5),
            render_p95_ms: pct(&r, 0.95),
        }
    }
}
