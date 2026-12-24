//! The program's end: a pseudo terminal with a program in it.

use std::ffi::OsStr;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use rustix::fs::{Mode, OFlags, fcntl_getfl, fcntl_setfl, open};
use rustix::process::{Pid, PidfdFlags, Signal, ioctl_tiocsctty, kill_process_group, pidfd_open, setsid};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{InputModes, OptionalActions, Winsize, tcgetattr, tcgetpgrp, tcsetattr, tcsetwinsize};

use super::frame::Size;
use super::term::{Options, Program, StartError};

/// What other terminals leave in the environment. A program that finds it talks to a terminal it
/// isn't in when Seance was started from one of them.
const NOT_OURS: [&str; 15] = [
    "COLUMNS",
    "LINES",
    "TERMCAP",
    "TERMINFO",
    "WINDOWID",
    "VTE_VERSION",
    "KITTY_WINDOW_ID",
    "KITTY_PID",
    "KITTY_PUBLIC_KEY",
    "KITTY_LISTEN_ON",
    "KITTY_INSTALLATION_DIR",
    "GHOSTTY_RESOURCES_DIR",
    "GHOSTTY_BIN_DIR",
    "GHOSTTY_SHELL_FEATURES",
    "WEZTERM_PANE",
];

/// A program and the terminal device it runs on.
pub(super) struct Pty {
    pub master: Arc<OwnedFd>,
    pub child: Child,
    /// Readable once the program has ended.
    pub ended: OwnedFd,
}

impl Pty {
    pub fn start(options: &Options) -> Result<Pty, StartError> {
        let (program, args) = match &options.program {
            Program::Shell => (shell(options), &[][..]),
            Program::Command { program, args } => (program.clone(), &args[..]),
        };
        let failed = |error: io::Error| StartError {
            program: program.to_string_lossy().into_owned(),
            error,
        };

        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)
            .map_err(|e| failed(e.into()))?;
        let slave = slave(&master).map_err(|e| failed(e.into()))?;
        resize(master.as_fd(), options.size).map_err(|e| failed(e.into()))?;

        let mut command = Command::new(&program);
        command.args(args);
        let env = options.env.iter().map(|(k, v)| (k, v));
        if options.clean {
            command.env_clear().envs(env.clone());
        }
        for name in NOT_OURS {
            command.env_remove(name);
        }
        command
            .env("TERM", &options.term)
            .env("COLORTERM", "truecolor")
            .env("TERM_PROGRAM", "seance")
            .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        if !options.clean {
            command.envs(env);
        }
        // A folder that has gone isn't the program's fault, and its error would read "no such file".
        if let Some(folder) = options.folder.as_ref().filter(|f| f.is_dir()) {
            command.current_dir(folder).env("PWD", folder);
        }
        let end = || slave.try_clone().map(Stdio::from);
        command
            .stdin(end().map_err(failed)?)
            .stdout(end().map_err(failed)?)
            .stderr(end().map_err(failed)?);
        // SAFETY: between fork and exec only system calls are made, and nothing is allocated.
        unsafe {
            command.pre_exec(|| {
                fresh_start();
                setsid()?;
                // SAFETY: standard input is the terminal, set up before this runs.
                ioctl_tiocsctty(BorrowedFd::borrow_raw(0))?;
                Ok(())
            });
        }
        let child = command.spawn().map_err(failed)?;
        let flags = fcntl_getfl(&master).map_err(|e| failed(e.into()))?;
        fcntl_setfl(&master, flags | OFlags::NONBLOCK).map_err(|e| failed(e.into()))?;
        let ended = pidfd_open(pid(&child), PidfdFlags::empty()).map_err(|e| failed(e.into()))?;
        Ok(Pty {
            master: Arc::new(master),
            child,
            ended,
        })
    }

    /// Tells the program and what runs in front that their terminal is gone, then lets go of it.
    ///
    /// What ignores the signal (`nohup`) lives on, as it asked to. The program is waited for on a
    /// thread of its own, so it doesn't stay behind as a zombie.
    pub fn close(self) {
        let Pty {
            master, mut child, ..
        } = self;
        let shell = pid(&child);
        let front = tcgetpgrp(&master).ok().filter(|p| *p != shell);
        for group in front.into_iter().chain([shell]) {
            let _ = kill_process_group(group, Signal::HUP);
            // a stopped program only hears the first once it goes on
            let _ = kill_process_group(group, Signal::CONT);
        }
        drop(master);
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("seance-reaper".into())
            .stack_size(64 * 1024)
            .spawn(move || child.wait());
    }
}

/// Lets go of what a new program would take over from this one and from whoever started it: ignored and
/// blocked signals, and open files other than its input, output and errors.
///
/// For [`pre_exec`](CommandExt::pre_exec): it makes only system calls, allocates nothing and can't fail. In a
/// process that goes on as it is, don't call it: files would be missing from its programs, and its signal
/// handlers would be gone.
pub fn fresh_start() {
    // A script's `seance &` ignores ctrl c, and `nohup` the hang-up. Both would last through every program.
    for signal in 1..=libc::SIGRTMAX() {
        // SAFETY: this is allowed after a fork. The two signals that can't be changed say no, and that is all.
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
    let mut none = MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: the set is filled by the first call before the second reads it.
    unsafe {
        libc::sigemptyset(none.as_mut_ptr());
        libc::sigprocmask(libc::SIG_SETMASK, none.as_ptr(), std::ptr::null_mut());
    }
    // They are closed by the exec and not here: the standard library tells through one of them if it fails.
    // SAFETY: only a mark is set, and no file is closed.
    unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3,
            libc::c_uint::MAX,
            libc::CLOSE_RANGE_CLOEXEC,
        )
    };
}

/// The shell of the user, as the login gave it.
fn shell(options: &Options) -> std::ffi::OsString {
    let given = options.env.iter().rev().find(|(name, _)| name == "SHELL");
    given
        .map(|(_, shell)| shell.clone())
        .or_else(|| std::env::var_os("SHELL"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into())
}

fn pid(child: &Child) -> Pid {
    Pid::from_child(child)
}

fn slave(master: &OwnedFd) -> rustix::io::Result<OwnedFd> {
    grantpt(master)?;
    unlockpt(master)?;
    let name = ptsname(master, Vec::new())?;
    let slave = open(
        name.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    // Backspace at a plain prompt (`cat`, a password) takes a whole letter away, not one byte of it.
    let mut modes = tcgetattr(&slave)?;
    modes.input_modes |= InputModes::IUTF8;
    tcsetattr(&slave, OptionalActions::Now, &modes)?;
    Ok(slave)
}

/// Tells the program how large its terminal is now.
pub(super) fn resize(master: BorrowedFd<'_>, size: Size) -> rustix::io::Result<()> {
    let cell = size.cell();
    tcsetwinsize(
        master,
        Winsize {
            ws_col: size.cols,
            ws_row: size.rows,
            ws_xpixel: size.cols.saturating_mul(cell.0),
            ws_ypixel: size.rows.saturating_mul(cell.1),
        },
    )
}

/// The program in front: the one that gets what is typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Front {
    pub pid: i32,
    /// Its short name. The program can choose it, so it is a claim like a title is.
    pub name: String,
    /// The user it runs as, 0 for root.
    pub uid: u32,
    /// It is the program the terminal was opened with, usually a shell at its prompt.
    pub first: bool,
}

pub(super) fn front(master: BorrowedFd<'_>, first: u32) -> Option<Front> {
    let pid = tcgetpgrp(master).ok()?.as_raw_nonzero().get();
    let folder = format!("/proc/{pid}");
    let name = std::fs::read(format!("{folder}/comm")).ok()?;
    let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&folder).ok()?);
    Some(Front {
        pid,
        name: super::plain(OsStr::from_bytes(&name).to_string_lossy().trim_end(), 64),
        uid,
        first: pid.unsigned_abs() == first,
    })
}

/// Reads what there is, up to the size of `into`. `Ok(0)` is "nothing now"; an error is the end.
pub(super) fn read(master: BorrowedFd<'_>, into: &mut [u8]) -> rustix::io::Result<usize> {
    loop {
        return match rustix::io::read(master, &mut *into) {
            Ok(0) => Err(rustix::io::Errno::IO),
            Err(rustix::io::Errno::INTR) => continue,
            Err(rustix::io::Errno::AGAIN) => Ok(0),
            other => other,
        };
    }
}

/// How much of `data` the terminal takes now.
pub(super) fn write(master: BorrowedFd<'_>, data: &[u8]) -> rustix::io::Result<usize> {
    loop {
        return match rustix::io::write(master, data) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(rustix::io::Errno::AGAIN) => Ok(0),
            other => other,
        };
    }
}

impl std::fmt::Debug for Pty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pty")
            .field("master", &self.master.as_raw_fd())
            .field("child", &self.child.id())
            .finish_non_exhaustive()
    }
}
