//! Numbers every route reports the same way.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

pub static START: OnceLock<Instant> = OnceLock::new();

pub fn since_start_ms() -> f64 {
    START.get().map(|s| s.elapsed().as_secs_f64() * 1000.0).unwrap_or(0.0)
}

#[derive(Default)]
pub struct Stats {
    /// Frames mpv rendered and we presented (swap for the subsurface, upload for textures).
    pub frames: AtomicU64,
    /// Geometry changes of the video view (size, position or clip).
    pub geometry_changes: AtomicU64,
    /// Geometry changes where the video's new frame was not ready for the window frame that showed
    /// the new geometry: one window frame with a video of the wrong size or place.
    pub late: AtomicU64,
    /// Texture routes: frames drawn stretched because the video frame's size was not the view's.
    pub stretched: AtomicU64,
    /// Time (ms since process start) when mpv was asked to load the file.
    pub load_ms: Mutex<Option<f64>>,
    /// Time (ms since process start) of the first video frame on screen.
    pub first_frame_ms: Mutex<Option<f64>>,
    /// Per-frame render+present time on the render thread, microseconds.
    pub render_us: Mutex<Vec<u64>>,
    /// Subsurface route: time spent in eglSwapBuffers, microseconds.
    pub swap_us: Mutex<Vec<u64>>,
    /// Subsurface route: Update frames skipped because one was already swapped this window frame.
    pub held: AtomicU64,
    /// Time the window thread waited for the video at a geometry change, microseconds.
    pub sync_wait_us: Mutex<Vec<u64>>,
    pub renderer: Mutex<String>,
    /// mpv said the first frame of the file is ready (MPV_EVENT_PLAYBACK_RESTART).
    pub started: AtomicBool,
    pub restart_ms: Mutex<Option<f64>>,
}

impl Stats {
    pub fn frame_presented(&self) {
        self.frames.fetch_add(1, Relaxed);
        if !self.started.load(Relaxed) {
            return;
        }
        let mut f = self.first_frame_ms.lock().unwrap();
        if f.is_none() {
            *f = Some(since_start_ms());
        }
    }
}

pub fn percentile(v: &[u64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_unstable();
    let i = ((s.len() - 1) as f64 * p).round() as usize;
    s[i] as f64
}

/// CPU time of this process (all threads), seconds.
pub fn cpu_seconds() -> f64 {
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let t = |tv: libc::timeval| tv.tv_sec as f64 + tv.tv_usec as f64 / 1e6;
    t(ru.ru_utime) + t(ru.ru_stime)
}

/// Resident set size, MiB.
pub fn rss_mib() -> f64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1).and_then(|p| p.parse::<f64>().ok()))
        .map(|pages| pages * 4096.0 / 1048576.0)
        .unwrap_or(0.0)
}
