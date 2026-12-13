//! Archives inside archives: the inner one is copied once into an unnamed temporary file (it
//! has no name, so it is gone when the last descriptor closes, even after a crash) and opened
//! from there, which gives zip and 7z the seeking they need.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rustix::fs as rfs;

use super::path::browse_path;
use super::{Archives, BOMB, Key, Opened, display, lib_error};
use crate::core::vfs::{Cancel, Error, IoContext, Loc, Op, Result};

/// Nested archives kept open.
const KEEP: usize = 8;

/// `$XDG_CACHE_HOME/hecate-satchel/archives`.
pub(crate) fn default_dir() -> PathBuf {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    cache.join("hecate-satchel/archives")
}

struct Spooled {
    loc: Loc,
    outer: Key,
    file: File,
    size: u64,
    root: crate::core::vfs::Entry,
}

pub(crate) struct Spools {
    dir: PathBuf,
    kept: Mutex<Vec<Spooled>>,
}

/// A new description of the same file, so two readers don't share an offset.
fn reopen(f: &File) -> io::Result<File> {
    File::open(format!("/proc/self/fd/{}", f.as_raw_fd())).or_else(|_| f.try_clone())
}

/// Whether `inner` is `outer` or inside it.
fn within(inner: &Loc, outer: &Loc) -> bool {
    inner == outer
        || match inner {
            Loc::Archive { archive, .. } => within(archive, outer),
            _ => false,
        }
}

impl Spools {
    pub fn new(dir: PathBuf) -> Self {
        Spools {
            dir,
            kept: Mutex::new(Vec::new()),
        }
    }

    fn temp(&self) -> Result<File> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .ctx(Op::Mkdir, &self.dir)?;
        let flags = rfs::OFlags::TMPFILE | rfs::OFlags::RDWR | rfs::OFlags::CLOEXEC;
        if let Ok(fd) = rfs::open(&self.dir, flags, rfs::Mode::from_raw_mode(0o600)) {
            return Ok(File::from(fd));
        }
        // no O_TMPFILE here: a name, removed at once
        for n in 0..100u32 {
            let p = self
                .dir
                .join(format!(".spool-{}-{}-{n}", std::process::id(), rand_suffix()));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&p)
            {
                Ok(f) => {
                    let _ = fs::remove_file(&p);
                    return Ok(f);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(Error::io(Op::Create, &p, e)),
            }
        }
        Err(Error::Other("couldn't make a temporary file".into()))
    }

    pub fn open(&self, archives: &Archives, loc: &Loc, cancel: &Cancel) -> Result<Opened> {
        let Loc::Archive {
            archive: outer,
            inner,
        } = loc
        else {
            unreachable!("spools hold nested archives only");
        };
        let inner = browse_path(inner.as_os_str());
        let (_, outer_opened) = archives.index(outer, cancel)?;
        let shown = display(loc);
        {
            let mut kept = self.kept.lock().unwrap();
            if let Some(i) = kept
                .iter()
                .position(|s| &s.loc == loc && s.outer == outer_opened.key)
            {
                let s = kept.remove(i);
                let file = reopen(&s.file).ctx(Op::Open, &shown)?;
                let opened = Opened {
                    key: Key::of(&file).ctx(Op::Stat, &shown)?,
                    file,
                    size: s.size,
                    path: shown.clone(),
                    root: s.root.clone(),
                };
                kept.push(s);
                return Ok(opened);
            }
        }
        let (mut r, mut root, _) = archives.open_entry(outer, &inner, cancel)?;
        let mut out = self.temp()?;
        let limit = archives.limits().max_bytes(outer_opened.size);
        let mut buf = vec![0u8; 256 * 1024];
        let mut size = 0u64;
        loop {
            cancel.check()?;
            let n = r.read(&mut buf).map_err(|e| lib_error(&shown, e))?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > limit {
                return Err(Error::unsupported(&shown, BOMB));
            }
            out.write_all(&buf[..n]).ctx(Op::Write, &shown)?;
        }
        root.kind = crate::core::vfs::Kind::Dir;
        let file = reopen(&out).ctx(Op::Open, &shown)?;
        let opened = Opened {
            key: Key::of(&file).ctx(Op::Stat, &shown)?,
            file,
            size,
            path: shown,
            root: root.clone(),
        };
        let mut kept = self.kept.lock().unwrap();
        kept.retain(|s| &s.loc != loc);
        kept.push(Spooled {
            loc: loc.clone(),
            outer: outer_opened.key,
            file: out,
            size,
            root,
        });
        if kept.len() > KEEP {
            kept.remove(0);
        }
        Ok(opened)
    }

    /// Drops the spools of `archive` and everything nested in it.
    pub fn forget_under(&self, archive: &Loc) {
        self.kept.lock().unwrap().retain(|s| !within(&s.loc, archive));
    }
}

fn rand_suffix() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(
        std::time::SystemTime::now()
            .elapsed()
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
    );
    h.finish()
}
