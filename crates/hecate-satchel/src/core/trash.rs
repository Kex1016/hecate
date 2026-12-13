//! The freedesktop trash (spec 1.0), home and per mount.
//!
//! A file on the home filesystem goes to `$XDG_DATA_HOME/Trash`. A file on another mount goes
//! to that mount's own trash (`<top>/.Trash/<uid>` when the admin made a sticky `.Trash`, else
//! `<top>/.Trash-<uid>`), so trashing on a USB stick is a rename, never a copy into home. When
//! no trash can be used there (read-only, a filesystem that won't take the folder), trashing
//! fails and the UI offers "delete for good" instead; nothing is ever copied silently.
//!
//! The info file is written first (with `O_EXCL`, which also reserves the name), then the file
//! is renamed into `files/`; if the rename fails the info file is removed again. Listing skips
//! info files without a file and files without an info file, as the spec says.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode, percent_encode};

use crate::core::ops::fault::Point;
use crate::core::ops::{Ctx, rename_noreplace};
use crate::core::vfs::mounts::Mounts;
use crate::core::vfs::{
    Backend, Cancel, Caps, Entry, Error, Extra, IoContext, Loc, Op, Result, WatchMode, list_local,
};

const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

/// `$XDG_DATA_HOME/Trash`.
pub fn home_trash() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    data.join("Trash")
}

/// Where trashing put something: enough to restore it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

    /// The id [`Loc::Trash`] uses: the trash folder's hash, `:`, the name in `files/`.
    pub fn id(&self) -> OsString {
        let mut h = DefaultHasher::new();
        self.trash_dir.hash(&mut h);
        let mut id = format!("{:016x}:", h.finish()).into_bytes();
        id.extend_from_slice(self.name.as_bytes());
        OsString::from_vec(id)
    }
}

/// One entry in the trash, as listed.
#[derive(Debug, Clone)]
pub struct TrashEntry {
    pub item: Trashed,
    /// `DeletionDate`, as written (`2026-12-12T15:30:00`, local time).
    pub deleted: String,
}

/// Makes `dir` (and its `files`, `info`) if missing; refuses symlinks and other users' folders.
fn ensure_trash_dir(dir: &Path) -> Result<()> {
    for d in [dir.to_path_buf(), dir.join("files"), dir.join("info")] {
        match fs::symlink_metadata(&d) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() && m.uid() == uid() => {}
            Ok(_) => return Err(Error::unsupported(&d, "the trash folder isn't a folder of ours")),
            Err(_) => {
                fs::create_dir(&d).ctx(Op::Trash, &d)?;
                fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).ctx(Op::Trash, &d)?;
            }
        }
    }
    Ok(())
}

/// The trash folder for `path`, made if needed, and the top folder relative paths are written
/// against (`None` for the home trash: absolute paths).
fn trash_for(path: &Path) -> Result<(PathBuf, Option<PathBuf>)> {
    let home = home_trash();
    let meta = fs::symlink_metadata(path).ctx(Op::Stat, path)?;
    // The data folder may not exist yet (a fresh account): its nearest existing folder tells the
    // file system, and the home trash is made with it, as the spec asks.
    let data = home.parent().unwrap_or(&home);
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
                .ctx(Op::Trash, data)?;
        }
        ensure_trash_dir(&home)?;
        return Ok((home, None));
    }
    let mounts = Mounts::current();
    let top = mounts
        .mount_for(path)
        .map(|m| m.point.clone())
        .ok_or_else(|| Error::unsupported(path, "no mount found for it"))?;
    let dir = topdir_trash(&top, path)?;
    Ok((dir, Some(top)))
}

/// The trash folder on the drive whose top folder is `top`: `$top/.Trash/$uid` when `.Trash` is a
/// real sticky folder (never a symlink), else `$top/.Trash-$uid`. Made if needed.
fn topdir_trash(top: &Path, path: &Path) -> Result<PathBuf> {
    let admin = top.join(".Trash");
    if let Ok(m) = fs::symlink_metadata(&admin)
        && m.is_dir()
        && !m.file_type().is_symlink()
        && m.mode() & 0o1000 != 0
    {
        let dir = admin.join(uid().to_string());
        if ensure_trash_dir(&dir).is_ok() {
            return Ok(dir);
        }
    }
    let dir = top.join(format!(".Trash-{}", uid()));
    ensure_trash_dir(&dir).map_err(|e| match e.kind() {
        crate::core::vfs::ErrorKind::ReadOnly | crate::core::vfs::ErrorKind::PermissionDenied => {
            Error::unsupported(path, "this drive has no trash we can use")
        }
        _ => e,
    })?;
    Ok(dir)
}

/// `YYYY-MM-DDThh:mm:ss` in local time.
fn now_local() -> String {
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

/// The first free `name`, `name.2`, `name.3`, ... in the trash, reserved by creating its info
/// file with `O_EXCL`.
fn reserve(dir: &Path, base: &OsStr, info_text: &str) -> Result<(OsString, PathBuf)> {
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
                f.write_all(info_text.as_bytes()).ctx(Op::Trash, &info)?;
                return Ok((name, info));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error::io(Op::Trash, &info, e)),
        }
    }
    unreachable!()
}

/// Moves `path` to its trash. A symlink is trashed itself, never what it points at.
pub fn trash(ctx: &Ctx, path: &Path) -> Result<Trashed> {
    ctx.checkpoint()?;
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ctx(Op::Trash, path)?.join(path)
    };
    let (dir, top) = trash_for(&path)?;
    trash_into(ctx, path, dir, top)
}

/// Moves the absolute `path` into the trash folder `dir`; `top` is the drive's top folder the
/// info file's Path is written against (`None`: absolute).
fn trash_into(ctx: &Ctx, path: PathBuf, dir: PathBuf, top: Option<PathBuf>) -> Result<Trashed> {
    let base = path
        .file_name()
        .ok_or_else(|| Error::unsupported(&path, "can't trash a root"))?;
    let written = match &top {
        Some(top) => path.strip_prefix(top).unwrap_or(&path).to_path_buf(),
        None => path.clone(),
    };
    let text = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        percent_encode(written.as_os_str().as_bytes(), PATH),
        now_local()
    );
    let (name, info) = reserve(&dir, base, &text)?;
    let target = dir.join("files").join(&name);
    let moved = ctx
        .fault(Point::Rename, &path)
        .and_then(|()| rename_noreplace(&path, &target));
    if let Err(e) = moved {
        let _ = fs::remove_file(&info);
        return Err(match e.raw_os_error() {
            Some(libc::EXDEV) => Error::unsupported(&path, "it can't be trashed here (another filesystem)"),
            _ => e,
        });
    }
    ctx.progress.add_file();
    if fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir()) {
        record_dir_size(&dir, &name, &info, &target);
    }
    Ok(Trashed {
        trash_dir: dir,
        name,
        original: path,
    })
}

/// The spec's `directorysizes` cache, so a trash listing can show folder sizes without a walk.
fn record_dir_size(dir: &Path, name: &OsStr, info: &Path, target: &Path) {
    let size = crate::core::ops::measure(&Ctx::new(), &[target.to_path_buf()])
        .map(|(_, b)| b)
        .unwrap_or(0);
    let mtime = fs::metadata(info).map(|m| m.mtime()).unwrap_or(0);
    let line = format!("{size} {mtime} {}\n", percent_encode(name.as_bytes(), PATH));
    if let Ok(mut f) = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(dir.join("directorysizes"))
    {
        let _ = f.write_all(line.as_bytes());
    }
}

fn forget_dir_size(dir: &Path, name: &OsStr) {
    let file = dir.join("directorysizes");
    let Ok(text) = fs::read(&file) else { return };
    let encoded = percent_encode(name.as_bytes(), PATH).to_string();
    let kept: Vec<&[u8]> = text
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty() && l.splitn(3, |&b| b == b' ').nth(2) != Some(encoded.as_bytes()))
        .collect();
    let mut out = kept.join(&b'\n');
    if !out.is_empty() {
        out.push(b'\n');
    }
    let _ = crate::core::ops::write_new_file(&Ctx::new(), &file.with_extension("new"), &out)
        .and_then(|()| fs::rename(file.with_extension("new"), &file).ctx(Op::Trash, &file));
}

fn parse_info(text: &[u8], top: Option<&Path>) -> Option<(PathBuf, String)> {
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
            let bytes: Vec<u8> = percent_decode(v).collect();
            let p = PathBuf::from(OsString::from_vec(bytes));
            path = Some(match top {
                Some(top) if p.is_relative() => top.join(p),
                _ => p,
            });
        } else if let Some(v) = line.strip_prefix(b"DeletionDate=") {
            date = String::from_utf8_lossy(v).into_owned();
        }
    }
    path.map(|p| (p, date))
}

/// Every trash folder of ours: home, then each local mount's (remote mounts aren't touched:
/// a stalled server would hang the listing).
pub fn trash_dirs() -> Vec<(PathBuf, Option<PathBuf>)> {
    let mut out = vec![(home_trash(), None)];
    for m in Mounts::current().mounts {
        if m.is_remote() {
            continue;
        }
        for dir in [
            m.point.join(".Trash").join(uid().to_string()),
            m.point.join(format!(".Trash-{}", uid())),
        ] {
            if out.iter().any(|(d, _)| *d == dir) {
                continue;
            }
            if fs::symlink_metadata(&dir).is_ok_and(|md| md.is_dir() && !md.file_type().is_symlink()) {
                out.push((dir, Some(m.point.clone())));
            }
        }
    }
    out
}

/// Everything in every trash.
pub fn list() -> Vec<TrashEntry> {
    list_in(trash_dirs())
}

fn list_in(dirs: Vec<(PathBuf, Option<PathBuf>)>) -> Vec<TrashEntry> {
    let mut out = Vec::new();
    for (dir, top) in dirs {
        let Ok(rd) = fs::read_dir(dir.join("info")) else {
            continue;
        };
        for e in rd.flatten() {
            let file_name = e.file_name();
            let Some(name) = file_name.as_bytes().strip_suffix(b".trashinfo") else {
                continue;
            };
            let name = OsStr::from_bytes(name).to_os_string();
            if fs::symlink_metadata(dir.join("files").join(&name)).is_err() {
                continue; // an info file without its file
            }
            let mut text = Vec::new();
            if fs::File::open(e.path())
                .and_then(|mut f| f.read_to_end(&mut text))
                .is_err()
            {
                continue;
            }
            if let Some((original, deleted)) = parse_info(&text, top.as_deref()) {
                out.push(TrashEntry {
                    item: Trashed {
                        trash_dir: dir.clone(),
                        name,
                        original,
                    },
                    deleted,
                });
            }
        }
    }
    out
}

/// Finds an entry by its [`Trashed::id`].
pub fn find(id: &OsStr) -> Option<TrashEntry> {
    list().into_iter().find(|e| e.item.id() == id)
}

/// Puts a trashed item back at `to` (its original place unless the user picked another after a
/// conflict). Never replaces anything: an existing file there is [`Error::Exists`]. Missing
/// parent folders are made.
pub fn restore(ctx: &Ctx, item: &Trashed, to: Option<&Path>) -> Result<PathBuf> {
    ctx.checkpoint()?;
    let to = to.unwrap_or(&item.original).to_path_buf();
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).ctx(Op::Restore, parent)?;
    }
    let from = item.file();
    ctx.fault(Point::Rename, &from)?;
    match rename_noreplace(&from, &to) {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            // the original place is on another filesystem now: a careful move
            let mut ask = |_: &crate::core::ops::Conflict| {
                crate::core::ops::Resolution::once(crate::core::ops::Choice::Cancel)
            };
            let report = crate::core::ops::Transfer::new(
                ctx,
                crate::core::ops::Mode::Move,
                Default::default(),
                &mut ask,
            )
            .pairs(&[(from.clone(), to.clone())]);
            if let Some(e) = report.fatal.or_else(|| report.failed.into_iter().next()) {
                return Err(e);
            }
        }
        Err(e) => return Err(e),
    }
    let _ = fs::remove_file(item.info());
    forget_dir_size(&item.trash_dir, &item.name);
    ctx.progress.add_file();
    Ok(to)
}

/// Deletes one trashed item for good.
pub fn delete(ctx: &Ctx, item: &Trashed) -> Result<()> {
    crate::core::ops::remove_tree(ctx, &item.file())?;
    let _ = fs::remove_file(item.info());
    forget_dir_size(&item.trash_dir, &item.name);
    Ok(())
}

/// Empties every trash. Stops at the first error.
pub fn empty(ctx: &Ctx) -> Result<()> {
    for entry in list() {
        delete(ctx, &entry.item)?;
    }
    // orphans: files without info and info without files
    for (dir, _) in trash_dirs() {
        for sub in ["files", "info"] {
            if let Ok(rd) = fs::read_dir(dir.join(sub)) {
                for e in rd.flatten() {
                    crate::core::ops::remove_tree(ctx, &e.path())?;
                }
            }
        }
        let _ = fs::remove_file(dir.join("directorysizes"));
    }
    Ok(())
}

/// Bytes in every trash (walks; call off the UI thread).
pub fn size() -> u64 {
    let paths: Vec<PathBuf> = list().into_iter().map(|e| e.item.file()).collect();
    crate::core::ops::measure(&Ctx::new(), &paths)
        .map(|(_, b)| b)
        .unwrap_or(0)
}

/// `trash:///`: the trash place, every trash merged, and folders inside trashed folders.
#[derive(Debug, Default)]
pub struct TrashBackend;

impl TrashBackend {
    pub fn new() -> Self {
        Self
    }

    /// The real path behind a trash location (`None` for the root).
    fn real(loc: &Loc) -> Result<Option<PathBuf>> {
        let Loc::Trash(path) = loc else {
            return Err(Error::unsupported(PathBuf::new(), "not a trash location"));
        };
        let mut comps = path.components();
        let Some(id) = comps.next() else { return Ok(None) };
        let entry = find(id.as_os_str())
            .ok_or_else(|| Error::io(Op::Stat, path, std::io::Error::from_raw_os_error(libc::ENOENT)))?;
        let rest = comps.as_path();
        Ok(Some(if rest.as_os_str().is_empty() {
            entry.item.file()
        } else {
            entry.item.file().join(rest)
        }))
    }
}

impl Backend for TrashBackend {
    fn caps(&self, _: &Loc) -> Caps {
        Caps {
            writable: false,
            watch: WatchMode::Notify,
            remote: false,
        }
    }

    fn list(&self, dir: &Loc, cancel: &Cancel, sink: &mut dyn FnMut(Vec<Entry>) -> bool) -> Result<()> {
        match Self::real(dir)? {
            Some(real) => list_local(&real, 512, cancel, sink),
            None => {
                let mut batch = Vec::new();
                for e in list() {
                    cancel.check()?;
                    let Ok(mut entry) = Entry::from_path(&e.item.file()) else {
                        continue;
                    };
                    entry.name = e
                        .item
                        .original
                        .file_name()
                        .map(OsStr::to_os_string)
                        .unwrap_or_else(|| e.item.name.clone());
                    entry.extra = Extra::Trash {
                        id: e.item.id(),
                        original: e.item.original.clone(),
                        deleted: e.deleted.clone(),
                        trash_dir: e.item.trash_dir.clone(),
                    };
                    batch.push(entry);
                }
                sink(batch);
                Ok(())
            }
        }
    }

    fn stat(&self, loc: &Loc) -> Result<Entry> {
        match Self::real(loc)? {
            Some(real) => Entry::from_path(&real),
            None => Entry::from_path(&home_trash()),
        }
    }

    fn read(&self, loc: &Loc) -> Result<Box<dyn Read + Send>> {
        let real =
            Self::real(loc)?.ok_or_else(|| Error::unsupported(PathBuf::new(), "the trash is a folder"))?;
        Ok(Box::new(fs::File::open(&real).ctx(Op::Open, &real)?))
    }
}

/// Watching the trash place means watching every trash's `info/`.
pub fn watch_dirs() -> Vec<PathBuf> {
    trash_dirs().into_iter().map(|(d, _)| d.join("info")).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Tests that change `XDG_DATA_HOME` take this lock (the environment is per process).
    pub(crate) static ENV: Mutex<()> = Mutex::new(());

    pub(crate) fn with_home_trash<T>(f: impl FnOnce(&Path) -> T) -> T {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let data = tempfile::tempdir().unwrap();
        // SAFETY: every test that reads or writes XDG_DATA_HOME holds ENV.
        unsafe { std::env::set_var("XDG_DATA_HOME", data.path()) };
        f(data.path())
    }

    #[test]
    fn a_missing_data_folder_gets_the_home_trash() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("new/.local/share");
        // SAFETY: every test that reads or writes XDG_DATA_HOME holds ENV.
        unsafe { std::env::set_var("XDG_DATA_HOME", &data) };
        let f = root.path().join("f");
        fs::write(&f, b"x").unwrap();
        let t = trash(&Ctx::new(), &f).unwrap();
        assert_eq!(t.trash_dir, data.join("Trash"));
        assert!(t.file().exists() && !f.exists());
        assert_eq!(fs::metadata(&data).unwrap().mode() & 0o777, 0o700);
    }

    #[test]
    fn trash_list_restore_with_awkward_names() {
        with_home_trash(|data| {
            // the files live on the same filesystem as the data dir: home trash
            let work = data.join("work");
            fs::create_dir(&work).unwrap();
            let odd = work.join(OsStr::from_bytes(b"caf\xe9 & %20.txt"));
            fs::write(&odd, b"x").unwrap();
            fs::create_dir_all(work.join("dir/sub")).unwrap();
            fs::write(work.join("dir/sub/f"), b"12345").unwrap();

            let ctx = Ctx::new();
            let a = trash(&ctx, &odd).unwrap();
            let b = trash(&ctx, &work.join("dir")).unwrap();
            assert_eq!(a.trash_dir, data.join("Trash"));
            assert!(!odd.exists() && a.file().exists() && a.info().exists());
            let listed = list();
            assert_eq!(listed.len(), 2);
            assert!(listed.iter().any(|e| e.item.original == odd));
            assert!(listed.iter().all(|e| e.deleted.len() == 19));
            let sizes = fs::read_to_string(data.join("Trash/directorysizes")).unwrap();
            assert!(sizes.starts_with("5 "), "{sizes}");

            // a second file with the same name gets name.2
            fs::write(&odd, b"y").unwrap();
            let c = trash(&ctx, &odd).unwrap();
            assert!(c.name.as_bytes().ends_with(b".2"));

            // restoring onto an existing file is refused, elsewhere works
            fs::write(&odd, b"in the way").unwrap();
            assert!(matches!(restore(&ctx, &a, None), Err(Error::Exists(_))));
            assert_eq!(fs::read(&odd).unwrap(), b"in the way");
            let to = work.join("restored");
            restore(&ctx, &a, Some(&to)).unwrap();
            assert_eq!(fs::read(&to).unwrap(), b"x");
            assert!(!a.info().exists());

            // a missing parent is made
            fs::remove_dir_all(&work).unwrap();
            restore(&ctx, &b, None).unwrap();
            assert_eq!(fs::read(work.join("dir/sub/f")).unwrap(), b"12345");
            assert!(
                !fs::read_to_string(data.join("Trash/directorysizes"))
                    .unwrap()
                    .contains("dir")
            );

            // the backend lists by original name and reads through ids
            let mut rows = vec![];
            TrashBackend
                .list(&Loc::trash_root(), &Cancel::new(), &mut |b| {
                    rows.extend(b);
                    true
                })
                .unwrap();
            assert_eq!(rows.len(), 1);
            let Extra::Trash { id, .. } = &rows[0].extra else {
                panic!()
            };
            let mut s = String::new();
            TrashBackend
                .read(&Loc::Trash(PathBuf::from(id)))
                .unwrap()
                .read_to_string(&mut s)
                .unwrap();
            assert_eq!(s, "y");

            empty(&ctx).unwrap();
            assert!(list().is_empty());
            assert_eq!(fs::read_dir(data.join("Trash/files")).unwrap().count(), 0);
        });
    }

    #[test]
    fn failed_rename_leaves_no_info_file() {
        with_home_trash(|data| {
            let f = data.join("f");
            fs::write(&f, b"x").unwrap();
            let ctx = Ctx {
                faults: Some(std::sync::Arc::new(crate::core::ops::fault::Faults::new().fail(
                    Point::Rename,
                    0,
                    libc::EIO,
                ))),
                ..Ctx::new()
            };
            assert!(trash(&ctx, &f).is_err());
            assert!(f.exists());
            assert_eq!(fs::read_dir(data.join("Trash/info")).unwrap().count(), 0);
        });
    }

    #[test]
    fn drive_trash_sticky_fallback_symlink_and_relative_paths() {
        use std::os::unix::fs::PermissionsExt;
        let ctx = Ctx::new();
        let me = uid().to_string();
        let trash_one = |top: &Path, rel: &str| {
            let p = top.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, rel).unwrap();
            let dir = topdir_trash(top, &p).unwrap();
            let t = trash_into(&ctx, p.clone(), dir.clone(), Some(top.to_path_buf())).unwrap();
            assert!(!p.exists());
            let info = fs::read_to_string(t.info()).unwrap();
            assert!(
                info.contains(&format!("Path={}\n", rel.replace(' ', "%20"))),
                "{info}"
            );
            (dir, t)
        };

        // a sticky .Trash: the per-user folder inside it
        let top = tempfile::tempdir().unwrap();
        fs::create_dir(top.path().join(".Trash")).unwrap();
        fs::set_permissions(top.path().join(".Trash"), fs::Permissions::from_mode(0o1777)).unwrap();
        let (dir, t) = trash_one(top.path(), "sub dir/a file");
        assert_eq!(dir, top.path().join(".Trash").join(&me));
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        let listed = list_in(vec![(dir.clone(), Some(top.path().to_path_buf()))]);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].item.original, top.path().join("sub dir/a file"));
        let back = restore(&ctx, &listed[0].item, None).unwrap();
        assert_eq!(back, top.path().join("sub dir/a file"));
        assert_eq!(fs::read(&back).unwrap(), b"sub dir/a file");
        assert!(!t.info().exists());

        // .Trash without the sticky bit: $top/.Trash-$uid
        let top = tempfile::tempdir().unwrap();
        fs::create_dir(top.path().join(".Trash")).unwrap();
        fs::set_permissions(top.path().join(".Trash"), fs::Permissions::from_mode(0o777)).unwrap();
        let (dir, _) = trash_one(top.path(), "b");
        assert_eq!(dir, top.path().join(format!(".Trash-{me}")));
        assert!(!top.path().join(".Trash").join(&me).exists());

        // a symlinked .Trash, even to a sticky folder, is never followed
        let top = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        fs::set_permissions(elsewhere.path(), fs::Permissions::from_mode(0o1777)).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), top.path().join(".Trash")).unwrap();
        let (dir, _) = trash_one(top.path(), "c");
        assert_eq!(dir, top.path().join(format!(".Trash-{me}")));
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);

        // a .Trash-$uid that is a symlink is refused, not written through
        let top = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), top.path().join(format!(".Trash-{me}"))).unwrap();
        let p = top.path().join("d");
        fs::write(&p, b"d").unwrap();
        assert!(topdir_trash(top.path(), &p).is_err());
        assert!(p.exists());
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    }

    #[test]
    fn info_parsing() {
        let text = b"[Trash Info]\nPath=foo/b%C3%A9r%20x\nDeletionDate=2026-12-12T10:00:00\n";
        let (p, d) = parse_info(text, Some(Path::new("/run/media/d/STICK"))).unwrap();
        assert_eq!(p, Path::new("/run/media/d/STICK/foo/bér x"));
        assert_eq!(d, "2026-12-12T10:00:00");
        assert!(parse_info(b"[Other]\nPath=/x\n", None).is_none());
    }
}
