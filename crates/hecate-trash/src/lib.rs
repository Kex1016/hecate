//! Putting a file in the freedesktop trash (spec 1.0), with the checks the spec asks for.
//!
//! One routine for every app that trashes: Satchel builds its trash place, restore and undo on
//! it, and Scry's `d` calls [`trash`]. A file on the home filesystem goes to
//! `$XDG_DATA_HOME/Trash`. A file on another drive goes to that drive's own trash:
//! `<top>/.Trash/<uid>` when the admin made a real sticky `.Trash`, else `<top>/.Trash-<uid>`.
//! Trashing is always a rename, never a copy; when no trash can be used there it fails, and the
//! app offers "delete for good" instead.
//!
//! Every trash folder (and its `files` and `info`) must be a real folder owned by the user: a
//! link, or a folder someone else made on a shared drive, is refused, so nobody can plant a
//! trash that collects another person's files.
//!
//! The trash folders are checked on open descriptors, and the info file and the move go through
//! those descriptors (`openat`, `renameat2`), so nothing is looked up by name again after the
//! check: a folder swapped for a link mid-trash changes nothing.
//!
//! The info file is written first (with `O_EXCL`, which also reserves the name), then the file
//! is renamed into `files/`; if the rename fails the info file is removed again.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{self, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use rustix::fs::{self, AtFlags, Mode, OFlags};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_encode};

/// What `Path=` and `directorysizes` leave unencoded: unreserved characters and `/`.
pub const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// `path` percent-encoded the way `Path=` and `file://` URIs write it.
pub fn encode(path: &Path) -> String {
    percent_encode(path.as_os_str().as_bytes(), PATH).to_string()
}

/// What an info file's name ends in.
const INFO: &str = ".trashinfo";

/// The longest name a file can have, in bytes.
const NAME_MAX: usize = 255;

/// The start of `name`, at most `max` bytes and not cut inside a character. The whole name
/// stays in the info file's `Path=`.
fn shorten(name: &OsStr, max: usize) -> &OsStr {
    let b = name.as_bytes();
    if b.len() <= max {
        return name;
    }
    let mut end = max;
    while end > max.saturating_sub(4) && b[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    OsStr::from_bytes(&b[..end])
}

/// The user's id.
pub fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and can't fail.
    unsafe { libc::getuid() }
}

/// `$XDG_DATA_HOME/Trash`.
pub fn home_trash() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    data.join("Trash")
}

/// What failed, for the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Stat,
    Make,
    Write,
    Move,
}

#[derive(Debug)]
pub enum Error {
    Io {
        step: Step,
        path: PathBuf,
        source: io::Error,
    },
    /// A trash folder that is a link, not a folder, or someone else's.
    NotOurs(PathBuf),
    /// The drive has no trash this user can make or use (read-only, no permission).
    NoTrash(PathBuf),
    /// No drive top was found for the file.
    NoMount(PathBuf),
    /// The file has no name (a root).
    Root(PathBuf),
    /// The file and its trash are on different filesystems.
    OtherFilesystem(PathBuf),
}

impl Error {
    fn io(step: Step, path: &Path) -> impl FnOnce(io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Error::Io { step, path, source }
    }

    /// The path the error is about.
    pub fn path(&self) -> &Path {
        match self {
            Error::Io { path, .. }
            | Error::NotOurs(path)
            | Error::NoTrash(path)
            | Error::NoMount(path)
            | Error::Root(path)
            | Error::OtherFilesystem(path) => path,
        }
    }

    /// An error the system gave, if any.
    pub fn raw_os_error(&self) -> Option<i32> {
        match self {
            Error::Io { source, .. } => source.raw_os_error(),
            _ => None,
        }
    }

    /// Read-only or not allowed: there's no trash to be had on that drive.
    fn refused(&self) -> bool {
        match self {
            Error::Io { source, .. } => {
                matches!(
                    source.raw_os_error(),
                    Some(libc::EACCES | libc::EPERM | libc::EROFS)
                ) || matches!(
                    source.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                )
            }
            _ => false,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io { step, path, source } => {
                let what = match step {
                    Step::Stat => "can't read",
                    Step::Make => "can't make",
                    Step::Write => "can't write",
                    Step::Move => "can't move",
                };
                write!(f, "{what} {}: {source}", path.display())
            }
            Error::NotOurs(p) => write!(
                f,
                "{} isn't a trash folder of ours (a link, or someone else's)",
                p.display()
            ),
            Error::NoTrash(_) => f.write_str("this drive has no trash we can use"),
            Error::NoMount(p) => write!(f, "no drive found for {}", p.display()),
            Error::Root(_) => f.write_str("can't trash a root"),
            Error::OtherFilesystem(_) => f.write_str("it can't be trashed here (another filesystem)"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// An open trash folder, checked: the folder, its `files` and `info` were opened without
/// following a link and are real folders owned by the user. Everything after the check goes
/// through these descriptors, never through the path again, so swapping the folder (or a
/// parent) for a link after the check changes nothing: what was checked is what is used.
#[derive(Debug)]
pub struct Trash {
    /// Where it is (for listing and restore; never used to write).
    pub path: PathBuf,
    /// The drive top `Path=` is written against; `None` for the home trash (absolute paths).
    pub top: Option<PathBuf>,
    dir: OwnedFd,
    files: OwnedFd,
    info: OwnedFd,
    /// The drive's top folder, for restoring beneath it; `None` for the home trash.
    top_fd: Option<OwnedFd>,
}

const DIR_FLAGS: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::RDONLY)
    .union(OFlags::CLOEXEC);

fn errno(step: Step, path: &Path) -> impl FnOnce(rustix::io::Errno) -> Error {
    let path = path.to_path_buf();
    move |e| Error::Io {
        step,
        path,
        source: e.into(),
    }
}

/// Opens the folder `name` in `parent` (made 0700 if missing and `make`) without following a
/// link, and checks it is a folder owned by `owner`. `shown` is its path, for errors.
fn open_owned(parent: BorrowedFd<'_>, name: &OsStr, owner: u32, shown: &Path, make: bool) -> Result<OwnedFd> {
    if make {
        match fs::mkdirat(parent, name, Mode::RWXU) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(e) => return Err(errno(Step::Make, shown)(e)),
        }
    }
    let fd = match fs::openat(parent, name, DIR_FLAGS, Mode::empty()) {
        Ok(fd) => fd,
        // a link (ELOOP), or not a folder (ENOTDIR)
        Err(rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR) => {
            return Err(Error::NotOurs(shown.to_path_buf()));
        }
        Err(e) => return Err(errno(Step::Make, shown)(e)),
    };
    let st = fs::fstat(&fd).map_err(errno(Step::Stat, shown))?;
    if fs::FileType::from_raw_mode(st.st_mode) != fs::FileType::Directory || st.st_uid != owner {
        return Err(Error::NotOurs(shown.to_path_buf()));
    }
    Ok(fd)
}

impl Trash {
    /// The trash folder `name` in the open folder `parent` (shown as `path`), with its `files`
    /// and `info`, made if missing and checked to be the user's.
    fn open_in(parent: BorrowedFd<'_>, name: &OsStr, path: PathBuf, top: Option<PathBuf>) -> Result<Self> {
        Trash::open_at(parent, name, path, top, true)
    }

    fn open_at(
        parent: BorrowedFd<'_>,
        name: &OsStr,
        path: PathBuf,
        top: Option<PathBuf>,
        make: bool,
    ) -> Result<Self> {
        let me = uid();
        let dir = open_owned(parent, name, me, &path, make)?;
        let files = open_owned(dir.as_fd(), OsStr::new("files"), me, &path.join("files"), make)?;
        let info = open_owned(dir.as_fd(), OsStr::new("info"), me, &path.join("info"), make)?;
        Ok(Trash {
            path,
            top,
            dir,
            files,
            info,
            top_fd: None,
        })
    }

    /// The home trash `home` ([`home_trash`]), made if missing (with its data folder).
    pub fn home(home: &Path) -> Result<Self> {
        let data = home.parent().unwrap_or(home);
        let name = home
            .file_name()
            .ok_or_else(|| Error::NoTrash(home.to_path_buf()))?;
        if std::fs::symlink_metadata(data).is_err() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(data)
                .map_err(Error::io(Step::Make, data))?;
        }
        // the data folder is the user's own (their home): opened by path
        let parent = fs::open(
            data,
            OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(errno(Step::Stat, data))?;
        Trash::open_in(parent.as_fd(), name, home.to_path_buf(), None)
    }

    /// The trash for `path`: the home trash when `path` is on home's filesystem, else its
    /// drive's ([`Trash::on_drive`], with `top_of` finding the drive's top folder).
    pub fn for_path(path: &Path, home: &Path, top_of: impl FnOnce(&Path) -> Option<PathBuf>) -> Result<Self> {
        let meta = std::fs::symlink_metadata(path).map_err(Error::io(Step::Stat, path))?;
        // The data folder may not exist yet (a fresh account): its nearest existing folder tells
        // the file system, and the home trash is made with it, as the spec asks.
        let data = home.parent().unwrap_or(home);
        let home_dev = data
            .ancestors()
            .find_map(|a| std::fs::metadata(a).ok())
            .map(|m| m.dev());
        if home_dev == Some(meta.dev()) {
            return Trash::home(home);
        }
        let top = top_of(path).ok_or_else(|| Error::NoMount(path.to_path_buf()))?;
        Trash::on_drive(&top, path)
    }

    /// The trash on the drive whose top folder is `top`: `$top/.Trash/$uid` when `.Trash` is a
    /// real sticky folder owned by root (one another user made could be renamed under us), and
    /// `$uid` in it is ours or can be made; else `$top/.Trash-$uid`. Made if needed.
    pub fn on_drive(top: &Path, path: &Path) -> Result<Self> {
        Trash::on_drive_with_admin(top, path, 0)
    }

    /// [`Trash::on_drive`] trusting a `.Trash` owned by `admin` (root in use; tests pass
    /// themselves).
    #[doc(hidden)]
    pub fn on_drive_with_admin(top: &Path, path: &Path, admin: u32) -> Result<Self> {
        let top_fd = fs::open(
            top,
            OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| match e {
            rustix::io::Errno::ACCESS | rustix::io::Errno::PERM => Error::NoTrash(path.to_path_buf()),
            e => errno(Step::Stat, top)(e),
        })?;
        let me = uid().to_string();
        if let Ok(admin_fd) = fs::openat(&top_fd, ".Trash", DIR_FLAGS, Mode::empty())
            && let Ok(st) = fs::fstat(&admin_fd)
            && fs::FileType::from_raw_mode(st.st_mode) == fs::FileType::Directory
            && st.st_mode & 0o1000 != 0
            && st.st_uid == admin
            && let Ok(mut t) = Trash::open_in(
                admin_fd.as_fd(),
                OsStr::new(&me),
                top.join(".Trash").join(&me),
                Some(top.to_path_buf()),
            )
        {
            t.top_fd = Some(top_fd);
            return Ok(t);
        }
        let name = format!(".Trash-{me}");
        Trash::open_in(
            top_fd.as_fd(),
            OsStr::new(&name),
            top.join(&name),
            Some(top.to_path_buf()),
        )
        .map(|mut t| {
            t.top_fd = Some(top_fd);
            t
        })
        .map_err(|e| {
            if e.refused() {
                Error::NoTrash(path.to_path_buf())
            } else {
                e
            }
        })
    }

    /// The first free `name`, `name.2`, `name.3`, ... in this trash, reserved by creating its
    /// info file (`O_EXCL`, never through a link) with `text`. Returns the name.
    pub fn reserve(&self, base: &OsStr, text: &str) -> Result<OsString> {
        for n in 1u64.. {
            let number = if n > 1 { format!(".{n}") } else { String::new() };
            let mut name = OsString::from(shorten(base, NAME_MAX - INFO.len() - number.len()));
            name.push(number);
            if fs::statat(&self.files, name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW).is_ok() {
                continue;
            }
            let mut info_name = name.clone();
            info_name.push(INFO);
            let shown = self.path.join("info").join(&info_name);
            match fs::openat(
                &self.info,
                info_name.as_os_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            ) {
                Ok(fd) => {
                    if let Err(e) = std::fs::File::from(fd).write_all(text.as_bytes()) {
                        let _ = fs::unlinkat(&self.info, info_name.as_os_str(), AtFlags::empty());
                        return Err(Error::io(Step::Write, &shown)(e));
                    }
                    return Ok(name);
                }
                Err(rustix::io::Errno::EXIST) => continue,
                Err(e) => return Err(errno(Step::Write, &shown)(e)),
            }
        }
        unreachable!()
    }

    /// Moves the absolute `path` into this trash after writing its info file; `before` runs
    /// just before the move (Satchel's fault injection) and can stop it. Returns the name under
    /// `files/`. A failed move removes the info file again.
    pub fn put<E: From<Error>>(
        &self,
        path: &Path,
        before: impl FnOnce(&Path) -> std::result::Result<(), E>,
    ) -> std::result::Result<OsString, E> {
        let base = path.file_name().ok_or_else(|| Error::Root(path.to_path_buf()))?;
        let name = self.reserve(base, &info_text(path, self.top.as_deref()))?;
        let mut info_name = name.clone();
        info_name.push(INFO);
        let undo = || {
            let _ = fs::unlinkat(&self.info, info_name.as_os_str(), AtFlags::empty());
        };
        if let Err(e) = before(path) {
            undo();
            return Err(e);
        }
        if let Err(e) = rename_into(path, &self.files, &name) {
            undo();
            return Err(match e.raw_os_error() {
                Some(libc::EXDEV) => Error::OtherFilesystem(path.to_path_buf()),
                _ => Error::io(Step::Move, path)(e),
            }
            .into());
        }
        Ok(name)
    }

    /// The modification time of `name`'s info file.
    pub fn info_mtime(&self, name: &OsStr) -> Option<i64> {
        let mut info_name = name.to_os_string();
        info_name.push(INFO);
        fs::statat(&self.info, info_name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW)
            .ok()
            .map(|st| st.st_mtime)
    }

    /// Appends `bytes` to the file `name` in the trash folder (made 0600 if missing, never
    /// through a link): the spec's `directorysizes`.
    pub fn append(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let fd = fs::openat(
            &self.dir,
            name,
            OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?;
        std::fs::File::from(fd).write_all(bytes)
    }
}

/// One item in a trash, as its info file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The name under `files/` (and `info/<name>.trashinfo`).
    pub name: OsString,
    /// Where it came from: absolute for the home trash; for a drive's trash, the drive top
    /// joined with the relative `Path=` (only those are taken, see [`parse_info`]).
    pub original: PathBuf,
    /// `DeletionDate`, as written (`2026-12-12T15:30:00`, local time).
    pub deleted: String,
}

/// An info file bigger than this isn't one.
const INFO_MAX: u64 = 64 << 10;

/// Reads `Path=` and `DeletionDate=` from an info file. With `top` (a drive's trash), only a
/// relative path of plain names is taken, as the spec writes it, and joined to `top`: an
/// absolute path, `..`, `.` or an empty name could send a restore anywhere, so the item is
/// refused (`None`). Without `top` (the home trash), the path must be absolute.
pub fn parse_info(text: &[u8], top: Option<&Path>) -> Option<(PathBuf, String)> {
    let mut path = None;
    let mut date = String::new();
    let mut in_section = false;
    for line in text.split(|&b| b == b'\n') {
        let line = line.trim_ascii();
        if line.starts_with(b"[") {
            in_section = line == b"[Trash Info]";
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some(v) = line.strip_prefix(b"Path=") {
            let bytes: Vec<u8> = percent_encoding::percent_decode(v).collect();
            path = Some(PathBuf::from(OsString::from_vec(bytes)));
        } else if let Some(v) = line.strip_prefix(b"DeletionDate=") {
            date = String::from_utf8_lossy(v).into_owned();
        }
    }
    let p = path?;
    let p = match top {
        Some(top) => top.join(plain_relative(&p)?),
        None if p.is_absolute() => p,
        None => return None,
    };
    Some((p, date))
}

/// `p` when it is relative and made of plain names only (no `..`, `.`, empty names or NUL).
fn plain_relative(p: &Path) -> Option<&Path> {
    let bytes = p.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.contains(&0) || p.is_absolute() {
        return None;
    }
    bytes
        .split(|&b| b == b'/')
        .all(|c| !c.is_empty() && c != b"." && c != b"..")
        .then_some(p)
}

/// Whether `name` is one plain name: not empty, `.` or `..`, no `/` or NUL. Item names from an
/// info file's name are checked with it: `..trashinfo` would name `files/..`, the trash folder.
pub fn plain_name(name: &OsStr) -> bool {
    let b = name.as_bytes();
    !b.is_empty() && b != b"." && b != b".." && !b.contains(&b'/') && !b.contains(&0)
}

/// The names in the open folder `dir` (not `.` and `..`).
fn names_in(dir: BorrowedFd<'_>) -> io::Result<Vec<OsString>> {
    let mut out = Vec::new();
    let mut rd = fs::Dir::read_from(dir)?;
    while let Some(e) = rd.read() {
        let e = e?;
        let n = e.file_name().to_bytes();
        if n != b"." && n != b".." {
            out.push(OsStr::from_bytes(n).to_os_string());
        }
    }
    Ok(out)
}

/// Opens `path` as a folder, by path (a home data folder or a drive's mount point: the user's
/// own, or root's), for the folders below it to be opened from.
fn open_root(path: &Path) -> Result<OwnedFd> {
    fs::open(
        path,
        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(errno(Step::Stat, path))
}

fn missing(e: &Error) -> bool {
    e.raw_os_error() == Some(libc::ENOENT)
}

impl Trash {
    /// The home trash `home` when it exists (never made), checked like [`Trash::home`].
    pub fn existing_home(home: &Path) -> Result<Option<Self>> {
        let data = home.parent().unwrap_or(home);
        let name = home
            .file_name()
            .ok_or_else(|| Error::NoTrash(home.to_path_buf()))?;
        let parent = match open_root(data) {
            Ok(fd) => fd,
            Err(e) if missing(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        match Trash::open_at(parent.as_fd(), name, home.to_path_buf(), None, false) {
            Ok(t) => Ok(Some(t)),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The trash folders of ours that already exist on the drive whose top folder is `top`
    /// (none is made): `$top/.Trash/$uid` when `.Trash` is a real sticky folder owned by root,
    /// and `$top/.Trash-$uid`. Each is checked like a trash that is written to (a real folder
    /// with real `files` and `info`, all the user's, none a link); one that fails the check is
    /// left out, so nothing on it is listed, restored or deleted. On a drive someone else
    /// formatted the owners are theirs to choose: the checks that hold there are that no link
    /// is followed and that everything after goes through these descriptors.
    pub fn existing_on_drive(top: &Path) -> Vec<Self> {
        Trash::existing_on_drive_with_admin(top, 0)
    }

    /// [`Trash::existing_on_drive`] trusting a `.Trash` owned by `admin` (tests).
    #[doc(hidden)]
    pub fn existing_on_drive_with_admin(top: &Path, admin: u32) -> Vec<Self> {
        let me = uid().to_string();
        let mut out = Vec::new();
        if let Ok(Some(t)) = Trash::existing_in(top, &top.join(".Trash").join(&me), admin) {
            out.push(t);
        }
        if let Ok(Some(t)) = Trash::existing_in(top, &top.join(format!(".Trash-{me}")), admin) {
            out.push(t);
        }
        out
    }

    /// Opens again, checked and never made, the trash folder `dir` that a listing (or trashing)
    /// gave: the home trash `home`, `<top>/.Trash-$uid` or `<top>/.Trash/$uid`. Any other path is
    /// refused. `Ok(None)` when it is gone.
    pub fn existing(dir: &Path, home: &Path) -> Result<Option<Self>> {
        Trash::existing_with_admin(dir, home, 0)
    }

    /// [`Trash::existing`] trusting a `.Trash` owned by `admin` (tests).
    #[doc(hidden)]
    pub fn existing_with_admin(dir: &Path, home: &Path, admin: u32) -> Result<Option<Self>> {
        if dir == home {
            return Trash::existing_home(home);
        }
        let me = uid().to_string();
        let name = dir.file_name().map(OsStr::as_bytes);
        let parent = dir.parent();
        let top = if name == Some(format!(".Trash-{me}").as_bytes()) {
            parent
        } else if name == Some(me.as_bytes())
            && parent.and_then(Path::file_name) == Some(OsStr::new(".Trash"))
        {
            parent.and_then(Path::parent)
        } else {
            None
        };
        let top = top.ok_or_else(|| Error::NotOurs(dir.to_path_buf()))?;
        Trash::existing_in(top, dir, admin)
    }

    /// `dir` (`<top>/.Trash-$uid` or `<top>/.Trash/$uid`), opened from `top` without following
    /// a link and checked; `.Trash` only when root's (`admin`'s) and sticky.
    fn existing_in(top: &Path, dir: &Path, admin: u32) -> Result<Option<Self>> {
        let top_fd = match open_root(top) {
            Ok(fd) => fd,
            Err(e) if missing(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        let rel = dir
            .strip_prefix(top)
            .map_err(|_| Error::NotOurs(dir.to_path_buf()))?;
        let mut comps: Vec<&OsStr> = rel.iter().collect();
        let name = comps.pop().ok_or_else(|| Error::NotOurs(dir.to_path_buf()))?;
        let opened = match comps.as_slice() {
            [] => Trash::open_at(
                top_fd.as_fd(),
                name,
                dir.to_path_buf(),
                Some(top.to_path_buf()),
                false,
            ),
            [admin_dir] if *admin_dir == ".Trash" => {
                let shown = top.join(".Trash");
                let fd = match fs::openat(&top_fd, ".Trash", DIR_FLAGS, Mode::empty()) {
                    Ok(fd) => fd,
                    Err(rustix::io::Errno::NOENT) => return Ok(None),
                    Err(rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR) => {
                        return Err(Error::NotOurs(shown));
                    }
                    Err(e) => return Err(errno(Step::Stat, &shown)(e)),
                };
                let st = fs::fstat(&fd).map_err(errno(Step::Stat, &shown))?;
                if st.st_mode & 0o1000 == 0 || st.st_uid != admin {
                    return Err(Error::NotOurs(shown));
                }
                Trash::open_at(
                    fd.as_fd(),
                    name,
                    dir.to_path_buf(),
                    Some(top.to_path_buf()),
                    false,
                )
            }
            _ => return Err(Error::NotOurs(dir.to_path_buf())),
        };
        match opened {
            Ok(mut t) => {
                t.top_fd = Some(top_fd);
                Ok(Some(t))
            }
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The items in this trash: every info file (a regular file, read without following a link,
    /// at most 64 KiB) whose file is in `files/` and whose `Path=` is taken ([`parse_info`]).
    pub fn items(&self) -> Vec<Item> {
        let Ok(names) = names_in(self.info.as_fd()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for info_name in names {
            let Some(name) = info_name.as_bytes().strip_suffix(b".trashinfo") else {
                continue;
            };
            let name = OsStr::from_bytes(name).to_os_string();
            if !plain_name(&name)
                || fs::statat(&self.files, name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW).is_err()
            {
                continue; // an info file without its file
            }
            let Some(text) = self.read_info(&info_name) else {
                continue;
            };
            if let Some((original, deleted)) = parse_info(&text, self.top.as_deref()) {
                out.push(Item {
                    name,
                    original,
                    deleted,
                });
            }
        }
        out
    }

    fn read_info(&self, info_name: &OsStr) -> Option<Vec<u8>> {
        let fd = fs::openat(
            &self.info,
            info_name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        let st = fs::fstat(&fd).ok()?;
        if fs::FileType::from_raw_mode(st.st_mode) != fs::FileType::RegularFile
            || st.st_size as u64 > INFO_MAX
        {
            return None;
        }
        let mut text = Vec::new();
        io::Read::read_to_end(&mut io::Read::take(std::fs::File::from(fd), INFO_MAX), &mut text).ok()?;
        Some(text)
    }

    /// The open `files` folder: remove items from it (`unlinkat`, and a walk from it for a
    /// folder), never through its path.
    pub fn files_fd(&self) -> BorrowedFd<'_> {
        self.files.as_fd()
    }

    /// The open `info` folder.
    pub fn info_fd(&self) -> BorrowedFd<'_> {
        self.info.as_fd()
    }

    /// The names in `files/` and in `info/`, for emptying.
    pub fn all_names(&self) -> (Vec<OsString>, Vec<OsString>) {
        (
            names_in(self.files.as_fd()).unwrap_or_default(),
            names_in(self.info.as_fd()).unwrap_or_default(),
        )
    }

    /// Forgets `name` once its file is gone or restored: its info file and its
    /// `directorysizes` line.
    pub fn forget(&self, name: &OsStr) {
        if !plain_name(name) {
            return;
        }
        let mut info_name = name.to_os_string();
        info_name.push(INFO);
        let _ = fs::unlinkat(&self.info, info_name.as_os_str(), AtFlags::empty());
        self.forget_size(name);
    }

    /// Drops `name`'s line from `directorysizes`, rewritten in the trash folder's descriptor
    /// (read and written without following a link, swapped in with `renameat`).
    pub fn forget_size(&self, name: &OsStr) {
        let Ok(fd) = fs::openat(
            &self.dir,
            "directorysizes",
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) else {
            return;
        };
        let Ok(st) = fs::fstat(&fd) else { return };
        if fs::FileType::from_raw_mode(st.st_mode) != fs::FileType::RegularFile {
            return;
        }
        let mut text = Vec::new();
        if io::Read::read_to_end(&mut io::Read::take(std::fs::File::from(fd), 16 << 20), &mut text).is_err() {
            return;
        }
        let encoded = percent_encode(name.as_bytes(), PATH).to_string();
        let kept: Vec<&[u8]> = text
            .split(|&b| b == b'\n')
            .filter(|l| !l.is_empty() && l.splitn(3, |&b| b == b' ').nth(2) != Some(encoded.as_bytes()))
            .collect();
        let mut out = kept.join(&b'\n');
        if !out.is_empty() {
            out.push(b'\n');
        }
        let tmp = "directorysizes.new";
        let _ = fs::unlinkat(&self.dir, tmp, AtFlags::empty());
        let Ok(fd) = fs::openat(
            &self.dir,
            tmp,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        ) else {
            return;
        };
        if std::fs::File::from(fd).write_all(&out).is_ok() {
            let _ = fs::renameat(&self.dir, tmp, &self.dir, "directorysizes");
        } else {
            let _ = fs::unlinkat(&self.dir, tmp, AtFlags::empty());
        }
    }

    /// Removes `directorysizes` (emptying).
    pub fn clear_sizes(&self) {
        let _ = fs::unlinkat(&self.dir, "directorysizes", AtFlags::empty());
    }

    /// Moves `name` out of `files/` to the absolute `to`, never replacing anything there (the
    /// home trash, or a place the user picked). Missing parent folders of `to` are made.
    /// `EXDEV` comes back as it is: the caller copies (see [`Trash::file_through_fd`]).
    pub fn restore_to(&self, name: &OsStr, to: &Path) -> io::Result<()> {
        if !plain_name(name) {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        rename_out(&self.files, name, fs::CWD, to.as_os_str())
    }

    /// Moves `name` out of this drive trash's `files/` to `rel` below the drive's top folder,
    /// walking from the top's descriptor: every folder on the way is opened without following a
    /// link (made if missing) and must stay on the drive, so a link planted on the drive can't
    /// send the file elsewhere. `rel` must be plain names ([`parse_info`] gives only those).
    /// Returns where it went.
    pub fn restore_beneath(&self, name: &OsStr, rel: &Path) -> io::Result<PathBuf> {
        let (Some(top), Some(top_fd)) = (&self.top, &self.top_fd) else {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        };
        if !plain_name(name) {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        let rel = plain_relative(rel).ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let dev = fs::fstat(top_fd)?.st_dev;
        let mut comps: Vec<&OsStr> = rel.iter().collect();
        let last = comps
            .pop()
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let mut cur: Option<OwnedFd> = None;
        for c in comps {
            let parent = cur.as_ref().map_or(top_fd.as_fd(), |f| f.as_fd());
            match fs::mkdirat(parent, c, Mode::from_raw_mode(0o777)) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                Err(e) => return Err(e.into()),
            }
            let fd = fs::openat(parent, c, DIR_FLAGS, Mode::empty())?;
            if fs::fstat(&fd)?.st_dev != dev {
                return Err(io::Error::from_raw_os_error(libc::EXDEV));
            }
            cur = Some(fd);
        }
        let parent = cur.as_ref().map_or(top_fd.as_fd(), |f| f.as_fd());
        rename_out(&self.files, name, parent, last)?;
        Ok(top.join(rel))
    }

    /// A path that reaches `name` in `files/` through this trash's open descriptor
    /// (`/proc/self/fd/N/name`), for a copy across filesystems that takes paths.
    pub fn file_through_fd(&self, name: &OsStr) -> PathBuf {
        use std::os::fd::AsRawFd;
        PathBuf::from(format!("/proc/self/fd/{}", self.files.as_raw_fd())).join(name)
    }
}

/// `renameat2(RENAME_NOREPLACE)` of `name` in `from` to `to` in `dir`, or a check first where
/// the filesystem lacks it.
fn rename_out(from: &OwnedFd, name: &OsStr, dir: BorrowedFd<'_>, to: &OsStr) -> io::Result<()> {
    match fs::renameat_with(from, name, dir, to, fs::RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS | rustix::io::Errno::OPNOTSUPP) => {
            if fs::statat(dir, to, AtFlags::SYMLINK_NOFOLLOW).is_ok() {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            fs::renameat(from, name, dir, to).map_err(Into::into)
        }
        Err(e) => Err(e.into()),
    }
}

/// `renameat2(RENAME_NOREPLACE)` of `from` into the open folder `dir` as `name`, or a check
/// first where the filesystem lacks it.
fn rename_into(from: &Path, dir: &OwnedFd, name: &OsStr) -> io::Result<()> {
    match fs::renameat_with(fs::CWD, from, dir, name, fs::RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS | rustix::io::Errno::OPNOTSUPP) => {
            if fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).is_ok() {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            fs::renameat(fs::CWD, from, dir, name).map_err(Into::into)
        }
        Err(e) => Err(e.into()),
    }
}

/// The top folder of the filesystem `path` is on, found by walking up while the device stays
/// the same. For callers without a mount table (Satchel uses its own).
pub fn device_top(path: &Path) -> Option<PathBuf> {
    let dev = std::fs::symlink_metadata(path).ok()?.dev();
    let mut top = path.to_path_buf();
    while let Some(parent) = top.parent() {
        match std::fs::metadata(parent) {
            Ok(m) if m.dev() == dev => top = parent.to_path_buf(),
            _ => break,
        }
    }
    Some(top)
}

/// `YYYY-MM-DDThh:mm:ss` in local time.
pub fn now_local() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0);
    // SAFETY: localtime_r writes only into `tm`, which outlives the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if !ok {
        return "1970-01-01T00:00:00".into();
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// The `.trashinfo` text for `path` (relative to `top` for a drive's trash).
pub fn info_text(path: &Path, top: Option<&Path>) -> String {
    let written = match top {
        Some(top) => path.strip_prefix(top).unwrap_or(path),
        None => path,
    };
    format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode(written),
        now_local()
    )
}

/// `rename(2)` that never replaces: `renameat2(RENAME_NOREPLACE)`, or a check first where the
/// filesystem lacks it.
pub fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    let from_c = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to_c = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP) => {
            if to.symlink_metadata().is_ok() {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            std::fs::rename(from, to)
        }
        _ => Err(e),
    }
}

/// Where trashing put something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trashed {
    pub trash_dir: PathBuf,
    /// The name under `files/` (and `info/<name>.trashinfo`).
    pub name: OsString,
    pub original: PathBuf,
}

impl Trashed {
    pub fn file(&self) -> PathBuf {
        self.trash_dir.join("files").join(&self.name)
    }

    pub fn info(&self) -> PathBuf {
        let mut n = self.name.clone();
        n.push(INFO);
        self.trash_dir.join("info").join(n)
    }
}

/// Moves `path` to its trash (home or its drive's). A link is trashed itself, never what it
/// points at.
pub fn trash(path: &Path) -> Result<Trashed> {
    trash_in(path, &home_trash(), device_top)
}

/// [`trash`] with the home trash and the drive-top lookup given.
pub fn trash_in(path: &Path, home: &Path, top_of: impl FnOnce(&Path) -> Option<PathBuf>) -> Result<Trashed> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(Error::io(Step::Stat, path))?
            .join(path)
    };
    let trash = Trash::for_path(&path, home, top_of)?;
    let name = trash.put(&path, |_| Ok::<(), Error>(()))?;
    Ok(Trashed {
        trash_dir: trash.path,
        name,
        original: path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn file(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
        p
    }

    fn count(dir: &Path) -> usize {
        std::fs::read_dir(dir).map(|r| r.count()).unwrap_or(0)
    }

    fn moved(t: &Trash, p: &Path) -> Result<OsString> {
        t.put(p, |_| Ok::<(), Error>(()))
    }

    #[test]
    fn the_home_trash_gets_the_file_and_an_info_file() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("data/Trash");
        let pic = file(root.path(), "pics/a b%.png");
        let t = trash_in(&pic, &home, device_top).unwrap();
        assert_eq!(t.trash_dir, home);
        assert!(!pic.exists());
        assert!(t.file().exists());
        let info = std::fs::read_to_string(t.info()).unwrap();
        assert!(info.contains(&format!("Path={}/pics/a%20b%25.png", root.path().display())));
        let again = file(root.path(), "pics/a b%.png");
        let t2 = trash_in(&again, &home, device_top).unwrap();
        assert_eq!(t2.name, OsString::from("a b%.png.2"));
        for d in [&home, &home.join("files"), &home.join("info")] {
            assert_eq!(std::fs::metadata(d).unwrap().permissions().mode() & 0o077, 0);
        }
    }

    #[test]
    fn a_name_as_long_as_names_get_goes_to_the_trash_and_back() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("data/Trash");
        // 85 characters of three bytes: the cut must not split one
        let long = "\u{65e5}".repeat(85);
        for again in [false, true] {
            let pic = file(root.path(), &format!("pics/{long}"));
            let t = trash_in(&pic, &home, device_top).unwrap();
            assert!(!pic.exists() && t.file().exists() && t.info().exists());
            assert!(t.name.to_str().is_some(), "{:?}", t.name);
            let held = Trash::existing_home(&home).unwrap().unwrap();
            let items = held.items();
            assert_eq!(items.len(), 1 + usize::from(again));
            assert!(items.iter().all(|i| i.original == pic), "{items:?}");
        }
    }

    #[test]
    fn a_linked_home_trash_is_refused_and_nothing_moves() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = root.path().join("someone-else");
        std::fs::create_dir_all(elsewhere.join("files")).unwrap();
        std::fs::create_dir_all(elsewhere.join("info")).unwrap();
        std::fs::create_dir_all(root.path().join("data")).unwrap();
        let home = root.path().join("data/Trash");
        symlink(&elsewhere, &home).unwrap();
        let pic = file(root.path(), "pics/secret.jpg");
        assert!(matches!(
            trash_in(&pic, &home, device_top),
            Err(Error::NotOurs(_))
        ));
        assert!(pic.exists());
        assert_eq!(count(&elsewhere.join("files")), 0);
    }

    // X4 #2: a drive's `.Trash-<uid>` (or its `files`/`info`) planted as a link
    #[test]
    fn a_planted_drive_trash_link_is_refused() {
        let top = tempfile::tempdir().unwrap();
        let top = top.path();
        let elsewhere = top.join("someone-else");
        std::fs::create_dir_all(elsewhere.join("files")).unwrap();
        std::fs::create_dir_all(elsewhere.join("info")).unwrap();
        let pic = file(top, "photos/secret.jpg");
        let mine = top.join(format!(".Trash-{}", uid()));
        symlink(&elsewhere, &mine).unwrap();
        assert!(matches!(Trash::on_drive(top, &pic), Err(Error::NotOurs(_))));

        std::fs::remove_file(&mine).unwrap();
        std::fs::create_dir(&mine).unwrap();
        symlink(elsewhere.join("files"), mine.join("files")).unwrap();
        assert!(matches!(Trash::on_drive(top, &pic), Err(Error::NotOurs(_))));
        assert!(pic.exists());
        assert_eq!(count(&elsewhere.join("files")), 0);
    }

    #[test]
    fn only_a_real_sticky_admin_trash_is_used() {
        let top = tempfile::tempdir().unwrap();
        let top = top.path();
        let me = uid();
        let elsewhere = top.join("someone-else");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let pic = file(top, "photos/p.jpg");
        let own = top.join(format!(".Trash-{me}"));
        let admin_mine = top.join(".Trash").join(me.to_string());

        // `.Trash` as a link to a sticky folder: not the admin's trash
        let sticky = top.join("sticky");
        std::fs::create_dir(&sticky).unwrap();
        std::fs::set_permissions(&sticky, std::fs::Permissions::from_mode(0o1777)).unwrap();
        symlink(&sticky, top.join(".Trash")).unwrap();
        assert_eq!(Trash::on_drive_with_admin(top, &pic, me).unwrap().path, own);
        assert!(!sticky.join(me.to_string()).exists());

        // a real sticky `.Trash` of the admin's: used
        std::fs::remove_file(top.join(".Trash")).unwrap();
        std::fs::create_dir(top.join(".Trash")).unwrap();
        std::fs::set_permissions(top.join(".Trash"), std::fs::Permissions::from_mode(0o1777)).unwrap();
        let t = Trash::on_drive_with_admin(top, &pic, me).unwrap();
        assert_eq!(t.path, admin_mine);
        let name = moved(&t, &pic).unwrap();
        let mut info = name.clone();
        info.push(INFO);
        let text = std::fs::read_to_string(admin_mine.join("info").join(info)).unwrap();
        assert!(text.contains("Path=photos/p.jpg\n"));

        // X4 #10: the same sticky `.Trash` owned by anyone but the admin (root): not used
        let pic = file(top, "photos/q.jpg");
        assert_eq!(
            Trash::on_drive_with_admin(top, &pic, me.wrapping_add(1))
                .unwrap()
                .path,
            own
        );

        // not sticky: not used
        std::fs::set_permissions(top.join(".Trash"), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(Trash::on_drive_with_admin(top, &pic, me).unwrap().path, own);

        // sticky, but `<uid>` in it is a planted link: our own instead
        std::fs::set_permissions(top.join(".Trash"), std::fs::Permissions::from_mode(0o1777)).unwrap();
        std::fs::remove_dir_all(&admin_mine).unwrap();
        symlink(&elsewhere, &admin_mine).unwrap();
        assert_eq!(Trash::on_drive_with_admin(top, &pic, me).unwrap().path, own);
        assert!(!elsewhere.join("files").exists());
    }

    #[test]
    fn opening_an_existing_trash_never_makes_one() {
        let root = tempfile::tempdir().unwrap();
        let top = root.path().join("stick");
        std::fs::create_dir(&top).unwrap();
        assert!(Trash::existing_on_drive(&top).is_empty());
        assert_eq!(count(&top), 0);
        let home = root.path().join("data/Trash");
        assert!(Trash::existing_home(&home).unwrap().is_none());
        assert!(!root.path().join("data").exists());
        // a trash folder without `info` is not one: left alone, not completed
        std::fs::create_dir_all(top.join(format!(".Trash-{}/files", uid()))).unwrap();
        assert!(Trash::existing_on_drive(&top).is_empty());
        assert!(!top.join(format!(".Trash-{}/info", uid())).exists());
        // only our trash folder names are reopened
        assert!(Trash::existing(root.path(), &home).is_err());
        assert!(Trash::existing(&top.join("x/.Trash-1"), &home).is_err());
    }

    #[test]
    fn items_read_info_files_without_following_links() {
        let root = tempfile::tempdir().unwrap();
        let top = root.path().join("stick");
        let dir = top.join(format!(".Trash-{}", uid()));
        std::fs::create_dir_all(dir.join("files")).unwrap();
        std::fs::create_dir_all(dir.join("info")).unwrap();
        let secret = root.path().join("secret");
        std::fs::write(&secret, "[Trash Info]\nPath=leaked\n").unwrap();
        for n in ["linked", "big", "ok", "fifo"] {
            std::fs::write(dir.join("files").join(n), n).unwrap();
        }
        symlink(&secret, dir.join("info/linked.trashinfo")).unwrap();
        std::fs::write(
            dir.join("info/big.trashinfo"),
            format!("[Trash Info]\nPath=big\n{}", "x".repeat(70 << 10)),
        )
        .unwrap();
        std::fs::write(dir.join("info/ok.trashinfo"), "[Trash Info]\nPath=a/ok\n").unwrap();
        rustix::fs::mknodat(
            fs::CWD,
            dir.join("info/fifo.trashinfo").as_path(),
            fs::FileType::Fifo,
            Mode::RUSR | Mode::WUSR,
            0,
        )
        .unwrap();
        std::fs::write(dir.join("info/gone.trashinfo"), "[Trash Info]\nPath=gone\n").unwrap();
        let t = Trash::existing_on_drive(&top).pop().unwrap();
        let items = t.items();
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].name, "ok");
        assert_eq!(items[0].original, top.join("a/ok"));
        // restored beneath the top, the folder made; a second time there's nothing to move
        assert_eq!(
            t.restore_beneath(OsStr::new("ok"), Path::new("a/ok")).unwrap(),
            top.join("a/ok")
        );
        assert_eq!(std::fs::read(top.join("a/ok")).unwrap(), b"ok");
        assert!(t.restore_beneath(OsStr::new("ok"), Path::new("a/ok")).is_err());
        // never over something, never through a link, never with `..`
        assert!(t.restore_beneath(OsStr::new("big"), Path::new("a/ok")).is_err());
        symlink(root.path(), top.join("way")).unwrap();
        assert!(
            t.restore_beneath(OsStr::new("big"), Path::new("way/big"))
                .is_err()
        );
        assert!(t.restore_beneath(OsStr::new("big"), Path::new("../big")).is_err());
        assert!(t.restore_beneath(OsStr::new("big"), Path::new("/big")).is_err());
        assert!(!root.path().join("big").exists());
        assert!(dir.join("files/big").exists());
    }

    #[test]
    fn forgetting_a_size_rewrites_it_in_the_held_folder() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("data/Trash");
        let t = Trash::home(&home).unwrap();
        t.append("directorysizes", b"5 1 a\n7 2 b\n").unwrap();
        t.forget_size(OsStr::new("a"));
        assert_eq!(
            std::fs::read_to_string(home.join("directorysizes")).unwrap(),
            "7 2 b\n"
        );
        // a link in its place is neither read nor written through
        let other = root.path().join("other");
        std::fs::write(&other, "9 9 b\n").unwrap();
        std::fs::remove_file(home.join("directorysizes")).unwrap();
        symlink(&other, home.join("directorysizes")).unwrap();
        t.forget_size(OsStr::new("b"));
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "9 9 b\n");
    }

    #[test]
    fn someone_elses_trash_folder_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let parent = fs::open(root.path(), OFlags::DIRECTORY | OFlags::RDONLY, Mode::empty()).unwrap();
        std::fs::create_dir(root.path().join(".Trash-1000")).unwrap();
        let shown = root.path().join(".Trash-1000");
        assert!(open_owned(parent.as_fd(), OsStr::new(".Trash-1000"), uid(), &shown, true).is_ok());
        assert!(matches!(
            open_owned(parent.as_fd(), OsStr::new(".Trash-1000"), uid().wrapping_add(1), &shown, false),
            Err(Error::NotOurs(p)) if p == shown
        ));
    }

    // X4 #10, the race window made certain: the trash is checked, then swapped for a link to
    // someone else's folder before the info file and the move. Both go to the checked folder.
    #[test]
    fn a_trash_swapped_after_the_check_still_gets_the_file() {
        let root = tempfile::tempdir().unwrap();
        let top = root.path().join("drive");
        let evil = root.path().join("evil");
        std::fs::create_dir_all(evil.join("files")).unwrap();
        std::fs::create_dir_all(evil.join("info")).unwrap();
        let pic = file(&top, "photos/secret.jpg");
        let real = top.join(format!(".Trash-{}", uid()));
        let t = Trash::on_drive(&top, &pic).unwrap();
        let parked = top.join("parked");
        std::fs::rename(&real, &parked).unwrap();
        symlink(&evil, &real).unwrap();
        let name = moved(&t, &pic).unwrap();
        assert!(parked.join("files").join(&name).exists());
        assert_eq!(count(&parked.join("info")), 1);
        assert_eq!(count(&evil.join("files")), 0);
        assert_eq!(count(&evil.join("info")), 0);
        // the same swap in the last moment (after the info file, before the move)
        let pic = file(&top, "photos/second.jpg");
        std::fs::remove_file(&real).unwrap();
        std::fs::rename(&parked, &real).unwrap();
        let t = Trash::on_drive(&top, &pic).unwrap();
        let name = t
            .put(&pic, |_| {
                std::fs::rename(&real, &parked).unwrap();
                symlink(&evil, &real).unwrap();
                Ok::<(), Error>(())
            })
            .unwrap();
        assert!(parked.join("files").join(&name).exists());
        assert_eq!(count(&evil.join("files")), 0);
        assert_eq!(count(&evil.join("info")), 0);
    }

    // X4 #10: the folder swapped for a link to someone else's between the check and the move.
    // Every move goes into the folder that was checked, or fails and leaves the file.
    #[test]
    fn a_trash_swapped_mid_trash_never_receives_a_file() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let root = tempfile::tempdir().unwrap();
        let top = root.path().join("drive");
        let evil = root.path().join("evil");
        std::fs::create_dir_all(evil.join("files")).unwrap();
        std::fs::create_dir_all(evil.join("info")).unwrap();
        std::fs::create_dir_all(top.join("photos")).unwrap();
        let name = format!(".Trash-{}", uid());
        let real = top.join(&name);
        let pic0 = file(&top, "photos/first.jpg");
        Trash::on_drive(&top, &pic0).unwrap();
        let link = top.join("evil-link");
        symlink(&evil, &link).unwrap();
        let parked = top.join("parked");

        let stop = Arc::new(AtomicBool::new(false));
        let swaps = Arc::new(AtomicUsize::new(0));
        let swapper = {
            let (stop, swaps) = (stop.clone(), swaps.clone());
            let (real, link, parked) = (real.clone(), link.clone(), parked.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    // real -> parked, link -> real (the swap), then back
                    if std::fs::rename(&real, &parked).is_ok() {
                        let _ = std::fs::rename(&link, &real);
                        std::thread::yield_now();
                        let _ = std::fs::rename(&real, &link);
                        let _ = std::fs::rename(&parked, &real);
                        swaps.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
        };
        let (mut ok, mut refused) = (0, 0);
        for i in 0..1500 {
            let p = file(&top, &format!("photos/{i}.jpg"));
            match Trash::on_drive(&top, &p).and_then(|t| moved(&t, &p)) {
                Ok(_) => {
                    ok += 1;
                    assert!(!p.exists());
                }
                Err(_) => {
                    refused += 1;
                    assert!(p.exists(), "a failed trash moved {i}.jpg");
                }
            }
        }
        stop.store(true, Ordering::Relaxed);
        swapper.join().unwrap();
        assert!(swaps.load(Ordering::Relaxed) > 0, "the swapper never ran");
        assert_eq!(count(&evil.join("files")), 0, "{ok} moved, {refused} refused");
        assert_eq!(count(&evil.join("info")), 0);
        // everything moved is in the real trash (or the parked one, the same folder)
        assert!(real.exists() || parked.exists());
    }

    #[test]
    fn a_failed_move_leaves_no_info_file() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("Trash");
        let t = Trash::home(&home).unwrap();
        let pic = file(root.path(), "p.jpg");
        let r = t.put(&pic, |p| {
            Err(Error::io(Step::Move, p)(io::Error::from_raw_os_error(libc::EIO)))
        });
        assert!(r.is_err());
        assert_eq!(count(&home.join("info")), 0);
        assert!(pic.exists());
        let gone = root.path().join("gone.jpg");
        assert!(moved(&t, &gone).is_err());
        assert_eq!(count(&home.join("info")), 0);
    }

    #[test]
    fn directory_sizes_append_without_following_a_link() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("Trash");
        let t = Trash::home(&home).unwrap();
        t.append("directorysizes", b"1 2 a\n").unwrap();
        t.append("directorysizes", b"3 4 b\n").unwrap();
        assert_eq!(
            std::fs::read(home.join("directorysizes")).unwrap(),
            b"1 2 a\n3 4 b\n"
        );
        let elsewhere = root.path().join("x");
        std::fs::write(&elsewhere, b"").unwrap();
        symlink(&elsewhere, home.join("sizes-link")).unwrap();
        assert!(t.append("sizes-link", b"no").is_err());
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"");
    }

    #[test]
    fn rename_never_replaces() {
        let root = tempfile::tempdir().unwrap();
        let a = file(root.path(), "a");
        let b = file(root.path(), "b");
        assert_eq!(
            rename_noreplace(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(a.exists());
    }
}
