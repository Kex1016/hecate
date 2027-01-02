//! Copying one file, symlink or special file.
//!
//! Data goes by the cheapest way the filesystems allow: a reflink (`FICLONE`: btrfs, XFS,
//! bcachefs; instant and shares blocks), else `copy_file_range` (in-kernel, server-side on NFS
//! and SMB), else read and write. Holes stay holes: a sparse source is copied extent by extent
//! (`SEEK_DATA`/`SEEK_HOLE`). Permissions, times and extended attributes come along; the owner
//! only when we may set it (root, or the admin helper).

use std::ffi::{CString, OsStr};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind as IoKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{self as rfs, AtFlags, CWD, Mode, SeekFrom, Timestamps};
use rustix::io::Errno;

use super::Ctx;
use super::fault::Point;
use crate::core::vfs::{Error, IoContext, Op, Result};

/// How much is copied between two checks for cancel and pause (and progress updates).
const CHUNK: usize = 8 << 20;
/// The read/write fallback's buffer.
const BUF: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reflink {
    /// Clone when the filesystem can, copy when it can't.
    #[default]
    Auto,
    /// Always copy the bytes (a copy that shares no blocks with the original).
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Verify {
    /// The copy's size must match.
    #[default]
    Size,
    /// Read both back and compare every byte.
    Content,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyOpts {
    pub reflink: Reflink,
    pub verify: Verify,
    /// `fsync` the copy before it gets its name (moves across filesystems: the source
    /// is removed only once the copy is on disk).
    pub fsync: bool,
    /// Copy the owner and group too (root only; otherwise left as ours).
    pub owner: bool,
}

impl Default for CopyOpts {
    fn default() -> Self {
        Self {
            reflink: Reflink::Auto,
            verify: Verify::Size,
            fsync: false,
            owner: rustix::process::geteuid().is_root(),
        }
    }
}

/// What the final rename may do to an existing destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replace {
    /// Fail with [`Error::Exists`] if anything is there.
    Never,
    /// Replace a file or symlink in one step (the user chose "overwrite").
    Atomic,
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
const TEMP_PREFIX: &[u8] = b".satchel-";
const TEMP_SUFFIX: &[u8] = b".part";

/// One of our temporary files (left by a crash; the trash and listings may hide them).
pub fn is_temp_name(name: &OsStr) -> bool {
    let b = name.as_bytes();
    b.starts_with(TEMP_PREFIX) && b.ends_with(TEMP_SUFFIX)
}

/// A temporary file that removes itself unless it was renamed into place.
struct Temp {
    path: PathBuf,
    armed: bool,
}

impl Drop for Temp {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn temp_in(dir: &Path) -> PathBuf {
    let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".satchel-{}-{n}.part", std::process::id()))
}

/// Creates a temporary sibling of `dst` with `make`, retrying on a name clash.
fn create_temp<T>(dst: &Path, mut make: impl FnMut(&Path) -> std::io::Result<T>) -> Result<(Temp, T)> {
    let dir = dst.parent().unwrap_or(Path::new("."));
    loop {
        let path = temp_in(dir);
        match make(&path) {
            Ok(v) => return Ok((Temp { path, armed: true }, v)),
            Err(e) if e.kind() == IoKind::AlreadyExists => continue,
            Err(e) => return Err(Error::io(Op::Create, dst, e)),
        }
    }
}

/// Renames `temp` to `dst` (without replacing unless `replace` says so) and disarms it.
fn commit(ctx: &Ctx, mut temp: Temp, dst: &Path, replace: Replace) -> Result<()> {
    ctx.fault(Point::Rename, dst)?;
    match replace {
        Replace::Atomic => std::fs::rename(&temp.path, dst).ctx(Op::Rename, dst)?,
        Replace::Never => super::rename_noreplace(&temp.path, dst)?,
    }
    temp.armed = false;
    Ok(())
}

/// Where a file copy is written before it gets its name.
enum Staging {
    /// An unnamed `O_TMPFILE` inode in the destination folder, linked in last: no name exists
    /// until the copy is complete, and nothing is left behind even by a crash.
    Anon,
    /// A `.satchel-*.part` sibling, renamed last (filesystems without `O_TMPFILE`, and
    /// overwrites, which need a rename to replace in one step).
    Named(Temp),
}

/// Linking an `O_TMPFILE` inode in needs `/proc/self/fd` (or `CAP_DAC_READ_SEARCH`).
fn proc_fd_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| Path::new("/proc/self/fd").is_dir())
}

fn create_staged(dst: &Path, replace: Replace) -> Result<(Staging, File)> {
    let dir = dst.parent().unwrap_or(Path::new("."));
    if replace == Replace::Never && proc_fd_available() {
        let flags = rfs::OFlags::TMPFILE | rfs::OFlags::RDWR | rfs::OFlags::CLOEXEC;
        // any error (no O_TMPFILE here, or a real one) goes to the named path, which reports it
        if let Ok(fd) = rfs::open(dir, flags, Mode::from_raw_mode(0o600)) {
            return Ok((Staging::Anon, File::from(fd)));
        }
    }
    let (temp, out) = create_temp(dst, |p| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC)
            .open(p)
    })?;
    Ok((Staging::Named(temp), out))
}

/// Gives the staged copy its name `dst`.
fn commit_staged(ctx: &Ctx, staging: Staging, out: &File, dst: &Path, replace: Replace) -> Result<()> {
    match staging {
        Staging::Named(temp) => commit(ctx, temp, dst, replace),
        Staging::Anon => {
            ctx.fault(Point::Rename, dst)?;
            use std::os::fd::AsRawFd;
            use std::sync::atomic::AtomicBool;
            // AT_EMPTY_PATH skips a lookup through /proc; it needs CAP_DAC_READ_SEARCH before
            // Linux 6.10, so remember when it's refused
            static EMPTY_PATH_REFUSED: AtomicBool = AtomicBool::new(false);
            if !EMPTY_PATH_REFUSED.load(Ordering::Relaxed) {
                match rfs::linkat(out, c"", CWD, dst, AtFlags::EMPTY_PATH) {
                    Ok(()) => return Ok(()),
                    Err(Errno::EXIST) => return Err(Error::Exists(dst.to_path_buf())),
                    Err(Errno::NOENT | Errno::PERM | Errno::INVAL) => {
                        EMPTY_PATH_REFUSED.store(true, Ordering::Relaxed)
                    }
                    Err(e) => return Err(Error::errno(Op::Rename, dst, e)),
                }
            }
            let proc = format!("/proc/self/fd/{}", out.as_raw_fd());
            match rfs::linkat(CWD, proc.as_str(), CWD, dst, AtFlags::SYMLINK_FOLLOW) {
                Ok(()) => Ok(()),
                Err(Errno::EXIST) => Err(Error::Exists(dst.to_path_buf())),
                Err(e) => Err(Error::errno(Op::Rename, dst, e)),
            }
        }
    }
}

/// Copies the bytes of `src` into `out` from `start` to `end`, preferring `copy_file_range`.
/// Where the kernel can't do it for these files, or fails without saying on which side, the
/// bytes are read and written here.
fn copy_range(
    ctx: &Ctx,
    src: &File,
    out: &File,
    start: u64,
    end: u64,
    (src_path, dst): (&Path, &Path),
    kernel: &mut bool,
) -> Result<()> {
    let mut off = start;
    while off < end {
        ctx.checkpoint()?;
        ctx.fault(Point::Read, src_path)?;
        ctx.fault(Point::Write, dst)?;
        let want = ((end - off) as usize).min(CHUNK);
        if *kernel {
            let (mut off_in, mut off_out) = (off, off);
            let copied = match ctx.fault(Point::CopyRange, dst) {
                Ok(()) => rfs::copy_file_range(src, Some(&mut off_in), out, Some(&mut off_out), want),
                Err(e) => Err(Errno::from_raw_os_error(e.raw_os_error().unwrap_or(libc::EIO))),
            };
            match copied {
                Ok(0) => *kernel = false, // procfs-like or a FUSE that says nothing: read it ourselves
                Ok(n) => {
                    off += n as u64;
                    ctx.progress.add_bytes(n as u64);
                    continue;
                }
                Err(
                    Errno::XDEV
                    | Errno::NOSYS
                    | Errno::INVAL
                    | Errno::OPNOTSUPP
                    | Errno::PERM
                    // the source or the destination: the calls below tell
                    | Errno::IO,
                ) => *kernel = false,
                Err(e) => return Err(Error::errno(Op::Write, dst, e)),
            }
        }
        // read and write
        let mut buf = vec![0u8; BUF.min(want)];
        let n = rustix::io::pread(src, &mut buf, off).map_err(|e| Error::errno(Op::Read, src_path, e))?;
        if n == 0 {
            break; // the source shrank under us; the size check catches it
        }
        let mut written = 0;
        while written < n {
            let w = rustix::io::pwrite(out, &buf[written..n], off + written as u64)
                .map_err(|e| Error::errno(Op::Write, dst, e))?;
            written += w;
        }
        off += n as u64;
        ctx.progress.add_bytes(n as u64);
    }
    Ok(())
}

/// The data extents of a sparse file, or one extent for a dense one.
fn extents(src: &File, size: u64, sparse: bool) -> Vec<(u64, u64)> {
    if !sparse || size == 0 {
        return vec![(0, size)];
    }
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < size {
        let data = match rfs::seek(src, SeekFrom::Data(pos)) {
            Ok(d) => d,
            Err(Errno::NXIO) => break, // only a hole left
            Err(_) => return vec![(0, size)],
        };
        let hole = rfs::seek(src, SeekFrom::Hole(data)).unwrap_or(size).min(size);
        if hole > data {
            out.push((data, hole));
        }
        pos = hole.max(data + 1);
    }
    out
}

/// Extended attributes: names and values.
pub(crate) type Xattrs = Vec<(CString, Vec<u8>)>;

/// The extended attributes of an open file or folder (user, security, trusted as far as we may).
pub(crate) fn read_xattrs(src: &File) -> Xattrs {
    let mut names = vec![0u8; 4096];
    let len = loop {
        match rfs::flistxattr(src, &mut names[..]) {
            Ok(n) => break n,
            Err(Errno::RANGE) => names.resize(names.len() * 4, 0),
            Err(_) => return vec![],
        }
    };
    let mut out = vec![];
    for name in names[..len].split(|&b| b == 0).filter(|n| !n.is_empty()) {
        let Ok(name) = CString::new(name) else { continue };
        let mut value = vec![0u8; 256];
        let n = loop {
            match rfs::fgetxattr(src, name.as_c_str(), &mut value[..]) {
                Ok(n) => break Some(n),
                Err(Errno::RANGE) => value.resize(value.len() * 4, 0),
                Err(_) => break None,
            }
        };
        if let Some(n) = n {
            value.truncate(n);
            out.push((name, value));
        }
    }
    out
}

/// Sets them. Those the destination filesystem can't hold (vfat, some FUSE) are dropped
/// quietly: the file itself is what matters.
pub(crate) fn write_xattrs(out: &File, xattrs: &Xattrs) {
    for (name, value) in xattrs {
        let _ = rfs::fsetxattr(out, name.as_c_str(), value, rfs::XattrFlags::empty());
    }
}

/// A mode or time the destination doesn't keep (a phone, a network share, a drive mounted for
/// another user) is dropped like an attribute it can't hold; anything else is an error.
fn if_kept(r: Result<()>) -> Result<()> {
    match r {
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EPERM | libc::EOPNOTSUPP | libc::ENOSYS | libc::EINVAL)
            ) =>
        {
            tracing::debug!("not kept: {e}");
            Ok(())
        }
        r => r,
    }
}

fn timestamps(meta: &std::fs::Metadata) -> Timestamps {
    Timestamps {
        last_access: rfs::Timespec {
            tv_sec: meta.atime(),
            tv_nsec: meta.atime_nsec() as _,
        },
        last_modification: rfs::Timespec {
            tv_sec: meta.mtime(),
            tv_nsec: meta.mtime_nsec() as _,
        },
    }
}

/// The mode the copy gets: the source's, minus setuid/setgid when the owner doesn't come along
/// (as `cp -p` does).
pub(crate) fn copied_mode(meta: &std::fs::Metadata, owner: bool) -> u32 {
    copied_mode_of(meta.mode(), meta.uid(), owner)
}

pub(crate) fn copied_mode_of(mode: u32, uid: u32, owner: bool) -> u32 {
    let mode = mode & 0o7777;
    if owner || uid == rustix::process::geteuid().as_raw() {
        mode
    } else {
        mode & !0o6000
    }
}

/// Copies the regular file `src` to `dst` (see the module docs). The copy is staged (unnamed,
/// or a temporary sibling) and given its name last; on any error or cancel nothing is left.
pub fn copy_file(ctx: &Ctx, src: &Path, dst: &Path, opts: &CopyOpts, replace: Replace) -> Result<()> {
    ctx.checkpoint()?;
    ctx.progress.set_current(src);
    ctx.fault(Point::OpenSource, src)?;
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(src)
        .ctx(Op::Open, src)?;
    let meta = input.metadata().ctx(Op::Stat, src)?;
    if !meta.is_file() {
        return Err(Error::unsupported(src, "not a regular file"));
    }
    let size = meta.len();

    ctx.fault(Point::Create, dst)?;
    let (staging, out) = create_staged(dst, replace)?;

    let before = ctx.progress.bytes_done.load(Ordering::Relaxed);
    let mut cloned = false;
    if opts.reflink == Reflink::Auto && size > 0 {
        ctx.fault(Point::Write, dst)?;
        if rfs::ioctl_ficlone(&out, &input).is_ok() {
            cloned = true;
            // it may have grown since it was looked at: the same bytes as without a clone
            if out.metadata().ctx(Op::Stat, dst)?.len() > size {
                rfs::ftruncate(&out, size).map_err(|e| Error::errno(Op::Write, dst, e))?;
            }
            ctx.progress.add_bytes(size);
        }
    }
    if !cloned {
        let sparse = meta.blocks() * 512 < size;
        let mut kernel = true;
        for (start, end) in extents(&input, size, sparse) {
            if let Err(e) = copy_range(ctx, &input, &out, start, end, (src, dst), &mut kernel) {
                ctx.progress.bytes_done.store(before, Ordering::Relaxed);
                return Err(e);
            }
        }
        if sparse {
            // holes at the end
            rfs::ftruncate(&out, size).map_err(|e| Error::errno(Op::Write, dst, e))?;
        }
    }

    // check before anything is in place
    let out_meta = out.metadata().ctx(Op::Stat, dst)?;
    let got = out_meta.len();
    if got != size {
        return Err(Error::Verify {
            path: src.to_path_buf(),
            what: format!("{got} bytes instead of {size}"),
        });
    }
    if opts.verify == Verify::Content && !same_content(ctx, &input, &out, size, dst)? {
        return Err(Error::Verify {
            path: src.to_path_buf(),
            what: "the bytes differ".into(),
        });
    }

    ctx.fault(Point::Attrs, dst)?;
    write_xattrs(&out, &read_xattrs(&input));
    if opts.owner && (out_meta.uid(), out_meta.gid()) != (meta.uid(), meta.gid()) {
        let _ = rfs::fchown(
            &out,
            Some(rfs::Uid::from_raw(meta.uid())),
            Some(rfs::Gid::from_raw(meta.gid())),
        );
    }
    if_kept(ctx.fault(Point::Mode, dst).and_then(|()| {
        rfs::fchmod(&out, Mode::from_raw_mode(copied_mode(&meta, opts.owner))).ctx(Op::Chmod, dst)
    }))?;
    if_kept(
        ctx.fault(Point::Times, dst)
            .and_then(|()| rfs::futimens(&out, &timestamps(&meta)).ctx(Op::Times, dst)),
    )?;
    if opts.fsync {
        ctx.fault(Point::Sync, dst)?;
        rfs::fsync(&out).ctx(Op::Sync, dst)?;
    }
    commit_staged(ctx, staging, &out, dst, replace)?;
    drop(out);
    ctx.progress.add_file();
    Ok(())
}

fn same_content(ctx: &Ctx, input: &File, copy: &File, size: u64, dst: &Path) -> Result<bool> {
    let (mut ba, mut bb) = (vec![0u8; BUF], vec![0u8; BUF]);
    let mut off = 0;
    while off < size {
        ctx.checkpoint()?;
        let n = ((size - off) as usize).min(BUF);
        read_exact_at(input, &mut ba[..n], off).ctx(Op::Read, dst)?;
        read_exact_at(copy, &mut bb[..n], off).ctx(Op::Read, dst)?;
        if ba[..n] != bb[..n] {
            return Ok(false);
        }
        off += n as u64;
    }
    Ok(true)
}

fn read_exact_at(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(f, buf, off)
}

/// Recreates the symlink `src` at `dst` (same target text), through a temporary name.
pub fn copy_symlink(ctx: &Ctx, src: &Path, dst: &Path, replace: Replace) -> Result<()> {
    ctx.checkpoint()?;
    ctx.progress.set_current(src);
    ctx.fault(Point::OpenSource, src)?;
    let target = std::fs::read_link(src).ctx(Op::Read, src)?;
    let meta = std::fs::symlink_metadata(src).ctx(Op::Stat, src)?;
    ctx.fault(Point::Create, dst)?;
    let (temp, ()) = create_temp(dst, |p| std::os::unix::fs::symlink(&target, p))?;
    let _ = rfs::utimensat(CWD, &temp.path, &timestamps(&meta), AtFlags::SYMLINK_NOFOLLOW);
    commit(ctx, temp, dst, replace)?;
    ctx.progress.add_file();
    Ok(())
}

/// Recreates a FIFO. Sockets and devices aren't copied (a socket is meaningless without its
/// server; devices need root and aren't files a person means to copy).
pub fn copy_special(ctx: &Ctx, src: &Path, dst: &Path, replace: Replace) -> Result<()> {
    use std::os::unix::fs::FileTypeExt;
    ctx.checkpoint()?;
    let meta = std::fs::symlink_metadata(src).ctx(Op::Stat, src)?;
    if !meta.file_type().is_fifo() {
        return Err(Error::unsupported(src, "sockets and devices aren't copied"));
    }
    ctx.fault(Point::Create, dst)?;
    let (temp, ()) = create_temp(dst, |p| {
        rfs::mknodat(
            CWD,
            p,
            rfs::FileType::Fifo,
            Mode::from_raw_mode(meta.mode() & 0o7777),
            0,
        )
        .map_err(std::io::Error::from)
    })?;
    commit(ctx, temp, dst, replace)?;
    ctx.progress.add_file();
    Ok(())
}

/// Writes `data` as a new file at `dst` (paste as file, new from template), through a
/// temporary name, never replacing anything.
pub(crate) fn write_new(ctx: &Ctx, dst: &Path, data: &[u8], mode: u32) -> Result<()> {
    ctx.fault(Point::Create, dst)?;
    let (temp, mut out) = create_temp(dst, |p| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_CLOEXEC)
            .open(p)
    })?;
    ctx.fault(Point::Write, dst)?;
    out.write_all(data).ctx(Op::Write, dst)?;
    drop(out);
    commit(ctx, temp, dst, Replace::Never)
}

/// Whether `out` was renamed into place: test helper for "no temp file left".
#[cfg(test)]
pub(crate) fn temp_files_in(dir: &Path) -> Vec<PathBuf> {
    walk(dir)
        .into_iter()
        .filter(|p| p.file_name().is_some_and(is_temp_name))
        .collect()
}

#[cfg(test)]
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                out.extend(walk(&p));
            }
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::fault::{Faults, Point};
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    fn ctx_with(f: Faults) -> Ctx {
        Ctx {
            faults: Some(Arc::new(f)),
            ..Ctx::new()
        }
    }

    #[test]
    fn copies_bytes_mode_times_and_xattrs() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7) as u8).collect();
        std::fs::write(&src, &data).unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o640)).unwrap();
        let has_xattr = rfs::setxattr(&src, "user.xdg.tags", b"red", rfs::XattrFlags::empty()).is_ok();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        File::options()
            .write(true)
            .open(&src)
            .unwrap()
            .set_modified(old)
            .unwrap();

        let dst = dir.path().join("dst");
        for reflink in [Reflink::Auto, Reflink::Never] {
            let _ = std::fs::remove_file(&dst);
            let opts = CopyOpts {
                reflink,
                verify: Verify::Content,
                ..CopyOpts::default()
            };
            copy_file(&Ctx::new(), &src, &dst, &opts, Replace::Never).unwrap();
            assert_eq!(std::fs::read(&dst).unwrap(), data);
            let m = std::fs::metadata(&dst).unwrap();
            assert_eq!(m.mode() & 0o777, 0o640);
            assert_eq!(m.modified().unwrap(), old);
            if has_xattr {
                let mut v = [0u8; 16];
                let n = rfs::getxattr(&dst, "user.xdg.tags", &mut v[..]).unwrap();
                assert_eq!(&v[..n], b"red");
            }
        }
        assert!(temp_files_in(dir.path()).is_empty());
    }

    #[test]
    fn never_replaces_unless_asked() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(&dst, b"old").unwrap();
        let err = copy_file(&Ctx::new(), &src, &dst, &CopyOpts::default(), Replace::Never).unwrap_err();
        assert!(
            matches!(err, Error::Exists(_)) || err.kind() == crate::core::vfs::ErrorKind::Exists,
            "{err}"
        );
        assert_eq!(std::fs::read(&dst).unwrap(), b"old");
        copy_file(&Ctx::new(), &src, &dst, &CopyOpts::default(), Replace::Atomic).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"new");
        assert!(temp_files_in(dir.path()).is_empty());
    }

    #[test]
    fn sparse_stays_sparse() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("sparse");
        let f = File::create(&src).unwrap();
        f.set_len(64 << 20).unwrap();
        rustix::io::pwrite(&f, b"middle", 32 << 20).unwrap();
        drop(f);
        let src_alloc = std::fs::metadata(&src).unwrap().blocks() * 512;
        if src_alloc >= 64 << 20 {
            return; // this filesystem doesn't do holes
        }
        let dst = dir.path().join("copy");
        let opts = CopyOpts {
            reflink: Reflink::Never,
            ..CopyOpts::default()
        };
        copy_file(&Ctx::new(), &src, &dst, &opts, Replace::Never).unwrap();
        let m = std::fs::metadata(&dst).unwrap();
        assert_eq!(m.len(), 64 << 20);
        assert!(
            m.blocks() * 512 < 8 << 20,
            "copy allocated {} bytes",
            m.blocks() * 512
        );
        let mut buf = [0u8; 6];
        rustix::io::pread(File::open(&dst).unwrap(), &mut buf, 32 << 20).unwrap();
        assert_eq!(&buf, b"middle");
    }

    #[test]
    fn every_fault_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::write(&src, vec![1u8; 20 << 20]).unwrap();
        for point in [
            Point::OpenSource,
            Point::Create,
            Point::Read,
            Point::Write,
            Point::Sync,
            Point::Attrs,
            Point::Rename,
        ] {
            for errno in [libc::ENOSPC, libc::EIO, libc::EACCES, libc::EROFS] {
                for skip in [0, 1] {
                    let dst = dir.path().join("dst");
                    let ctx = ctx_with(Faults::new().fail(point, skip, errno));
                    let opts = CopyOpts {
                        reflink: Reflink::Never,
                        fsync: true,
                        ..CopyOpts::default()
                    };
                    let r = copy_file(&ctx, &src, &dst, &opts, Replace::Never);
                    let fired = ctx.faults.as_ref().unwrap().all_fired();
                    assert_eq!(r.is_err(), fired, "{point:?} {errno} skip {skip}");
                    if fired {
                        assert!(!dst.exists(), "{point:?}: a partial copy is in place");
                        assert_eq!(r.unwrap_err().raw_os_error(), Some(errno));
                    } else {
                        std::fs::remove_file(&dst).unwrap();
                    }
                    assert!(temp_files_in(dir.path()).is_empty(), "{point:?}: temp file left");
                    assert_eq!(std::fs::metadata(&src).unwrap().len(), 20 << 20);
                }
            }
        }
    }

    #[test]
    fn cancel_mid_file_removes_the_partial_copy() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::write(&src, vec![7u8; 40 << 20]).unwrap();
        let ctx = Ctx::new();
        let cancel = ctx.cancel.clone();
        let ctx = Ctx {
            faults: Some(Arc::new(
                Faults::new().run(Point::Write, 2, move |_| cancel.cancel()),
            )),
            ..ctx
        };
        let opts = CopyOpts {
            reflink: Reflink::Never,
            ..CopyOpts::default()
        };
        let err = copy_file(&ctx, &src, &dir.path().join("dst"), &opts, Replace::Never).unwrap_err();
        assert!(err.is_cancelled());
        assert!(!dir.path().join("dst").exists());
        assert!(temp_files_in(dir.path()).is_empty());
    }

    #[test]
    fn vanished_source() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::write(&src, b"x").unwrap();
        let s2 = src.clone();
        let ctx =
            ctx_with(Faults::new().run(Point::OpenSource, 0, move |_| std::fs::remove_file(&s2).unwrap()));
        let err = copy_file(
            &ctx,
            &src,
            &dir.path().join("dst"),
            &CopyOpts::default(),
            Replace::Never,
        )
        .unwrap_err();
        assert_eq!(err.kind(), crate::core::vfs::ErrorKind::NotFound);
        assert!(temp_files_in(dir.path()).is_empty());
    }

    #[test]
    fn symlinks_and_fifos() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("../somewhere", dir.path().join("l")).unwrap();
        copy_symlink(
            &Ctx::new(),
            &dir.path().join("l"),
            &dir.path().join("l2"),
            Replace::Never,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_link(dir.path().join("l2")).unwrap(),
            Path::new("../somewhere")
        );
        rfs::mknodat(
            CWD,
            dir.path().join("f"),
            rfs::FileType::Fifo,
            Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        copy_special(
            &Ctx::new(),
            &dir.path().join("f"),
            &dir.path().join("f2"),
            Replace::Never,
        )
        .unwrap();
        use std::os::unix::fs::FileTypeExt;
        assert!(
            std::fs::symlink_metadata(dir.path().join("f2"))
                .unwrap()
                .file_type()
                .is_fifo()
        );
    }
}
