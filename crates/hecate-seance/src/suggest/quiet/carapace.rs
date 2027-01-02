//! carapace, which knows the subcommands and flags of most programs. For much of the rest it runs the
//! program, and that obeys the folder: `make` runs what stands in the Makefile.
//!
//! Here it can't. It is in no folder of anybody's and has a `PATH` with nothing on it, and the kernel refuses it new
//! processes and the network, so not even a program it knows by its whole name can be started. Where it
//! would have needed one it says which, and the list can offer to ask that.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde::Deserialize;
use serde_json::Value;

use crate::suggest::Kind;
use crate::widget::fresh_start;

/// How long carapace is waited for. It takes some 30 ms, and longer when it has to come from the disk.
/// Tests share the machine with many others.
pub const LIMIT: Duration = Duration::from_millis(if cfg!(test) { 4000 } else { 1500 });
/// Bytes of an answer.
const MOST: usize = 2 << 20;
/// Answers that are kept, and for how long: while a word is typed, and for going back to one.
const KEPT: usize = 16;
const FRESH: Duration = Duration::from_secs(20);
/// Bytes of memory for carapace, which needs some 50 MB.
const MEMORY: u64 = 1 << 30;
/// Its `PATH`. An empty one means the folder it is in, to some programs.
const NOWHERE: &str = "/dev/null";
/// What it is told about the person. The rest of the environment stays here.
const ENV: [&str; 6] = [
    "HOME",
    "USER",
    "LANG",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub text: String,
    pub about: String,
    pub kind: Kind,
    pub space: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub found: Vec<Found>,
    /// The program that it couldn't start.
    pub only: Option<String>,
}

/// What is asked, and of whom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// The `PATH` that it is on.
    pub path: OsString,
    env: Vec<(&'static str, OsString)>,
    words: Vec<String>,
}

static ANSWERS: Mutex<VecDeque<(Question, Instant, Arc<Answer>)>> = Mutex::new(VecDeque::new());

impl Question {
    /// `None` for a program it can't know. `words` are the program's name and what
    /// stands before the typed word, `None` for one that only the shell can work out.
    ///
    /// Of `word`, the typed one, only the beginning that decides what fits is asked about. So the next
    /// letter needs no new answer, and what is typed isn't in the list of processes for all to read.
    pub fn new(words: &[Option<String>], word: &str, env: &[(OsString, OsString)]) -> Option<Question> {
        let (program, words) = words.split_first()?;
        let var = |name: &str| match env.iter().rev().find(|(n, _)| n == name) {
            Some((_, value)) => Some(value.clone()),
            None => std::env::var_os(name),
        };
        let start = match word.split_once('=') {
            _ if !word.starts_with('-') => "",
            Some((flag, _)) => &word[..flag.len() + 1],
            None => "-",
        };
        Some(Question {
            path: var("PATH")?,
            env: ENV.iter().filter_map(|name| Some((*name, var(name)?))).collect(),
            words: [name(program.as_deref()?)?.to_owned()]
                .into_iter()
                .chain(words.iter().map(|w| w.clone().unwrap_or_else(|| "_".into())))
                .chain([start.to_owned()])
                .collect(),
        })
    }

    /// The answer, if it is known already.
    pub fn known(&self) -> Option<Arc<Answer>> {
        let mut answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
        answers.retain(|(_, since, _)| since.elapsed() < FRESH);
        answers
            .iter()
            .find(|(q, ..)| q == self)
            .map(|(.., answer)| answer.clone())
    }

    pub fn ask(self, given_up: &AtomicBool) -> Option<Arc<Answer>> {
        let answer = Arc::new(read(&self.run(given_up)?, &self.words[0])?);
        let mut answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
        answers.truncate(KEPT - 1);
        answers.push_front((self, Instant::now(), answer.clone()));
        Some(answer)
    }

    fn run(&self, given_up: &AtomicBool) -> Option<Vec<u8>> {
        let mut command = Command::new(carapace(&self.path)?);
        command
            .args([&self.words[0], "export"])
            .args(&self.words)
            .env_clear()
            .env("PATH", NOWHERE)
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // SAFETY: between fork and exec only system calls are made, and nothing is allocated.
        unsafe {
            command.pre_exec(|| {
                fresh_start();
                cage::close()
            });
        }
        let started = command.spawn();
        let mut child = Ended(started.inspect_err(|e| tracing::debug!("carapace: {e}")).ok()?);
        let mut out = child.0.stdout.take()?;
        let mut read = vec![];
        let mut part = [0; 16 << 10];
        let tick = Timespec {
            tv_sec: 0,
            tv_nsec: 10_000_000,
        };
        while !given_up.load(Relaxed) && read.len() < MOST {
            match poll(&mut [PollFd::new(&out, PollFlags::IN)], Some(&tick)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                Ok(_) => {}
                Err(_) => return None,
            }
            match out.read(&mut part) {
                Ok(0) => return Some(read),
                Ok(n) => read.extend(&part[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
        None
    }
}

/// Doesn't outlive its use.
struct Ended(Child);

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// carapace on this `PATH`. A part that isn't a whole path means the folder the shell is in, so it
/// doesn't count.
fn carapace(path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("carapace"))
        .find(|file| {
            file.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

/// The name carapace knows a program by. Its own options start with a dash and its own commands with an
/// underscore, and a program with a path from here is the folder's.
pub fn name(program: &str) -> Option<&str> {
    let name = match program.starts_with('/') {
        true => Path::new(program).file_name()?.to_str()?,
        false => program,
    };
    let fits = |c: char| c.is_ascii_alphanumeric() || "._+-".contains(c);
    (name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(fits)).then_some(name)
}

#[derive(Deserialize)]
struct Export {
    #[serde(default)]
    messages: Option<Vec<String>>,
    /// Letters that no space follows, or `*` for all.
    #[serde(default)]
    nospace: String,
    values: Option<Vec<Value>>,
}

#[derive(Deserialize)]
struct Row {
    value: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    tag: String,
}

/// What carapace said about the program `asked`.
fn read(export: &[u8], asked: &str) -> Option<Answer> {
    let export: Export = serde_json::from_slice(export)
        .inspect_err(|e| tracing::debug!("carapace's answer: {e}"))
        .ok()?;
    let found = export.values.unwrap_or_default().into_iter().filter_map(|row| {
        let row: Row = serde_json::from_value(row).ok()?;
        // those of the folder it is in, which isn't the shell's, and its own errors
        if matches!(&*row.tag, "files" | "directories" | "executables")
            || matches!(&*row.value, "" | "ERR" | "_")
        {
            return None;
        }
        Some(Found {
            kind: match &*row.tag {
                _ if row.value.starts_with('-') => Kind::Flag,
                tag if tag.ends_with("commands") => Kind::Program,
                _ => Kind::Value,
            },
            space: !export.nospace.contains('*') && !row.value.ends_with(|c| export.nospace.contains(c)),
            text: row.value,
            about: row.description,
        })
    });
    Some(Answer {
        found: found.collect(),
        only: export.messages.unwrap_or_default().iter().find_map(|message| {
            // it starts itself for some programs, and that is refused as well
            if message.starts_with("fork/exec ") {
                return Some(asked.to_owned());
            }
            let (program, _) = match message.strip_prefix("exec: \"") {
                Some(rest) => rest.split_once("\": executable file not found")?,
                // the words of carapace 1.7 for the same
                None => message.split_once(" resolves to executable in current directory")?,
            };
            name(program).filter(|name| *name == program).map(str::to_owned)
        }),
    })
}

/// What holds carapace. The kernel's filter counts for whatever the process turns into, so a script in
/// front of the real one may hand over to it.
mod cage {
    use std::io;
    use std::os::raw::c_ulong;

    use libc::{
        BPF_ABS, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_JSET, BPF_K, BPF_LD, BPF_RET, BPF_W, SECCOMP_RET_ALLOW,
        SECCOMP_RET_ERRNO, SECCOMP_RET_KILL_PROCESS, c_int, c_long, sock_filter, sock_fprog,
    };

    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xc000_00b7;
    /// From here on the numbers are those of x32, a second set for the same calls.
    const OTHER_NUMBERS: u32 = 0x4000_0000;

    // where these stand in what the filter is shown, the lower half of the first argument last
    const NUMBER: u32 = 0;
    const MACHINE: u32 = 4;
    const ARGUMENT: u32 = if cfg!(target_endian = "little") { 16 } else { 20 };

    const fn take(at: u32) -> sock_filter {
        step(BPF_LD | BPF_W | BPF_ABS, at, 0, 0)
    }

    const fn give(answer: u32) -> sock_filter {
        step(BPF_RET | BPF_K, answer, 0, 0)
    }

    const fn refuse(error: c_int) -> sock_filter {
        give(SECCOMP_RET_ERRNO | error as u32)
    }

    /// Passes over the next step, unless what was taken is `value`.
    const fn only(value: u32) -> sock_filter {
        step(BPF_JMP | BPF_JEQ | BPF_K, value, 0, 1)
    }

    const fn call(number: c_long) -> sock_filter {
        only(number as u32)
    }

    const fn step(code: u32, k: u32, jt: u8, jf: u8) -> sock_filter {
        sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        }
    }

    #[cfg(target_arch = "x86_64")]
    const FORKS: [c_long; 2] = [libc::SYS_fork, libc::SYS_vfork];
    // there is only `clone`
    #[cfg(target_arch = "aarch64")]
    const FORKS: [c_long; 2] = [libc::SYS_clone3; 2];

    static FILTER: [sock_filter; 21] = [
        take(MACHINE),
        step(BPF_JMP | BPF_JEQ | BPF_K, ARCH, 1, 0),
        give(SECCOMP_RET_KILL_PROCESS),
        take(NUMBER),
        step(BPF_JMP | BPF_JGE | BPF_K, OTHER_NUMBERS, 0, 1),
        refuse(libc::ENOSYS),
        // its flags are out of sight; without it `clone` is used, as on an older kernel
        call(libc::SYS_clone3),
        refuse(libc::ENOSYS),
        call(FORKS[0]),
        refuse(libc::EPERM),
        call(FORKS[1]),
        refuse(libc::EPERM),
        call(libc::SYS_socket),
        refuse(libc::EPERM),
        // could open sockets out of the filter's sight
        call(libc::SYS_io_uring_setup),
        refuse(libc::EPERM),
        step(BPF_JMP | BPF_JEQ | BPF_K, libc::SYS_clone as u32, 0, 3),
        take(ARGUMENT),
        // a thread is fine
        step(BPF_JMP | BPF_JSET | BPF_K, libc::CLONE_THREAD as u32, 1, 0),
        refuse(libc::EPERM),
        give(SECCOMP_RET_ALLOW),
    ];

    /// Without all of this carapace isn't started. For `pre_exec`: it makes only system calls.
    pub fn close() -> io::Result<()> {
        let done = |result: c_int| match result {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        };
        let limit = |what, most| {
            let most = libc::rlimit {
                rlim_cur: most,
                rlim_max: most,
            };
            // SAFETY: the limit lives as long as the call.
            done(unsafe { libc::setrlimit(what, &most) })
        };
        limit(libc::RLIMIT_DATA, super::MEMORY)?;
        limit(libc::RLIMIT_CORE, 0)?;
        limit(libc::RLIMIT_CPU, super::LIMIT.as_secs() + 1)?;
        let filter = sock_fprog {
            len: FILTER.len() as u16,
            filter: FILTER.as_ptr().cast_mut(),
        };
        // SAFETY: plain system calls. The kernel only reads the filter, which is a static.
        unsafe {
            // ends with the thread that waits for it
            done(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as c_ulong))?;
            done(libc::prctl(
                libc::PR_SET_NO_NEW_PRIVS,
                1 as c_ulong,
                0 as c_ulong,
                0 as c_ulong,
                0 as c_ulong,
            ))?;
            done(libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER as c_ulong,
                &raw const filter,
            ))
        }
    }
}
