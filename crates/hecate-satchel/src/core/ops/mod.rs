//! The file operations themselves: what a task runs.
//!
//! The rules that keep data safe:
//!
//! - **Nothing is written under its final name until it is whole.** A file is copied into an
//!   unnamed `O_TMPFILE` inode in the destination folder (or, where the filesystem has none and
//!   for overwrites, a temporary sibling `.satchel-<pid>-<n>.part`), checked, given its
//!   permissions, times and attributes, and only then linked or renamed into place: without
//!   replacing anything unless the user chose "overwrite", in which case the rename replaces the
//!   old file in one step. A failed or cancelled copy leaves nothing; an unnamed one leaves
//!   nothing even after a crash.
//! - **A move across filesystems copies, checks, syncs and only then removes the source**, one
//!   file at a time, so at any moment every file exists whole in at least one place.
//! - **Deleting never follows a symlink**: trees are removed relative to open folder handles
//!   with `O_NOFOLLOW`, so a symlink swapped in during the walk can't send it elsewhere.
//! - Every step that can fail has a fault point ([`fault`]); the tests fail each one and check
//!   the rules above still hold.

pub mod bulk;
mod copy;
#[cfg(test)]
pub(crate) use copy::temp_files_in;
pub mod fault;
mod fsops;
pub mod names;
mod transfer;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod testutil;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub use copy::{CopyOpts, Reflink, Replace, Verify, copy_file, copy_special, copy_symlink, is_temp_name};
pub use fsops::{
    ModeSpec, chmod, chown, hardlink, mkdir, remove_at, remove_tree, rename, rename_noreplace, symlink,
    write_new_file,
};
pub use transfer::{
    Choice, Conflict, Done, INSIDE_ITSELF, Mode, Resolution, Transfer, TransferReport, lands_inside, measure,
    still,
};

use crate::core::vfs::{Cancel, Error, Op, Result};

/// Counters a running operation updates and a task's owner reads.
#[derive(Debug, Default)]
pub struct Progress {
    pub bytes_done: AtomicU64,
    pub bytes_total: AtomicU64,
    pub files_done: AtomicU64,
    pub files_total: AtomicU64,
    /// Bytes the destination has too few of for what was counted (0: it fits, or nobody knows).
    pub short_of: AtomicU64,
    current: Mutex<PathBuf>,
}

impl Progress {
    pub fn set_current(&self, path: &Path) {
        let mut c = self.current.lock().unwrap();
        c.clear();
        c.push(path);
    }

    pub fn current(&self) -> PathBuf {
        self.current.lock().unwrap().clone()
    }

    pub fn add_bytes(&self, n: u64) {
        self.bytes_done.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_file(&self) {
        self.files_done.fetch_add(1, Ordering::Relaxed);
    }
}

/// Pausing: operations wait at their next checkpoint while paused.
#[derive(Debug, Default)]
pub struct PauseGate {
    paused: Mutex<bool>,
    cv: Condvar,
}

impl PauseGate {
    pub fn set(&self, paused: bool) {
        *self.paused.lock().unwrap() = paused;
        self.cv.notify_all();
    }

    pub fn is_paused(&self) -> bool {
        *self.paused.lock().unwrap()
    }

    /// Blocks while paused; returns early when `cancel` is set.
    pub fn wait(&self, cancel: &Cancel) {
        let mut paused = self.paused.lock().unwrap();
        while *paused && !cancel.is_cancelled() {
            paused = self
                .cv
                .wait_timeout(paused, Duration::from_millis(100))
                .unwrap()
                .0;
        }
    }
}

/// What an operation gets from the task running it.
#[derive(Clone, Default)]
pub struct Ctx {
    pub cancel: Cancel,
    pub pause: Arc<PauseGate>,
    pub progress: Arc<Progress>,
    #[cfg(any(test, feature = "fault-injection"))]
    pub faults: Option<Arc<fault::Faults>>,
}

impl Ctx {
    pub fn new() -> Self {
        Self::default()
    }

    /// A context that shares a task's cancel flag, pause gate and counters.
    pub fn with(cancel: Cancel, pause: Arc<PauseGate>, progress: Arc<Progress>) -> Self {
        Self {
            cancel,
            pause,
            progress,
            #[cfg(any(test, feature = "fault-injection"))]
            faults: None,
        }
    }

    /// Between steps: waits while paused, then fails if cancelled.
    pub fn checkpoint(&self) -> Result<()> {
        if self.pause.is_paused() {
            self.pause.wait(&self.cancel);
        }
        self.cancel.check()
    }

    /// A fault point (see [`fault`]). Free in builds without fault injection.
    #[inline]
    pub fn fault(&self, point: fault::Point, path: &Path) -> Result<()> {
        #[cfg(any(test, feature = "fault-injection"))]
        if let Some(f) = &self.faults {
            return f.hit(point, path);
        }
        let _ = (point, path);
        Ok(())
    }
}

/// Errors after which a transfer can't usefully go on: the destination is full, read-only or
/// failing, or the user cancelled.
pub fn is_fatal(e: &Error) -> bool {
    use crate::core::vfs::ErrorKind::*;
    match e.kind() {
        NoSpace | ReadOnly | Cancelled => true,
        Io => matches!(
            e,
            Error::Io {
                op: Op::Write | Op::Create | Op::Sync | Op::Rename | Op::Mkdir,
                ..
            }
        ),
        _ => false,
    }
}
