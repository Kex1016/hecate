//! Memory, swap and zram (`/proc/meminfo`, `/sys/block/zram*`). Sizes are KiB.

use serde::{Deserialize, Serialize};

use crate::fs::{Roots, list, read, read_num, suffix_number};

/// A zram device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Zram {
    pub name: String,
    /// Size of the device.
    pub disksize: u64,
    /// What is stored in it, before compression.
    pub original: u64,
    /// The same after compression.
    pub compressed: u64,
    /// RAM it takes, with overhead.
    pub used: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    pub total: u64,
    /// `total - available`, what `free` calls used.
    pub used: u64,
    pub available: u64,
    pub free: u64,
    pub buffers: u64,
    pub cached: u64,
    pub shared: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub zram: Vec<Zram>,
}

fn field(meminfo: &str, key: &str) -> u64 {
    meminfo
        .lines()
        .find(|l| l.starts_with(key) && l[key.len()..].starts_with(':'))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(0)
}

/// `/proc/meminfo`, without zram.
pub fn parse_meminfo(meminfo: &str) -> Memory {
    let total = field(meminfo, "MemTotal");
    let available = field(meminfo, "MemAvailable");
    let swap_total = field(meminfo, "SwapTotal");
    let swap_free = field(meminfo, "SwapFree");
    Memory {
        total,
        used: total.saturating_sub(available),
        available,
        free: field(meminfo, "MemFree"),
        buffers: field(meminfo, "Buffers"),
        cached: field(meminfo, "Cached") + field(meminfo, "SReclaimable"),
        shared: field(meminfo, "Shmem"),
        swap_total,
        swap_used: swap_total.saturating_sub(swap_free),
        zram: Vec::new(),
    }
}

/// Used, total, swap used, swap total: the form the bar has always used.
pub fn memory(meminfo: &str) -> (u64, u64, u64, u64) {
    let m = parse_meminfo(meminfo);
    (m.used, m.total, m.swap_used, m.swap_total)
}

/// `mm_stat`: orig_data_size compr_data_size mem_used_total ..., bytes.
pub fn parse_mm_stat(text: &str) -> Option<(u64, u64, u64)> {
    let v: Vec<u64> = text.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    Some((*v.first()?, *v.get(1)?, *v.get(2)?))
}

pub(crate) fn zram(roots: &Roots) -> Vec<Zram> {
    let dir = roots.sys.join("block");
    list(&dir)
        .into_iter()
        .filter(|n| suffix_number(n, "zram").is_some())
        .filter_map(|n| {
            let d = dir.join(&n);
            let (orig, compr, used) = parse_mm_stat(&read(d.join("mm_stat"))?)?;
            Some(Zram {
                disksize: read_num::<u64>(d.join("disksize")).unwrap_or(0) / 1024,
                original: orig / 1024,
                compressed: compr / 1024,
                used: used / 1024,
                name: n,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEM: &str = "MemTotal:       16000000 kB\nMemFree: 1000 kB\nMemAvailable:    6000000 kB\nBuffers: 20 kB\nCached: 300 kB\nShmem: 40 kB\nSReclaimable: 5 kB\nSwapTotal: 4000 kB\nSwapFree: 1000 kB\n";

    #[test]
    fn reads_meminfo() {
        assert_eq!(memory(MEM), (10_000_000, 16_000_000, 3000, 4000));
        let m = parse_meminfo(MEM);
        assert_eq!((m.free, m.buffers, m.cached, m.shared), (1000, 20, 305, 40));
    }

    #[test]
    fn a_key_is_matched_whole() {
        // "Swap" must not read SwapTotal, "Cached" must not read SwapCached
        assert_eq!(field("SwapCached: 9 kB\nCached: 3 kB\n", "Cached"), 3);
    }

    #[test]
    fn mm_stat() {
        assert_eq!(
            parse_mm_stat("2097152 524288 786432 0 1048576 0 0 0 0\n"),
            Some((2097152, 524288, 786432))
        );
        assert_eq!(parse_mm_stat(""), None);
    }
}
