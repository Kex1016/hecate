//! A process the helper is asked to act on, and the checks that it is the process the caller
//! meant.
//!
//! A pid alone is not who: the process may have exited and the number been given to another one
//! between the caller's list and the call. The caller sends the pid with the process's start time
//! (`starttime` of `/proc/<pid>/stat`, jiffies after boot), which together name one process. The
//! helper opens `/proc/<pid>` and a pidfd for it, then reads `stat` through the directory
//! descriptor (which belongs to the process it was opened for, and reads as `ESRCH` once that
//! process is gone) and compares the start time. Signals go out through the pidfd, which can't
//! reach any other process. `setpriority` and `ioprio_set` only take a pid or a thread id, so
//! for those the process and the thread (through the process's own `task` folder) are checked
//! again right before each call, and an id reused in that window of microseconds is the one
//! thing left; it takes a wrap of the whole pid space inside it.

use std::ffi::CStr;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use hecate_sysinfo::proc::parse_pid_stat;

/// `PF_KTHREAD` in `stat`'s flags.
const PF_KTHREAD: u64 = 0x0020_0000;

/// The signals Wisp offers. Anything else is refused.
pub const SIGNALS: [i32; 8] = [
    libc::SIGTERM,
    libc::SIGKILL,
    libc::SIGSTOP,
    libc::SIGCONT,
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// One process: the pid and the start time the caller saw it with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub pid: u32,
    pub start_time: u64,
}

/// Why nothing was done to a target. The first three are the caller's to expect.
#[derive(Debug, thiserror::Error)]
pub enum TargetError {
    /// The process is gone.
    #[error("process {0} is gone")]
    Gone(u32),
    /// The pid belongs to another process now.
    #[error("pid {0} is a different process than the one listed (started at {1}, not {2})")]
    Stale(u32, u64, u64),
    /// Not a process this helper acts on.
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Failed(#[from] io::Error),
}

impl TargetError {
    /// The code the D-Bus reply carries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Gone(_) => "gone",
            Self::Stale(..) => "stale",
            Self::Refused(_) => "refused",
            Self::Failed(_) => "failed",
        }
    }
}

/// A syscall's return value as a descriptor or the error it left in `errno`.
fn fd_or_errno(r: i64) -> io::Result<i32> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r as i32)
    }
}

fn read_at(dir: RawFd, name: &CStr) -> io::Result<String> {
    // SAFETY: `dir` is an open descriptor and `name` is NUL-terminated.
    let fd = unsafe { libc::openat(dir, name.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat gave us this descriptor and nothing else owns it.
    let mut f = unsafe { File::from_raw_fd(fd) };
    let mut s = String::new();
    f.read_to_string(&mut s)?;
    Ok(s)
}

/// A process the helper has checked, and the descriptors that keep the check true.
pub struct Verified {
    pub target: Target,
    dir: OwnedFd,
    pidfd: OwnedFd,
}

impl Verified {
    /// Checks that `target` is a live process of the kind this helper acts on and the one the
    /// caller meant.
    pub fn open(target: Target) -> Result<Self, TargetError> {
        let pid = target.pid;
        if pid <= 1 {
            return Err(TargetError::Refused(format!("pid {pid} is not offered")));
        }
        if pid == std::process::id() {
            return Err(TargetError::Refused("the helper does not act on itself".into()));
        }
        Self::check(target)
    }

    /// [`Verified::open`] past the pids that are never offered.
    fn check(target: Target) -> Result<Self, TargetError> {
        let Target { pid, start_time } = target;
        let path = std::ffi::CString::new(format!("/proc/{pid}")).expect("no NUL in a number");
        // SAFETY: `path` is NUL-terminated.
        let dir = unsafe { libc::open(path.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        if dir < 0 {
            return Err(gone_or(pid, io::Error::last_os_error()));
        }
        // SAFETY: open gave us this descriptor.
        let dir = unsafe { OwnedFd::from_raw_fd(dir) };
        // SAFETY: pidfd_open takes a pid and flags and returns a descriptor or -1.
        let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::c_int, 0 as libc::c_uint) };
        let pidfd = fd_or_errno(pidfd).map_err(|e| gone_or(pid, e))?;
        // SAFETY: the syscall gave us this descriptor.
        let pidfd = unsafe { OwnedFd::from_raw_fd(pidfd) };
        let v = Self { target, dir, pidfd };
        // after the pidfd: a process alive now was alive when the pidfd was opened, so the pidfd
        // is that process's
        let st = v.stat()?;
        if st.start_time != start_time {
            return Err(TargetError::Stale(pid, st.start_time, start_time));
        }
        if st.flags & PF_KTHREAD != 0 {
            return Err(TargetError::Refused(format!("{pid} is a kernel thread")));
        }
        Ok(v)
    }

    fn stat(&self) -> Result<hecate_sysinfo::proc::PidStat, TargetError> {
        let pid = self.target.pid;
        let text = read_at(self.dir.as_raw_fd(), c"stat").map_err(|e| gone_or(pid, e))?;
        parse_pid_stat(&text).ok_or(TargetError::Gone(pid))
    }

    /// That it is still the process: used right before each call that takes a bare pid.
    pub fn recheck(&self) -> Result<(), TargetError> {
        let st = self.stat()?;
        if st.start_time != self.target.start_time {
            return Err(TargetError::Stale(
                self.target.pid,
                st.start_time,
                self.target.start_time,
            ));
        }
        // a zombie takes no signal and has nothing to change
        if st.state == 'Z' || st.state == 'X' {
            return Err(TargetError::Gone(self.target.pid));
        }
        Ok(())
    }

    /// Sends `sig` through the pidfd.
    pub fn signal(&self, sig: i32) -> Result<(), TargetError> {
        if !SIGNALS.contains(&sig) {
            return Err(TargetError::Refused(format!("signal {sig} is not offered")));
        }
        // SAFETY: the pidfd is open; a null siginfo asks for the default.
        let r = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.pidfd.as_raw_fd(),
                sig,
                std::ptr::null::<libc::siginfo_t>(),
                0u32,
            )
        };
        if r == 0 {
            Ok(())
        } else {
            Err(gone_or(self.target.pid, io::Error::last_os_error()))
        }
    }

    /// The process's name, as it gave it itself (`comm`): for people, never for a decision.
    pub fn name(&self) -> Result<String, TargetError> {
        Ok(self.stat()?.name)
    }

    /// The start time of thread `tid`, looked up inside this process's `task` folder: `None` for
    /// a thread that has ended, whoever has its number now.
    fn thread_start(&self, tid: u32) -> Option<u64> {
        let path = std::ffi::CString::new(format!("task/{tid}/stat")).ok()?;
        let st = parse_pid_stat(&read_at(self.dir.as_raw_fd(), &path).ok()?)?;
        Some(st.start_time)
    }

    /// The threads of the process, each with its start time: `setpriority` and `ioprio_set` act
    /// on one thread each.
    fn threads(&self) -> Vec<(u32, u64)> {
        let dir = format!("/proc/self/fd/{}/task", self.dir.as_raw_fd());
        let mut v: Vec<(u32, u64)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
            .filter_map(|tid| Some((tid, self.thread_start(tid)?)))
            .collect();
        v.sort_unstable();
        v
    }

    /// Sets the nice value of every thread.
    pub fn renice(&self, nice: i32) -> Result<(), TargetError> {
        if !(-20..=19).contains(&nice) {
            return Err(TargetError::Refused(format!("nice {nice} is outside -20 to 19")));
        }
        self.each_thread(|tid| {
            // SAFETY: plain syscall wrapper.
            let r = unsafe { libc::setpriority(libc::PRIO_PROCESS, tid, nice) };
            (r == 0).then_some(()).ok_or_else(io::Error::last_os_error)
        })
    }

    /// Sets the I/O scheduling class (1 realtime, 2 best effort, 3 idle) and level (0 to 7) of
    /// every thread.
    pub fn set_ioprio(&self, class: u32, level: u32) -> Result<(), TargetError> {
        if !(1..=3).contains(&class) || level > 7 {
            return Err(TargetError::Refused(format!(
                "I/O class {class} level {level} is not one of classes 1 to 3 and levels 0 to 7"
            )));
        }
        let value = (class << 13) | level;
        self.each_thread(|tid| {
            // IOPRIO_WHO_PROCESS is 1
            // SAFETY: plain syscall.
            let r =
                unsafe { libc::syscall(libc::SYS_ioprio_set, 1, tid as libc::c_int, value as libc::c_int) };
            (r == 0).then_some(()).ok_or_else(io::Error::last_os_error)
        })
    }

    fn each_thread(&self, mut f: impl FnMut(u32) -> io::Result<()>) -> Result<(), TargetError> {
        let mut done = 0;
        let mut first_err = None;
        for (tid, start) in self.threads() {
            // both identities again, right before the call that takes a bare number
            self.recheck()?;
            if self.thread_start(tid) != Some(start) {
                continue;
            }
            match f(tid) {
                Ok(()) => done += 1,
                // a thread that ended in between is not a failure of the others
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {}
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        match (done, first_err) {
            (0, Some(e)) => Err(TargetError::Failed(e)),
            (0, None) => Err(TargetError::Gone(self.target.pid)),
            _ => Ok(()),
        }
    }
}

fn gone_or(pid: u32, e: io::Error) -> TargetError {
    if e.raw_os_error() == Some(libc::ESRCH) || e.kind() == io::ErrorKind::NotFound {
        TargetError::Gone(pid)
    } else {
        TargetError::Failed(e)
    }
}

/// The start time of a process now, for callers that built a [`Target`] by hand (tests, the
/// command line).
pub fn start_time_of(pid: u32) -> Option<u64> {
    parse_pid_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?).map(|s| s.start_time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A thread of this process that ends when told to.
    fn thread() -> (u32, mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        let (stop, wait) = mpsc::channel::<()>();
        let (tell, tid) = mpsc::channel();
        let h = std::thread::spawn(move || {
            // SAFETY: gettid has no preconditions.
            tell.send(unsafe { libc::gettid() } as u32).unwrap();
            let _ = wait.recv();
        });
        (tid.recv().unwrap(), stop, h)
    }

    #[test]
    fn a_thread_that_ended_since_the_listing_is_left_alone() {
        let pid = std::process::id();
        let me = Verified::check(Target {
            pid,
            start_time: start_time_of(pid).unwrap(),
        })
        .unwrap();
        let mut mine: Vec<_> = (0..3).map(|_| Some(thread())).collect();
        let tids: Vec<u32> = mine.iter().flatten().map(|t| t.0).collect();
        let mut called = Vec::new();
        me.each_thread(|tid| {
            if tids.contains(&tid) {
                called.push(tid);
                // The others end: their numbers may be anybody's from here on.
                for (other, stop, h) in mine.iter_mut().filter_map(|t| t.take_if(|t| t.0 != tid)) {
                    drop(stop);
                    h.join().unwrap();
                    while me.thread_start(other).is_some() {
                        std::thread::yield_now();
                    }
                }
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(called.len(), 1, "{called:?} of {tids:?}");
    }
}
