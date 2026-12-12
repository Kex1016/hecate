//! CPU time, per core, frequency, load and pressure (`/proc/stat`, `/proc/loadavg`,
//! `/proc/pressure/*`, cpufreq).

use serde::{Deserialize, Serialize};

use crate::fs::{Roots, list, read, read_num, suffix_number};

/// Jiffies one `cpu` line of `/proc/stat` adds up to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
}

impl CpuTimes {
    /// Share of the time between two readings spent busy, 0..1.
    pub fn since(self, last: CpuTimes) -> f64 {
        let total = self.total.saturating_sub(last.total);
        if total == 0 {
            return 0.;
        }
        (self.busy.saturating_sub(last.busy) as f64 / total as f64).clamp(0., 1.)
    }
}

/// What `/proc/stat` holds that the sampler wants.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stat {
    pub total: Option<CpuTimes>,
    /// `(core number, times)` in the order of the file.
    pub cores: Vec<(usize, CpuTimes)>,
}

fn times(fields: &str) -> Option<CpuTimes> {
    let v: Vec<u64> = fields.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal; guest and guest_nice are already in
    // user and nice
    let total: u64 = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some(CpuTimes {
        busy: total.saturating_sub(idle),
        total,
    })
}

/// `/proc/stat`'s `cpu` and `cpuN` lines.
pub fn parse_stat(text: &str) -> Stat {
    let mut out = Stat::default();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("cpu") else {
            continue;
        };
        let (name, fields) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if name.is_empty() {
            out.total = times(fields);
        } else if let (Ok(n), Some(t)) = (name.parse::<usize>(), times(fields)) {
            out.cores.push((n, t));
        }
    }
    out
}

/// `(busy, total)` jiffies of the first line, the form the bar has always used.
pub fn cpu_counters(stat: &str) -> Option<(u64, u64)> {
    parse_stat(stat).total.map(|t| (t.busy, t.total))
}

/// `/proc/loadavg`: the three averages.
pub fn parse_loadavg(text: &str) -> Option<[f32; 3]> {
    let mut it = text.split_whitespace().map(|n| n.parse::<f32>());
    Some([it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?])
}

/// One line of `/proc/pressure/*`: how long tasks stalled, as a share of the last 10, 60 and
/// 300 seconds (0..100), and the total in microseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PressureLine {
    pub avg10: f32,
    pub avg60: f32,
    pub avg300: f32,
    pub total_us: u64,
}

/// Pressure of one resource. `full` is missing for the CPU on older kernels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Pressure {
    pub some: PressureLine,
    pub full: Option<PressureLine>,
}

pub fn parse_pressure(text: &str) -> Option<Pressure> {
    let mut p = Pressure::default();
    let mut found = false;
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let kind = words.next()?;
        let mut l = PressureLine::default();
        for w in words {
            let Some((k, v)) = w.split_once('=') else {
                continue;
            };
            match k {
                "avg10" => l.avg10 = v.parse().unwrap_or(0.),
                "avg60" => l.avg60 = v.parse().unwrap_or(0.),
                "avg300" => l.avg300 = v.parse().unwrap_or(0.),
                "total" => l.total_us = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        match kind {
            "some" => {
                p.some = l;
                found = true;
            }
            "full" => p.full = Some(l),
            _ => {}
        }
    }
    found.then_some(p)
}

/// The three kinds of pressure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Pressures {
    pub cpu: Option<Pressure>,
    pub memory: Option<Pressure>,
    pub io: Option<Pressure>,
}

pub(crate) fn pressures(roots: &Roots) -> Pressures {
    let get = |n: &str| read(roots.proc.join("pressure").join(n)).and_then(|t| parse_pressure(&t));
    Pressures {
        cpu: get("cpu"),
        memory: get("memory"),
        io: get("io"),
    }
}

/// One core as a reading.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Core {
    pub index: usize,
    /// 0..1 since the last sample.
    pub load: f32,
    /// MHz, when cpufreq says.
    pub freq_mhz: Option<u32>,
}

/// CPU as sampled.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cpu {
    /// 0..1 since the last sample.
    pub load: f64,
    /// The counters the next sample is measured against.
    pub counters: CpuTimes,
    pub cores: Vec<Core>,
    pub load_avg: Option<[f32; 3]>,
    pub pressure: Option<Pressure>,
}

/// Current frequency per core in MHz, by core number.
pub(crate) fn frequencies(roots: &Roots) -> Vec<(usize, u32)> {
    let dir = roots.sys.join("devices/system/cpu");
    list(&dir)
        .into_iter()
        .filter_map(|n| {
            let i = suffix_number(&n, "cpu")? as usize;
            let khz: u64 = read_num(dir.join(&n).join("cpufreq/scaling_cur_freq"))?;
            Some((i, (khz / 1000) as u32))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_lines() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\ncpu1 10 0 10 70 10 0 0 0\nintr 5\n";
        assert_eq!(cpu_counters(stat), Some((150, 1000)));
        let s = parse_stat(stat);
        assert_eq!(s.cores.len(), 2);
        assert_eq!(s.cores[1], (1, CpuTimes { busy: 20, total: 100 }));
    }

    #[test]
    fn guest_time_is_not_counted_twice() {
        // user 100 includes guest 40
        let s = parse_stat("cpu 100 0 0 100 0 0 0 0 40 0\n");
        assert_eq!(
            s.total,
            Some(CpuTimes {
                busy: 100,
                total: 200
            })
        );
    }

    #[test]
    fn since() {
        let a = CpuTimes { busy: 10, total: 100 };
        let b = CpuTimes { busy: 60, total: 200 };
        assert_eq!(b.since(a), 0.5);
        assert_eq!(a.since(a), 0.);
        // counters that went backwards (a reset) read as idle, not as a huge number
        assert_eq!(a.since(b), 0.);
    }

    #[test]
    fn loadavg_and_pressure() {
        assert_eq!(
            parse_loadavg("0.34 0.12 0.04 1/163 859\n"),
            Some([0.34, 0.12, 0.04])
        );
        let p = parse_pressure(
            "some avg10=1.50 avg60=0.50 avg300=0.10 total=12345\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=7\n",
        )
        .unwrap();
        assert_eq!(p.some.avg10, 1.5);
        assert_eq!(p.some.total_us, 12345);
        assert_eq!(p.full.unwrap().total_us, 7);
        assert!(parse_pressure("").is_none());
    }
}
