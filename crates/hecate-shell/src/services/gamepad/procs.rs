//! The user's processes, as the owner check needs them: who holds which pad node, the parent of
//! each, and (read only when asked) the command line and the Steam app id from the environment.
//!
//! Lists the user's own processes (`/proc/<pid>` owned by our uid; the rest can't be read
//! anyway) with one `stat` read each, and reads `/proc/<pid>/fd` only for the processes the
//! owner check asks about (the focused window's tree and processes sharing its app id), so a
//! check stays near a millisecond even with browsers holding thousands of descriptors.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// One process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proc {
    pub pid: i32,
    pub ppid: i32,
    /// `comm` (the kernel's 15-character name).
    pub comm: String,
}

/// A snapshot of the user's processes.
#[derive(Debug, Clone, Default)]
pub struct Table {
    pub root: PathBuf,
    pub procs: BTreeMap<i32, Proc>,
    /// The pad nodes to look for.
    pub nodes: HashSet<PathBuf>,
    holds: RefCell<HashMap<i32, BTreeSet<PathBuf>>>,
}

impl Table {
    /// List `root` (`/proc`) for processes owned by `uid`; `nodes` are the pad nodes that
    /// [`Table::holds`] looks for.
    pub fn scan(root: &Path, uid: u32, nodes: &HashSet<PathBuf>) -> Table {
        let mut procs = BTreeMap::new();
        if let Ok(entries) = fs::read_dir(root) {
            for e in entries.flatten() {
                let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else {
                    continue;
                };
                let dir = e.path();
                match fs::metadata(&dir) {
                    Ok(m) if m.uid() == uid => {}
                    _ => continue,
                }
                let Some((comm, ppid)) = stat(&dir) else {
                    continue;
                };
                procs.insert(pid, Proc { pid, ppid, comm });
            }
        }
        Table {
            root: root.to_owned(),
            procs,
            nodes: nodes.clone(),
            holds: RefCell::default(),
        }
    }

    /// The pad nodes `pid` holds open (read once, then cached).
    pub fn holds(&self, pid: i32) -> BTreeSet<PathBuf> {
        if let Some(h) = self.holds.borrow().get(&pid) {
            return h.clone();
        }
        let mut holds = BTreeSet::new();
        if !self.nodes.is_empty()
            && let Ok(fds) = fs::read_dir(self.root.join(pid.to_string()).join("fd"))
        {
            for fd in fds.flatten() {
                if let Ok(target) = fs::read_link(fd.path())
                    && self.nodes.contains(&target)
                {
                    holds.insert(target);
                }
            }
        }
        self.holds.borrow_mut().insert(pid, holds.clone());
        holds
    }

    pub fn get(&self, pid: i32) -> Option<&Proc> {
        self.procs.get(&pid)
    }

    /// `pid` and every process below it.
    pub fn subtree(&self, pid: i32) -> BTreeSet<i32> {
        self.subtree_without(pid, |_| false)
    }

    /// `pid` and every process below it, leaving out each one `cut` names with all below it
    /// (`pid` itself always stays).
    pub fn subtree_without(&self, pid: i32, cut: impl Fn(i32) -> bool) -> BTreeSet<i32> {
        let mut children: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
        for p in self.procs.values() {
            children.entry(p.ppid).or_default().push(p.pid);
        }
        let mut out = BTreeSet::new();
        let mut stack = vec![pid];
        while let Some(p) = stack.pop() {
            if (p == pid || !cut(p))
                && out.insert(p)
                && let Some(c) = children.get(&p)
            {
                stack.extend(c);
            }
        }
        out
    }

    /// Whether `pid` is `ancestor` or below it.
    pub fn descends_from(&self, mut pid: i32, ancestor: i32) -> bool {
        for _ in 0..64 {
            if pid == ancestor {
                return true;
            }
            match self.procs.get(&pid) {
                Some(p) if p.ppid > 0 && p.ppid != pid => pid = p.ppid,
                _ => return false,
            }
        }
        false
    }

    /// The command line, split on NULs.
    pub fn cmdline(&self, pid: i32) -> Vec<String> {
        fs::read(self.root.join(pid.to_string()).join("cmdline"))
            .map(|b| {
                b.split(|c| *c == 0)
                    .filter(|s| !s.is_empty())
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The executable's file name (from `exe`, else the command line's first word, else comm).
    pub fn exe_name(&self, pid: i32) -> String {
        let dir = self.root.join(pid.to_string());
        if let Ok(exe) = fs::read_link(dir.join("exe"))
            && let Some(n) = exe.file_name().and_then(OsStr::to_str)
        {
            return n.trim_end_matches(" (deleted)").to_owned();
        }
        if let Some(first) = self.cmdline(pid).first()
            && let Some(n) = first.rsplit(['/', '\\']).next()
            && !n.is_empty()
        {
            return n.to_owned();
        }
        self.procs.get(&pid).map(|p| p.comm.clone()).unwrap_or_default()
    }

    /// The Steam app id in its environment (`SteamAppId`, else `STEAM_COMPAT_APP_ID`), when it
    /// is set and not `0` (Steam's own Proton helpers carry 0).
    pub fn steam_app_id(&self, pid: i32) -> Option<String> {
        let env = fs::read(self.root.join(pid.to_string()).join("environ")).ok()?;
        let mut compat = None;
        for var in env.split(|c| *c == 0) {
            let var = String::from_utf8_lossy(var);
            if let Some(v) = var.strip_prefix("SteamAppId=") {
                if !v.is_empty() && v != "0" {
                    return Some(v.to_owned());
                }
            } else if let Some(v) = var.strip_prefix("STEAM_COMPAT_APP_ID=")
                && !v.is_empty()
                && v != "0"
            {
                compat = Some(v.to_owned());
            }
        }
        compat
    }

    /// Whether we can look inside it: listed (ours, readable) and not in a Flatpak or snap
    /// sandbox, whose game processes can hide behind a portal or a pid namespace.
    pub fn inspectable(&self, pid: i32) -> bool {
        if !self.procs.contains_key(&pid) {
            return false;
        }
        let cgroup = fs::read_to_string(self.root.join(pid.to_string()).join("cgroup")).unwrap_or_default();
        !(cgroup.contains("app-flatpak-") || cgroup.contains("snap."))
    }
}

/// `comm` and `ppid` from `/proc/<pid>/stat` (`comm` is in parentheses and may hold spaces).
fn stat(dir: &Path) -> Option<(String, i32)> {
    let s = fs::read_to_string(dir.join("stat")).ok()?;
    let open = s.find('(')?;
    let close = s.rfind(')')?;
    let comm = s[open + 1..close].to_owned();
    let mut rest = s[close + 1..].split_whitespace();
    let _state = rest.next()?;
    let ppid = rest.next()?.parse().ok()?;
    Some((comm, ppid))
}
