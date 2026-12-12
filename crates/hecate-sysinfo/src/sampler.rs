//! The sampler: state between samples and the snapshot it returns.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::cpu::{self, Core, Cpu, CpuTimes, Pressures};
use crate::disk::{self, DiskIo, Mount};
use crate::fs::{Roots, read};
use crate::gpu::{self, Gpu, GpuInfo};
use crate::hwmon::{self, Hwmon};
use crate::mem::{self, Memory};
use crate::net::{self, Iface};
use crate::proc::{self, Details, ProcOptions, Process, Table};

/// What a sample should read. A part that isn't asked for costs nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Want {
    /// Total CPU load.
    pub cpu: bool,
    /// Per core load and frequency, and the load averages.
    pub cores: bool,
    /// `/proc/pressure/*`.
    pub pressure: bool,
    pub memory: bool,
    /// Throughput of the disks.
    pub disk_io: bool,
    /// Usage of the mounted file systems (`statvfs` per mount).
    pub mounts: bool,
    pub net: bool,
    pub gpu: bool,
    /// hwmon chips that aren't GPUs: CPU, drive and board temperatures, fans.
    pub sensors: bool,
    /// The processes, with what to read for each.
    pub processes: Option<ProcOptions>,
}

impl Want {
    /// What the bar's ☼ window shows: CPU and memory.
    pub const fn usage() -> Self {
        Self {
            cpu: true,
            memory: true,
            ..Self::none()
        }
    }

    /// What the system widgets show: CPU, memory, the GPU, the network.
    pub const fn meters() -> Self {
        Self {
            gpu: true,
            net: true,
            ..Self::usage()
        }
    }

    /// Everything but the processes.
    pub const fn system() -> Self {
        Self {
            cpu: true,
            cores: true,
            pressure: true,
            memory: true,
            disk_io: true,
            mounts: true,
            net: true,
            gpu: true,
            sensors: true,
            processes: None,
        }
    }

    /// What the monitor shows: everything, with the processes' I/O and GPU use.
    pub const fn monitor() -> Self {
        Self {
            processes: Some(ProcOptions { io: true, gpu: true }),
            ..Self::system()
        }
    }

    pub const fn none() -> Self {
        Self {
            cpu: false,
            cores: false,
            pressure: false,
            memory: false,
            disk_io: false,
            mounts: false,
            net: false,
            gpu: false,
            sensors: false,
            processes: None,
        }
    }

    /// Everything either asks for.
    pub fn union(self, o: Self) -> Self {
        Self {
            cpu: self.cpu || o.cpu,
            cores: self.cores || o.cores,
            pressure: self.pressure || o.pressure,
            memory: self.memory || o.memory,
            disk_io: self.disk_io || o.disk_io,
            mounts: self.mounts || o.mounts,
            net: self.net || o.net,
            gpu: self.gpu || o.gpu,
            sensors: self.sensors || o.sensors,
            processes: match (self.processes, o.processes) {
                (Some(a), Some(b)) => Some(ProcOptions {
                    io: a.io || b.io,
                    gpu: a.gpu || b.gpu,
                }),
                (a, b) => a.or(b),
            },
        }
    }

    /// Whether a sample of `self` holds everything `o` asks for.
    pub fn covers(self, o: Self) -> bool {
        self.union(o) == self
    }
}

/// One sample.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Unix time in milliseconds.
    pub at_ms: u64,
    /// What this was asked to read.
    pub want: Want,
    /// Time since the previous sample of the same sampler; zero for the first, whose rates and
    /// loads are not to be trusted (CPU load there is the average since boot).
    pub interval: Duration,
    pub cpu: Option<Cpu>,
    pub pressure: Option<Pressures>,
    pub memory: Option<Memory>,
    pub disks: Vec<DiskIo>,
    pub mounts: Vec<Mount>,
    pub net: Vec<Iface>,
    pub gpus: Vec<Gpu>,
    pub sensors: Vec<Hwmon>,
    pub processes: Vec<Process>,
}

impl Snapshot {
    /// The interface of the default route, else the busiest that isn't `lo`.
    pub fn main_iface(&self) -> Option<&Iface> {
        self.net.iter().find(|i| i.default).or_else(|| {
            self.net
                .iter()
                .filter(|i| i.name != "lo")
                .max_by_key(|i| i.rx_total + i.tx_total)
        })
    }
}

/// A set of counters and when they were read.
type Counters<T> = Option<(Instant, HashMap<String, T>)>;

#[derive(Default)]
struct Last {
    cpu: Option<CpuTimes>,
    cores: HashMap<usize, CpuTimes>,
    net: Counters<(u64, u64)>,
    disks: Counters<disk::Counters>,
    sample: Option<Instant>,
}

/// Reads the machine and remembers what it read, so the next sample can say how much changed.
pub struct Sampler {
    roots: Roots,
    last: Last,
    table: Table,
    gpus: Vec<GpuInfo>,
    /// The sample the GPUs were looked for in.
    gpus_found: u64,
    users: Option<Users>,
    n: u64,
}

use crate::proc::Users;

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    pub fn new() -> Self {
        Self::with_roots(Roots::default())
    }

    /// A sampler reading from other trees: a fixture in a test.
    pub fn with_roots(roots: Roots) -> Self {
        Self {
            roots,
            last: Last::default(),
            table: Table::new(),
            gpus: Vec::new(),
            gpus_found: 0,
            users: None,
            n: 0,
        }
    }

    /// Measures the first CPU load against these counters instead of against boot: the bar
    /// keeps its own between its windows.
    pub fn seed_cpu(&mut self, busy: u64, total: u64) {
        if self.last.cpu.is_none() && total > 0 {
            self.last.cpu = Some(CpuTimes { busy, total });
        }
    }

    /// The names for uids, read from `passwd` when first asked for.
    pub fn user_name(&mut self, uid: u32) -> String {
        let roots = &self.roots;
        self.users.get_or_insert_with(|| Users::load(roots)).name(uid)
    }

    pub fn sample(&mut self, want: Want) -> Snapshot {
        let now = Instant::now();
        self.n += 1;
        let interval = self
            .last
            .sample
            .map(|t| now.duration_since(t))
            .unwrap_or_default();
        self.last.sample = Some(now);
        let mut s = Snapshot {
            at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            want,
            interval,
            ..Default::default()
        };
        let roots = self.roots.clone();

        if want.cpu || want.cores {
            let stat = cpu::parse_stat(&read(roots.proc.join("stat")).unwrap_or_default());
            let total = stat.total.unwrap_or_default();
            let load = total.since(self.last.cpu.unwrap_or_default());
            self.last.cpu = Some(total);
            let mut c = Cpu {
                load,
                counters: total,
                ..Default::default()
            };
            if want.cores {
                let freq: HashMap<usize, u32> = cpu::frequencies(&roots).into_iter().collect();
                for (i, t) in &stat.cores {
                    let before = self.last.cores.insert(*i, *t).unwrap_or_default();
                    c.cores.push(Core {
                        index: *i,
                        load: t.since(before) as f32,
                        freq_mhz: freq.get(i).copied(),
                    });
                }
                c.load_avg = read(roots.proc.join("loadavg")).and_then(|t| cpu::parse_loadavg(&t));
            }
            if want.pressure {
                c.pressure = cpu::pressures(&roots).cpu;
            }
            s.cpu = Some(c);
        }
        if want.pressure {
            s.pressure = Some(cpu::pressures(&roots));
        }
        if want.memory {
            let mut m = mem::parse_meminfo(&read(roots.proc.join("meminfo")).unwrap_or_default());
            m.zram = mem::zram(&roots);
            s.memory = Some(m);
        }
        if want.net {
            self.net(&roots, now, &mut s);
        }
        if want.disk_io {
            self.disks(&roots, now, &mut s);
        }
        if want.mounts {
            s.mounts = disk::mounts(&roots);
        }
        if want.gpu {
            // look for cards again now and then: one can show up (a dock) or be unbound
            if self.gpus.is_empty() && self.gpus_found == 0 || self.n - self.gpus_found >= 60 {
                self.gpus = gpu::discover(&roots);
                self.gpus_found = self.n;
            }
            s.gpus = self.gpus.iter().map(|g| gpu::read_gpu(&roots, g)).collect();
        }
        if want.sensors {
            s.sensors = hwmon::read_all(&roots);
        }
        if let Some(opts) = want.processes {
            s.processes = self.table.sample(&roots, opts);
        }
        s
    }

    fn net(&mut self, roots: &Roots, now: Instant, s: &mut Snapshot) {
        let (devs, default) = net::read_dev(roots);
        let dt = self
            .last
            .net
            .as_ref()
            .map(|(t, _)| now.duration_since(*t).as_secs_f64())
            .unwrap_or(0.);
        for d in &devs {
            let (kind, state, speed) = net::describe(roots, &d.name);
            let (rx_bps, tx_bps) = match self.last.net.as_ref().and_then(|(_, m)| m.get(&d.name)) {
                Some((prx, ptx)) if dt > 0. => (
                    d.rx.saturating_sub(*prx) as f64 / dt,
                    d.tx.saturating_sub(*ptx) as f64 / dt,
                ),
                _ => (0., 0.),
            };
            s.net.push(Iface {
                default: default.as_deref() == Some(d.name.as_str()),
                name: d.name.clone(),
                kind,
                state,
                speed_mbit: speed,
                rx_total: d.rx,
                tx_total: d.tx,
                rx_bps,
                tx_bps,
            });
        }
        self.last.net = Some((now, devs.into_iter().map(|d| (d.name, (d.rx, d.tx))).collect()));
    }

    fn disks(&mut self, roots: &Roots, now: Instant, s: &mut Snapshot) {
        let stats = disk::read_stats(roots);
        let dt = self
            .last
            .disks
            .as_ref()
            .map(|(t, _)| now.duration_since(*t).as_secs_f64())
            .unwrap_or(0.);
        for c in &stats {
            let io = match self.last.disks.as_ref().and_then(|(_, m)| m.get(&c.name)) {
                Some(p) if dt > 0. => DiskIo {
                    read_bps: c.read.saturating_sub(p.read) as f64 / dt,
                    write_bps: c.written.saturating_sub(p.written) as f64 / dt,
                    busy: (c.busy_ms.saturating_sub(p.busy_ms) as f64 / (dt * 1000.)).clamp(0., 1.) as f32,
                    ..disk_io(c)
                },
                _ => disk_io(c),
            };
            s.disks.push(io);
        }
        self.last.disks = Some((now, stats.into_iter().map(|c| (c.name.clone(), c)).collect()));
    }

    /// More about one process.
    pub fn details(&self, pid: u32) -> Details {
        let mut d = proc::details(&self.roots, pid, &self.roots.sys.join("fs/cgroup"));
        if d.children.is_empty() {
            // no `task/<pid>/children` in this kernel: the table's parent links say it
            d.children = std::fs::read_dir(&self.roots.proc)
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
                .filter(|p| {
                    read(self.roots.proc.join(p.to_string()).join("stat"))
                        .and_then(|t| proc::parse_pid_stat(&t))
                        .is_some_and(|st| st.ppid == pid)
                })
                .collect();
            d.children.sort_unstable();
        }
        d
    }
}

fn disk_io(c: &disk::Counters) -> DiskIo {
    DiskIo {
        name: c.name.clone(),
        read_total: c.read,
        write_total: c.written,
        in_flight: c.in_flight,
        ..Default::default()
    }
}

/// One sampler for the whole process, so the bar and the widgets don't each read `/proc`.
pub struct Shared {
    inner: Mutex<SharedInner>,
}

struct SharedInner {
    sampler: Sampler,
    last: Option<(Instant, Arc<Snapshot>)>,
    /// What was asked for lately, to read it in one go for the next caller.
    recent: Vec<(Instant, Want)>,
}

/// How long a part someone asked for keeps being read for everyone else.
const RECENT: Duration = Duration::from_secs(10);

impl Shared {
    pub fn new(sampler: Sampler) -> Self {
        Self {
            inner: Mutex::new(SharedInner {
                sampler,
                last: None,
                recent: Vec::new(),
            }),
        }
    }

    /// The last snapshot if it is younger than `max_age` and holds `want`, else a new one. The
    /// new one holds what other callers asked for in the last ten seconds too, so the next of
    /// them finds it. Blocks while a sample is read (a few milliseconds, more with processes):
    /// call from a thread that may block.
    pub fn sample(&self, want: Want, max_age: Duration) -> Arc<Snapshot> {
        self.sample_seeded(want, max_age, None)
    }

    /// As [`sample`](Self::sample); `seed` is the CPU counters (busy, total) to measure the
    /// first load against, used only when this is the first CPU sample.
    pub fn sample_seeded(&self, want: Want, max_age: Duration, seed: Option<(u64, u64)>) -> Arc<Snapshot> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some((at, snap)) = &g.last
            && now.duration_since(*at) <= max_age
            && snap.want.covers(want)
        {
            return snap.clone();
        }
        g.recent.retain(|(t, _)| now.duration_since(*t) < RECENT);
        g.recent.push((now, want));
        let all = g.recent.iter().fold(Want::none(), |a, (_, w)| a.union(*w));
        if let Some((busy, total)) = seed {
            g.sampler.seed_cpu(busy, total);
        }
        let snap = Arc::new(g.sampler.sample(all));
        g.last = Some((Instant::now(), snap.clone()));
        snap
    }

    /// The uid's name.
    pub fn user_name(&self, uid: u32) -> String {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sampler
            .user_name(uid)
    }

    /// More about one process.
    pub fn details(&self, pid: u32) -> Details {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sampler
            .details(pid)
    }
}

/// The process-wide sampler.
pub fn shared() -> &'static Shared {
    static S: OnceLock<Shared> = OnceLock::new();
    S.get_or_init(|| Shared::new(Sampler::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn want_union_and_covers() {
        let w = Want::usage();
        assert!(Want::meters().covers(w));
        assert!(!w.covers(Want::meters()));
        assert!(Want::monitor().covers(Want::meters()));
        let p = Want {
            processes: Some(ProcOptions { io: true, gpu: false }),
            ..Want::none()
        }
        .union(Want {
            processes: Some(ProcOptions { io: false, gpu: true }),
            ..Want::none()
        });
        assert_eq!(p.processes, Some(ProcOptions { io: true, gpu: true }));
    }
}
