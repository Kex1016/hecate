//! What the ☼ window shows (`ResourceUsage.qml` as far as the bar needs it): CPU use since the
//! last sample, memory and swap. Read from `/proc` only while that window is open.

/// The CPU counters of `/proc/stat`'s first line: (busy, total) jiffies.
pub fn cpu_counters(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|n| n.parse().ok())
        .collect();
    if v.len() < 4 {
        return None;
    }
    let total: u64 = v.iter().sum();
    // idle + iowait
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

/// Memory from `/proc/meminfo`, kB: (used, total, swap used, swap total).
pub fn memory(meminfo: &str) -> (u64, u64, u64, u64) {
    let get = |key: &str| {
        meminfo
            .lines()
            .find(|l| l.starts_with(key) && l[key.len()..].starts_with(':'))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let total = get("MemTotal");
    let available = get("MemAvailable");
    let swap_total = get("SwapTotal");
    let swap_free = get("SwapFree");
    (
        total.saturating_sub(available),
        total,
        swap_total.saturating_sub(swap_free),
        swap_total,
    )
}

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

/// One sample, measured against `last`.
pub async fn sample(last: (u64, u64)) -> Usage {
    let stat = tokio::fs::read_to_string("/proc/stat").await.unwrap_or_default();
    let meminfo = tokio::fs::read_to_string("/proc/meminfo")
        .await
        .unwrap_or_default();
    let counters = cpu_counters(&stat).unwrap_or(last);
    let (busy, total) = (
        counters.0.saturating_sub(last.0),
        counters.1.saturating_sub(last.1),
    );
    let cpu = if total > 0 {
        busy as f64 / total as f64
    } else {
        0.0
    };
    let (mem_used, mem_total, swap_used, swap_total) = memory(&meminfo);
    Usage {
        cpu,
        mem_used,
        mem_total,
        swap_used,
        swap_total,
        counters,
    }
}

/// kB as GiB with one decimal (`3.2`).
pub fn gib(kb: u64) -> String {
    let g = kb as f64 / 1024.0 / 1024.0;
    let s = format!("{g:.1}");
    s.strip_suffix(".0").map(str::to_owned).unwrap_or(s)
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
}
