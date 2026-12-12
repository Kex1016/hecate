//! File operations beneath one folder, by descriptor. Every path is walked one component at a
//! time with `openat(O_NOFOLLOW | O_DIRECTORY)` from the folder's descriptor, and every file is
//! made with `*at` calls on the descriptor of its parent: a symlink, whether the archive made
//! it or someone swapped one in while we worked, is never followed. X1 found the engine's path
//! based operations can be steered that way; extraction is not.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{self as rfs, AtFlags, Mode, OFlags};
use rustix::io::Errno;

use super::IN_THE_WAY;
use crate::core::vfs::{Error, Op, Result};

/// Directory descriptors kept for reuse (entries usually come folder by folder).
const KEEP_FDS: usize = 64;

const DIR_FLAGS: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::RDONLY)
    .union(OFlags::CLOEXEC);

/// What is at a name, without following it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    Dir,
    /// A file, symlink or anything else that isn't a folder.
    Other,
}

pub(crate) struct Beneath {
    root: Arc<OwnedFd>,
    /// For messages only: what the root's path was when it was opened.
    path: PathBuf,
    fds: HashMap<PathBuf, Arc<OwnedFd>>,
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// A `.satchel-*.part` name, which listings and the trash know as ours.
pub(crate) fn temp_name() -> OsString {
    let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    OsString::from(format!(".satchel-{}-a{n}.part", std::process::id()))
}

fn in_the_way(path: &Path) -> Error {
    Error::unsupported(path, IN_THE_WAY)
}

fn single(name: &OsStr) -> bool {
    let mut c = Path::new(name).components();
    matches!((c.next(), c.next()), (Some(Component::Normal(n)), None) if n == name)
}

impl Beneath {
    /// Opens `dir`, the folder the user chose (a symlink to a folder is fine here: it's the
    /// user's own choice, not the archive's).
    pub fn open(dir: &Path) -> Result<Self> {
        let fd = rfs::open(
            dir,
            OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| Error::errno(Op::Open, dir, e))?;
        Ok(Beneath {
            root: Arc::new(fd),
            path: dir.to_path_buf(),
            fds: HashMap::new(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn shown(&self, rel: &Path) -> PathBuf {
        self.path.join(rel)
    }

    /// The folder `name` inside the root, as a new root.
    pub fn sub(&self, name: &OsStr) -> Result<Beneath> {
        let shown = self.path.join(name);
        let fd = rfs::openat(&*self.root, name, DIR_FLAGS, Mode::empty()).map_err(|e| match e {
            Errno::LOOP | Errno::NOTDIR => in_the_way(&shown),
            e => Error::errno(Op::Open, &shown, e),
        })?;
        Ok(Beneath {
            root: Arc::new(fd),
            path: shown,
            fds: HashMap::new(),
        })
    }

    fn remember(&mut self, rel: &Path, fd: Arc<OwnedFd>) {
        if self.fds.len() >= KEEP_FDS {
            self.fds.clear();
        }
        self.fds.insert(rel.to_path_buf(), fd);
    }

    /// The folder at `rel`, creating what's missing (mode 0700; the caller sets the real mode
    /// at the end). `created` gets each folder made, outermost first.
    pub fn mkdirs(&mut self, rel: &Path, created: &mut Vec<PathBuf>) -> Result<Arc<OwnedFd>> {
        self.walk(rel, Some(created))
    }

    /// The existing folder at `rel`.
    pub fn dir(&mut self, rel: &Path) -> Result<Arc<OwnedFd>> {
        self.walk(rel, None)
    }

    fn walk(&mut self, rel: &Path, mut created: Option<&mut Vec<PathBuf>>) -> Result<Arc<OwnedFd>> {
        if let Some(fd) = self.fds.get(rel) {
            return Ok(fd.clone());
        }
        let mut cur = self.root.clone();
        let mut at = PathBuf::new();
        for c in rel.components() {
            let Component::Normal(name) = c else {
                // callers pass safe paths only; anything else is a bug, not a path to follow
                return Err(in_the_way(&self.shown(rel)));
            };
            at.push(name);
            if let Some(fd) = self.fds.get(&at) {
                cur = fd.clone();
                continue;
            }
            let next = loop {
                match rfs::openat(&*cur, name, DIR_FLAGS, Mode::empty()) {
                    Ok(fd) => break fd,
                    Err(Errno::NOENT) if created.is_some() => {
                        match rfs::mkdirat(&*cur, name, Mode::from_raw_mode(0o700)) {
                            Ok(()) => created.as_deref_mut().unwrap().push(at.clone()),
                            Err(Errno::EXIST) => {}
                            Err(e) => return Err(Error::errno(Op::Mkdir, self.shown(&at), e)),
                        }
                    }
                    Err(Errno::LOOP | Errno::NOTDIR) => return Err(in_the_way(&self.shown(&at))),
                    Err(e) => return Err(Error::errno(Op::Open, self.shown(&at), e)),
                }
            };
            cur = Arc::new(next);
            self.remember(&at, cur.clone());
        }
        Ok(cur)
    }

    /// The root's own descriptor.
    pub fn root(&self) -> Arc<OwnedFd> {
        self.root.clone()
    }

    /// What is at `name` in `parent`, not following it.
    pub fn found(parent: &OwnedFd, name: &OsStr) -> Option<Found> {
        let st = rfs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        Some(if (st.st_mode & libc::S_IFMT) == libc::S_IFDIR {
            Found::Dir
        } else {
            Found::Other
        })
    }

    /// Removes `name` in `parent` and, for a folder, everything in it, never following a link.
    pub fn remove(parent: &OwnedFd, name: &OsStr, shown: &Path) -> Result<()> {
        match rfs::unlinkat(parent, name, AtFlags::empty()) {
            Ok(()) => return Ok(()),
            Err(Errno::ISDIR | Errno::PERM) => {}
            Err(Errno::NOENT) => return Ok(()),
            Err(e) => return Err(Error::errno(Op::Remove, shown, e)),
        }
        let dir = match rfs::openat(parent, name, DIR_FLAGS, Mode::empty()) {
            Ok(d) => d,
            Err(Errno::NOENT) => return Ok(()),
            Err(e) => return Err(Error::errno(Op::Remove, shown, e)),
        };
        let names: Vec<OsString> = {
            let dup = rustix::io::dup(&dir).map_err(|e| Error::errno(Op::List, shown, e))?;
            let mut d = rfs::Dir::new(dup).map_err(|e| Error::errno(Op::List, shown, e))?;
            let mut v = Vec::new();
            while let Some(ent) = d.read() {
                let ent = ent.map_err(|e| Error::errno(Op::List, shown, e))?;
                let n = ent.file_name().to_bytes();
                if n != b"." && n != b".." {
                    v.push(OsStr::from_bytes(n).to_os_string());
                }
            }
            v
        };
        for n in names {
            Self::remove(&dir, &n, &shown.join(&n))?;
        }
        rfs::unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(|e| Error::errno(Op::Remove, shown, e))
    }
}

/// A new file in `parent` with no name yet (`O_TMPFILE`), or with a temporary one when the
/// filesystem can't do that.
pub(crate) struct Staged {
    pub file: File,
    temp: Option<OsString>,
    parent: Arc<OwnedFd>,
}

impl Staged {
    pub fn new(parent: Arc<OwnedFd>, shown: &Path) -> Result<Self> {
        let flags = OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC;
        if let Ok(fd) = rfs::openat(&*parent, c".", flags, Mode::from_raw_mode(0o600)) {
            return Ok(Staged {
                file: File::from(fd),
                temp: None,
                parent,
            });
        }
        loop {
            let name = temp_name();
            let flags = OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            match rfs::openat(&*parent, &name, flags, Mode::from_raw_mode(0o600)) {
                Ok(fd) => {
                    return Ok(Staged {
                        file: File::from(fd),
                        temp: Some(name),
                        parent,
                    });
                }
                Err(Errno::EXIST) => continue,
                Err(e) => return Err(Error::errno(Op::Create, shown, e)),
            }
        }
    }

    /// Gives the file its name. Without `replace`, an existing name is an [`Error::Exists`].
    pub fn commit(mut self, name: &OsStr, replace: bool, shown: &Path) -> Result<()> {
        debug_assert!(single(name));
        let parent = self.parent.clone();
        let temp = match self.temp.take() {
            Some(t) => t,
            None if !replace => return link_anon(&self.file, &parent, name, shown),
            None => {
                // a name first, then one rename over the old file
                loop {
                    let t = temp_name();
                    match link_anon(&self.file, &parent, &t, shown) {
                        Ok(()) => break t,
                        Err(Error::Exists(_)) => continue,
                        Err(e) => return Err(e),
                    }
                }
            }
        };
        let r = if replace {
            rfs::renameat(&*parent, &temp, &*parent, name)
        } else {
            rfs::renameat_with(&*parent, &temp, &*parent, name, rfs::RenameFlags::NOREPLACE)
        };
        match r {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = rfs::unlinkat(&*parent, &temp, AtFlags::empty());
                Err(match e {
                    Errno::EXIST => Error::Exists(shown.to_path_buf()),
                    e => Error::errno(Op::Rename, shown, e),
                })
            }
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(t) = self.temp.take() {
            let _ = rfs::unlinkat(&*self.parent, &t, AtFlags::empty());
        }
    }
}

/// Links an `O_TMPFILE` file in at `name`: `AT_EMPTY_PATH` where allowed, else through
/// `/proc/self/fd` (which is how an unprivileged process gets there before Linux 6.10).
fn link_anon(file: &File, parent: &OwnedFd, name: &OsStr, shown: &Path) -> Result<()> {
    let r = match rfs::linkat(file.as_fd(), c"", parent, name, AtFlags::EMPTY_PATH) {
        Err(Errno::NOENT | Errno::PERM | Errno::INVAL) => {
            let proc = format!("/proc/self/fd/{}", file.as_raw_fd());
            rfs::linkat(rfs::CWD, proc.as_str(), parent, name, AtFlags::SYMLINK_FOLLOW)
        }
        r => r,
    };
    r.map_err(|e| match e {
        Errno::EXIST => Error::Exists(shown.to_path_buf()),
        e => Error::errno(Op::Link, shown, e),
    })
}

/// A symlink at `name` in `parent`; `replace` swaps it in with one rename.
pub(crate) fn symlink(
    parent: &OwnedFd,
    name: &OsStr,
    target: &OsStr,
    replace: bool,
    shown: &Path,
) -> Result<()> {
    if !replace {
        return rfs::symlinkat(target, parent, name).map_err(|e| match e {
            Errno::EXIST => Error::Exists(shown.to_path_buf()),
            e => Error::errno(Op::Link, shown, e),
        });
    }
    let t = loop {
        let t = temp_name();
        match rfs::symlinkat(target, parent, &t) {
            Ok(()) => break t,
            Err(Errno::EXIST) => continue,
            Err(e) => return Err(Error::errno(Op::Link, shown, e)),
        }
    };
    rfs::renameat(parent, &t, parent, name).map_err(|e| {
        let _ = rfs::unlinkat(parent, &t, AtFlags::empty());
        Error::errno(Op::Rename, shown, e)
    })
}

/// The process's umask, read without changing it (`umask(2)` can only set it).
pub(crate) fn umask() -> u32 {
    static UMASK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *UMASK.get_or_init(|| {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("Umask:"))
                    .and_then(|v| u32::from_str_radix(v.trim(), 8).ok())
            })
            .unwrap_or(0o022)
    })
}
