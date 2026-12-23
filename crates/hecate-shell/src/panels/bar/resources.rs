//! What the ☼ window shows (`ResourceUsage.qml` as far as the bar needs it): CPU use, memory and
//! swap. Read only while that window is open, through `hecate-sysinfo`'s shared sampler, which
//! the system widgets read from too, so the two don't each go through `/proc`.

use std::time::Duration;

use haiiro_iced::slider::{Job, progress};
use hecate_sysinfo::{Snapshot, Want, shared};
use iced::Element;

pub use hecate_sysinfo::cpu::cpu_counters;
pub use hecate_sysinfo::gib;
pub use hecate_sysinfo::mem::memory;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    /// 0..1.
    pub cpu: f64,
    pub mem_used: u64,
    pub mem_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    /// The counters the next sample is measured against.
    pub counters: (u64, u64),
}

/// How old a sample the window accepts instead of reading a new one: the widgets read once a
/// second or so, and this is the half it shares with them.
const MAX_AGE: Duration = Duration::from_millis(1000);

/// Whether a meter at `frac` (0..1) is above `warn` percent, going by the whole percent shown.
pub fn over(frac: f32, warn: i64) -> bool {
    (f64::from(frac) * 100.0).round() > warn as f64
}

/// One meter of the ☼ window: love once it is above its warning threshold.
pub fn meter<'a, M: 'a>(word: &str, count: String, frac: f32, warn: i64) -> Element<'a, M> {
    let job = if over(frac, warn) {
        // the kit's love meter is a failed job, which shows its reason where the count goes
        Job::Failed(frac, count.clone())
    } else {
        Job::Running(frac)
    };
    progress(word, count, job)
}

/// The usage a snapshot holds.
pub fn usage(s: &Snapshot) -> Usage {
    let cpu = s.cpu.clone().unwrap_or_default();
    let mem = s.memory.clone().unwrap_or_default();
    Usage {
        cpu: cpu.load,
        mem_used: mem.used,
        mem_total: mem.total,
        swap_used: mem.swap_used,
        swap_total: mem.swap_total,
        counters: (cpu.counters.busy, cpu.counters.total),
    }
}

/// One sample, measured against what the shared sampler read last (`last` is only where that
/// starts from: the bar's own counters from before).
pub async fn sample(last: (u64, u64)) -> Usage {
    let read = move || usage(&shared().sample_seeded(Want::usage(), MAX_AGE, Some(last)));
    match tokio::runtime::Handle::try_current() {
        Ok(h) => h.spawn_blocking(read).await.unwrap_or_default(),
        Err(_) => read(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_proc() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\n";
        assert_eq!(cpu_counters(stat), Some((150, 1000)));
        let mem = "MemTotal:       16000000 kB\nMemFree: 1 kB\nMemAvailable:    6000000 kB\nSwapTotal: 4000 kB\nSwapFree: 1000 kB\n";
        assert_eq!(memory(mem), (10_000_000, 16_000_000, 3000, 4000));
        assert_eq!(gib(16_777_216), "16");
        assert_eq!(gib(3_355_443), "3.2");
    }

    #[test]
    fn a_snapshot_is_a_usage() {
        let mut snap = Snapshot::default();
        assert_eq!(usage(&snap), Usage::default());
        snap.cpu = Some(hecate_sysinfo::Cpu {
            load: 0.25,
            counters: hecate_sysinfo::CpuTimes { busy: 5, total: 20 },
            ..Default::default()
        });
        snap.memory = Some(hecate_sysinfo::Memory {
            total: 100,
            used: 40,
            swap_total: 10,
            swap_used: 1,
            ..Default::default()
        });
        assert_eq!(
            usage(&snap),
            Usage {
                cpu: 0.25,
                mem_used: 40,
                mem_total: 100,
                swap_used: 1,
                swap_total: 10,
                counters: (5, 20)
            }
        );
    }

    #[test]
    fn a_meter_warns_above_its_threshold() {
        assert!(!over(0.0, 90));
        assert!(!over(0.90, 90), "at the threshold is not above it");
        assert!(!over(0.904, 90), "shows 90%");
        assert!(over(0.906, 90), "shows 91%");
        assert!(over(1.0, 95));
        assert!(!over(1.0, 100));
    }

    #[tokio::test]
    async fn samples_this_machine() {
        let u = sample((0, 0)).await;
        assert!(u.mem_total > 0);
        assert!((0.0..=1.0).contains(&u.cpu));
    }
}
