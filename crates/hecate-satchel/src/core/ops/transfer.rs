//! Copying and moving trees, with conflicts.
//!
//! A [`Transfer`] walks each source and asks about every name that already exists at the
//! destination (overwrite, skip, keep both, merge for folders; "apply to the rest" makes the
//! answer stick per kind). Errors on one file are recorded and the walk goes on; errors that
//! make going on pointless (a full or read-only destination, a failing disk, cancel) end it.
//! Either way the [`TransferReport`] says exactly what was done, which is what undo works from.
//!
//! A move is a rename when source and destination share a filesystem. Across filesystems each
//! file is copied, checked, synced and only then removed from the source, and a folder is
//! removed only once everything in it has moved, so a move that stops halfway leaves every file
//! whole in exactly one place.

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::copy::{Xattrs, copied_mode_of, copy_file, copy_special, copy_symlink, read_xattrs, write_xattrs};
use super::fault::Point;
use super::names::{keep_both_on_disk, normalize};
use super::{CopyOpts, Ctx, Replace, is_fatal, mkdir, rename_noreplace};
use crate::core::vfs::{Entry, Error, IoContext, Kind, Op, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Copy,
    Move,
}

/// An existing name at the destination.
#[derive(Debug, Clone)]
pub struct Conflict {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub src_entry: Entry,
    pub dst_entry: Entry,
}

impl Conflict {
    /// Both are folders: "merge" is on offer and "overwrite" means merge.
    pub fn is_folders(&self) -> bool {
        self.src_entry.kind == Kind::Dir && self.dst_entry.kind == Kind::Dir
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Replace the file (for two folders: merge).
    Overwrite,
    Skip,
    /// Keep both: the new one gets `name (1).ext`.
    KeepBoth,
    /// Two folders: walk into the existing one.
    Merge,
    /// Stop the whole transfer.
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolution {
    pub choice: Choice,
    /// Use the same answer for every later conflict of the same kind (files or folders).
    pub apply_to_rest: bool,
}

impl Resolution {
    pub fn once(choice: Choice) -> Self {
        Self {
            choice,
            apply_to_rest: false,
        }
    }

    pub fn always(choice: Choice) -> Self {
        Self {
            choice,
            apply_to_rest: true,
        }
    }
}

/// One thing a transfer did, for the report and for undo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// A new file, link or folder (with everything copied into it).
    Created(PathBuf),
    /// An existing file replaced by the copy (the old version is gone).
    Replaced(PathBuf),
    Moved {
        from: PathBuf,
        to: PathBuf,
    },
}

#[derive(Debug, Default)]
pub struct TransferReport {
    /// In the order they happened.
    pub done: Vec<Done>,
    pub skipped: Vec<PathBuf>,
    /// Files that failed while the transfer went on.
    pub failed: Vec<Error>,
    /// The error that ended the transfer early, if one did.
    pub fatal: Option<Error>,
}

impl TransferReport {
    pub fn is_clean(&self) -> bool {
        self.failed.is_empty() && self.fatal.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Complete,
    Partial,
}

pub struct Transfer<'a> {
    ctx: &'a Ctx,
    mode: Mode,
    opts: CopyOpts,
    ask: &'a mut dyn FnMut(&Conflict) -> Resolution,
    sticky_file: Option<Choice>,
    sticky_dir: Option<Choice>,
    report: TransferReport,
    /// The folders made, by device and inode: met again as a source, the walk is inside its own
    /// copy (a bind mount hides that from the check before it).
    made: HashSet<(u64, u64)>,
}

pub const INSIDE_ITSELF: &str = "a folder can't go inside itself";

/// Whether the folder `dst` is to be made in is `src` or below it, by the disk's own account
/// and not the paths': a symlink may lead there.
pub fn lands_inside(src: &Path, dst: &Path) -> bool {
    let Ok(s) = std::fs::symlink_metadata(src) else {
        return false;
    };
    if !s.is_dir() {
        return false;
    }
    let Some(Ok(parent)) = dst.parent().map(Path::canonicalize) else {
        return false;
    };
    parent
        .ancestors()
        .filter_map(|p| std::fs::symlink_metadata(p).ok())
        .any(|m| (m.dev(), m.ino()) == (s.dev(), s.ino()))
}

/// Whether `src` is still the file it was when `was` was read, asked just before a move takes it
/// away: another program may have saved it since, and where a drive is reached two ways the copy
/// that took its place shows up here too. Either way this is the only whole one.
pub fn still(src: &Path, was: &Entry) -> Result<()> {
    let now = Entry::from_path(src)?;
    let same = (now.dev, now.ino, now.kind) == (was.dev, was.ino, was.kind)
        && (was.kind != Kind::File || (now.size, now.mtime) == (was.size, was.mtime));
    if same {
        return Ok(());
    }
    Err(Error::Other(format!(
        "{} changed while it was moved: it was copied, and left where it was",
        src.display()
    )))
}

/// What [`measure`] counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Measured {
    /// Files and folders.
    pub files: u64,
    /// The files' sizes.
    pub bytes: u64,
    /// What the files take on their disk, never more than their sizes: a sparse file's holes
    /// (which a copy keeps) and a compressed file's savings aren't in it.
    pub on_disk: u64,
}

/// Files and bytes under `paths` (symlinks not followed), for progress totals.
pub fn measure(ctx: &Ctx, paths: &[PathBuf]) -> Result<Measured> {
    fn walk(ctx: &Ctx, p: &Path, acc: &mut Measured) -> Result<()> {
        ctx.cancel.check()?;
        let Ok(meta) = std::fs::symlink_metadata(p) else {
            return Ok(());
        };
        acc.files += 1;
        if meta.is_dir() {
            if let Ok(rd) = std::fs::read_dir(p) {
                for e in rd.flatten() {
                    walk(ctx, &e.path(), acc)?;
                }
            }
        } else if meta.is_file() {
            acc.bytes += meta.len();
            acc.on_disk += meta.len().min(meta.blocks().saturating_mul(512));
        }
        Ok(())
    }
    let mut acc = Measured::default();
    for p in paths {
        walk(ctx, p, &mut acc)?;
    }
    Ok(acc)
}

impl<'a> Transfer<'a> {
    pub fn new(
        ctx: &'a Ctx,
        mode: Mode,
        opts: CopyOpts,
        ask: &'a mut dyn FnMut(&Conflict) -> Resolution,
    ) -> Self {
        let opts = CopyOpts {
            fsync: opts.fsync || mode == Mode::Move,
            ..opts
        };
        Self {
            ctx,
            mode,
            opts,
            ask,
            sticky_file: None,
            sticky_dir: None,
            report: TransferReport::default(),
            made: HashSet::new(),
        }
    }

    /// Copies or moves each source into `dest_dir`, under its own name.
    pub fn into_dir(self, sources: &[PathBuf], dest_dir: &Path) -> TransferReport {
        let pairs: Vec<(PathBuf, PathBuf)> = sources
            .iter()
            .filter_map(|s| s.file_name().map(|n| (s.clone(), dest_dir.join(n))))
            .collect();
        self.pairs(&pairs)
    }

    /// Copies or moves each `(source, destination)` pair (undo, rename-on-paste).
    pub fn pairs(mut self, pairs: &[(PathBuf, PathBuf)]) -> TransferReport {
        for (src, dst) in pairs {
            let (ns, nd) = (normalize(src), normalize(dst));
            if nd != ns && (nd.starts_with(&ns) || lands_inside(src, dst)) {
                self.report.failed.push(Error::unsupported(src, INSIDE_ITSELF));
                continue;
            }
            match self.item(src, dst, false) {
                Ok(_) => {}
                Err(e) => {
                    self.report.fatal = Some(e);
                    break;
                }
            }
        }
        self.report
    }

    /// Records a non-fatal error; returns a fatal one.
    fn fail(&mut self, e: Error) -> Result<Outcome> {
        if is_fatal(&e) {
            Err(e)
        } else {
            self.report.failed.push(e);
            Ok(Outcome::Partial)
        }
    }

    fn resolve(&mut self, conflict: &Conflict) -> Result<Choice> {
        let folders = conflict.is_folders();
        let sticky = if folders {
            self.sticky_dir
        } else {
            self.sticky_file
        };
        let choice = match sticky {
            Some(c) => c,
            None => {
                let r = (self.ask)(conflict);
                if r.apply_to_rest {
                    if folders {
                        self.sticky_dir = Some(r.choice);
                    } else {
                        self.sticky_file = Some(r.choice);
                    }
                }
                r.choice
            }
        };
        if choice == Choice::Cancel {
            Err(Error::Cancelled)
        } else {
            Ok(choice)
        }
    }

    fn item(&mut self, src: &Path, dst: &Path, in_created: bool) -> Result<Outcome> {
        self.ctx.checkpoint()?;
        let s = match Entry::from_path(src) {
            Ok(s) => s,
            Err(e) => return self.fail(e),
        };
        if s.kind == Kind::Dir && self.made.contains(&(s.dev, s.ino)) {
            return self.fail(Error::unsupported(src, INSIDE_ITSELF));
        }
        let mut dst = dst.to_path_buf();
        let mut replace = Replace::Never;
        let mut merge = false;
        if !in_created && let Ok(d) = Entry::from_path(&dst) {
            if s.dev == d.dev && s.ino == d.ino {
                match self.mode {
                    // onto itself: nothing to do
                    Mode::Move => return Ok(Outcome::Complete),
                    // pasted where it already is: a numbered copy, no question
                    Mode::Copy => {
                        dst = keep_both_on_disk(
                            dst.parent().unwrap_or(Path::new("/")),
                            &s.name,
                            s.kind == Kind::Dir,
                        )
                    }
                }
            } else {
                let conflict = Conflict {
                    src: src.to_path_buf(),
                    dst: dst.clone(),
                    src_entry: s.clone(),
                    dst_entry: d.clone(),
                };
                let both_dirs = conflict.is_folders();
                match self.resolve(&conflict)? {
                    Choice::Skip => {
                        self.report.skipped.push(src.to_path_buf());
                        return Ok(Outcome::Partial);
                    }
                    Choice::KeepBoth => {
                        dst = keep_both_on_disk(
                            dst.parent().unwrap_or(Path::new("/")),
                            &s.name,
                            s.kind == Kind::Dir,
                        )
                    }
                    Choice::Merge | Choice::Overwrite if both_dirs => merge = true,
                    Choice::Merge | Choice::Overwrite => {
                        if d.kind == Kind::Dir {
                            return self
                                .fail(Error::unsupported(&dst, "a folder can't be replaced by a file"));
                        }
                        if s.kind == Kind::Dir {
                            return self
                                .fail(Error::unsupported(&dst, "a file can't be replaced by a folder"));
                        }
                        replace = Replace::Atomic;
                    }
                    Choice::Cancel => unreachable!("resolve returns Err for Cancel"),
                }
            }
        }
        if s.kind == Kind::Dir {
            self.dir(src, &dst, &s, merge, in_created)
        } else {
            self.leaf(src, &dst, &s, replace, in_created)
        }
    }

    fn record_copy(&mut self, dst: &Path, replace: Replace, in_created: bool) {
        if !in_created {
            self.report.done.push(match replace {
                Replace::Atomic => Done::Replaced(dst.to_path_buf()),
                Replace::Never => Done::Created(dst.to_path_buf()),
            });
        }
    }

    fn copy_leaf(&mut self, src: &Path, dst: &Path, s: &Entry, replace: Replace) -> Result<()> {
        match s.kind {
            Kind::File => copy_file(self.ctx, src, dst, &self.opts, replace),
            Kind::Symlink => copy_symlink(self.ctx, src, dst, replace),
            _ => copy_special(self.ctx, src, dst, replace),
        }
    }

    fn leaf(
        &mut self,
        src: &Path,
        dst: &Path,
        s: &Entry,
        replace: Replace,
        in_created: bool,
    ) -> Result<Outcome> {
        if self.mode == Mode::Move {
            let renamed = match replace {
                Replace::Atomic => self
                    .ctx
                    .fault(Point::MoveRename, src)
                    .and_then(|()| std::fs::rename(src, dst).ctx(Op::Rename, src)),
                Replace::Never => self
                    .ctx
                    .fault(Point::MoveRename, src)
                    .and_then(|()| rename_noreplace(src, dst)),
            };
            match renamed {
                Ok(()) => {
                    self.ctx.progress.add_bytes(s.size);
                    self.ctx.progress.add_file();
                    self.report.done.push(Done::Moved {
                        from: src.to_path_buf(),
                        to: dst.to_path_buf(),
                    });
                    return Ok(Outcome::Complete);
                }
                Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
                Err(e) => return self.fail(e),
            }
            // across filesystems: copy (synced), then remove the source
            if let Err(e) = self.copy_leaf(src, dst, s, replace) {
                return self.fail(e);
            }
            let removed = self
                .ctx
                .fault(Point::Unlink, src)
                .and_then(|()| still(src, s))
                .and_then(|()| std::fs::remove_file(src).ctx(Op::Remove, src));
            return match removed {
                Ok(()) => {
                    self.report.done.push(Done::Moved {
                        from: src.to_path_buf(),
                        to: dst.to_path_buf(),
                    });
                    Ok(Outcome::Complete)
                }
                Err(e) => {
                    // both exist: the copy is recorded so undo can take it away again
                    self.record_copy(dst, replace, false);
                    self.fail(e)
                }
            };
        }
        if matches!(
            s.kind,
            Kind::Socket | Kind::CharDevice | Kind::BlockDevice | Kind::Unknown
        ) {
            return self.fail(Error::unsupported(src, "sockets and devices aren't copied"));
        }
        match self.copy_leaf(src, dst, s, replace) {
            Ok(()) => {
                self.record_copy(dst, replace, in_created);
                Ok(Outcome::Complete)
            }
            Err(e) => self.fail(e),
        }
    }

    fn dir(&mut self, src: &Path, dst: &Path, s: &Entry, merge: bool, in_created: bool) -> Result<Outcome> {
        if self.mode == Mode::Move && !merge {
            let renamed = self
                .ctx
                .fault(Point::MoveRename, src)
                .and_then(|()| rename_noreplace(src, dst));
            match renamed {
                Ok(()) => {
                    self.ctx.progress.add_file();
                    self.report.done.push(Done::Moved {
                        from: src.to_path_buf(),
                        to: dst.to_path_buf(),
                    });
                    return Ok(Outcome::Complete);
                }
                Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
                Err(e) => return self.fail(e),
            }
        }
        let created = !merge;
        if created {
            // private while it fills; the source's mode comes at the end
            if let Err(e) = mkdir(self.ctx, dst, 0o700) {
                return self.fail(e);
            }
            if let Ok(m) = std::fs::symlink_metadata(dst) {
                self.made.insert((m.dev(), m.ino()));
            }
        }
        // now, because a moved folder is gone by the end
        let xattrs = match std::fs::File::open(src) {
            Ok(f) if created => read_xattrs(&f),
            _ => Xattrs::new(),
        };
        let mark = self.report.done.len();
        let mut complete = true;
        let mut names: Vec<OsString> = match std::fs::read_dir(src).ctx(Op::List, src) {
            Ok(rd) => {
                let (names, failed): (Vec<_>, Vec<_>) = rd.partition(|e| e.is_ok());
                for e in failed.into_iter().filter_map(|e| e.err()) {
                    complete = false;
                    self.report.failed.push(Error::io(Op::List, src, e));
                }
                names.into_iter().flatten().map(|e| e.file_name()).collect()
            }
            Err(e) => {
                if created {
                    let _ = std::fs::remove_dir(dst);
                }
                return self.fail(e);
            }
        };
        names.sort();
        let child_created = in_created || (created && self.mode == Mode::Copy);
        for name in names {
            match self.item(&src.join(&name), &dst.join(&name), child_created) {
                Ok(Outcome::Complete) => {}
                Ok(Outcome::Partial) => complete = false,
                Err(fatal) => {
                    self.finish_dir(src, dst, s, &xattrs, created, false, mark, in_created);
                    return Err(fatal);
                }
            }
        }
        self.ctx.progress.add_file();
        if self.mode == Mode::Move && complete {
            let removed = self
                .ctx
                .fault(Point::Rmdir, src)
                .and_then(|()| std::fs::remove_dir(src).ctx(Op::Remove, src));
            if let Err(e) = removed {
                complete = false;
                let _ = self.fail(e);
            }
        }
        self.finish_dir(src, dst, s, &xattrs, created, complete, mark, in_created);
        Ok(if complete {
            Outcome::Complete
        } else {
            Outcome::Partial
        })
    }

    /// Gives a created folder the source's attributes, mode and times, and rewrites the
    /// report's records for it (one record for the folder when that says it all).
    #[allow(clippy::too_many_arguments)]
    fn finish_dir(
        &mut self,
        src: &Path,
        dst: &Path,
        s: &Entry,
        xattrs: &Xattrs,
        created: bool,
        complete: bool,
        mark: usize,
        in_created: bool,
    ) {
        if created {
            // from the entry read before the walk: a moved source folder is gone by now
            use std::os::unix::fs::PermissionsExt;
            if !xattrs.is_empty()
                && let Ok(f) = std::fs::File::open(dst)
            {
                // while it is still ours to write
                write_xattrs(&f, xattrs);
            }
            let mode = copied_mode_of(s.mode, s.uid, self.opts.owner);
            let _ = std::fs::set_permissions(dst, std::fs::Permissions::from_mode(mode));
            if let (Some(mtime), Some(atime)) = (s.mtime, s.atime)
                && let Ok(f) = std::fs::File::open(dst)
            {
                let _ = f.set_times(std::fs::FileTimes::new().set_modified(mtime).set_accessed(atime));
            }
        }
        match self.mode {
            Mode::Copy => {
                if created && !in_created {
                    self.report.done.truncate(mark);
                    self.report.done.push(Done::Created(dst.to_path_buf()));
                }
            }
            Mode::Move => {
                if created && complete {
                    self.report.done.truncate(mark);
                    self.report.done.push(Done::Moved {
                        from: src.to_path_buf(),
                        to: dst.to_path_buf(),
                    });
                } else if created {
                    // undo moves the children back, then takes the folder away
                    self.report.done.insert(mark, Done::Created(dst.to_path_buf()));
                }
            }
        }
    }
}
