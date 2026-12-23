//! The write itself: walking to the folder without following links, checking the file is the
//! one the editor opened, and replacing it atomically with its owner and mode kept.
//!
//! Everything here works on file descriptors from a trusted start ([`Fs`]): `/` in the helper,
//! a temporary folder in the tests. No path is ever resolved twice by name.

use std::ffi::{CStr, CString, OsStr};
use std::io::Write;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Longest path accepted (Linux's `PATH_MAX`).
pub const MAX_PATH: usize = 4096;
/// Longest file name.
const MAX_NAME: usize = 255;

/// Trees the helper never writes into, whatever their owners say: the store is read-only by
/// design, the others aren't files.
const NEVER: &[&str] = &["/nix/store", "/proc", "/sys", "/dev", "/run/user"];

/// A file by device and inode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

impl FileId {
    fn of(st: &libc::stat) -> FileId {
        FileId {
            dev: st.st_dev,
            ino: st.st_ino,
        }
    }
}

/// A file as somebody read it: which one, how long, and when it was last written. The inode
/// alone misses a program that writes in place (`sed` without `-i`, `echo >>`, an installer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub id: FileId,
    pub size: u64,
    /// Seconds and nanoseconds.
    pub mtime: (i64, i64),
}

impl Seen {
    fn of(st: &libc::stat) -> Seen {
        Seen {
            id: FileId::of(st),
            size: st.st_size as u64,
            mtime: (st.st_mtime, st.st_mtime_nsec),
        }
    }
}

/// What the editor believes is at the path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// A file it made: nothing may be there yet.
    New,
    /// The file it opened, as it was then.
    Existing(Seen),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WriteError {
    /// The call was malformed (not an absolute plain path, too long, no text).
    #[error("{0}")]
    Invalid(String),
    /// The path is one the helper never writes (a link on the way, a folder users can change).
    #[error("{0}")]
    Refused(String),
    /// The file changed since the editor opened it.
    #[error("{0}")]
    Stale(String),
    /// A system call failed.
    #[error("{0}")]
    Failed(String),
}

impl WriteError {
    /// `invalid`, `refused`, `stale` or `failed`: what Scribe's bar keys on.
    pub fn code(&self) -> &'static str {
        match self {
            WriteError::Invalid(_) => "invalid",
            WriteError::Refused(_) => "refused",
            WriteError::Stale(_) => "stale",
            WriteError::Failed(_) => "failed",
        }
    }
}

fn failed(what: &str, e: std::io::Error) -> WriteError {
    WriteError::Failed(format!("{what}: {e}"))
}

/// A checked path: the folders on the way and the file's name.
#[derive(Debug, PartialEq, Eq)]
pub struct Parts {
    pub dirs: Vec<CString>,
    pub name: CString,
}

/// Checks a path's shape: absolute, no `.`, `..` or empty parts, no NUL, not in a tree the
/// helper never writes, a name that isn't too long.
pub fn split(path: &str) -> Result<Parts, WriteError> {
    if path.len() > MAX_PATH {
        return Err(WriteError::Invalid("the path is too long".into()));
    }
    if path.contains('\0') {
        return Err(WriteError::Invalid("the path has a NUL byte".into()));
    }
    let Some(rest) = path.strip_prefix('/') else {
        return Err(WriteError::Invalid(format!("{path}: not an absolute path")));
    };
    for never in NEVER {
        if path == *never || path.starts_with(&format!("{never}/")) {
            return Err(WriteError::Refused(format!(
                "{path}: nothing under {never} is saved as root"
            )));
        }
    }
    let mut parts: Vec<&str> = rest.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        return Err(WriteError::Invalid(format!(
            "{path}: not a plain path (empty, `.` or `..` parts)"
        )));
    }
    let name = parts.pop().unwrap_or_default();
    if name.len() > MAX_NAME {
        return Err(WriteError::Invalid("the file name is too long".into()));
    }
    let c = |s: &str| CString::new(s).map_err(|_| WriteError::Invalid("the path has a NUL byte".into()));
    Ok(Parts {
        dirs: parts.into_iter().map(c).collect::<Result<_, _>>()?,
        name: c(name)?,
    })
}

fn stat_at(dir: RawFd, name: &CStr) -> std::io::Result<libc::stat> {
    let mut st = MaybeUninit::<libc::stat>::zeroed();
    // SAFETY: `name` is a valid C string and `st` has room for a stat.
    let r = unsafe { libc::fstatat(dir, name.as_ptr(), st.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fstatat filled it.
    Ok(unsafe { st.assume_init() })
}

fn fstat(fd: RawFd) -> std::io::Result<libc::stat> {
    let mut st = MaybeUninit::<libc::stat>::zeroed();
    // SAFETY: `st` has room for a stat.
    if unsafe { libc::fstat(fd, st.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fstat filled it.
    Ok(unsafe { st.assume_init() })
}

fn open_at(dir: RawFd, name: &CStr, flags: i32, mode: libc::mode_t) -> std::io::Result<OwnedFd> {
    // SAFETY: `name` is a valid C string.
    let fd = unsafe { libc::openat(dir, name.as_ptr(), flags | libc::O_CLOEXEC, mode as libc::c_uint) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn kind(mode: libc::mode_t) -> libc::mode_t {
    mode & libc::S_IFMT
}

/// Who may own the folders on the way, and who owns a new file.
#[derive(Clone, Copy, Debug)]
pub struct Trust {
    pub owner: u32,
    pub group: u32,
}

/// Where paths start: `/` for the helper.
pub struct Fs {
    root: OwnedFd,
    trust: Trust,
}

/// The folder and file a save goes to, checked.
pub struct Target {
    dir: OwnedFd,
    name: CString,
    old: Option<libc::stat>,
}

impl Target {
    /// The owner, group and mode the file has (or a new file gets).
    pub fn owner_mode(&self, trust: Trust) -> (u32, u32, u32) {
        match &self.old {
            Some(st) => (st.st_uid, st.st_gid, st.st_mode & 0o7777),
            None => (trust.owner, trust.group, 0o644),
        }
    }
}

static TEMP: AtomicU64 = AtomicU64::new(0);

impl Fs {
    /// The real tree: paths from `/`, every folder owned by root.
    pub fn system() -> Result<Fs, WriteError> {
        Fs::at(Path::new("/"), Trust { owner: 0, group: 0 })
    }

    /// Paths from `dir`, folders owned by `trust.owner` (the tests' own user).
    pub fn at(dir: &Path, trust: Trust) -> Result<Fs, WriteError> {
        let c = CString::new(dir.as_os_str().as_bytes())
            .map_err(|_| WriteError::Invalid("NUL in root".into()))?;
        let root = open_at(
            libc::AT_FDCWD,
            &c,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            0,
        )
        .map_err(|e| failed("open the root folder", e))?;
        Ok(Fs { root, trust })
    }

    pub fn trust(&self) -> Trust {
        self.trust
    }

    fn trusted(&self, st: &libc::stat, shown: &str) -> Result<(), WriteError> {
        if kind(st.st_mode) != libc::S_IFDIR {
            return Err(WriteError::Refused(format!("{shown} is not a folder")));
        }
        if st.st_uid != self.trust.owner || st.st_mode & 0o022 != 0 {
            return Err(WriteError::Refused(format!(
                "{shown} can be changed by someone other than root, so a save as root can't trust \
                 it (save a copy instead)"
            )));
        }
        Ok(())
    }

    /// Walks to the file's folder, one part at a time, refusing links and any folder someone
    /// other than root could change, and checks the file against `expect`.
    pub fn walk(&self, path: &str, expect: Expect) -> Result<Target, WriteError> {
        let parts = split(path)?;
        let root_st = fstat(self.root.as_raw_fd()).map_err(|e| failed("stat /", e))?;
        self.trusted(&root_st, "/")?;
        let mut shown = String::new();
        let mut cur = open_at(self.root.as_raw_fd(), c".", libc::O_RDONLY | libc::O_DIRECTORY, 0)
            .map_err(|e| failed("open /", e))?;
        for d in &parts.dirs {
            shown.push('/');
            shown.push_str(&OsStr::from_bytes(d.as_bytes()).to_string_lossy());
            let st = match stat_at(cur.as_raw_fd(), d) {
                Ok(st) => st,
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {
                    return Err(WriteError::Stale(format!("{shown} is gone")));
                }
                Err(e) => return Err(failed(&shown, e)),
            };
            if kind(st.st_mode) == libc::S_IFLNK {
                return Err(WriteError::Refused(format!(
                    "{shown} is a link: a save as root only goes through real folders (open the \
                     file by its real path)"
                )));
            }
            self.trusted(&st, &shown)?;
            let next = open_at(
                cur.as_raw_fd(),
                d,
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
                0,
            )
            .map_err(|e| failed(&shown, e))?;
            let again = fstat(next.as_raw_fd()).map_err(|e| failed(&shown, e))?;
            if FileId::of(&again) != FileId::of(&st) {
                return Err(WriteError::Stale(format!("{shown} changed while it was opened")));
            }
            cur = next;
        }
        let name_shown = OsStr::from_bytes(parts.name.as_bytes())
            .to_string_lossy()
            .into_owned();
        let old = match stat_at(cur.as_raw_fd(), &parts.name) {
            Ok(st) => Some(st),
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => None,
            Err(e) => return Err(failed(&name_shown, e)),
        };
        match (&old, expect) {
            (None, Expect::Existing(_)) => {
                return Err(WriteError::Stale(format!(
                    "{name_shown} is gone since it was opened"
                )));
            }
            (Some(_), Expect::New) => {
                return Err(WriteError::Stale(format!(
                    "a file named {name_shown} appeared since: open it before saving over it"
                )));
            }
            (Some(st), Expect::Existing(seen)) => {
                match kind(st.st_mode) {
                    libc::S_IFREG => {}
                    libc::S_IFLNK => {
                        return Err(WriteError::Refused(format!(
                            "{name_shown} is a link: save the file it points to"
                        )));
                    }
                    _ => return Err(WriteError::Refused(format!("{name_shown} is not a regular file"))),
                }
                if st.st_nlink > 1 {
                    return Err(WriteError::Refused(format!(
                        "{name_shown} has other hard links, which a save would split from it"
                    )));
                }
                if FileId::of(st) != seen.id {
                    return Err(WriteError::Stale(format!(
                        "{name_shown} was replaced since it was opened"
                    )));
                }
                if Seen::of(st) != seen {
                    return Err(WriteError::Stale(format!(
                        "{name_shown} was changed since it was opened"
                    )));
                }
            }
            (None, Expect::New) => {}
        }
        Ok(Target {
            dir: cur,
            name: parts.name,
            old,
        })
    }

    /// Replaces the file at `path` with `data`: a temporary file beside it, the old owner,
    /// group and mode, synced, then renamed over it. Returns the new file.
    pub fn save(&self, path: &str, data: &[u8], expect: Expect) -> Result<Seen, WriteError> {
        let target = self.walk(path, expect)?;
        let (uid, gid, mode) = target.owner_mode(self.trust);
        let name = target.name.as_bytes();
        let keep = &name[..name.len().min(MAX_NAME - 40)];
        let tmp = CString::new(
            [
                b".".as_slice(),
                keep,
                format!(
                    ".scribe-{}-{}",
                    std::process::id(),
                    TEMP.fetch_add(1, Ordering::Relaxed)
                )
                .as_bytes(),
            ]
            .concat(),
        )
        .map_err(|_| WriteError::Invalid("NUL in name".into()))?;
        let dir = target.dir.as_raw_fd();
        let fd = open_at(
            dir,
            &tmp,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW,
            0o600,
        )
        .map_err(|e| failed("create the temporary file", e))?;
        let unlink = |why: WriteError| {
            // SAFETY: valid fd and C string.
            unsafe { libc::unlinkat(dir, tmp.as_ptr(), 0) };
            why
        };
        let raw = fd.as_raw_fd();
        let mut file = std::fs::File::from(fd);
        if let Err(e) = file.write_all(data) {
            return Err(unlink(failed("write", e)));
        }
        // chown first: it clears set-id bits, which the chmod then puts back.
        // SAFETY: plain calls on an fd we own.
        if unsafe { libc::fchown(raw, uid, gid) } != 0 {
            return Err(unlink(failed("keep the owner", std::io::Error::last_os_error())));
        }
        // SAFETY: as above.
        if unsafe { libc::fchmod(raw, mode as libc::mode_t) } != 0 {
            return Err(unlink(failed("keep the mode", std::io::Error::last_os_error())));
        }
        if let Err(e) = file.sync_all() {
            return Err(unlink(failed("sync", e)));
        }
        let new = match fstat(raw) {
            Ok(st) => Seen::of(&st),
            Err(e) => return Err(unlink(failed("stat", e))),
        };
        // The folder is root's alone, so nobody can have swapped the file, but another program
        // of root's (or the file's owner) may have written to it.
        let now = stat_at(dir, &target.name).ok();
        let same = match (&now, &target.old) {
            (None, None) => true,
            (Some(a), Some(b)) => Seen::of(a) == Seen::of(b),
            _ => false,
        };
        if !same {
            return Err(unlink(WriteError::Stale(
                "the file changed during the save".into(),
            )));
        }
        // SAFETY: valid fds and C strings.
        if unsafe { libc::renameat(dir, tmp.as_ptr(), dir, target.name.as_ptr()) } != 0 {
            return Err(unlink(failed("rename", std::io::Error::last_os_error())));
        }
        // SAFETY: an fd we own.
        unsafe { libc::fsync(dir) };
        Ok(new)
    }
}

/// Reads the text a caller sent: a regular file or memfd, at most `max` bytes. A pipe or a
/// socket is refused (reading one could block the helper).
pub fn read_text(fd: BorrowedFd<'_>, max: u64) -> Result<Vec<u8>, WriteError> {
    let st = fstat(fd.as_raw_fd()).map_err(|e| failed("stat the text", e))?;
    if kind(st.st_mode) != libc::S_IFREG {
        return Err(WriteError::Invalid(
            "the text must come as a memfd or regular file".into(),
        ));
    }
    let size = st.st_size as u64;
    if size > max {
        return Err(WriteError::Invalid(format!(
            "the text is larger than {max} bytes"
        )));
    }
    let mut out = vec![0u8; size as usize];
    let mut at = 0usize;
    while at < out.len() {
        // SAFETY: the buffer has room from `at` on.
        let n = unsafe {
            libc::pread(
                fd.as_raw_fd(),
                out[at..].as_mut_ptr().cast(),
                out.len() - at,
                at as libc::off_t,
            )
        };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(failed("read the text", e));
        }
        if n == 0 {
            out.truncate(at);
            break;
        }
        at += n as usize;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    fn me() -> Trust {
        // SAFETY: no preconditions.
        unsafe {
            Trust {
                owner: libc::geteuid(),
                group: libc::getegid(),
            }
        }
    }

    fn fs() -> (tempfile::TempDir, Fs) {
        let d = tempfile::tempdir().unwrap();
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let fs = Fs::at(d.path(), me()).unwrap();
        (d, fs)
    }

    fn id(p: &Path) -> Expect {
        let m = std::fs::symlink_metadata(p).unwrap();
        Expect::Existing(Seen {
            id: FileId {
                dev: m.dev(),
                ino: m.ino(),
            },
            size: m.size(),
            mtime: (m.mtime(), m.mtime_nsec()),
        })
    }

    #[test]
    fn paths_must_be_absolute_and_plain() {
        assert!(matches!(split("etc/hosts"), Err(WriteError::Invalid(_))));
        assert!(matches!(split("/etc/../shadow"), Err(WriteError::Invalid(_))));
        assert!(matches!(split("/etc/./hosts"), Err(WriteError::Invalid(_))));
        assert!(matches!(split("/etc//hosts"), Err(WriteError::Invalid(_))));
        assert!(matches!(split("/etc/"), Err(WriteError::Invalid(_))));
        assert!(matches!(split("/nix/store/abc-x/y"), Err(WriteError::Refused(_))));
        assert!(matches!(split("/proc/sys/kernel/x"), Err(WriteError::Refused(_))));
        assert!(matches!(
            split(&format!("/{}", "a".repeat(300))),
            Err(WriteError::Invalid(_))
        ));
        let p = split("/etc/nixos/configuration.nix").unwrap();
        assert_eq!(p.dirs.len(), 2);
        assert_eq!(p.name.as_bytes(), b"configuration.nix");
        // /nix/storex is not the store
        assert!(split("/nix/storex/a").is_ok());
    }

    #[test]
    fn saves_keeping_mode_and_replaces_atomically() {
        let (d, fs) = fs();
        std::fs::create_dir(d.path().join("etc")).unwrap();
        let f = d.path().join("etc/hosts");
        std::fs::write(&f, "old\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        let before = id(&f);
        let new = fs.save("/etc/hosts", b"new\n", before).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new\n");
        let m = std::fs::metadata(&f).unwrap();
        assert_eq!(m.mode() & 0o7777, 0o640);
        assert_eq!(m.ino(), new.id.ino);
        assert_ne!(
            Expect::Existing(new),
            before,
            "a new inode: the old one was replaced"
        );
        // no temporary file left
        let left: Vec<_> = std::fs::read_dir(d.path().join("etc")).unwrap().collect();
        assert_eq!(left.len(), 1);
        // the old id is stale now
        assert!(matches!(
            fs.save("/etc/hosts", b"x", before),
            Err(WriteError::Stale(_))
        ));
    }

    #[test]
    fn new_files_get_0644_and_refuse_a_file_that_appeared() {
        let (d, fs) = fs();
        std::fs::create_dir(d.path().join("etc")).unwrap();
        fs.save("/etc/new.conf", b"a", Expect::New).unwrap();
        let m = std::fs::metadata(d.path().join("etc/new.conf")).unwrap();
        assert_eq!(m.mode() & 0o7777, 0o644);
        assert!(matches!(
            fs.save("/etc/new.conf", b"b", Expect::New),
            Err(WriteError::Stale(_))
        ));
    }

    #[test]
    fn links_on_the_way_or_at_the_end_are_refused() {
        let (d, fs) = fs();
        std::fs::create_dir(d.path().join("real")).unwrap();
        std::fs::write(d.path().join("real/f"), "x").unwrap();
        symlink(d.path().join("real"), d.path().join("link")).unwrap();
        let e = fs
            .save("/link/f", b"y", id(&d.path().join("real/f")))
            .unwrap_err();
        assert!(matches!(e, WriteError::Refused(_)), "{e}");
        symlink("f", d.path().join("real/l")).unwrap();
        let e = fs
            .save("/real/l", b"y", id(&d.path().join("real/l")))
            .unwrap_err();
        assert!(matches!(e, WriteError::Refused(_)), "{e}");
        assert_eq!(std::fs::read(d.path().join("real/f")).unwrap(), b"x");
    }

    #[test]
    fn folders_others_can_change_are_refused() {
        let (d, fs) = fs();
        let open = d.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o1777)).unwrap();
        std::fs::write(open.join("f"), "x").unwrap();
        let e = fs.save("/open/f", b"y", id(&open.join("f"))).unwrap_err();
        assert!(matches!(e, WriteError::Refused(_)), "{e}");
        let g = d.path().join("group");
        std::fs::create_dir(&g).unwrap();
        std::fs::set_permissions(&g, std::fs::Permissions::from_mode(0o775)).unwrap();
        std::fs::write(g.join("f"), "x").unwrap();
        assert!(matches!(
            fs.save("/group/f", b"y", id(&g.join("f"))),
            Err(WriteError::Refused(_))
        ));
    }

    #[test]
    fn hard_links_fifos_and_folders_are_refused() {
        let (d, fs) = fs();
        std::fs::write(d.path().join("a"), "x").unwrap();
        std::fs::hard_link(d.path().join("a"), d.path().join("b")).unwrap();
        assert!(matches!(
            fs.save("/a", b"y", id(&d.path().join("a"))),
            Err(WriteError::Refused(_))
        ));
        let fifo = CString::new(d.path().join("fifo").as_os_str().as_bytes()).unwrap();
        // SAFETY: valid C string.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
        assert!(matches!(
            fs.save("/fifo", b"y", id(&d.path().join("fifo"))),
            Err(WriteError::Refused(_))
        ));
        std::fs::create_dir(d.path().join("dir")).unwrap();
        assert!(matches!(
            fs.save("/dir", b"y", id(&d.path().join("dir"))),
            Err(WriteError::Refused(_))
        ));
    }

    #[test]
    fn a_swapped_file_is_stale() {
        let (d, fs) = fs();
        let f = d.path().join("f");
        std::fs::write(&f, "x").unwrap();
        // Made while the first still exists, so the inode can't be reused.
        std::fs::write(d.path().join("other"), "secret").unwrap();
        let before = id(&f);
        std::fs::remove_file(&f).unwrap();
        std::fs::rename(d.path().join("other"), &f).unwrap();
        assert!(matches!(fs.save("/f", b"y", before), Err(WriteError::Stale(_))));
        assert_eq!(std::fs::read(&f).unwrap(), b"secret");
        std::fs::remove_file(&f).unwrap();
        assert!(matches!(fs.save("/f", b"y", before), Err(WriteError::Stale(_))));
    }

    #[test]
    fn a_file_written_in_place_is_stale() {
        use std::io::Write;
        let (d, fs) = fs();
        let f = d.path().join("f");
        std::fs::write(&f, "one\n").unwrap();
        let before = id(&f);
        // Longer, the same inode: `echo >>` as root while the editor had it open.
        std::fs::OpenOptions::new()
            .append(true)
            .open(&f)
            .unwrap()
            .write_all(b"two\n")
            .unwrap();
        assert!(matches!(fs.walk("/f", before), Err(WriteError::Stale(_))));
        assert!(matches!(fs.save("/f", b"y", before), Err(WriteError::Stale(_))));
        assert_eq!(std::fs::read(&f).unwrap(), b"one\ntwo\n");
        // The same length, another time.
        let before = id(&f);
        let file = std::fs::OpenOptions::new().write(true).open(&f).unwrap();
        (&file).write_all(b"ONE\n").unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(1))
            .unwrap();
        assert!(matches!(fs.save("/f", b"y", before), Err(WriteError::Stale(_))));
        // What a save returns is what the next one expects.
        let new = fs.save("/f", b"three\n", id(&f)).unwrap();
        fs.save("/f", b"four\n", Expect::Existing(new)).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"four\n");
    }

    #[test]
    fn text_comes_from_a_regular_fd_with_a_cap() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("t");
        std::fs::write(&p, "hello").unwrap();
        let f = std::fs::File::open(&p).unwrap();
        use std::os::fd::AsFd;
        assert_eq!(read_text(f.as_fd(), 10).unwrap(), b"hello");
        assert!(matches!(read_text(f.as_fd(), 3), Err(WriteError::Invalid(_))));
        let (r, _w) = std::io::pipe().unwrap();
        assert!(matches!(read_text(r.as_fd(), 10), Err(WriteError::Invalid(_))));
    }
}
