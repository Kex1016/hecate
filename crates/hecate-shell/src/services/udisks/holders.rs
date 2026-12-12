//! Who keeps a mount busy: the processes with their working directory, executable, root or an
//! open file under a mount point (what `fuser -m` and `lsof` find). Only what the user may
//! see: another user's processes are skipped, so a busy mount held by root can come back with
//! no names.

use std::path::Path;

/// A process holding a mount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    /// `comm`, the name the kernel shows (`dolphin`, `bash`).
    pub name: String,
}

/// The processes holding anything under any of `mounts`, by pid.
pub fn holders(mounts: &[String]) -> Vec<Holder> {
    holders_in(Path::new("/proc"), mounts)
}

pub fn holders_in(proc: &Path, mounts: &[String]) -> Vec<Holder> {
    let Ok(read) = std::fs::read_dir(proc) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in read.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let dir = entry.path();
        if holds(&dir, mounts) {
            let name = std::fs::read_to_string(dir.join("comm"))
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            out.push(Holder { pid, name });
        }
    }
    out.sort_by_key(|h| h.pid);
    out
}

fn under(target: &Path, mounts: &[String]) -> bool {
    mounts.iter().any(|m| target.starts_with(m))
}

fn holds(dir: &Path, mounts: &[String]) -> bool {
    for link in ["cwd", "exe", "root"] {
        if let Ok(t) = std::fs::read_link(dir.join(link))
            && under(&t, mounts)
        {
            return true;
        }
    }
    let Ok(fds) = std::fs::read_dir(dir.join("fd")) else {
        return false;
    };
    fds.flatten().any(|fd| {
        std::fs::read_link(fd.path())
            .map(|t| under(&t, mounts))
            .unwrap_or(false)
    })
}
