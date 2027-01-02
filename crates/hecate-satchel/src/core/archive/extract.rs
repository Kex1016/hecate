//! Extracting: the whole archive (to a folder, or "here" the smart way) or the entries yanked
//! from inside it, as a task with progress, conflicts and undo.
//!
//! The rules, for entries that are untrusted input:
//!
//! - A name that is absolute or has `..` anywhere is refused ([`Problem::Absolute`],
//!   [`Problem::ParentDir`]), never rewritten into something "safe".
//! - A symlink is made only when its target, as written, stays inside the target folder at
//!   every step from where the link lands; a hard link only to a file this task extracted.
//! - Devices, pipes and sockets are never made; setuid, setgid and sticky bits never set; the
//!   owner is never changed; the umask applies.
//! - Everything is written through [`Beneath`]: folders are walked with `O_NOFOLLOW`, files
//!   are made unnamed (`O_TMPFILE`) in their parent's descriptor and linked in when complete,
//!   so a symlink in the archive or in the target folder (made in a race or not) is never
//!   written through.
//! - Output past [`Limits`] stops the task and removes what it made.
//!
//! [`Problem::Absolute`]: super::Problem::Absolute
//! [`Problem::ParentDir`]: super::Problem::ParentDir

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rustix::fs::{self as rfs, AtFlags, Mode, Timespec, Timestamps};

use super::beneath::{Beneath, Found, Staged, symlink, temp_name, umask};
use super::engine::Source;
use super::ffi::Header;
use super::format;
use super::index::{Index, entry_of};
use super::path::{Refusal, browse_path, link_stays_inside, safe_path};
use super::{
    ABSOLUTE, Archives, BOMB, LINK_OUTSIDE, Limits, NEEDS_PASSWORD, PARENT_DIR, SPECIAL, WRONG_PASSWORD,
    display, lib_error, raw_shown,
};
use crate::core::ops::{Choice, Conflict, Resolution, is_fatal, names};
use crate::core::tasks::{CustomJob, Outcome, TaskCtx};
use crate::core::undo::Record;
use crate::core::vfs::{Entry, Error, Kind, Loc, Op, Result};

/// What to extract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Everything.
    All,
    /// These entries (paths inside the archive, as listed) and what's in them. Each lands in
    /// the target under its own name, as a paste of yanked files does.
    Items(Vec<PathBuf>),
}

/// Where the whole archive goes in the target folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// As the archive has it.
    AsIs,
    /// "Extract here": an archive with one top-level folder extracts as is; anything else goes
    /// into a new folder named after the archive (`photos.tar.gz` → `photos/`).
    Smart,
}

/// The extract task.
pub struct Extract {
    archives: Arc<Archives>,
    archive: Loc,
    selection: Selection,
    dest: PathBuf,
    layout: Layout,
    limits: Option<Limits>,
}

impl Extract {
    /// Extracts `selection` of `archive` into the folder `dest`, as is.
    pub fn new(archives: Arc<Archives>, archive: Loc, selection: Selection, dest: PathBuf) -> Self {
        Extract {
            archives,
            archive,
            selection,
            dest,
            layout: Layout::AsIs,
            limits: None,
        }
    }

    /// "Extract here": the whole archive, next to it, the smart way.
    pub fn here(archives: Arc<Archives>, archive: PathBuf) -> Self {
        let dest = archive
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| "/".into());
        Self::new(archives, Loc::Local(archive), Selection::All, dest).layout(Layout::Smart)
    }

    /// "Extract to": the whole archive into `dest`, the smart way; made if it isn't there.
    pub fn to(archives: Arc<Archives>, archive: Loc, dest: PathBuf) -> Self {
        Self::new(archives, archive, Selection::All, dest).layout(Layout::Smart)
    }

    pub fn layout(mut self, layout: Layout) -> Self {
        self.layout = layout;
        self
    }

    /// Other limits than the backend's (`Limits::none()` for "extract anyway").
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = Some(limits);
        self
    }
}

impl CustomJob for Extract {
    fn title(&self) -> String {
        let name = self
            .archive
            .name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match &self.selection {
            Selection::Items(items) if items.len() == 1 => {
                let item = items[0].file_name().map(|n| n.to_string_lossy().into_owned());
                format!("extract {} from {name}", item.unwrap_or_default())
            }
            Selection::Items(items) => format!("extract {} items from {name}", items.len()),
            Selection::All => format!("extract {name}"),
        }
    }

    fn paths(&self) -> Vec<PathBuf> {
        let mut outer = &self.archive;
        while let Loc::Archive { archive, .. } = outer {
            outer = archive;
        }
        let mut v = vec![self.dest.clone()];
        v.extend(outer.as_local().map(Path::to_path_buf));
        v
    }

    fn run(&mut self, task: &TaskCtx) -> Outcome {
        let mut out = Outcome::default();
        let mut run = match Run::start(self, task) {
            Ok(r) => r,
            Err(e) => {
                out.fatal = Some(e);
                return out;
            }
        };
        let result = run.extract(self);
        use super::Problem::{Bomb, NeedsPassword, WrongPassword};
        let start_over = match result.as_ref().err().and_then(super::problem) {
            Some(Bomb) => true,
            // the right password runs it again from the start; what replaced a file stays, or
            // neither the old one nor the new one would be there
            Some(NeedsPassword | WrongPassword) => run.replaced.is_empty(),
            _ => false,
        };
        if start_over {
            run.undo_all();
        } else {
            run.finish_dirs();
        }
        out.record = run.record();
        out.failed = std::mem::take(&mut run.failed);
        out.skipped = run.skipped;
        out.fatal = result.err();
        out
    }
}

/// A folder made, its mode from the archive and its time.
type DirMode = (PathBuf, u32, Option<(i64, i64)>);

struct Run<'a> {
    task: &'a TaskCtx,
    index: Arc<Index>,
    opened: super::Opened,
    root: Beneath,
    /// The archive and where its entries show, for conflicts and messages.
    shown: PathBuf,
    /// The folder "extract here" made: everything is inside it, so undo needs only it.
    made_folder: Option<PathBuf>,
    /// The folders above it that weren't there either, the deepest first.
    made_above: Vec<PathBuf>,
    created: Vec<PathBuf>,
    replaced: Vec<PathBuf>,
    created_dirs: HashSet<PathBuf>,
    /// Folders made, with the mode and time to give them at the end.
    dir_modes: Vec<DirMode>,
    /// Files made, for hard links.
    written: HashSet<PathBuf>,
    /// Folders renamed by "keep both", and subtrees skipped.
    renamed: Vec<(PathBuf, PathBuf)>,
    skipped_trees: Vec<PathBuf>,
    sticky_file: Option<Choice>,
    sticky_dir: Option<Choice>,
    failed: Vec<Error>,
    skipped: usize,
    bytes: u64,
    entries: u64,
    max_bytes: u64,
    max_entries: u64,
}

fn refusal(path: &Path, r: Refusal) -> Error {
    Error::unsupported(
        path,
        match r {
            Refusal::Absolute => ABSOLUTE,
            Refusal::Parent => PARENT_DIR,
        },
    )
}

/// Where an entry goes, relative to the target, for this selection (`None`: not selected).
fn place(path: &Path, selection: &Selection) -> Option<PathBuf> {
    match selection {
        Selection::All => Some(path.to_path_buf()),
        Selection::Items(items) => items.iter().find_map(|item| {
            let item = browse_path(item.as_os_str());
            if item.as_os_str().is_empty() {
                return Some(path.to_path_buf());
            }
            if path.starts_with(&item) {
                let base = item.parent().unwrap_or(Path::new(""));
                path.strip_prefix(base).ok().map(Path::to_path_buf)
            } else {
                None
            }
        }),
    }
}

fn split(rel: &Path) -> (&Path, &OsStr) {
    (
        rel.parent().unwrap_or(Path::new("")),
        rel.file_name()
            .expect("a safe path that isn't empty has a last component"),
    )
}

fn ts((s, ns): (i64, i64)) -> Timespec {
    Timespec {
        tv_sec: s,
        tv_nsec: ns.clamp(0, 999_999_999) as _,
    }
}

impl<'a> Run<'a> {
    fn start(job: &Extract, task: &'a TaskCtx) -> Result<Self> {
        let ctx = &task.ctx;
        let (index, opened) = job.archives.index(&job.archive, &ctx.cancel)?;
        if index.encrypted && job.archives.password(&job.archive).is_none() {
            return Err(Error::unsupported(display(&job.archive), NEEDS_PASSWORD));
        }
        let limits = job.limits.unwrap_or_else(|| job.archives.limits());

        // totals for progress
        let (mut bytes, mut files) = (0u64, 0u64);
        let mut count = |id| {
            let n = index.node(id);
            if n.entry.kind == Kind::File && n.hardlink.is_none() {
                bytes += n.entry.size;
                files += 1;
            }
        };
        match &job.selection {
            Selection::All => {
                bytes = index.total_size;
                files = index.files;
            }
            Selection::Items(items) => {
                for item in items {
                    let p = browse_path(item.as_os_str());
                    let id = index.lookup(&p).ok_or_else(|| {
                        Error::io(
                            Op::Read,
                            display(&job.archive).join(&p),
                            std::io::Error::from_raw_os_error(libc::ENOENT),
                        )
                    })?;
                    count(id);
                    for d in index.descendants(id) {
                        count(d);
                    }
                }
            }
        }
        let p = &ctx.progress;
        p.bytes_total.store(bytes, Ordering::Relaxed);
        p.files_total.store(files, Ordering::Relaxed);

        let smart = job.selection == Selection::All && job.layout == Layout::Smart;
        let mut made_folder = None;
        let mut made_above = vec![];
        // a folder that isn't there yet is the one to extract into: no second one in it
        if smart
            && job
                .dest
                .symlink_metadata()
                .is_err_and(|e| e.kind() == ErrorKind::NotFound)
        {
            let made = |e| Error::io(Op::Mkdir, &job.dest, e);
            let missing = |p: &&Path| !p.as_os_str().is_empty() && p.symlink_metadata().is_err();
            made_above = job
                .dest
                .ancestors()
                .skip(1)
                .take_while(missing)
                .map(Path::to_path_buf)
                .collect();
            std::fs::create_dir_all(job.dest.parent().unwrap_or(&job.dest)).map_err(made)?;
            std::fs::create_dir(&job.dest).map_err(made)?;
            made_folder = Some(job.dest.clone());
        }
        let mut root = Beneath::open(&job.dest)?;
        if smart && made_folder.is_none() {
            let top: Vec<_> = index.children(super::index::ROOT).into_iter().flatten().collect();
            let one_folder = matches!(top.as_slice(), [id] if index.node(*id).entry.kind == Kind::Dir);
            if !one_folder {
                let name = job
                    .archive
                    .name()
                    .map(format::stem)
                    .unwrap_or_else(|| OsString::from("archive"));
                let name = if name.is_empty() {
                    OsString::from("archive")
                } else {
                    name
                };
                let fd = root.root();
                let folder = loop {
                    // the plain name first, numbered only when it's taken
                    let pick = if Beneath::found(&fd, &name).is_none() {
                        name.clone()
                    } else {
                        Self::both(&fd, &name, true)
                    };
                    match rfs::mkdirat(&*fd, &pick, Mode::from_raw_mode(0o777 & !umask())) {
                        Ok(()) => break pick,
                        Err(rustix::io::Errno::EXIST) => continue,
                        Err(e) => return Err(Error::errno(Op::Mkdir, root.shown(Path::new(&pick)), e)),
                    }
                };
                made_folder = Some(job.dest.join(&folder));
                root = root.sub(&folder)?;
            }
        }
        Ok(Run {
            task,
            shown: display(&job.archive),
            index,
            max_bytes: limits.max_bytes(opened.size),
            max_entries: limits.max_entries(opened.size),
            opened,
            root,
            made_folder,
            made_above,
            created: vec![],
            replaced: vec![],
            created_dirs: HashSet::new(),
            dir_modes: vec![],
            written: HashSet::new(),
            renamed: vec![],
            skipped_trees: vec![],
            sticky_file: None,
            sticky_dir: None,
            failed: vec![],
            skipped: 0,
            bytes: 0,
            entries: 0,
        })
    }

    fn extract(&mut self, job: &Extract) -> Result<()> {
        let mut r = job.archives.reader(&job.archive, &self.opened, true)?;
        let mut ordinal = 0u64;
        loop {
            self.task.ctx.checkpoint()?;
            let Some(h) = r.next().map_err(|e| lib_error(&self.shown, e))? else {
                return Ok(());
            };
            let at = ordinal;
            ordinal += 1;
            let bp = browse_path(&h.path);
            let Some(rel) = place(&bp, &job.selection) else {
                continue;
            };
            // an earlier header with the same path: the later one wins, as when browsing
            if let Some(id) = self.index.lookup(&bp)
                && let Some(last) = self.index.node(id).header
                && last != at
            {
                continue;
            }
            if let Err(why) = safe_path(&h.path) {
                self.failed.push(refusal(&raw_shown(&self.shown, &h.path), why));
                continue;
            }
            if rel.as_os_str().is_empty() {
                continue;
            }
            self.entries += 1;
            if self.entries > self.max_entries {
                return Err(Error::unsupported(&self.shown, BOMB));
            }
            let Some(rel) = self.route(rel) else {
                self.skipped += 1;
                continue;
            };
            let result = self.entry(&mut r, &h, &bp, &rel, job);
            match result {
                Ok(()) => {}
                Err(e) if is_fatal(&e) || stops(&e) => return Err(e),
                Err(e) => self.failed.push(e),
            }
        }
    }

    /// Applies "keep both" renames of folders and skips skipped ones.
    fn route(&self, rel: PathBuf) -> Option<PathBuf> {
        if self.skipped_trees.iter().any(|s| rel.starts_with(s)) {
            return None;
        }
        for (from, to) in &self.renamed {
            if let Ok(rest) = rel.strip_prefix(from) {
                return Some(to.join(rest));
            }
        }
        Some(rel)
    }

    fn note_created(&mut self, rel: &Path) {
        let parent = rel.parent().unwrap_or(Path::new(""));
        if self.made_folder.is_none() && !self.created_dirs.contains(parent) {
            self.created.push(self.root.shown(rel));
        }
    }

    fn parent(&mut self, rel: &Path) -> Result<Arc<OwnedFd>> {
        let (parent, _) = split(rel);
        let mut made = Vec::new();
        let fd = self.root.mkdirs(parent, &mut made);
        for d in made {
            self.note_created(&d);
            self.created_dirs.insert(d.clone());
            self.dir_modes.push((d, 0o755, None));
        }
        fd
    }

    fn ask(&mut self, rel: &Path, bp: &Path, h: &Header, folder: bool) -> Result<Choice> {
        let sticky = if folder { self.sticky_dir } else { self.sticky_file };
        if let Some(c) = sticky {
            return Ok(c);
        }
        let dst = self.root.shown(rel);
        let conflict = Conflict {
            src: self.shown.join(bp),
            src_entry: entry_of(bp.file_name().unwrap_or_default().to_os_string(), h),
            dst_entry: Entry::from_path(&dst)?,
            dst,
        };
        let Resolution {
            choice,
            apply_to_rest,
        } = self.task.ask(&conflict);
        if apply_to_rest {
            if folder {
                self.sticky_dir = Some(choice);
            } else {
                self.sticky_file = Some(choice);
            }
        }
        if choice == Choice::Cancel {
            return Err(Error::Cancelled);
        }
        Ok(choice)
    }

    /// A free name next to `name` in `parent` for "keep both".
    fn both(parent: &OwnedFd, name: &OsStr, folder: bool) -> OsString {
        names::keep_both(Path::new(""), name, folder, |p| {
            Beneath::found(parent, p.as_os_str()).is_some()
        })
        .into_os_string()
    }

    fn entry(&mut self, r: &mut Source, h: &Header, bp: &Path, rel: &Path, job: &Extract) -> Result<()> {
        let kind = if h.hardlink.is_some() && h.filetype == 0 {
            Kind::File
        } else {
            super::index::kind_of(h.filetype)
        };
        match kind {
            Kind::Dir => self.dir(h, bp, rel),
            Kind::File if h.hardlink.is_some() => self.hardlink(h, bp, rel, job),
            Kind::File => self.file(r, h, bp, rel),
            Kind::Symlink => self.symlink(h, bp, rel),
            _ => Err(Error::unsupported(self.shown.join(bp), SPECIAL)),
        }
    }

    fn dir(&mut self, h: &Header, bp: &Path, rel: &Path) -> Result<()> {
        let parent = self.parent(rel)?;
        let (_, name) = split(rel);
        match Beneath::found(&parent, name) {
            Some(Found::Dir) => return Ok(()),
            None => {}
            Some(Found::Other) => match self.ask(rel, bp, h, true)? {
                Choice::Skip => {
                    self.skipped_trees.push(rel.to_path_buf());
                    self.skipped += 1;
                    return Ok(());
                }
                Choice::KeepBoth => {
                    let new = Self::both(&parent, name, true);
                    let to = rel.with_file_name(&new);
                    self.renamed.push((rel.to_path_buf(), to.clone()));
                    return self.make_dir(&parent, &to, h);
                }
                // replace the file with the folder
                _ => {
                    let shown = self.root.shown(rel);
                    Beneath::remove(&parent, name, &shown)?;
                    self.replaced.push(shown);
                }
            },
        }
        self.make_dir(&parent, rel, h)
    }

    fn make_dir(&mut self, parent: &OwnedFd, rel: &Path, h: &Header) -> Result<()> {
        let (_, name) = split(rel);
        rfs::mkdirat(parent, name, Mode::from_raw_mode(0o700))
            .map_err(|e| Error::errno(Op::Mkdir, self.root.shown(rel), e))?;
        self.note_created(rel);
        self.created_dirs.insert(rel.to_path_buf());
        self.dir_modes.push((rel.to_path_buf(), h.perm, h.mtime));
        Ok(())
    }

    /// Decides what to do about an existing name for a file or link: `Some((name, replace))`
    /// to go ahead, `None` to skip.
    fn settle(
        &mut self,
        parent: &OwnedFd,
        rel: &Path,
        bp: &Path,
        h: &Header,
    ) -> Result<Option<(OsString, bool)>> {
        let (_, name) = split(rel);
        match Beneath::found(parent, name) {
            None => Ok(Some((name.to_os_string(), false))),
            Some(found) => match self.ask(rel, bp, h, false)? {
                Choice::Skip => {
                    self.skipped += 1;
                    Ok(None)
                }
                Choice::KeepBoth => Ok(Some((Self::both(parent, name, false), false))),
                _ if found == Found::Dir => Err(Error::unsupported(self.root.shown(rel), super::IN_THE_WAY)),
                _ => Ok(Some((name.to_os_string(), true))),
            },
        }
    }

    fn done(&mut self, rel: &Path, name: &OsStr, replaced: bool) {
        let rel = rel.with_file_name(name);
        if replaced {
            self.replaced.push(self.root.shown(&rel));
        } else {
            self.note_created(&rel);
        }
        self.task.ctx.progress.add_file();
    }

    fn file(&mut self, r: &mut Source, h: &Header, bp: &Path, rel: &Path) -> Result<()> {
        let parent = self.parent(rel)?;
        let Some((name, replace)) = self.settle(&parent, rel, bp, h)? else {
            return Ok(());
        };
        let shown = self.root.shown(&rel.with_file_name(&name));
        self.task.ctx.progress.set_current(&shown);
        let mut staged = Staged::new(parent, &shown)?;
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            self.task.ctx.checkpoint()?;
            let n = r.read(&mut buf).map_err(|e| lib_error(&self.shown.join(bp), e))?;
            if n == 0 {
                break;
            }
            self.bytes += n as u64;
            if self.bytes > self.max_bytes {
                return Err(Error::unsupported(&self.shown, BOMB));
            }
            staged
                .file
                .write_all(&buf[..n])
                .map_err(|e| Error::io(Op::Write, &shown, e))?;
            self.task.ctx.progress.add_bytes(n as u64);
        }
        // never setuid, setgid or sticky; the umask applies
        let mode = h.perm & 0o777 & !umask();
        rfs::fchmod(&staged.file, Mode::from_raw_mode(mode))
            .map_err(|e| Error::errno(Op::Chmod, &shown, e))?;
        if let Some(m) = h.mtime {
            let t = Timestamps {
                last_access: ts(h.atime.unwrap_or(m)),
                last_modification: ts(m),
            };
            let _ = rfs::futimens(&staged.file, &t);
        }
        staged.commit(&name, replace, &shown)?;
        self.written.insert(rel.with_file_name(&name));
        self.done(rel, &name, replace);
        Ok(())
    }

    fn symlink(&mut self, h: &Header, bp: &Path, rel: &Path) -> Result<()> {
        let target = h.symlink.clone().unwrap_or_default();
        if !link_stays_inside(rel, &target) {
            return Err(Error::unsupported(raw_shown(&self.shown, &h.path), LINK_OUTSIDE));
        }
        let parent = self.parent(rel)?;
        let Some((name, replace)) = self.settle(&parent, rel, bp, h)? else {
            return Ok(());
        };
        let shown = self.root.shown(&rel.with_file_name(&name));
        symlink(&parent, &name, &target, replace, &shown)?;
        self.done(rel, &name, replace);
        Ok(())
    }

    fn hardlink(&mut self, h: &Header, bp: &Path, rel: &Path, job: &Extract) -> Result<()> {
        let raw = h.hardlink.clone().unwrap_or_default();
        let outside = || Error::unsupported(raw_shown(&self.shown, &h.path), LINK_OUTSIDE);
        let target = safe_path(&raw)
            .ok()
            .and_then(|t| place(&t, &job.selection))
            .and_then(|t| self.route(t))
            .filter(|t| self.written.contains(t))
            .ok_or_else(outside)?;
        let (tparent, tname) = split(&target);
        let tfd = self.root.dir(tparent)?;
        let parent = self.parent(rel)?;
        let Some((name, replace)) = self.settle(&parent, rel, bp, h)? else {
            return Ok(());
        };
        let shown = self.root.shown(&rel.with_file_name(&name));
        // over an existing file by a rename, so that it stays when the link can't be made
        let made = if replace { temp_name() } else { name.clone() };
        // flags 0: never follows a symlink at the target name
        rfs::linkat(&*tfd, tname, &*parent, &made, AtFlags::empty())
            .map_err(|e| Error::errno(Op::Link, &shown, e))?;
        if replace {
            let renamed = rfs::renameat(&*parent, &made, &*parent, &name);
            // left behind by a failure, and by a rename between two names of one file
            let _ = rfs::unlinkat(&*parent, &made, AtFlags::empty());
            renamed.map_err(|e| Error::errno(Op::Rename, &shown, e))?;
        }
        self.done(rel, &name, replace);
        Ok(())
    }

    /// Gives the folders made their modes and times, deepest first (a read-only folder
    /// is filled before it becomes one). The owner always keeps rwx, so the tree can be
    /// removed again.
    fn finish_dirs(&mut self) {
        let mut dirs = std::mem::take(&mut self.dir_modes);
        dirs.sort_by_key(|(p, _, _)| std::cmp::Reverse(p.components().count()));
        for (rel, perm, mtime) in dirs {
            let Ok(fd) = self.root.dir(&rel) else { continue };
            let mode = (perm & 0o777 & !umask()) | 0o700;
            let _ = rfs::fchmod(&*fd, Mode::from_raw_mode(mode));
            if let Some(m) = mtime {
                let _ = rfs::futimens(
                    &*fd,
                    &Timestamps {
                        last_access: ts(m),
                        last_modification: ts(m),
                    },
                );
            }
        }
    }

    /// Removes everything this task made.
    fn undo_all(&mut self) {
        if let Some(folder) = self.made_folder.take() {
            if let (Some(parent), Some(name)) = (folder.parent(), folder.file_name())
                && let Ok(b) = Beneath::open(parent)
            {
                let _ = Beneath::remove(&b.root(), name, &folder);
            }
            // only while they are empty
            for above in std::mem::take(&mut self.made_above) {
                if std::fs::remove_dir(above).is_err() {
                    break;
                }
            }
        } else {
            for shown in std::mem::take(&mut self.created).into_iter().rev() {
                let Ok(rel) = shown.strip_prefix(self.root.path()).map(Path::to_path_buf) else {
                    continue;
                };
                let (parent, name) = split(&rel);
                if let Ok(fd) = self.root.dir(parent) {
                    let _ = Beneath::remove(&fd, name, &shown);
                }
            }
        }
        self.dir_modes.clear();
    }

    fn record(&mut self) -> Option<Record> {
        let created = match self.made_folder.clone() {
            Some(f) => vec![f],
            None => std::mem::take(&mut self.created),
        };
        let replaced = std::mem::take(&mut self.replaced);
        (!created.is_empty() || !replaced.is_empty()).then_some(Record::Copy { created, replaced })
    }
}

/// Errors that end the whole task: the archive can't be read on, or it's a bomb.
fn stops(e: &Error) -> bool {
    match e {
        Error::Unsupported { what, .. } => [
            BOMB,
            NEEDS_PASSWORD,
            WRONG_PASSWORD,
            super::ENCRYPTION_UNSUPPORTED,
        ]
        .contains(what),
        // libarchive's own errors are reads of the archive: past one, the stream is lost
        Error::Io { op: Op::Read, .. } => true,
        _ => false,
    }
}
