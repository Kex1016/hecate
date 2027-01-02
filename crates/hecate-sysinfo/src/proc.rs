//! Processes: the parsers for the `/proc/<pid>` files and the table the sampler keeps between
//! samples (so a sample reads one file per process, and the rest only for a process it hasn't
//! seen).

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::cgroup::{self, Unit};
use crate::drm::{self, DrmClient};
use crate::fs::{Roots, list, read};

/// `PF_KTHREAD` in the `flags` of `stat`.
const PF_KTHREAD: u64 = 0x0020_0000;

/// The fields of `/proc/<pid>/stat` the monitor uses.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PidStat {
    pub pid: u32,
    pub name: String,
    pub state: char,
    pub ppid: u32,
    pub flags: u64,
    /// Jiffies in user and kernel mode.
    pub utime: u64,
    pub stime: u64,
    pub priority: i32,
    pub nice: i32,
    pub threads: u32,
    /// Jiffies after boot the process started. With the pid, who the process is.
    pub start_time: u64,
    /// Pages.
    pub rss: u64,
}

/// Parses `stat`. The name is in parentheses and may hold spaces and parentheses, so the fields
/// are counted from the last `)`.
pub fn parse_pid_stat(text: &str) -> Option<PidStat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close < open {
        return None;
    }
    let pid = text[..open].trim().parse().ok()?;
    let f: Vec<&str> = text[close + 1..].split_whitespace().collect();
    // f[0] is field 3 of the man page
    let n = |i: usize| -> Option<i64> { f.get(i)?.parse().ok() };
    Some(PidStat {
        pid,
        name: plain(&text[open + 1..close]),
        state: f.first()?.chars().next()?,
        ppid: n(1)? as u32,
        flags: n(6)? as u64,
        utime: n(11)? as u64,
        stime: n(12)? as u64,
        priority: n(15)? as i32,
        nice: n(16)? as i32,
        threads: n(17)? as u32,
        start_time: n(19)? as u64,
        rss: n(21)?.max(0) as u64,
    })
}

/// The real and effective uid of `status`.
pub fn parse_status_uid(text: &str) -> Option<(u32, u32)> {
    let l = text.lines().find_map(|l| l.strip_prefix("Uid:"))?;
    let mut it = l.split_whitespace().map(|n| n.parse::<u32>());
    Some((it.next()?.ok()?, it.next()?.ok()?))
}

/// `read_bytes` and `write_bytes` of `io` (what reached a disk, not what was `read(2)`).
pub fn parse_io(text: &str) -> Option<(u64, u64)> {
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k))
            .and_then(|v| v.trim().parse::<u64>().ok())
    };
    Some((get("read_bytes:")?, get("write_bytes:")?))
}

/// A process's own words, made safe to show in a row: it can call itself anything, line breaks
/// and direction marks included. Joiners stay, since file names in arguments need them.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}' => '\u{fffd}',
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect()
}

/// `cmdline`: arguments separated by NULs, each on one line.
pub fn parse_cmdline(raw: &[u8]) -> Vec<String> {
    raw.split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| plain(&String::from_utf8_lossy(a).replace('\n', " ")))
        .collect()
}

/// `Pss:` of `smaps_rollup`, KiB.
pub fn parse_pss(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("Pss:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// A GPU's share by one process.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcGpu {
    /// Busy share of its busiest engine, 0..1 of one GPU.
    pub busy: f32,
    /// Per engine (`gfx`, `compute`, `enc`), 0..1.
    pub engines: BTreeMap<String, f32>,
    /// KiB.
    pub vram: u64,
    pub gtt: u64,
    /// The `GpuInfo.pci` of the device it uses most.
    pub pci: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcIo {
    pub read_bps: f64,
    pub write_bps: f64,
    pub read_total: u64,
    pub write_total: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    /// With the pid, identifies the process: a reused pid has another one. Jiffies after boot.
    pub start_time: u64,
    pub uid: u32,
    /// The `comm` name, 15 characters at most.
    pub name: String,
    /// The command line; empty for kernel threads and zombies.
    pub cmdline: String,
    pub state: char,
    pub nice: i32,
    pub priority: i32,
    pub threads: u32,
    /// Share of one core since the last sample (2.0 is two cores busy).
    pub cpu: f32,
    /// CPU time used so far, seconds.
    pub cpu_time: f64,
    /// Resident memory, KiB.
    pub rss: u64,
    pub io: Option<ProcIo>,
    pub gpu: Option<ProcGpu>,
    pub unit: Option<Unit>,
    pub kernel: bool,
}

/// What stays the same, or nearly, while a process runs.
struct Fixed {
    start_time: u64,
    uid: u32,
    cmdline: String,
    unit: Option<Unit>,
    /// The sample number the cgroup and uid were read in.
    refreshed: u64,
}

struct Prev {
    start_time: u64,
    ticks: u64,
    io: Option<(u64, u64)>,
}

/// DRM fds of a process and the last readings of its clients.
#[derive(Default)]
struct DrmState {
    fds: Vec<u32>,
    scanned: u64,
    prev: HashMap<(String, u64), DrmClient>,
}

/// What to read for each process besides `stat`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcOptions {
    /// `io`: disk read and write per process.
    pub io: bool,
    /// DRM fdinfo: GPU use per process.
    pub gpu: bool,
}

/// How often (in samples) the cgroup and uid of a process are read again, and the fds of
/// a process that had no GPU are scanned again.
const REFRESH: u64 = 10;

pub(crate) struct Table {
    prev: HashMap<u32, Prev>,
    fixed: HashMap<u32, Fixed>,
    drm: HashMap<u32, DrmState>,
    at: Option<std::time::Instant>,
    n: u64,
    tck: f64,
    page_kib: u64,
    buf: String,
}

impl Table {
    pub(crate) fn new() -> Self {
        // SAFETY: sysconf has no preconditions.
        let (tck, page) = unsafe {
            (
                libc::sysconf(libc::_SC_CLK_TCK),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        Self {
            prev: HashMap::new(),
            fixed: HashMap::new(),
            drm: HashMap::new(),
            at: None,
            n: 0,
            tck: if tck > 0 { tck as f64 } else { 100. },
            page_kib: if page > 0 { page as u64 / 1024 } else { 4 },
            buf: String::new(),
        }
    }

    fn read_into(&mut self, path: &Path) -> Option<&str> {
        self.buf.clear();
        std::fs::File::open(path)
            .ok()?
            .read_to_string(&mut self.buf)
            .ok()?;
        Some(&self.buf)
    }

    /// The processes now. Cheap per process: one `stat` read, and for a process this table
    /// hasn't seen (or every tenth sample) its cmdline, uid and cgroup.
    pub(crate) fn sample(&mut self, roots: &Roots, opts: ProcOptions) -> Vec<Process> {
        let now = std::time::Instant::now();
        let dt = self
            .at
            .map(|t| now.duration_since(t))
            .unwrap_or_default()
            .as_secs_f64();
        self.at = Some(now);
        self.n += 1;
        let n = self.n;
        let mut out = Vec::new();
        let mut alive: Vec<u32> = Vec::new();

        let Ok(dir) = std::fs::read_dir(&roots.proc) else {
            return out;
        };
        let pids: Vec<u32> = dir
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect();
        for pid in pids {
            let pdir = roots.proc.join(pid.to_string());
            let Some(text) = self.read_into(&pdir.join("stat")) else {
                continue;
            };
            let Some(st) = parse_pid_stat(text) else {
                continue;
            };
            alive.push(pid);
            let kernel = st.flags & PF_KTHREAD != 0 || pid == 2;

            // who: new, reused (another start time) or due for a refresh
            let stale = self
                .fixed
                .get(&pid)
                .is_none_or(|f| f.start_time != st.start_time || n - f.refreshed >= REFRESH);
            let new = self.fixed.get(&pid).is_none_or(|f| f.start_time != st.start_time);
            if new {
                self.drm.remove(&pid);
            }
            if stale {
                let uid = self
                    .read_into(&pdir.join("status"))
                    .and_then(parse_status_uid)
                    .map(|u| u.0)
                    .unwrap_or(u32::MAX);
                let unit = self
                    .read_into(&pdir.join("cgroup"))
                    .and_then(cgroup::parse_cgroup)
                    .and_then(|c| cgroup::unit_of(&c));
                let cmdline = if new && !kernel {
                    std::fs::read(pdir.join("cmdline"))
                        .map(|raw| parse_cmdline(&raw).join(" "))
                        .unwrap_or_default()
                } else {
                    self.fixed
                        .get(&pid)
                        .map(|f| f.cmdline.clone())
                        .unwrap_or_default()
                };
                self.fixed.insert(
                    pid,
                    Fixed {
                        start_time: st.start_time,
                        uid,
                        cmdline,
                        unit,
                        refreshed: n,
                    },
                );
            }
            let (fixed_uid, cmdline, unit) = {
                let f = &self.fixed[&pid];
                (f.uid, f.cmdline.clone(), f.unit.clone())
            };
            let ticks = st.utime + st.stime;
            let prev = self
                .prev
                .get(&pid)
                .filter(|p| p.start_time == st.start_time)
                .map(|p| (p.ticks, p.io));
            let cpu = match prev {
                Some((pt, _)) if dt > 0. => (ticks.saturating_sub(pt) as f64 / self.tck / dt) as f32,
                _ => 0.,
            };

            let mut io = None;
            let mut io_counters = None;
            if opts.io
                && let Some((r, w)) = self.read_into(&pdir.join("io")).and_then(parse_io)
            {
                io_counters = Some((r, w));
                io = Some(match prev.and_then(|p| p.1) {
                    Some((pr, pw)) if dt > 0. => ProcIo {
                        read_bps: r.saturating_sub(pr) as f64 / dt,
                        write_bps: w.saturating_sub(pw) as f64 / dt,
                        read_total: r,
                        write_total: w,
                    },
                    _ => ProcIo {
                        read_total: r,
                        write_total: w,
                        ..Default::default()
                    },
                });
            }

            self.prev.insert(
                pid,
                Prev {
                    start_time: st.start_time,
                    ticks,
                    io: io_counters,
                },
            );
            let gpu = if opts.gpu && !kernel {
                self.gpu_of(roots, pid, dt)
            } else {
                None
            };
            out.push(Process {
                pid,
                ppid: st.ppid,
                start_time: st.start_time,
                uid: fixed_uid,
                name: st.name,
                cmdline,
                state: st.state,
                nice: st.nice,
                priority: st.priority,
                threads: st.threads,
                cpu,
                cpu_time: ticks as f64 / self.tck,
                rss: st.rss * self.page_kib,
                io,
                gpu,
                unit,
                kernel,
            });
        }
        // forget what went away
        self.prev.retain(|p, _| alive.contains(p));
        self.fixed.retain(|p, _| alive.contains(p));
        self.drm.retain(|p, _| alive.contains(p));
        out
    }

    /// GPU use of one process from its DRM fds. The fds are found by looking at the process's
    /// fd directory, which costs a `readlink` per fd: a process with a DRM fd is read from the
    /// fdinfo of just those fds every sample, one without is looked at again every tenth sample
    /// (staggered by pid, so the scans don't all land on one sample).
    fn gpu_of(&mut self, roots: &Roots, pid: u32, dt: f64) -> Option<ProcGpu> {
        let n = self.n;
        let pdir = roots.proc.join(pid.to_string());
        let st = self.drm.entry(pid).or_default();
        if st.scanned == 0 || (st.fds.is_empty() && (n + pid as u64).is_multiple_of(REFRESH)) {
            st.fds = scan_drm_fds(&pdir);
            st.scanned = n;
        }
        if st.fds.is_empty() {
            return None;
        }
        let mut clients: Vec<DrmClient> = Vec::new();
        let mut gone = false;
        st.fds.retain(|fd| {
            match read(pdir.join("fdinfo").join(fd.to_string())).and_then(|t| drm::parse(&t)) {
                Some(c) => {
                    if !clients
                        .iter()
                        .any(|o| o.pdev == c.pdev && o.client_id == c.client_id)
                    {
                        clients.push(c);
                    }
                    true
                }
                None => {
                    gone = true;
                    false
                }
            }
        });
        if gone {
            // an fd closed or was reused: look at the directory again next time
            st.scanned = 0;
        }
        if clients.is_empty() {
            return None;
        }
        let mut engines: BTreeMap<String, f32> = BTreeMap::new();
        let (mut vram, mut gtt) = (0, 0);
        let mut by_pdev: BTreeMap<String, u64> = BTreeMap::new();
        for c in &clients {
            vram += c.vram;
            gtt += c.gtt;
            *by_pdev.entry(c.pdev.clone()).or_default() += c.vram + c.gtt + 1;
            let key = (c.pdev.clone(), c.client_id);
            if let Some(p) = st.prev.get(&key)
                && dt > 0.
            {
                for (e, ns) in &c.engines {
                    let before = p.engines.get(e).copied().unwrap_or(*ns);
                    let share = ns.saturating_sub(before) as f64 / (dt * 1e9);
                    *engines.entry(e.clone()).or_default() += share as f32;
                }
                for (e, (cy, total)) in &c.cycles {
                    let (bc, bt) = p.cycles.get(e).copied().unwrap_or((*cy, *total));
                    let dtotal = total.saturating_sub(bt);
                    if dtotal > 0 {
                        *engines.entry(e.clone()).or_default() +=
                            cy.saturating_sub(bc) as f32 / dtotal as f32;
                    }
                }
            }
        }
        // remember these readings, and forget clients that closed
        st.prev = clients
            .iter()
            .map(|c| ((c.pdev.clone(), c.client_id), c.clone()))
            .collect();
        for v in engines.values_mut() {
            *v = v.clamp(0., 1.);
        }
        let busy = engines.values().copied().fold(0., f32::max);
        let pci = by_pdev
            .into_iter()
            .max_by_key(|(_, w)| *w)
            .map(|(p, _)| p)
            .unwrap_or_default();
        Some(ProcGpu {
            busy,
            engines,
            vram,
            gtt,
            pci,
        })
    }
}

/// The fds of a process that point at a DRM device (`/dev/dri/*`).
fn scan_drm_fds(pdir: &Path) -> Vec<u32> {
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(pdir.join("fd")) else {
        return v;
    };
    for e in rd.filter_map(|e| e.ok()) {
        let Some(fd) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        if let Ok(t) = std::fs::read_link(e.path())
            && t.starts_with("/dev/dri/")
        {
            v.push(fd);
        }
    }
    v.sort_unstable();
    v
}

/// `/etc/passwd` as uid → name.
pub struct Users(HashMap<u32, String>);

impl Users {
    pub fn load(roots: &Roots) -> Self {
        let text = read(roots.etc.join("passwd")).unwrap_or_default();
        Self::parse(&text)
    }

    pub fn parse(passwd: &str) -> Self {
        Self(
            passwd
                .lines()
                .filter_map(|l| {
                    let mut f = l.split(':');
                    let name = f.next()?;
                    let uid = f.nth(1)?.parse().ok()?;
                    Some((uid, name.to_owned()))
                })
                .collect(),
        )
    }

    /// The name, or the number when `passwd` doesn't have it.
    pub fn name(&self, uid: u32) -> String {
        self.0.get(&uid).cloned().unwrap_or_else(|| uid.to_string())
    }
}

/// The processes as a tree: `(depth, index into processes)` in display order, children after
/// their parent, each level sorted by pid. A process whose parent isn't in the list is a root.
pub fn tree(processes: &[Process]) -> Vec<(usize, usize)> {
    let by_pid: HashMap<u32, usize> = processes.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
    let mut children: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut roots = Vec::new();
    for (i, p) in processes.iter().enumerate() {
        match by_pid.get(&p.ppid) {
            Some(&parent) if processes[parent].pid != p.pid => children.entry(p.ppid).or_default().push(i),
            _ => roots.push(i),
        }
    }
    let key = |i: &usize| processes[*i].pid;
    roots.sort_by_key(key);
    let mut out = Vec::with_capacity(processes.len());
    let mut stack: Vec<(usize, usize)> = roots.into_iter().rev().map(|i| (0, i)).collect();
    while let Some((depth, i)) = stack.pop() {
        out.push((depth, i));
        if let Some(kids) = children.get_mut(&processes[i].pid) {
            kids.sort_by_key(key);
            stack.extend(kids.iter().rev().map(|k| (depth + 1, *k)));
        }
    }
    out
}

/// What the processes of one unit add up to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UnitUsage {
    /// `None` for the processes in no unit.
    pub unit: Option<Unit>,
    pub pids: Vec<u32>,
    pub cpu: f32,
    pub rss: u64,
    pub gpu: f32,
    pub vram: u64,
}

/// The processes grouped by unit, the busiest (by CPU) first.
pub fn by_unit(processes: &[Process]) -> Vec<UnitUsage> {
    let mut groups: Vec<UnitUsage> = Vec::new();
    for p in processes {
        let g = match groups
            .iter_mut()
            .find(|g| g.unit.as_ref().map(|u| &u.name) == p.unit.as_ref().map(|u| &u.name))
        {
            Some(g) => g,
            None => {
                groups.push(UnitUsage {
                    unit: p.unit.clone(),
                    ..Default::default()
                });
                groups.last_mut().unwrap()
            }
        };
        g.pids.push(p.pid);
        g.cpu += p.cpu;
        g.rss += p.rss;
        if let Some(gpu) = &p.gpu {
            g.gpu += gpu.busy;
            g.vram += gpu.vram;
        }
    }
    groups.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
    groups
}

/// More about one process, read when it is selected: too much to read for every one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Details {
    pub pid: u32,
    pub exe: Option<String>,
    pub cwd: Option<String>,
    pub args: Vec<String>,
    /// `NAME=value`, only where the process is the caller's (the kernel refuses others).
    pub environ: Vec<String>,
    /// `(fd, target)`.
    pub files: Vec<(u32, String)>,
    pub children: Vec<u32>,
    /// Proportional set size, KiB.
    pub pss: Option<u64>,
    /// The unit's cgroup limits: `(file, value)` of `cpu.max`, `cpu.weight`, `memory.max`,
    /// `memory.high`, `io.weight`, `pids.max`.
    pub limits: Vec<(String, String)>,
}

pub(crate) fn details(roots: &Roots, pid: u32, cgroup_root: &Path) -> Details {
    let pdir = roots.proc.join(pid.to_string());
    let link = |n: &str| {
        std::fs::read_link(pdir.join(n))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    };
    let mut d = Details {
        pid,
        exe: link("exe"),
        cwd: link("cwd"),
        args: std::fs::read(pdir.join("cmdline"))
            .map(|r| parse_cmdline(&r))
            .unwrap_or_default(),
        environ: std::fs::read(pdir.join("environ"))
            .map(|r| parse_cmdline(&r))
            .unwrap_or_default(),
        pss: read(pdir.join("smaps_rollup")).and_then(|t| parse_pss(&t)),
        ..Default::default()
    };
    for n in list(pdir.join("fd")) {
        if let (Ok(fd), Some(t)) = (n.parse::<u32>(), link(&format!("fd/{n}"))) {
            d.files.push((fd, t));
        }
    }
    d.files.sort();
    // the children are the entries of /proc whose ppid is this pid: `task/<pid>/children` lists
    // them when the kernel was built with it, else the table does the work
    if let Some(t) = read(pdir.join(format!("task/{pid}/children"))) {
        d.children = t.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    }
    if let Some(cg) = read(pdir.join("cgroup")).and_then(|t| cgroup::parse_cgroup(&t)) {
        let dir = cgroup_root.join(cg.trim_start_matches('/'));
        for f in [
            "cpu.max",
            "cpu.weight",
            "memory.max",
            "memory.high",
            "io.weight",
            "pids.max",
        ] {
            if let Some(v) = crate::fs::read_trim(dir.join(f)) {
                d.limits.push((f.to_owned(), v));
            }
        }
    }
    d
}

/// A CPU time as `1:02:03.4`.
pub fn format_cpu_time(seconds: f64) -> String {
    let d = Duration::from_secs_f64(seconds.max(0.));
    let (h, m, s) = (d.as_secs() / 3600, d.as_secs() / 60 % 60, d.as_secs() % 60);
    let tenth = d.subsec_millis() / 100;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{tenth}")
    } else {
        format!("{m}:{s:02}.{tenth}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "4242 (Web Content (x)) S 1 4242 4242 0 -1 4194560 12345 0 17 0 150 50 0 0 20 -2 12 0 987654 1073741824 5000 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 3 0 0 0 0 0\n";

    #[test]
    fn stat_with_parentheses_and_spaces_in_the_name() {
        let s = parse_pid_stat(STAT).unwrap();
        assert_eq!(s.pid, 4242);
        assert_eq!(s.name, "Web Content (x)");
        assert_eq!((s.state, s.ppid), ('S', 1));
        assert_eq!((s.utime, s.stime), (150, 50));
        assert_eq!((s.priority, s.nice, s.threads), (20, -2, 12));
        assert_eq!(s.start_time, 987654);
        assert_eq!(s.rss, 5000);
        assert_eq!(s.flags, 4194560);
    }

    #[test]
    fn a_process_can_not_rewrite_the_row_it_is_shown_in() {
        let s = parse_pid_stat(&STAT.replace("Web Content (x)", "ab\u{202e}c\nd\u{200b}e")).unwrap();
        assert_eq!(s.name, "ab\u{fffd}c\u{fffd}d\u{fffd}e");
        assert_eq!(s.start_time, 987654, "the fields after it still count");
        assert_eq!(
            parse_cmdline("sh\0-c\0a\nb\u{202e}c\0".as_bytes()),
            ["sh", "-c", "a b\u{fffd}c"]
        );
        // other scripts stay as they are
        assert_eq!(parse_cmdline("نام\0日本\0".as_bytes()), ["نام", "日本"]);
    }

    #[test]
    fn a_kernel_thread_has_the_flag() {
        let s = parse_pid_stat("2 (kthreadd) S 0 0 0 0 -1 2129984 0 0 0 0 0 0 0 0 20 0 1 0 5 0 0 18446744073709551615 0 0 0 0 0 0 0 2147483647 0 0 0 0 17 0 0 0 0 0 0\n").unwrap();
        assert!(s.flags & PF_KTHREAD != 0);
    }

    #[test]
    fn a_cut_stat_is_nothing() {
        assert!(parse_pid_stat("12 (x) S 1 2").is_none());
        assert!(parse_pid_stat("").is_none());
        assert!(parse_pid_stat("garbage").is_none());
    }

    #[test]
    fn status_io_cmdline_pss() {
        assert_eq!(
            parse_status_uid("Name:\tx\nUid:\t1000\t1001\t1000\t1000\n"),
            Some((1000, 1001))
        );
        assert_eq!(
            parse_io("rchar: 5\nwchar: 6\nread_bytes: 4096\nwrite_bytes: 8192\ncancelled_write_bytes: 0\n"),
            Some((4096, 8192))
        );
        assert_eq!(
            parse_cmdline(b"/bin/sh\0-c\0echo hi\0"),
            vec!["/bin/sh", "-c", "echo hi"]
        );
        assert!(parse_cmdline(b"").is_empty());
        assert_eq!(parse_pss("Rss: 10 kB\nPss: 7 kB\nPss_Anon: 3 kB\n"), Some(7));
    }

    #[test]
    fn passwd() {
        let u = Users::parse("root:x:0:0:root:/root:/bin/sh\nme:x:1000:100::/home/me:/bin/nu\n# no\n");
        assert_eq!(
            (u.name(0).as_str(), u.name(1000).as_str(), u.name(4).as_str()),
            ("root", "me", "4")
        );
    }

    fn proc(pid: u32, ppid: u32) -> Process {
        Process {
            pid,
            ppid,
            ..Default::default()
        }
    }

    #[test]
    fn tree_orders_children_after_parents() {
        let ps = vec![proc(5, 1), proc(1, 0), proc(3, 1), proc(4, 3), proc(9, 77)];
        let t: Vec<(usize, u32)> = tree(&ps).into_iter().map(|(d, i)| (d, ps[i].pid)).collect();
        assert_eq!(t, vec![(0, 1), (1, 3), (2, 4), (1, 5), (0, 9)]);
    }

    #[test]
    fn a_process_that_is_its_own_parent_does_not_loop() {
        let ps = vec![proc(1, 1)];
        assert_eq!(tree(&ps), vec![(0, 0)]);
    }

    #[test]
    fn units_add_up() {
        let unit = |n: &str| {
            Some(Unit {
                name: n.into(),
                kind: crate::cgroup::UnitKind::Service,
                user: None,
                cgroup: String::new(),
            })
        };
        let mk = |pid, u: Option<Unit>, cpu, rss| Process {
            pid,
            unit: u,
            cpu,
            rss,
            ..Default::default()
        };
        let g = by_unit(&[
            mk(1, unit("a.service"), 0.5, 10),
            mk(2, unit("b.service"), 1.5, 5),
            mk(3, unit("a.service"), 0.25, 20),
            mk(4, None, 0.1, 1),
        ]);
        assert_eq!(g[0].unit.as_ref().unwrap().name, "b.service");
        assert_eq!(g[1].pids, vec![1, 3]);
        assert_eq!((g[1].cpu, g[1].rss), (0.75, 30));
        assert!(g[2].unit.is_none());
    }

    #[test]
    fn cpu_time() {
        assert_eq!(format_cpu_time(3.25), "0:03.2");
        assert_eq!(format_cpu_time(3723.5), "1:02:03.5");
    }
}
