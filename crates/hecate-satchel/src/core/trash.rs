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
//!
//! Listing, restoring, deleting and emptying go through `hecate-trash`'s checked, open trash
//! folders too (the same checks as trashing): nothing in a trash folder is looked up by path,
//! so a drive's trash someone planted (a link for `files`, a stick formatted elsewhere) can't
//! steer a delete or a restore outside it.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use hecate_trash::PATH;
pub use hecate_trash::home_trash;
#[cfg(test)]
use hecate_trash::uid;
use percent_encoding::percent_encode;

use crate::core::ops::Ctx;
use crate::core::ops::fault::Point;
use crate::core::vfs::mounts::Mounts;
use crate::core::vfs::{
    Backend, Cancel, Caps, Entry, Error, Extra, IoContext, Loc, Op, Result, WatchMode, list_local,
    open_regular,
};

/// Putting things in the trash is `hecate-trash`'s (shared with Scry); its errors in ours.
impl From<hecate_trash::Error> for Error {
    fn from(e: hecate_trash::Error) -> Self {
        use hecate_trash::Error as T;
        match e {
            T::Io { step, path, source } => {
                let op = match step {
                    hecate_trash::Step::Stat => Op::Stat,
                    _ => Op::Trash,
                };
                Error::io(op, path, source)
            }
            T::NotOurs(p) => Error::unsupported(p, "the trash folder isn't a folder of ours"),
            T::NoTrash(p) => Error::unsupported(p, "this drive has no trash we can use"),
            T::NoMount(p) => Error::unsupported(p, "no mount found for it"),
            T::Root(p) => Error::unsupported(p, "can't trash a root"),
            T::OtherFilesystem(p) => Error::unsupported(p, "it can't be trashed here (another filesystem)"),
        }
    }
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

/// The trash for `path`, opened and checked (links and other users' folders refused; what is
/// checked is what is written to), with the drive top its paths are written against.
fn trash_for(path: &Path) -> Result<hecate_trash::Trash> {
    Ok(hecate_trash::Trash::for_path(path, &home_trash(), |p| {
        Mounts::current().mount_for(p).map(|m| m.point.clone())
    })?)
}

/// The trash on the drive whose top folder is `top`, trusting a sticky `.Trash` of the test
/// user's own as root's.
#[cfg(test)]
fn topdir_trash(top: &Path, path: &Path) -> Result<hecate_trash::Trash> {
    Ok(hecate_trash::Trash::on_drive_with_admin(top, path, uid())?)
}

/// Moves `path` to its trash. A symlink is trashed itself, never what it points at.
pub fn trash(ctx: &Ctx, path: &Path) -> Result<Trashed> {
    ctx.checkpoint()?;
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ctx(Op::Trash, path)?.join(path)
    };
    let to = trash_for(&path)?;
    trash_into(ctx, path, to)
}

/// Moves the absolute `path` into the open trash `to`.
fn trash_into(ctx: &Ctx, path: PathBuf, to: hecate_trash::Trash) -> Result<Trashed> {
    let name = to.put(&path, |from| ctx.fault(Point::Rename, from))?;
    let target = to.path.join("files").join(&name);
    ctx.progress.add_file();
    if fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir()) {
        record_dir_size(&to, &name, &target);
    }
    Ok(Trashed {
        trash_dir: to.path,
        name,
        original: path,
    })
}

/// The spec's `directorysizes` cache, so a trash listing can show folder sizes without a walk.
fn record_dir_size(to: &hecate_trash::Trash, name: &OsStr, target: &Path) {
    let size = crate::core::ops::measure(&Ctx::new(), &[target.to_path_buf()])
        .map(|m| m.bytes)
        .unwrap_or(0);
    let mtime = to.info_mtime(name).unwrap_or(0);
    let line = format!("{size} {mtime} {}\n", percent_encode(name.as_bytes(), PATH));
    let _ = to.append("directorysizes", line.as_bytes());
}

/// Every existing trash folder of ours, checked and held open: home, then each local mount's
/// (remote mounts aren't touched: a stalled server would hang the listing). A trash folder that
/// fails the check (a link, not a folder, someone else's, `.Trash` not root's and sticky) is
/// left out, so nothing in it is listed, restored or deleted. Nothing is made.
pub fn trashes() -> Vec<hecate_trash::Trash> {
    trashes_in(
        &home_trash(),
        Mounts::current()
            .mounts
            .iter()
            .filter(|m| !m.is_remote())
            .map(|m| m.point.clone()),
        0,
    )
}

fn trashes_in(home: &Path, tops: impl Iterator<Item = PathBuf>, admin: u32) -> Vec<hecate_trash::Trash> {
    let mut out: Vec<hecate_trash::Trash> = hecate_trash::Trash::existing_home(home)
        .ok()
        .flatten()
        .into_iter()
        .collect();
    for top in tops {
        for t in hecate_trash::Trash::existing_on_drive_with_admin(&top, admin) {
            if !out.iter().any(|o| o.path == t.path) {
                out.push(t);
            }
        }
    }
    out
}

/// Everything in every trash.
pub fn list() -> Vec<TrashEntry> {
    list_in(&trashes())
}

fn list_in(trashes: &[hecate_trash::Trash]) -> Vec<TrashEntry> {
    let mut out = Vec::new();
    for t in trashes {
        for item in t.items() {
            out.push(TrashEntry {
                item: Trashed {
                    trash_dir: t.path.clone(),
                    name: item.name,
                    original: item.original,
                },
                deleted: item.deleted,
            });
        }
    }
    out
}

/// Finds an entry by its [`Trashed::id`].
pub fn find(id: &OsStr) -> Option<TrashEntry> {
    list().into_iter().find(|e| e.item.id() == id)
}

/// The trash `item` is in, opened again and checked (never made).
fn open(item: &Trashed) -> Result<hecate_trash::Trash> {
    open_with(item, &home_trash(), 0)
}

fn open_with(item: &Trashed, home: &Path, admin: u32) -> Result<hecate_trash::Trash> {
    hecate_trash::Trash::existing_with_admin(&item.trash_dir, home, admin)?.ok_or_else(|| {
        Error::io(
            Op::Restore,
            &item.trash_dir,
            std::io::Error::from_raw_os_error(libc::ENOENT),
        )
    })
}

/// Puts a trashed item back at `to` (its original place unless the user picked another after a
/// conflict). Never replaces anything: an existing file there is [`Error::Exists`]. Missing
/// parent folders are made. The item is moved out of the trash's open `files` folder. An item
/// of a drive's trash goes back below the drive's top through descriptors (no link on the drive
/// is followed); a place the user picked, or the home trash's absolute path, is taken as given.
pub fn restore(ctx: &Ctx, item: &Trashed, to: Option<&Path>) -> Result<PathBuf> {
    restore_in(ctx, &open(item)?, item, to)
}

fn restore_in(ctx: &Ctx, trash: &hecate_trash::Trash, item: &Trashed, to: Option<&Path>) -> Result<PathBuf> {
    ctx.checkpoint()?;
    check_name(item)?;
    ctx.fault(Point::Rename, &item.file())?;
    // A drive's item always goes back below the drive's top, through descriptors, wherever the
    // place came from (its `Path=`, undo's record, a keep-both name): a link on the drive is
    // never followed. Only the home trash takes a place as given.
    let beneath = match &trash.top {
        Some(top) => {
            let want = to.unwrap_or(&item.original);
            Some(
                want.strip_prefix(top)
                    .map_err(|_| {
                        Error::unsupported(
                            want,
                            "an item of a drive's trash goes back on that drive only: move it from there",
                        )
                    })?
                    .to_path_buf(),
            )
        }
        None => None,
    };
    let to = match beneath {
        Some(rel) => trash
            .restore_beneath(&item.name, &rel)
            .map_err(|e| restore_error(e, to.unwrap_or(&item.original)))?,
        None => {
            let to = to.unwrap_or(&item.original).to_path_buf();
            match trash.restore_to(&item.name, &to) {
                Ok(()) => {}
                Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                    // the original place is on another filesystem now: a careful move, from
                    // the trash's open folder
                    let from = trash.file_through_fd(&item.name);
                    let mut ask = |_: &crate::core::ops::Conflict| {
                        crate::core::ops::Resolution::once(crate::core::ops::Choice::Cancel)
                    };
                    let report = crate::core::ops::Transfer::new(
                        ctx,
                        crate::core::ops::Mode::Move,
                        Default::default(),
                        &mut ask,
                    )
                    .pairs(&[(from, to.clone())]);
                    if let Some(e) = report.fatal.or_else(|| report.failed.into_iter().next()) {
                        return Err(e);
                    }
                }
                Err(e) => return Err(restore_error(e, &to)),
            }
            to
        }
    };
    trash.forget(&item.name);
    ctx.progress.add_file();
    Ok(to)
}

/// An item's name is one name in `files/`: not `.`, `..`, empty or with a `/` (X4 #12).
fn check_name(item: &Trashed) -> Result<()> {
    if hecate_trash::plain_name(&item.name) {
        Ok(())
    } else {
        Err(Error::unsupported(item.file(), "not a name in the trash"))
    }
}

fn restore_error(e: std::io::Error, to: &Path) -> Error {
    match e.raw_os_error() {
        Some(libc::EEXIST) => Error::Exists(to.to_path_buf()),
        _ if e.kind() == std::io::ErrorKind::AlreadyExists => Error::Exists(to.to_path_buf()),
        Some(libc::ELOOP | libc::ENOTDIR) => Error::unsupported(
            to,
            "a folder on the way back is a link or not a folder: not followed",
        ),
        Some(libc::EXDEV) => Error::unsupported(to, "its place is on another drive now: restore it by hand"),
        _ => Error::io(Op::Restore, to, e),
    }
}

/// Deletes one trashed item for good, from the trash's open `files` folder.
pub fn delete(ctx: &Ctx, item: &Trashed) -> Result<()> {
    delete_in(ctx, &open(item)?, item)
}

fn delete_in(ctx: &Ctx, trash: &hecate_trash::Trash, item: &Trashed) -> Result<()> {
    check_name(item)?;
    crate::core::ops::remove_at(ctx, trash.files_fd(), &item.name, &item.file())?;
    trash.forget(&item.name);
    Ok(())
}

/// Empties every trash: everything in each checked trash's `files` and `info` (orphans
/// included), removed from their open folders. Stops at the first error.
pub fn empty(ctx: &Ctx) -> Result<()> {
    empty_in(ctx, &trashes())
}

fn empty_in(ctx: &Ctx, trashes: &[hecate_trash::Trash]) -> Result<()> {
    for t in trashes {
        let (files, infos) = t.all_names();
        for name in files {
            crate::core::ops::remove_at(ctx, t.files_fd(), &name, &t.path.join("files").join(&name))?;
        }
        for name in infos {
            crate::core::ops::remove_at(ctx, t.info_fd(), &name, &t.path.join("info").join(&name))?;
        }
        t.clear_sizes();
    }
    Ok(())
}

/// Bytes in every trash (walks; call off the UI thread).
pub fn size() -> u64 {
    let paths: Vec<PathBuf> = list().into_iter().map(|e| e.item.file()).collect();
    crate::core::ops::measure(&Ctx::new(), &paths)
        .map(|m| m.bytes)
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
        Ok(Box::new(open_regular(&real).ctx(Op::Open, &real)?))
    }
}

/// Watching the trash place means watching every trash's `info/`.
pub fn watch_dirs() -> Vec<PathBuf> {
    trashes().into_iter().map(|t| t.path.join("info")).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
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
            let to = topdir_trash(top, &p).unwrap();
            let dir = to.path.clone();
            let t = trash_into(&ctx, p.clone(), to).unwrap();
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
        let held = trashes_in(
            Path::new("/nonexistent/Trash"),
            [top.path().to_path_buf()].into_iter(),
            uid(),
        );
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].path, dir);
        let listed = list_in(&held);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].item.original, top.path().join("sub dir/a file"));
        // the folder on the way back was removed meanwhile: made again
        fs::remove_dir(top.path().join("sub dir")).unwrap();
        let reopened = open_with(&listed[0].item, Path::new("/nonexistent/Trash"), uid()).unwrap();
        let back = restore_in(&ctx, &reopened, &listed[0].item, None).unwrap();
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

    /// A drive top with a stand-in home beside it: `victim/Documents/a` and `victim/notes.txt`.
    fn drive_and_victim() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let top = root.path().join("stick");
        let victim = root.path().join("victim");
        fs::create_dir_all(&top).unwrap();
        fs::create_dir_all(victim.join("Documents")).unwrap();
        fs::write(victim.join("Documents/a"), b"keep").unwrap();
        fs::write(victim.join("notes.txt"), b"keep").unwrap();
        (root, top, victim)
    }

    fn victim_whole(victim: &Path) {
        assert_eq!(fs::read(victim.join("Documents/a")).unwrap(), b"keep");
        assert_eq!(fs::read(victim.join("notes.txt")).unwrap(), b"keep");
    }

    fn info(dir: &Path, name: &str, path: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join(format!("{name}.trashinfo")),
            format!("[Trash Info]\nPath={path}\nDeletionDate=2026-12-14T10:00:00\n"),
        )
        .unwrap();
    }

    const NOHOME: &str = "/nonexistent/Trash";

    #[test]
    fn a_planted_drive_trash_is_never_listed_emptied_deleted_or_restored_through() {
        let ctx = Ctx::new();
        let me = uid().to_string();
        let home = Path::new(NOHOME);
        // `files` a link to the stand-in home (X4 #11's reproduction)
        let (_r, top, victim) = drive_and_victim();
        let planted = top.join(format!(".Trash-{me}"));
        info(&planted.join("info"), "Documents", "old/Documents");
        std::os::unix::fs::symlink(&victim, planted.join("files")).unwrap();
        let held = trashes_in(home, [top.clone()].into_iter(), uid());
        assert!(held.is_empty(), "a trash with a linked `files` is left out");
        assert!(list_in(&held).is_empty());
        empty_in(&ctx, &held).unwrap();
        let forged = Trashed {
            trash_dir: planted.clone(),
            name: "Documents".into(),
            original: top.join("old/Documents"),
        };
        assert!(open_with(&forged, home, uid()).is_err());
        victim_whole(&victim);

        // `info` a link, and the trash folder itself a link
        let (_r, top, victim) = drive_and_victim();
        let planted = top.join(format!(".Trash-{me}"));
        fs::create_dir_all(planted.join("files/Documents")).unwrap();
        std::os::unix::fs::symlink(&victim, planted.join("info")).unwrap();
        assert!(trashes_in(home, [top.clone()].into_iter(), uid()).is_empty());
        let (_r, top, victim) = drive_and_victim();
        std::os::unix::fs::symlink(&victim, top.join(format!(".Trash-{me}"))).unwrap();
        assert!(trashes_in(home, [top.clone()].into_iter(), uid()).is_empty());
        let forged = Trashed {
            trash_dir: top.join(format!(".Trash-{me}")),
            name: "Documents".into(),
            original: top.join("Documents"),
        };
        assert!(open_with(&forged, home, uid()).is_err());
        victim_whole(&victim);

        // a .Trash that isn't root's (here: not ours either way) or isn't sticky is not used
        let (_r, top, victim) = drive_and_victim();
        fs::create_dir_all(top.join(".Trash").join(&me).join("files")).unwrap();
        info(&top.join(".Trash").join(&me).join("info"), "x", "x");
        fs::write(top.join(".Trash").join(&me).join("files/x"), b"x").unwrap();
        assert!(
            trashes_in(home, [top.clone()].into_iter(), uid()).is_empty(),
            "not sticky"
        );
        victim_whole(&victim);

        // only our own trash folder names are ever reopened
        let forged = Trashed {
            trash_dir: victim.clone(),
            name: "notes.txt".into(),
            original: victim.join("x"),
        };
        assert!(open_with(&forged, home, uid()).is_err());
        assert!(delete(&ctx, &forged).is_err());
        victim_whole(&victim);
    }

    #[test]
    fn a_drive_trash_restores_only_beneath_its_top_and_never_through_a_link() {
        let ctx = Ctx::new();
        let me = uid().to_string();
        let home = Path::new(NOHOME);
        let (_r, top, victim) = drive_and_victim();
        let dir = top.join(format!(".Trash-{me}"));
        fs::create_dir_all(dir.join("files")).unwrap();
        for n in ["abs", "up", "linked", "fine"] {
            fs::write(dir.join("files").join(n), n).unwrap();
        }
        // an absolute Path= and a `..` are not listed (and so not restorable)
        info(&dir.join("info"), "abs", &format!("{}/planted", victim.display()));
        info(&dir.join("info"), "up", "../victim/planted");
        // a folder on the way back is a link planted on the drive
        std::os::unix::fs::symlink(&victim, top.join("way")).unwrap();
        info(&dir.join("info"), "linked", "way/planted");
        info(&dir.join("info"), "fine", "sub/fine");
        let held = trashes_in(home, [top.clone()].into_iter(), uid());
        assert_eq!(held.len(), 1);
        let mut listed = list_in(&held);
        listed.sort_by(|a, b| a.item.name.cmp(&b.item.name));
        let names: Vec<_> = listed.iter().map(|e| e.item.name.clone()).collect();
        assert_eq!(names, ["fine", "linked"]);
        // restore through the planted link: refused, the item stays in the trash
        let linked = &listed[1].item;
        assert!(restore_in(&ctx, &held[0], linked, None).is_err());
        assert!(!victim.join("planted").exists());
        assert!(dir.join("files/linked").exists());
        // a forged absolute original for a drive item is refused too
        let forged = Trashed {
            original: victim.join("planted"),
            ..listed[0].item.clone()
        };
        assert!(restore_in(&ctx, &held[0], &forged, None).is_err());
        assert!(!victim.join("planted").exists());
        // a plain one comes back, its folder made
        let back = restore_in(&ctx, &held[0], &listed[0].item, None).unwrap();
        assert_eq!(back, top.join("sub/fine"));
        assert_eq!(fs::read(&back).unwrap(), b"fine");
        assert!(!dir.join("info/fine.trashinfo").exists());
        victim_whole(&victim);
        // emptying removes the rest from the held folders only
        empty_in(&ctx, &held).unwrap();
        assert_eq!(fs::read_dir(dir.join("files")).unwrap().count(), 0);
        assert_eq!(fs::read_dir(dir.join("info")).unwrap().count(), 0);
        assert!(top.join("way").symlink_metadata().is_ok());
        victim_whole(&victim);
    }

    // X4 #11, third re-check: the trash place's `r` runs Job::Restore -> undo -> restore(Some).
    #[test]
    fn the_ui_restore_path_never_follows_a_drive_link() {
        use crate::core::ops::{Choice, Resolution};
        let ctx = Ctx::new();
        let me = uid().to_string();
        let (_r, top, victim) = drive_and_victim();
        let dir = top.join(format!(".Trash-{me}"));
        fs::create_dir_all(dir.join("files")).unwrap();
        fs::write(dir.join("files/evil.desktop"), b"[Desktop Entry]").unwrap();
        fs::write(dir.join("files/f"), b"trashed").unwrap();
        info(&dir.join("info"), "evil.desktop", "way/evil.desktop");
        info(&dir.join("info"), "f", "sub/f");
        std::os::unix::fs::symlink(&victim, top.join("way")).unwrap();
        fs::create_dir_all(top.join("sub")).unwrap();
        fs::write(top.join("sub/f"), b"in the way").unwrap();
        let held = trashes_in(Path::new(NOHOME), [top.clone()].into_iter(), uid());
        let mut items: Vec<Trashed> = list_in(&held).into_iter().map(|e| e.item).collect();
        items.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(items.len(), 2);
        // straight: Some(original) through a link is refused, as None is
        for to in [None, Some(items[0].original.as_path())] {
            assert!(restore_in(&ctx, &held[0], &items[0], to).is_err());
        }
        // a place off the drive is refused for a drive item
        assert!(restore_in(&ctx, &held[0], &items[1], Some(&victim.join("f"))).is_err());
        assert!(!victim.join("f").exists());
        // the way the UI does it, through undo (reopening the trash by its path)
        let mut ask = |_: &crate::core::ops::Conflict| Resolution::once(Choice::KeepBoth);
        let report = crate::core::undo::undo(
            &ctx,
            &crate::core::undo::Record::Trash { items: items.clone() },
            &mut ask,
        );
        assert!(
            !victim.join("evil.desktop").exists(),
            "restored through the planted link"
        );
        assert!(
            dir.join("files/evil.desktop").exists(),
            "the refused item stays in the trash"
        );
        assert_eq!(report.failed.len(), 1, "{:?}", report.failed);
        // the other one went back beside what's in the way, below the top
        assert_eq!(fs::read(top.join("sub/f")).unwrap(), b"in the way");
        let beside: Vec<_> = fs::read_dir(top.join("sub"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(beside.len(), 2, "{beside:?}");
        assert!(!dir.join("files/f").exists());
        victim_whole(&victim);
        assert_eq!(fs::read_dir(&victim).unwrap().count(), 2);
    }

    // X4 #12: `..trashinfo` names `files/..`, the trash folder itself.
    #[test]
    fn dot_names_are_not_items() {
        let ctx = Ctx::new();
        let me = uid().to_string();
        let (_r, top, victim) = drive_and_victim();
        let dir = top.join(format!(".Trash-{me}"));
        fs::create_dir_all(dir.join("files/real")).unwrap();
        fs::write(dir.join("files/real/a"), b"a").unwrap();
        info(&dir.join("info"), "real", "real");
        info(&dir.join("info"), "..", "dotdot");
        info(&dir.join("info"), ".", "dot");
        info(&dir.join("info"), "", "none");
        let held = trashes_in(Path::new(NOHOME), [top.clone()].into_iter(), uid());
        let listed = list_in(&held);
        let names: Vec<_> = listed.iter().map(|e| e.item.name.clone()).collect();
        assert_eq!(names, ["real"]);
        for bad in ["..", ".", "", "real/a"] {
            let forged = Trashed {
                name: bad.into(),
                ..listed[0].item.clone()
            };
            assert!(delete_in(&ctx, &held[0], &forged).is_err(), "{bad:?}");
            assert!(restore_in(&ctx, &held[0], &forged, None).is_err(), "{bad:?}");
        }
        assert_eq!(fs::read(dir.join("files/real/a")).unwrap(), b"a");
        assert!(dir.join("info/real.trashinfo").exists());
        victim_whole(&victim);
    }

    #[test]
    fn a_trash_swapped_for_a_link_after_listing_is_not_followed() {
        let ctx = Ctx::new();
        let me = uid().to_string();
        let home = Path::new(NOHOME);
        let (_r, top, victim) = drive_and_victim();
        let dir = top.join(format!(".Trash-{me}"));
        fs::create_dir_all(dir.join("files/Documents")).unwrap();
        info(&dir.join("info"), "Documents", "Documents");
        let held = trashes_in(home, [top.clone()].into_iter(), uid());
        let listed = list_in(&held);
        assert_eq!(listed.len(), 1);
        // `files` swapped for a link to the stand-in home after the check
        fs::rename(dir.join("files"), top.join("old-files")).unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("files")).unwrap();
        delete_in(&ctx, &held[0], &listed[0].item).unwrap();
        victim_whole(&victim);
        assert!(
            !top.join("old-files/Documents").exists(),
            "the held folder's item went"
        );
        empty_in(&ctx, &held).unwrap();
        victim_whole(&victim);
        // and opening it again now refuses it
        assert!(open_with(&listed[0].item, home, uid()).is_err());
    }

    #[test]
    fn info_parsing() {
        let text = b"[Trash Info]\nPath=foo/b%C3%A9r%20x\nDeletionDate=2026-12-12T10:00:00\n";
        let parse_info = hecate_trash::parse_info;
        let (p, d) = parse_info(text, Some(Path::new("/run/media/d/STICK"))).unwrap();
        assert_eq!(p, Path::new("/run/media/d/STICK/foo/bér x"));
        assert_eq!(d, "2026-12-12T10:00:00");
        assert!(parse_info(b"[Other]\nPath=/x\n", None).is_none());
        // a drive's trash takes only plain relative paths
        let stick = Some(Path::new("/run/media/d/STICK"));
        for bad in [
            &b"/home/me/.bashrc"[..],
            b"../x",
            b"a/../../x",
            b"a/./b",
            b"a//b",
            b"",
            b"%2Fetc%2Fpasswd",
            b"a%2F..%2F..%2Fx",
        ] {
            let mut text = b"[Trash Info]\nPath=".to_vec();
            text.extend_from_slice(bad);
            assert!(
                parse_info(&text, stick).is_none(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        // the home trash takes only absolute ones
        assert!(parse_info(b"[Trash Info]\nPath=rel\n", None).is_none());
    }
}
