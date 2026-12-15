//! Renames, links, folders, permissions and deleting trees.

use std::ffi::{CStr, OsStr};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{self as rfs, AtFlags, CWD, Mode, OFlags, RenameFlags};
use rustix::io::Errno;

use super::Ctx;
use super::fault::Point;
use crate::core::vfs::{Error, IoContext, Op, Result};

/// Renames without replacing anything: fails with [`Error::Exists`] when `dst` exists.
/// Filesystems without `RENAME_NOREPLACE` (some FUSE) get a check then a rename.
pub fn rename_noreplace(src: &Path, dst: &Path) -> Result<()> {
    match rfs::renameat_with(CWD, src, CWD, dst, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(Errno::EXIST) => Err(Error::Exists(dst.to_path_buf())),
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
            if dst.symlink_metadata().is_ok() {
                return Err(Error::Exists(dst.to_path_buf()));
            }
            std::fs::rename(src, dst).ctx(Op::Rename, src)
        }
        Err(e) => Err(Error::errno(Op::Rename, src, e)),
    }
}

/// A rename for the user (`r`): never replaces; across filesystems it fails with `EXDEV` (the
/// caller turns that into a move task).
pub fn rename(ctx: &Ctx, src: &Path, dst: &Path) -> Result<()> {
    ctx.fault(Point::Rename, src)?;
    rename_noreplace(src, dst)
}

/// Creates a folder (not its parents).
pub fn mkdir(ctx: &Ctx, path: &Path, mode: u32) -> Result<()> {
    ctx.fault(Point::Create, path)?;
    match rfs::mkdirat(CWD, path, Mode::from_raw_mode(mode)) {
        Ok(()) => Ok(()),
        Err(Errno::EXIST) => Err(Error::Exists(path.to_path_buf())),
        Err(e) => Err(Error::errno(Op::Mkdir, path, e)),
    }
}

pub fn symlink(ctx: &Ctx, target: &Path, link: &Path) -> Result<()> {
    ctx.fault(Point::Create, link)?;
    match std::os::unix::fs::symlink(target, link) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(Error::Exists(link.to_path_buf())),
        Err(e) => Err(Error::io(Op::Link, link, e)),
    }
}

pub fn hardlink(ctx: &Ctx, target: &Path, link: &Path) -> Result<()> {
    ctx.fault(Point::Create, link)?;
    match std::fs::hard_link(target, link) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(Error::Exists(link.to_path_buf())),
        Err(e) => Err(Error::io(Op::Link, link, e)),
    }
}

/// A new file with these bytes (paste as file, new from a template), never replacing anything.
pub fn write_new_file(ctx: &Ctx, path: &Path, data: &[u8]) -> Result<()> {
    super::copy::write_new(ctx, path, data, 0o644)
}

/// A permission change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeSpec {
    /// Exactly these bits (0o7777 at most).
    Set(u32),
    /// Add and remove bits. `X` semantics for execute: added execute bits go only to folders and
    /// files that already have one (as `chmod +X` does), so a recursive "make readable"
    /// doesn't make every file executable.
    Change {
        add: u32,
        remove: u32,
        exec_like_x: bool,
    },
}

impl ModeSpec {
    pub fn apply(&self, old: u32, is_dir: bool) -> u32 {
        let old = old & 0o7777;
        match *self {
            ModeSpec::Set(m) => m & 0o7777,
            ModeSpec::Change {
                add,
                remove,
                exec_like_x,
            } => {
                let mut add = add & 0o7777;
                if exec_like_x && !is_dir && old & 0o111 == 0 {
                    add &= !0o111;
                }
                (old | add) & !(remove & 0o7777)
            }
        }
    }
}

/// Changes the mode of `path` (not following a symlink: symlinks have no mode of their own and
/// are skipped). Returns the old mode, for undo.
pub fn chmod(ctx: &Ctx, path: &Path, spec: ModeSpec) -> Result<Option<(u32, u32)>> {
    let meta = std::fs::symlink_metadata(path).ctx(Op::Stat, path)?;
    if meta.file_type().is_symlink() {
        return Ok(None);
    }
    let old = meta.mode() & 0o7777;
    let new = spec.apply(old, meta.is_dir());
    if new == old {
        return Ok(None);
    }
    ctx.fault(Point::Attrs, path)?;
    rfs::chmodat(CWD, path, Mode::from_raw_mode(new), AtFlags::empty()).ctx(Op::Chmod, path)?;
    Ok(Some((old, new)))
}

/// Changes owner and/or group of `path` itself (a symlink's own owner). Returns the old pair.
pub fn chown(ctx: &Ctx, path: &Path, uid: Option<u32>, gid: Option<u32>) -> Result<(u32, u32)> {
    let meta = std::fs::symlink_metadata(path).ctx(Op::Stat, path)?;
    ctx.fault(Point::Attrs, path)?;
    rfs::chownat(
        CWD,
        path,
        uid.map(rfs::Uid::from_raw),
        gid.map(rfs::Gid::from_raw),
        AtFlags::SYMLINK_NOFOLLOW,
    )
    .ctx(Op::Chown, path)?;
    Ok((meta.uid(), meta.gid()))
}

fn open_dir_at(dirfd: impl AsFd, name: &CStr, path: &Path) -> Result<OwnedFd> {
    rfs::openat(
        dirfd,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ctx(Op::Open, path)
}

/// Removes `path` for good: a file, a symlink (never what it points at) or a whole folder,
/// counting files on `ctx.progress`. Children are removed relative to open folder handles
/// opened with `O_NOFOLLOW`, so a folder swapped for a symlink during the walk is not followed.
/// Stops at the first error, leaving what wasn't removed yet.
pub fn remove_tree(ctx: &Ctx, path: &Path) -> Result<()> {
    ctx.checkpoint()?;
    let meta = std::fs::symlink_metadata(path).ctx(Op::Stat, path)?;
    if !meta.is_dir() {
        ctx.fault(Point::Unlink, path)?;
        std::fs::remove_file(path).ctx(Op::Remove, path)?;
        ctx.progress.add_file();
        return Ok(());
    }
    let parent = path.parent().unwrap_or(Path::new("/"));
    let name = path
        .file_name()
        .ok_or_else(|| Error::unsupported(path, "can't remove a root"))?;
    let parent_fd = rfs::open(
        parent,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ctx(Op::Open, parent)?;
    let cname =
        std::ffi::CString::new(name.as_bytes()).map_err(|_| Error::unsupported(path, "NUL in name"))?;
    remove_dir_at(ctx, parent_fd.as_fd(), &cname, path)
}

/// Removes `name` in the open folder `parent` for good (a file, a link itself, or a folder
/// walked from descriptors), never resolving a path: for folders someone else may have made,
/// such as a drive's trash. `shown` is its path, for errors.
pub fn remove_at(ctx: &Ctx, parent: BorrowedFd<'_>, name: &OsStr, shown: &Path) -> Result<()> {
    ctx.checkpoint()?;
    let b = name.as_bytes();
    if b.is_empty() || b == b"." || b == b".." || b.contains(&b'/') {
        return Err(Error::unsupported(shown, "not one name in that folder"));
    }
    let cname =
        std::ffi::CString::new(name.as_bytes()).map_err(|_| Error::unsupported(shown, "NUL in name"))?;
    let st = rfs::statat(parent, cname.as_c_str(), AtFlags::SYMLINK_NOFOLLOW).ctx(Op::Stat, shown)?;
    if rfs::FileType::from_raw_mode(st.st_mode) == rfs::FileType::Directory {
        return remove_dir_at(ctx, parent, &cname, shown);
    }
    ctx.fault(Point::Unlink, shown)?;
    rfs::unlinkat(parent, cname.as_c_str(), AtFlags::empty()).ctx(Op::Remove, shown)?;
    ctx.progress.add_file();
    Ok(())
}

fn remove_dir_at(ctx: &Ctx, parent: BorrowedFd<'_>, name: &CStr, path: &Path) -> Result<()> {
    let fd = open_dir_at(parent, name, path)?;
    let mut dir = rfs::Dir::read_from(&fd).ctx(Op::List, path)?;
    let mut children = Vec::new();
    while let Some(entry) = dir.read() {
        let entry = entry.ctx(Op::List, path)?;
        let n = entry.file_name();
        if n == c"." || n == c".." {
            continue;
        }
        children.push((n.to_owned(), entry.file_type()));
    }
    drop(dir);
    for (child, ftype) in children {
        ctx.checkpoint()?;
        let child_path = path.join(OsStr::from_bytes(child.to_bytes()));
        let is_dir = match ftype {
            rfs::FileType::Directory => true,
            rfs::FileType::Unknown => rfs::statat(&fd, child.as_c_str(), AtFlags::SYMLINK_NOFOLLOW)
                .map(|s| rfs::FileType::from_raw_mode(s.st_mode) == rfs::FileType::Directory)
                .unwrap_or(false),
            _ => false,
        };
        if is_dir {
            remove_dir_at(ctx, fd.as_fd(), &child, &child_path)?;
        } else {
            ctx.fault(Point::Unlink, &child_path)?;
            rfs::unlinkat(&fd, child.as_c_str(), AtFlags::empty()).ctx(Op::Remove, &child_path)?;
            ctx.progress.add_file();
        }
    }
    ctx.fault(Point::Rmdir, path)?;
    rfs::unlinkat(parent, name, AtFlags::REMOVEDIR).ctx(Op::Remove, path)?;
    ctx.progress.add_file();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::fault::Faults;
    use super::*;
    use std::sync::Arc;

    #[test]
    fn noreplace() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a"), b"a").unwrap();
        std::fs::write(d.path().join("b"), b"b").unwrap();
        assert!(matches!(
            rename_noreplace(&d.path().join("a"), &d.path().join("b")),
            Err(Error::Exists(_))
        ));
        assert_eq!(std::fs::read(d.path().join("b")).unwrap(), b"b");
        rename_noreplace(&d.path().join("a"), &d.path().join("c")).unwrap();
    }

    #[test]
    fn remove_tree_doesnt_follow_links() {
        let d = tempfile::tempdir().unwrap();
        let keep = d.path().join("keep");
        std::fs::create_dir(&keep).unwrap();
        std::fs::write(keep.join("precious"), b"!").unwrap();
        let t = d.path().join("tree");
        std::fs::create_dir_all(t.join("a/b/c")).unwrap();
        std::fs::write(t.join("a/b/c/f"), b"x").unwrap();
        std::os::unix::fs::symlink(&keep, t.join("a/link-to-keep")).unwrap();
        std::fs::write(t.join(OsStr::from_bytes(b"\xff")), b"x").unwrap();
        let ctx = Ctx::new();
        remove_tree(&ctx, &t).unwrap();
        assert!(!t.exists());
        assert!(keep.join("precious").exists());
        assert_eq!(
            ctx.progress.files_done.load(std::sync::atomic::Ordering::Relaxed),
            7
        );
    }

    #[test]
    fn remove_tree_swap_to_symlink_is_not_followed() {
        // A folder replaced by a symlink to elsewhere after the walk saw it: O_NOFOLLOW refuses it.
        let d = tempfile::tempdir().unwrap();
        let keep = d.path().join("keep");
        std::fs::create_dir(&keep).unwrap();
        std::fs::write(keep.join("precious"), b"!").unwrap();
        let t = d.path().join("tree");
        std::fs::create_dir_all(t.join("sub")).unwrap();
        std::fs::write(t.join("sub/f"), b"x").unwrap();
        std::fs::write(t.join("a-first"), b"x").unwrap();
        let (sub, keep2) = (t.join("sub"), keep.clone());
        let ctx = Ctx {
            faults: Some(Arc::new(Faults::new().run(Point::Unlink, 0, move |_| {
                let _ = std::fs::remove_dir_all(&sub);
                std::os::unix::fs::symlink(&keep2, &sub).unwrap();
            }))),
            ..Ctx::new()
        };
        let _ = remove_tree(&ctx, &t);
        assert!(
            keep.join("precious").exists(),
            "the walk followed a swapped-in symlink"
        );
    }

    #[test]
    fn mode_specs() {
        let x = ModeSpec::Change {
            add: 0o055,
            remove: 0o002,
            exec_like_x: true,
        };
        assert_eq!(x.apply(0o600, false), 0o644);
        assert_eq!(x.apply(0o700, false), 0o755);
        assert_eq!(x.apply(0o700, true), 0o755);
        assert_eq!(ModeSpec::Set(0o4755).apply(0o644, false), 0o4755);
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        std::fs::write(&f, b"").unwrap();
        let ctx = Ctx::new();
        let (old, new) = chmod(&ctx, &f, ModeSpec::Set(0o600))
            .unwrap()
            .unwrap_or((0o600, 0o600));
        assert_eq!(new, 0o600);
        chmod(&ctx, &f, ModeSpec::Set(old)).unwrap();
    }
}
