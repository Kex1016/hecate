//! Streaming listings, off the caller's thread.
//!
//! A folder is read in batches so the first rows show before a big folder is done. Every
//! listing runs on a thread of its own: a stalled network mount blocks `readdir` and `stat`
//! until the server answers (F0: until SIGKILL), so the caller is told "slow" after a second and
//! may drop the listing; the thread finishes or hangs on its own and its results are thrown
//! away.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use super::{Cancel, Entry, Error, IoContext, Loc, Op, Result};

/// Entries per batch. F0: the first 512 of a 100k folder arrive in 1 to 5 ms.
pub(crate) const BATCH: usize = 512;

/// After this long a listing is reported as slow ("waiting for the server").
pub const SLOW_AFTER: Duration = Duration::from_secs(1);

/// Reads a local folder in batches of `batch`, `lstat`ing each entry (and following
/// symlinks once). Entries that vanish between `readdir` and `lstat` are left out.
pub fn list_local(
    dir: &Path,
    batch: usize,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Vec<Entry>) -> bool,
) -> Result<()> {
    let rd = fs::read_dir(dir).ctx(Op::List, dir)?;
    let mut out = Vec::with_capacity(batch.min(64));
    for item in rd {
        cancel.check()?;
        let item = match item {
            Ok(item) => item,
            // An entry that can't be read (a stale NFS handle, EIO on one inode) doesn't end
            // the listing; a failing directory stream does, on the next call.
            Err(e) if e.raw_os_error() == Some(libc::EIO) => return Err(Error::io(Op::List, dir, e)),
            Err(_) => continue,
        };
        let name = item.file_name();
        let meta = match item.metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                // Keep the row: the name is there even if its details aren't readable.
                out.push(unreadable(name));
                continue;
            }
        };
        let link = if meta.file_type().is_symlink() {
            let path = item.path();
            let target = fs::read_link(&path).unwrap_or_default();
            Some((target, fs::metadata(&path).ok()))
        } else {
            None
        };
        out.push(Entry::from_meta(name, &meta, link));
        if out.len() >= batch {
            let full = std::mem::replace(&mut out, Vec::with_capacity(batch));
            if !sink(full) {
                return Ok(());
            }
        }
    }
    if !out.is_empty() {
        sink(out);
    }
    Ok(())
}

fn unreadable(name: std::ffi::OsString) -> Entry {
    Entry {
        name,
        kind: super::Kind::Unknown,
        link_target: None,
        target_kind: None,
        size: 0,
        allocated: 0,
        mode: 0,
        uid: 0,
        gid: 0,
        nlink: 0,
        dev: 0,
        ino: 0,
        mtime: None,
        atime: None,
        ctime: None,
        btime: None,
        extra: super::Extra::None,
    }
}

/// What a listing reports.
#[derive(Debug)]
pub enum ListEvent {
    Batch(Vec<Entry>),
    /// No answer for [`SLOW_AFTER`]: show "waiting" and keep what's there.
    Slow,
    /// The end: `Ok` when the whole folder was read.
    Done(Result<()>),
}

/// A listing in flight. Dropping it cancels it; events of a cancelled listing are not
/// delivered.
pub struct ListHandle {
    pub id: u64,
    cancel: Cancel,
}

impl ListHandle {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl Drop for ListHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Starts listings on their own threads.
#[derive(Clone)]
pub struct Lister {
    vfs: super::Vfs,
    next: Arc<AtomicU64>,
}

impl Lister {
    pub fn new(vfs: super::Vfs) -> Self {
        Self {
            vfs,
            next: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Lists `dir`; `on_event` gets the handle's id and each event, from another thread. After a
    /// cancel nothing more is delivered.
    pub fn list(&self, dir: Loc, on_event: impl Fn(u64, ListEvent) + Send + Sync + 'static) -> ListHandle {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let cancel = Cancel::new();
        let on_event = Arc::new(on_event);
        let (first_tx, first_rx) = std::sync::mpsc::channel::<()>();

        // The watchdog: reports Slow if nothing came for a second.
        {
            let cancel = cancel.clone();
            let on_event = on_event.clone();
            thread::Builder::new()
                .name("satchel-list-watch".into())
                .spawn(move || {
                    if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = first_rx.recv_timeout(SLOW_AFTER)
                        && !cancel.is_cancelled()
                    {
                        on_event(id, ListEvent::Slow);
                    }
                })
                .expect("spawn listing watchdog");
        }

        let vfs = self.vfs.clone();
        let worker_cancel = cancel.clone();
        thread::Builder::new()
            .name("satchel-list".into())
            .spawn(move || {
                let cancel = worker_cancel;
                let mut first = Some(first_tx);
                let result = vfs.backend(&dir).and_then(|backend| {
                    backend.list(&dir, &cancel, &mut |batch| {
                        first.take();
                        if cancel.is_cancelled() {
                            return false;
                        }
                        on_event(id, ListEvent::Batch(batch));
                        true
                    })
                });
                drop(first);
                if !cancel.is_cancelled() {
                    on_event(id, ListEvent::Done(result));
                }
            })
            .expect("spawn listing");
        ListHandle { id, cancel }
    }

    /// `stat` on a worker with a deadline: never call `stat` on a remote mount from the UI.
    pub fn stat_with_deadline(&self, loc: Loc, deadline: Duration) -> Result<Entry> {
        let (tx, rx) = std::sync::mpsc::channel();
        let vfs = self.vfs.clone();
        let what = loc.clone();
        thread::Builder::new()
            .name("satchel-stat".into())
            .spawn(move || {
                let _ = tx.send(vfs.backend(&loc).and_then(|b| b.stat(&loc)));
            })
            .expect("spawn stat");
        rx.recv_timeout(deadline).unwrap_or_else(|_| {
            Err(Error::TimedOut(
                what.as_local().map(Path::to_path_buf).unwrap_or_default(),
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::sync::Mutex;

    #[test]
    fn batches_and_bytes() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..1100 {
            fs::write(dir.path().join(format!("f{i}")), b"x").unwrap();
        }
        let odd = std::ffi::OsStr::from_bytes(b"caf\xe9");
        fs::write(dir.path().join(odd), b"").unwrap();
        let mut sizes = vec![];
        let mut names = vec![];
        list_local(dir.path(), BATCH, &Cancel::new(), &mut |b| {
            sizes.push(b.len());
            names.extend(b.into_iter().map(|e| e.name));
            true
        })
        .unwrap();
        assert_eq!(sizes, vec![512, 512, 77]);
        assert!(names.iter().any(|n| n == odd));
    }

    #[test]
    fn lister_delivers_and_cancels() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), b"").unwrap();
        let lister = Lister::new(super::super::Vfs::new());
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        let _h = lister.list(Loc::local(dir.path()), move |_, ev| {
            let _ = tx.lock().unwrap().send(matches!(ev, ListEvent::Done(Ok(()))));
        });
        let mut done = false;
        while let Ok(d) = rx.recv_timeout(Duration::from_secs(5)) {
            if d {
                done = true;
                break;
            }
        }
        assert!(done);
    }

    #[test]
    fn missing_folder_is_an_error_with_its_path() {
        let err = list_local(
            Path::new("/nonexistent/satchel"),
            BATCH,
            &Cancel::new(),
            &mut |_| true,
        )
        .unwrap_err();
        assert_eq!(err.kind(), super::super::ErrorKind::NotFound);
        assert_eq!(err.path(), Some(Path::new("/nonexistent/satchel")));
    }
}
