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
//! The info file is written first (with `O_EXCL`, which also reserves the name), then the file
//! is renamed into `files/`; if the rename fails the info file is removed again.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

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

/// Makes `dir` (and its `files`, `info`) if missing; refuses links and other users' folders.
pub fn ensure_trash_dir(dir: &Path) -> Result<()> {
    ensure_owned_by(dir, uid())
}

fn ensure_owned_by(dir: &Path, owner: u32) -> Result<()> {
    for d in [dir.to_path_buf(), dir.join("files"), dir.join("info")] {
        match fs::symlink_metadata(&d) {
            Ok(m) if m.file_type().is_dir() && m.uid() == owner => {}
            Ok(_) => return Err(Error::NotOurs(d)),
            // mkdir never follows a link in the last component: a link planted since the
            // check makes it fail rather than land elsewhere
            Err(_) => fs::DirBuilder::new()
                .mode(0o700)
                .create(&d)
                .map_err(Error::io(Step::Make, &d))?,
        }
    }
    Ok(())
}

/// The trash folder for `path`, made if needed, and the drive top relative paths are written
/// against (`None` for the home trash: absolute paths). `home` is the home trash
/// ([`home_trash`]); `top_of` finds the top folder of the drive `path` is on.
pub fn place(
    path: &Path,
    home: &Path,
    top_of: impl FnOnce(&Path) -> Option<PathBuf>,
) -> Result<(PathBuf, Option<PathBuf>)> {
    let meta = fs::symlink_metadata(path).map_err(Error::io(Step::Stat, path))?;
    // The data folder may not exist yet (a fresh account): its nearest existing folder tells the
    // file system, and the home trash is made with it, as the spec asks.
    let data = home.parent().unwrap_or(home);
    let home_dev = data
        .ancestors()
        .find_map(|a| fs::metadata(a).ok())
        .map(|m| m.dev());
    if home_dev == Some(meta.dev()) {
        if fs::symlink_metadata(data).is_err() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(data)
                .map_err(Error::io(Step::Make, data))?;
        }
        ensure_trash_dir(home)?;
        return Ok((home.to_path_buf(), None));
    }
    let top = top_of(path).ok_or_else(|| Error::NoMount(path.to_path_buf()))?;
    let dir = drive_trash(&top, path)?;
    Ok((dir, Some(top)))
}

/// The trash folder on the drive whose top folder is `top`: `$top/.Trash/$uid` when `.Trash` is a
/// real sticky folder (never a link) and `$uid` in it is ours or can be made, else
/// `$top/.Trash-$uid`. Made if needed.
pub fn drive_trash(top: &Path, path: &Path) -> Result<PathBuf> {
    let admin = top.join(".Trash");
    if let Ok(m) = fs::symlink_metadata(&admin)
        && m.file_type().is_dir()
        && m.mode() & 0o1000 != 0
    {
        let dir = admin.join(uid().to_string());
        if ensure_trash_dir(&dir).is_ok() {
            return Ok(dir);
        }
    }
    let dir = top.join(format!(".Trash-{}", uid()));
    ensure_trash_dir(&dir).map_err(|e| {
        if e.refused() {
            Error::NoTrash(path.to_path_buf())
        } else {
            e
        }
    })?;
    Ok(dir)
}

/// The top folder of the filesystem `path` is on, found by walking up while the device stays
/// the same. For callers without a mount table (Satchel uses its own).
pub fn device_top(path: &Path) -> Option<PathBuf> {
    let dev = fs::symlink_metadata(path).ok()?.dev();
    let mut top = path.to_path_buf();
    while let Some(parent) = top.parent() {
        match fs::metadata(parent) {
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

/// The first free `name`, `name.2`, `name.3`, ... in the trash `dir`, reserved by creating its
/// info file with `O_EXCL`. Returns the name and the info file.
pub fn reserve(dir: &Path, base: &OsStr, info_text: &str) -> Result<(OsString, PathBuf)> {
    for n in 1u64.. {
        let mut name = base.to_os_string();
        if n > 1 {
            name.push(format!(".{n}"));
        }
        if fs::symlink_metadata(dir.join("files").join(&name)).is_ok() {
            continue;
        }
        let mut info_name = name.clone();
        info_name.push(".trashinfo");
        let info = dir.join("info").join(info_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&info)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(info_text.as_bytes()) {
                    let _ = fs::remove_file(&info);
                    return Err(Error::io(Step::Write, &info)(e));
                }
                return Ok((name, info));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error::io(Step::Write, &info)(e)),
        }
    }
    unreachable!()
}

/// Moves the absolute `path` into the trash folder `dir` (from [`place`]) with `rename`, after
/// writing its info file. `top` is the drive top from [`place`]. Returns the name under
/// `files/`. A failed rename removes the info file again and returns the rename's error.
pub fn put<E: From<Error>>(
    path: &Path,
    dir: &Path,
    top: Option<&Path>,
    rename: impl FnOnce(&Path, &Path) -> std::result::Result<(), E>,
) -> std::result::Result<OsString, E> {
    let base = path.file_name().ok_or_else(|| Error::Root(path.to_path_buf()))?;
    let (name, info) = reserve(dir, base, &info_text(path, top))?;
    let target = dir.join("files").join(&name);
    if let Err(e) = rename(path, &target) {
        let _ = fs::remove_file(&info);
        return Err(e);
    }
    Ok(name)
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
            fs::rename(from, to)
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
        n.push(".trashinfo");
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
    let (dir, top) = place(&path, home, top_of)?;
    let name = put(&path, &dir, top.as_deref(), |from, to| {
        rename_noreplace(from, to).map_err(|e| match e.raw_os_error() {
            Some(libc::EXDEV) => Error::OtherFilesystem(from.to_path_buf()),
            _ => Error::io(Step::Move, from)(e),
        })
    })?;
    Ok(Trashed {
        trash_dir: dir,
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
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"x").unwrap();
        p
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
        let info = fs::read_to_string(t.info()).unwrap();
        assert!(info.contains(&format!("Path={}/pics/a%20b%25.png", root.path().display())));
        let again = file(root.path(), "pics/a b%.png");
        let t2 = trash_in(&again, &home, device_top).unwrap();
        assert_eq!(t2.name, OsString::from("a b%.png.2"));
        for d in [&home, &home.join("files"), &home.join("info")] {
            assert_eq!(fs::metadata(d).unwrap().permissions().mode() & 0o077, 0);
        }
    }

    #[test]
    fn a_linked_home_trash_is_refused_and_nothing_moves() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = root.path().join("someone-else");
        fs::create_dir_all(elsewhere.join("files")).unwrap();
        fs::create_dir_all(elsewhere.join("info")).unwrap();
        fs::create_dir_all(root.path().join("data")).unwrap();
        let home = root.path().join("data/Trash");
        symlink(&elsewhere, &home).unwrap();
        let pic = file(root.path(), "pics/secret.jpg");
        assert!(matches!(
            trash_in(&pic, &home, device_top),
            Err(Error::NotOurs(_))
        ));
        assert!(pic.exists());
        assert_eq!(fs::read_dir(elsewhere.join("files")).unwrap().count(), 0);
    }

    // X4 #2: a drive's `.Trash-<uid>` (or its `files`/`info`) planted as a link
    #[test]
    fn a_planted_drive_trash_link_is_refused() {
        let top = tempfile::tempdir().unwrap();
        let top = top.path();
        let elsewhere = top.join("someone-else");
        fs::create_dir_all(elsewhere.join("files")).unwrap();
        fs::create_dir_all(elsewhere.join("info")).unwrap();
        let pic = file(top, "photos/secret.jpg");
        let mine = top.join(format!(".Trash-{}", uid()));
        symlink(&elsewhere, &mine).unwrap();
        assert!(matches!(drive_trash(top, &pic), Err(Error::NotOurs(_))));

        fs::remove_file(&mine).unwrap();
        fs::create_dir(&mine).unwrap();
        symlink(elsewhere.join("files"), mine.join("files")).unwrap();
        assert!(matches!(drive_trash(top, &pic), Err(Error::NotOurs(_))));
        assert!(pic.exists());
        assert_eq!(fs::read_dir(elsewhere.join("files")).unwrap().count(), 0);
    }

    #[test]
    fn a_planted_admin_trash_falls_back_to_our_own() {
        let top = tempfile::tempdir().unwrap();
        let top = top.path();
        let elsewhere = top.join("someone-else");
        fs::create_dir_all(&elsewhere).unwrap();
        let pic = file(top, "photos/p.jpg");
        // `.Trash` as a link to a sticky folder: not the admin's trash
        let sticky = top.join("sticky");
        fs::create_dir(&sticky).unwrap();
        fs::set_permissions(&sticky, fs::Permissions::from_mode(0o1777)).unwrap();
        symlink(&sticky, top.join(".Trash")).unwrap();
        assert_eq!(
            drive_trash(top, &pic).unwrap(),
            top.join(format!(".Trash-{}", uid()))
        );
        assert!(!sticky.join(uid().to_string()).exists());

        // a real sticky `.Trash` whose `<uid>` is a planted link: ours instead
        fs::remove_file(top.join(".Trash")).unwrap();
        fs::create_dir(top.join(".Trash")).unwrap();
        fs::set_permissions(top.join(".Trash"), fs::Permissions::from_mode(0o1777)).unwrap();
        symlink(&elsewhere, top.join(".Trash").join(uid().to_string())).unwrap();
        assert_eq!(
            drive_trash(top, &pic).unwrap(),
            top.join(format!(".Trash-{}", uid()))
        );
        assert!(!elsewhere.join("files").exists());
    }

    #[test]
    fn someone_elses_trash_folder_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(".Trash-1000");
        fs::create_dir_all(dir.join("files")).unwrap();
        fs::create_dir_all(dir.join("info")).unwrap();
        assert!(ensure_owned_by(&dir, uid()).is_ok());
        assert!(matches!(ensure_owned_by(&dir, uid().wrapping_add(1)), Err(Error::NotOurs(p)) if p == dir));
    }

    #[test]
    fn the_admin_trash_is_used_when_sticky_and_relative_paths_are_written() {
        let top = tempfile::tempdir().unwrap();
        let top = top.path();
        fs::create_dir(top.join(".Trash")).unwrap();
        fs::set_permissions(top.join(".Trash"), fs::Permissions::from_mode(0o1777)).unwrap();
        let pic = file(top, "photos/p.jpg");
        let dir = drive_trash(top, &pic).unwrap();
        assert_eq!(dir, top.join(".Trash").join(uid().to_string()));
        let name = put(&pic, &dir, Some(top), |a, b| {
            rename_noreplace(a, b).map_err(Error::io(Step::Move, a))
        })
        .unwrap();
        let mut info = name.clone();
        info.push(".trashinfo");
        let text = fs::read_to_string(dir.join("info").join(info)).unwrap();
        assert!(text.contains("Path=photos/p.jpg\n"));
    }

    #[test]
    fn a_failed_rename_leaves_no_info_file() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("Trash");
        ensure_trash_dir(&home).unwrap();
        let pic = file(root.path(), "p.jpg");
        let r: std::result::Result<OsString, Error> = put(&pic, &home, None, |a, _| {
            Err(Error::io(Step::Move, a)(io::Error::from_raw_os_error(libc::EIO)))
        });
        assert!(r.is_err());
        assert_eq!(fs::read_dir(home.join("info")).unwrap().count(), 0);
        assert!(pic.exists());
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
