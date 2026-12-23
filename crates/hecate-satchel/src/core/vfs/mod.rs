//! Locations, entries and the backends that list them.
//!
//! A [`Loc`] is where something is: a local path (GVfs's FUSE mounts are local paths too), a
//! place in the trash, or a path inside an archive. A [`Backend`] lists, stats and reads one
//! kind of location; [`Vfs`] picks the backend. Names are bytes everywhere (`OsString`), so a
//! name that isn't UTF-8 lists, sorts and copies like any other.
//!
//! The archive explorer (F1c) plugs in through [`Vfs::set_archive`].

mod entry;
mod error;
pub mod gvfs;
mod list;
pub mod mounts;
pub mod sort;
pub mod watch;

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use entry::{Entry, Extra, Kind, extension};
pub use error::{Error, ErrorKind, IoContext, Op, Result};
pub use list::{ListEvent, ListHandle, Lister, list_local};

/// Opens a file to read it, only a regular one (links are followed). A named pipe nobody
/// writes to would hold the thread that opens it for good, and whoever fills a folder picks the
/// names in it: everything that reads a file because of its name or type opens it here.
pub fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    let meta = f.metadata()?;
    if meta.is_dir() {
        return Err(std::io::Error::from_raw_os_error(libc::EISDIR));
    }
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(f)
}

/// Where a file or folder is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Loc {
    /// A path on a mounted filesystem, GVfs's FUSE mounts included.
    Local(PathBuf),
    /// A place in the trash: empty for the trash itself (every trash folder merged), else the
    /// entry's id as [`crate::core::trash::TrashEntry::id`] gives it, then a path inside it.
    Trash(PathBuf),
    /// A path inside an archive (F1c). `archive` is where the archive itself is, so archives
    /// inside archives nest.
    Archive { archive: Box<Loc>, inner: PathBuf },
}

impl Loc {
    pub fn local(path: impl Into<PathBuf>) -> Self {
        Loc::Local(path.into())
    }

    pub fn trash_root() -> Self {
        Loc::Trash(PathBuf::new())
    }

    pub fn as_local(&self) -> Option<&Path> {
        match self {
            Loc::Local(p) => Some(p),
            _ => None,
        }
    }

    /// The location one level up, or `None` at a root.
    pub fn parent(&self) -> Option<Loc> {
        match self {
            Loc::Local(p) => p.parent().map(|p| Loc::Local(p.to_path_buf())),
            Loc::Trash(p) => {
                if p.as_os_str().is_empty() {
                    None
                } else {
                    Some(Loc::Trash(p.parent().map(Path::to_path_buf).unwrap_or_default()))
                }
            }
            Loc::Archive { archive, inner } => {
                if inner.as_os_str().is_empty() || inner == Path::new("/") {
                    archive.parent()
                } else {
                    Some(Loc::Archive {
                        archive: archive.clone(),
                        inner: inner.parent().map(Path::to_path_buf).unwrap_or_default(),
                    })
                }
            }
        }
    }

    pub fn join(&self, name: impl AsRef<OsStr>) -> Loc {
        let name = name.as_ref();
        match self {
            Loc::Local(p) => Loc::Local(p.join(name)),
            Loc::Trash(p) => Loc::Trash(p.join(name)),
            Loc::Archive { archive, inner } => Loc::Archive {
                archive: archive.clone(),
                inner: inner.join(name),
            },
        }
    }

    /// The last component, if there is one.
    pub fn name(&self) -> Option<&OsStr> {
        match self {
            Loc::Local(p) | Loc::Trash(p) => p.file_name(),
            Loc::Archive { archive, inner } => inner.file_name().or_else(|| archive.name()),
        }
    }
}

/// A flag a long call checks between steps. Cloning shares it.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// How a folder learns about changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    /// inotify: changes show within the debounce.
    Notify,
    /// FUSE and network filesystems, where inotify misses what the server changes: list again
    /// every few seconds.
    Poll,
    /// Nothing changes behind our back (the inside of an archive).
    None,
}

/// What a location allows and what costs too much there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// Files can be created, renamed and removed here (as far as we can tell without asking
    /// the disk).
    pub writable: bool,
    pub watch: WatchMode,
    /// A network or device mount: no thumbnails and no content sniffing by default, and every
    /// call may hang.
    pub remote: bool,
}

/// One kind of location.
pub trait Backend: Send + Sync {
    fn caps(&self, dir: &Loc) -> Caps;

    /// Lists `dir`, handing entries to `sink` in batches as they come. Stops early when the
    /// sink returns `false` or `cancel` is set.
    fn list(&self, dir: &Loc, cancel: &Cancel, sink: &mut dyn FnMut(Vec<Entry>) -> bool) -> Result<()>;

    fn stat(&self, loc: &Loc) -> Result<Entry>;

    /// Opens a file for reading (previews, copies out of an archive).
    fn read(&self, loc: &Loc) -> Result<Box<dyn Read + Send>>;
}

/// Local paths, GVfs's FUSE mounts included.
#[derive(Debug, Default)]
pub struct LocalBackend;

impl Backend for LocalBackend {
    fn caps(&self, dir: &Loc) -> Caps {
        let Loc::Local(path) = dir else {
            return Caps {
                writable: false,
                watch: WatchMode::None,
                remote: false,
            };
        };
        let mounts = mounts::Mounts::current();
        let mount = mounts.mount_for(path);
        let remote = mount.is_some_and(mounts::Mount::is_remote) || gvfs::is_gvfs_path(path);
        let polled = remote || mount.is_some_and(mounts::Mount::needs_polling);
        Caps {
            writable: !mount.is_some_and(|m| m.read_only),
            watch: if polled {
                WatchMode::Poll
            } else {
                WatchMode::Notify
            },
            remote,
        }
    }

    fn list(&self, dir: &Loc, cancel: &Cancel, sink: &mut dyn FnMut(Vec<Entry>) -> bool) -> Result<()> {
        let Loc::Local(path) = dir else {
            return Err(Error::unsupported(PathBuf::new(), "not a local path"));
        };
        list_local(path, list::BATCH, cancel, sink)
    }

    fn stat(&self, loc: &Loc) -> Result<Entry> {
        let Loc::Local(path) = loc else {
            return Err(Error::unsupported(PathBuf::new(), "not a local path"));
        };
        Entry::from_path(path)
    }

    fn read(&self, loc: &Loc) -> Result<Box<dyn Read + Send>> {
        let Loc::Local(path) = loc else {
            return Err(Error::unsupported(PathBuf::new(), "not a local path"));
        };
        Ok(Box::new(open_regular(path).ctx(Op::Open, path)?))
    }
}

/// Picks the backend for a location.
#[derive(Clone)]
pub struct Vfs {
    local: Arc<dyn Backend>,
    trash: Arc<dyn Backend>,
    archive: Option<Arc<dyn Backend>>,
}

impl Default for Vfs {
    fn default() -> Self {
        Self::new()
    }
}

impl Vfs {
    pub fn new() -> Self {
        Self {
            local: Arc::new(LocalBackend),
            trash: Arc::new(crate::core::trash::TrashBackend::new()),
            archive: None,
        }
    }

    /// Installs the archive explorer's backend (F1c).
    pub fn set_archive(&mut self, backend: Arc<dyn Backend>) {
        self.archive = Some(backend);
    }

    pub fn backend(&self, loc: &Loc) -> Result<&dyn Backend> {
        match loc {
            Loc::Local(_) => Ok(&*self.local),
            Loc::Trash(_) => Ok(&*self.trash),
            Loc::Archive { inner, .. } => self
                .archive
                .as_deref()
                .ok_or_else(|| Error::unsupported(inner, "archives aren't available")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;
    use crate::core::archive::Archives;
    use crate::core::meta::checksum::{Algo, Checksum, file_digest};
    use crate::core::mime::Mimes;

    /// A named pipe with nobody at the other end, named like the files that get opened by
    /// themselves: whatever reads one has to come back.
    #[test]
    fn a_pipe_is_never_waited_for() {
        let d = tempfile::tempdir().unwrap();
        let pipe = |name: &str| {
            let p = d.path().join(name);
            rustix::fs::mknodat(
                rustix::fs::CWD,
                &p,
                rustix::fs::FileType::Fifo,
                rustix::fs::Mode::from_raw_mode(0o600),
                0,
            )
            .unwrap();
            p
        };
        let (text, zip) = (pipe("notes.txt"), pipe("a.zip"));
        let link = d.path().join("link.txt");
        std::os::unix::fs::symlink(&text, &link).unwrap();
        let spool = d.path().join("spool");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for p in [&text, &link] {
                let e = open_regular(p).unwrap_err();
                assert_eq!(e.to_string(), "not a regular file");
                assert!(LocalBackend.read(&Loc::Local(p.clone())).is_err());
                assert!(file_digest(p, Algo::Md5, &Checksum::default()).is_err());
                Mimes::system().sniff(p, &Entry::from_path(p).unwrap());
            }
            let inside = Loc::Archive {
                archive: Box::new(Loc::Local(zip)),
                inner: PathBuf::new(),
            };
            let archives = Archives::with_spool_dir(spool);
            assert!(archives.list(&inside, &Cancel::default(), &mut |_| true).is_err());
            tx.send(()).unwrap();
        });
        rx.recv_timeout(Duration::from_secs(20))
            .expect("something waited for a pipe");
    }

    #[test]
    fn only_a_regular_file_opens() {
        let d = tempfile::tempdir().unwrap();
        let e = open_regular(d.path()).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EISDIR));
        std::fs::write(d.path().join("f"), "x").unwrap();
        std::os::unix::fs::symlink("f", d.path().join("l")).unwrap();
        let mut s = String::new();
        open_regular(&d.path().join("l"))
            .unwrap()
            .read_to_string(&mut s)
            .unwrap();
        assert_eq!(s, "x");
        assert!(open_regular(Path::new("/dev/null")).is_err());
    }
}
