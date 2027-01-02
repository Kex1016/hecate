//! Saving as the user: what is on disk ([`OnDisk`]), whether it changed since it was opened, and
//! the write itself. A file you own is replaced atomically (a temporary file beside it, synced,
//! renamed over it, its mode, group and attributes kept); a file someone else owns that you may
//! write, one with other hard links, or one in a folder you can't write is written in place. A link is saved through:
//! its target changes, the link stays.
//!
//! Saving as root is the helper's (`crate::helper`); this module only says when it is needed.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::helper::write::{Expect, FileId, Seen};

/// What a file was on disk when it was read or saved: enough to notice another program
/// changing it.
///
/// The metadata alone says too much on some file systems: an rclone mount (iCloud Drive) sets
/// the time again, at the server's precision, once it has uploaded a save, and hands out new
/// inode numbers. So `hash` keeps what the text was; a file whose metadata moved but whose
/// bytes are still those is not a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnDisk {
    pub id: FileId,
    pub mtime: (i64, i64),
    pub size: u64,
    pub uid: u32,
    pub mode: u32,
    /// [`content_hash`] of the bytes read or saved; `None` when not known (or too big).
    pub hash: Option<u64>,
}

/// Files up to this size are hashed to tell a real change from moved metadata.
pub const HASH_MAX: u64 = 64 << 20;

/// A hash of `bytes`, keyed per process (so it can't be steered from outside).
pub fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::BuildHasher;
    static KEY: std::sync::OnceLock<std::collections::hash_map::RandomState> = std::sync::OnceLock::new();
    KEY.get_or_init(Default::default).hash_one(bytes)
}

impl OnDisk {
    pub fn of(m: &std::fs::Metadata) -> OnDisk {
        OnDisk {
            id: FileId {
                dev: m.dev(),
                ino: m.ino(),
            },
            mtime: (m.mtime(), m.mtime_nsec()),
            size: m.size(),
            uid: m.uid(),
            mode: m.mode() & 0o7777,
            hash: None,
        }
    }

    /// The file at `path` now (links followed).
    pub fn read(path: &Path) -> Option<OnDisk> {
        std::fs::metadata(path).ok().map(|m| OnDisk::of(&m))
    }

    /// The same, remembering that its text is `bytes`.
    pub fn with_text(self, bytes: &[u8]) -> OnDisk {
        OnDisk {
            hash: (bytes.len() as u64 <= HASH_MAX).then(|| content_hash(bytes)),
            ..self
        }
    }

    /// Whether the file `now` (at `path`) is still what this was: the same metadata, or the
    /// same bytes when only the metadata moved.
    fn still(&self, now: &std::fs::Metadata, path: &Path) -> bool {
        let n = OnDisk::of(now);
        if (OnDisk { hash: None, ..*self }) == n {
            return true;
        }
        let Some(h) = self.hash else {
            return false;
        };
        if n.size != self.size || n.size > HASH_MAX || !now.file_type().is_file() {
            return false;
        }
        let Ok(f) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
        else {
            return false;
        };
        let mut bytes = Vec::with_capacity(n.size as usize);
        use std::io::Read;
        if f.take(HASH_MAX + 1).read_to_end(&mut bytes).is_err() {
            return false;
        }
        content_hash(&bytes) == h
    }

    /// What the helper should expect there.
    pub fn expect(this: Option<OnDisk>) -> Expect {
        match this {
            Some(d) => Expect::Existing(Seen {
                id: d.id,
                size: d.size,
                mtime: d.mtime,
            }),
            None => Expect::New,
        }
    }

    /// What a save as root should expect at `path`, for text read when the file was `was`: the
    /// file as it is now, if that is still what was read. The helper compares it again before
    /// it writes, so a change after this is caught there.
    pub fn expect_root(was: Option<OnDisk>, path: &Path) -> Result<Expect, SaveError> {
        match (was, std::fs::metadata(path)) {
            (Some(w), Ok(now)) if w.still(&now, path) => Ok(OnDisk::expect(Some(OnDisk::of(&now)))),
            (Some(_), Ok(_)) => Err(SaveError::Changed),
            // New, gone or out of reach: the helper looks.
            _ => Ok(OnDisk::expect(was)),
        }
    }

    /// The file at `path` after the helper wrote it as `new`: its own numbers, so a change since
    /// then still shows.
    pub fn after_root(path: &Path, new: Seen) -> Option<OnDisk> {
        OnDisk::read(path).map(|d| OnDisk {
            id: new.id,
            size: new.size,
            mtime: new.mtime,
            ..d
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveError {
    /// The file changed on disk since it was read (or appeared, for a new one).
    Changed,
    /// Permission denied: offer the save as root.
    NeedsRoot(String),
    Failed(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Changed => f.write_str("the file changed on disk since it was opened"),
            SaveError::NeedsRoot(m) | SaveError::Failed(m) => f.write_str(m),
        }
    }
}

fn io(e: std::io::Error, path: &Path) -> SaveError {
    match e.raw_os_error() {
        Some(libc::EACCES) | Some(libc::EPERM) => {
            SaveError::NeedsRoot(format!("{}: you can't write it", path.display()))
        }
        Some(libc::EROFS) => SaveError::Failed(format!("{}: a read-only file system", path.display())),
        _ => SaveError::Failed(format!("{}: {e}", path.display())),
    }
}

/// Whether the file (or, for a new one, its folder) can be written by this user.
pub fn writable(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let probe = if path.exists() {
        path.to_path_buf()
    } else {
        path.parent().map(Path::to_path_buf).unwrap_or_else(|| "/".into())
    };
    let Ok(c) = CString::new(probe.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: a valid C string.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// Where a save really goes: a link's final target, else the path itself.
pub fn resolve(path: &Path) -> PathBuf {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    }
}

/// The real path for the helper: the folder through its real path, the link's target.
pub fn real_path(path: &Path) -> Option<PathBuf> {
    let target = resolve(path);
    let parent = std::fs::canonicalize(target.parent()?).ok()?;
    Some(parent.join(target.file_name()?))
}

/// Puts `bytes` in the place of `target` (`now`, or a new file) in one step, its mode, group,
/// attributes and access list kept. `false`, with nothing changed, when only writing into the
/// file that is there keeps it what it is: its folder takes no new file, or its group is one
/// this user can't give.
fn replace(target: &Path, bytes: &[u8], now: Option<&std::fs::Metadata>) -> Result<bool, SaveError> {
    let dir = target.parent().unwrap_or(Path::new("/"));
    // the name may be as long as names get already, and the rest has to fit; not cut inside a
    // character, since FAT takes UTF-8 only
    let name = target.file_name().unwrap_or_default().as_bytes();
    let mut end = name.len().min(200);
    while end < name.len() && end > 196 && name[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    let name = OsStr::from_bytes(&name[..end]);
    let mode = now.map_or(0o644, |m| m.mode() & 0o7777);
    let mut tmp = None;
    for n in 0..32 {
        let mut p = OsString::from(".");
        p.push(name);
        p.push(format!(".scribe-{}-{n}", std::process::id()));
        let p = dir.join(p);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&p)
        {
            Ok(f) => {
                tmp = Some((p, f));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) if now.is_some() && e.kind() == std::io::ErrorKind::PermissionDenied => return Ok(false),
            Err(e) => return Err(io(e, target)),
        }
    }
    let Some((tmp_path, mut f)) = tmp else {
        return Err(SaveError::Failed("no free temporary name beside the file".into()));
    };
    let result = (|| {
        f.write_all(bytes)?;
        // the group first: a change of it clears set-id bits
        if let Some(now) = now
            && f.metadata()?.gid() != now.gid()
            && std::os::unix::fs::fchown(&f, None, Some(now.gid())).is_err()
        {
            std::fs::remove_file(&tmp_path)?;
            return Ok(false);
        }
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        if now.is_some()
            && let Ok(old) = std::fs::File::open(target)
        {
            copy_xattrs(&old, &f);
        }
        f.sync_all()?;
        std::fs::rename(&tmp_path, target)?;
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok::<_, std::io::Error>(true)
    })();
    result.map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        io(e, target)
    })
}

/// Copies extended attributes, the access list among them. One that can't be read or set is
/// left out: the text is what matters.
fn copy_xattrs(from: &std::fs::File, to: &std::fs::File) {
    use std::os::fd::AsRawFd;
    let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
    // what the kernel allows at most, for the list and for each value
    let mut names = vec![0u8; 64 << 10];
    // SAFETY: an open file and a buffer of the length given.
    let len = unsafe { libc::flistxattr(from, names.as_mut_ptr().cast(), names.len()) };
    names.truncate(len.max(0) as usize);
    let mut value = vec![0u8; 64 << 10];
    for name in names.split_inclusive(|&b| b == 0) {
        let Ok(name) = std::ffi::CStr::from_bytes_with_nul(name) else {
            continue;
        };
        // SAFETY: open files, a C string, and a buffer of the length given; what is set is what
        // was just read into it.
        unsafe {
            let n = libc::fgetxattr(from, name.as_ptr(), value.as_mut_ptr().cast(), value.len());
            if n >= 0 {
                libc::fsetxattr(to, name.as_ptr(), value.as_ptr().cast(), n as usize, 0);
            }
        }
    }
}

/// Saves `bytes` to `path` as the user. `was` is what was on disk when the text was read
/// (`None` for a new file); unless `force`, a file that changed since is not overwritten.
pub fn save(path: &Path, bytes: &[u8], was: Option<OnDisk>, force: bool) -> Result<OnDisk, SaveError> {
    let target = resolve(path);
    let now = std::fs::metadata(&target).ok();
    if !force {
        let changed = match (&was, &now) {
            (Some(w), Some(n)) => !w.still(n, &target),
            (None, Some(_)) => true,
            (Some(_), None) => false, // deleted meanwhile: saving makes it again
            (None, None) => false,
        };
        if changed {
            // what moved, for a report of a question that shouldn't have come
            tracing::info!(
                path = %target.display(),
                was = ?was,
                now = ?now.as_ref().map(OnDisk::of),
                "changed on disk since it was read"
            );
            return Err(SaveError::Changed);
        }
    }
    // SAFETY: no preconditions.
    let me = unsafe { libc::geteuid() };
    let in_place = now
        .as_ref()
        .is_some_and(|m| m.uid() != me || m.nlink() > 1 || !m.file_type().is_file());
    if in_place || !replace(&target, bytes, now.as_ref())? {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&target)
            .map_err(|e| io(e, &target))?;
        f.write_all(bytes).map_err(|e| io(e, &target))?;
        f.sync_all().map_err(|e| io(e, &target))?;
    }
    OnDisk::read(&target)
        .map(|d| d.with_text(bytes))
        .ok_or_else(|| SaveError::Failed(format!("{}: gone after saving", target.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn saves_atomically_and_keeps_the_mode() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.toml");
        std::fs::write(&f, "a = 1\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let was = OnDisk::read(&f);
        let now = save(&f, b"a = 2\n", was, false).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"a = 2\n");
        assert_eq!(now.mode, 0o600);
        assert_eq!(
            std::fs::read_dir(d.path()).unwrap().count(),
            1,
            "no temporary file left"
        );
    }

    #[test]
    fn refuses_a_file_changed_on_disk_unless_forced() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a");
        std::fs::write(&f, "1").unwrap();
        let was = OnDisk::read(&f);
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&f, "22").unwrap();
        assert_eq!(save(&f, b"3", was, false), Err(SaveError::Changed));
        save(&f, b"3", was, true).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"3");
        // a new file that appeared meanwhile
        let g = d.path().join("new");
        std::fs::write(&g, "x").unwrap();
        assert_eq!(save(&g, b"y", None, false), Err(SaveError::Changed));
    }

    #[test]
    fn moved_metadata_with_the_same_text_is_not_a_change() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("notes.txt");
        let now = save(&f, b"one\n", None, false).unwrap();
        assert!(now.hash.is_some());
        // what an rclone mount does after the upload: a new time (and a new inode), same bytes
        let t = std::fs::File::options().write(true).open(&f).unwrap();
        t.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
            .unwrap();
        drop(t);
        std::fs::copy(&f, d.path().join("tmp")).unwrap();
        std::fs::rename(d.path().join("tmp"), &f).unwrap();
        assert_ne!(OnDisk::read(&f).map(|d| d.id), Some(now.id));
        let again = save(&f, b"two\n", Some(now), false).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two\n");
        // a real change of the same size is still caught
        std::fs::write(&f, "TWO\n").unwrap();
        assert_eq!(save(&f, b"3\n", Some(again), false), Err(SaveError::Changed));
        // and one without a known text falls back to the metadata
        std::fs::write(&f, "two\n").unwrap();
        let bare = OnDisk { hash: None, ..again };
        assert_eq!(save(&f, b"3\n", Some(bare), false), Err(SaveError::Changed));
    }

    #[test]
    fn a_save_as_root_expects_the_file_that_was_read() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.conf");
        std::fs::write(&f, "one\n").unwrap();
        let was = OnDisk::read(&f).map(|d| d.with_text(b"one\n"));
        assert_eq!(OnDisk::expect_root(was, &f), Ok(OnDisk::expect(was)));
        // Only the time moved: the same text, so no question, and the helper gets the new time.
        let t = std::fs::File::options().write(true).open(&f).unwrap();
        t.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
            .unwrap();
        assert_eq!(OnDisk::expect_root(was, &f), Ok(OnDisk::expect(OnDisk::read(&f))));
        // Another program added a line in place.
        std::fs::write(&f, "one\ntwo\n").unwrap();
        assert_eq!(OnDisk::expect_root(was, &f), Err(SaveError::Changed));
        // A new file, and one that went away, are the helper's to judge.
        assert_eq!(OnDisk::expect_root(None, &f), Ok(Expect::New));
        std::fs::remove_file(&f).unwrap();
        assert_eq!(OnDisk::expect_root(was, &f), Ok(OnDisk::expect(was)));
    }

    #[test]
    fn saves_through_a_link_and_keeps_hard_links() {
        let d = tempfile::tempdir().unwrap();
        let real = d.path().join("real.conf");
        std::fs::write(&real, "old").unwrap();
        let link = d.path().join("link.conf");
        symlink(&real, &link).unwrap();
        save(&link, b"new", OnDisk::read(&link), false).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        let hard = d.path().join("hard.conf");
        std::fs::hard_link(&real, &hard).unwrap();
        save(&real, b"both", OnDisk::read(&real), false).unwrap();
        assert_eq!(std::fs::read(&hard).unwrap(), b"both");
    }

    #[test]
    fn a_name_as_long_as_names_get_is_saved() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("n".repeat(255));
        std::fs::write(&f, "old").unwrap();
        save(&f, b"new", OnDisk::read(&f), false).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
    }

    #[test]
    fn a_save_keeps_the_group_and_the_attributes() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.txt");
        std::fs::write(&f, "old").unwrap();
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).unwrap();
        // SAFETY: valid C strings and lengths.
        let tagged = unsafe {
            libc::setxattr(c(&f).as_ptr(), c"user.tag".as_ptr(), b"red".as_ptr().cast(), 3, 0) == 0
        };
        // only root may pick any group
        // SAFETY: no preconditions, and a valid C string.
        let grouped = unsafe { libc::geteuid() == 0 && libc::chown(c(&f).as_ptr(), u32::MAX, 54321) == 0 };
        let ino = std::fs::metadata(&f).unwrap().ino();
        save(&f, b"new", OnDisk::read(&f), false).unwrap();
        let m = std::fs::metadata(&f).unwrap();
        assert_ne!(m.ino(), ino, "still replaced in one step");
        if grouped {
            assert_eq!(m.gid(), 54321);
        }
        if tagged {
            let mut v = [0u8; 8];
            // SAFETY: valid C strings and a buffer of the length given.
            let n = unsafe {
                libc::getxattr(
                    c(&f).as_ptr(),
                    c"user.tag".as_ptr(),
                    v.as_mut_ptr().cast(),
                    v.len(),
                )
            };
            assert_eq!(&v[..n.max(0) as usize], b"red");
        }
    }

    #[test]
    fn my_file_in_a_folder_i_can_not_write_is_saved_in_place() {
        // SAFETY: no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return; // root writes every folder
        }
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("etc");
        std::fs::create_dir(&sub).unwrap();
        let f = sub.join("a.conf");
        std::fs::write(&f, "old").unwrap();
        let mode = |m| std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let saved = save(&f, b"new", OnDisk::read(&f), false);
        mode(0o755);
        saved.unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
    }

    #[test]
    fn real_path_goes_through_links() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("real")).unwrap();
        symlink(d.path().join("real"), d.path().join("via")).unwrap();
        let p = real_path(&d.path().join("via/x.conf")).unwrap();
        assert_eq!(p, std::fs::canonicalize(d.path()).unwrap().join("real/x.conf"));
    }
}
