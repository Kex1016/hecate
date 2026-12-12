//! One row of a listing.

use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{IoContext, Op, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Fifo,
    Socket,
    CharDevice,
    BlockDevice,
    Unknown,
}

impl Kind {
    pub fn of(meta: &Metadata) -> Self {
        let t = meta.file_type();
        if t.is_symlink() {
            Kind::Symlink
        } else if t.is_dir() {
            Kind::Dir
        } else if t.is_file() {
            Kind::File
        } else if t.is_fifo() {
            Kind::Fifo
        } else if t.is_socket() {
            Kind::Socket
        } else if t.is_char_device() {
            Kind::CharDevice
        } else if t.is_block_device() {
            Kind::BlockDevice
        } else {
            Kind::Unknown
        }
    }
}

/// What a backend knows beyond the usual fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Extra {
    #[default]
    None,
    /// An entry in the trash.
    Trash {
        /// The id to open it with: `Loc::Trash(id)`.
        id: OsString,
        /// Where it was before it was trashed.
        original: PathBuf,
        /// When it was trashed, as the trash info file says (local time, no zone).
        deleted: String,
        /// The trash folder it is in (`~/.local/share/Trash`, `<mount>/.Trash-1000`).
        trash_dir: PathBuf,
    },
}

/// A file, folder or anything else a listing returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The name as the filesystem has it (bytes; may not be UTF-8).
    pub name: OsString,
    /// The kind of the entry itself (a symlink is `Symlink`, see `target_kind`).
    pub kind: Kind,
    /// For a symlink: what it points at, as written.
    pub link_target: Option<PathBuf>,
    /// For a symlink: the kind of what it resolves to, `None` when it's broken or a loop.
    pub target_kind: Option<Kind>,
    /// Size in bytes (for a symlink, of the file it points to when that is a file).
    pub size: u64,
    /// Bytes actually allocated on disk (sparse files have fewer).
    pub allocated: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub nlink: u64,
    pub dev: u64,
    pub ino: u64,
    pub mtime: Option<SystemTime>,
    pub atime: Option<SystemTime>,
    pub ctime: Option<SystemTime>,
    /// Creation time, where the filesystem records it.
    pub btime: Option<SystemTime>,
    pub extra: Extra,
}

fn time(secs: i64, nsecs: i64) -> Option<SystemTime> {
    if secs >= 0 {
        UNIX_EPOCH.checked_add(Duration::new(secs as u64, nsecs.clamp(0, 999_999_999) as u32))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_secs(secs.unsigned_abs()))
    }
}

impl Entry {
    /// Builds an entry from `lstat` data; for a symlink, `target` is the `stat` of what it
    /// points at (if that worked).
    pub fn from_meta(name: OsString, meta: &Metadata, link: Option<(PathBuf, Option<Metadata>)>) -> Self {
        let kind = Kind::of(meta);
        let (link_target, target_kind, size) = match link {
            Some((target, target_meta)) => {
                let size = match &target_meta {
                    Some(m) if m.is_file() => m.len(),
                    _ => meta.len(),
                };
                (Some(target), target_meta.as_ref().map(Kind::of), size)
            }
            None => (None, None, meta.len()),
        };
        Entry {
            name,
            kind,
            link_target,
            target_kind,
            size,
            allocated: meta.blocks().saturating_mul(512),
            mode: meta.mode(),
            uid: meta.uid(),
            gid: meta.gid(),
            nlink: meta.nlink(),
            dev: meta.dev(),
            ino: meta.ino(),
            mtime: time(meta.mtime(), meta.mtime_nsec()),
            atime: time(meta.atime(), meta.atime_nsec()),
            ctime: time(meta.ctime(), meta.ctime_nsec()),
            btime: meta.created().ok(),
            extra: Extra::None,
        }
    }

    /// `lstat`s `path` (and follows a symlink once for its target).
    pub fn from_path(path: &Path) -> Result<Self> {
        let meta = fs::symlink_metadata(path).ctx(Op::Stat, path)?;
        let name = path
            .file_name()
            .map(OsStr::to_os_string)
            .unwrap_or_else(|| path.as_os_str().to_os_string());
        let link = if meta.file_type().is_symlink() {
            let target = fs::read_link(path).ctx(Op::Stat, path)?;
            Some((target, fs::metadata(path).ok()))
        } else {
            None
        };
        Ok(Self::from_meta(name, &meta, link))
    }

    /// A folder, or a symlink to one.
    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Dir || (self.kind == Kind::Symlink && self.target_kind == Some(Kind::Dir))
    }

    pub fn is_symlink(&self) -> bool {
        self.kind == Kind::Symlink
    }

    /// A symlink that points nowhere (or into a loop).
    pub fn is_broken_link(&self) -> bool {
        self.kind == Kind::Symlink && self.target_kind.is_none()
    }

    pub fn is_hidden(&self) -> bool {
        self.name.as_bytes().first() == Some(&b'.')
    }

    /// Fewer blocks than bytes: a sparse file (or one with holes).
    pub fn is_sparse(&self) -> bool {
        self.kind == Kind::File && self.allocated < self.size
    }

    /// The extension, without the dot: the bytes after the last `.` that isn't the first
    /// character.
    pub fn extension(&self) -> Option<&OsStr> {
        extension(&self.name)
    }
}

/// The extension of a name, as [`Entry::extension`] reads it.
pub fn extension(name: &OsStr) -> Option<&OsStr> {
    let bytes = name.as_bytes();
    let dot = bytes.iter().rposition(|&b| b == b'.')?;
    if dot == 0 || dot + 1 == bytes.len() {
        return None;
    }
    Some(OsStr::from_bytes(&bytes[dot + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(extension(OsStr::new("a.txt")), Some(OsStr::new("txt")));
        assert_eq!(extension(OsStr::new(".bashrc")), None);
        assert_eq!(extension(OsStr::new("a.")), None);
        assert_eq!(extension(OsStr::new("a.tar.gz")), Some(OsStr::new("gz")));
        assert_eq!(
            extension(OsStr::from_bytes(b"\xff.\xfe")),
            Some(OsStr::from_bytes(b"\xfe"))
        );
    }

    #[test]
    fn entry_of_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        std::os::unix::fs::symlink("d", dir.path().join("l")).unwrap();
        std::os::unix::fs::symlink("nowhere", dir.path().join("b")).unwrap();
        let l = Entry::from_path(&dir.path().join("l")).unwrap();
        assert!(l.is_symlink() && l.is_dir() && !l.is_broken_link());
        assert_eq!(l.link_target.as_deref(), Some(Path::new("d")));
        let b = Entry::from_path(&dir.path().join("b")).unwrap();
        assert!(b.is_broken_link() && !b.is_dir());
    }
}
