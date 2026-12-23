//! Changing an archive in place: paste into an open archive, or delete inside it. The archive
//! is rewritten next to itself, unnamed, and swapped in with one rename once complete, so the
//! old archive stays whole until the new one is. zip, 7z, cpio and tar (plain or compressed)
//! can be changed; rar, iso, deb and rpm stay read only, and so does an archive inside an
//! archive. A change is not undoable (the old archive is gone, as with an overwrite).

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rustix::fs::{self as rfs, Mode, OFlags};

use super::beneath::{Beneath, Staged};
use super::create::{add_tree, werr, writer};
use super::path::browse_path;
use super::{
    Archives, BOMB, CHANGED_MEANWHILE, Key, Limits, NEEDS_PASSWORD, NESTED, READ_ONLY_FORMAT, display,
    format, lib_error,
};
use crate::core::ops::{Choice, Conflict, measure, names};
use crate::core::tasks::{CustomJob, Outcome, TaskCtx};
use crate::core::vfs::{Cancel, Entry, Error, IoContext, Loc, Op, Result};

/// What to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Paste: `sources` (local files and folders) go into the folder `into` inside the archive.
    Add { sources: Vec<PathBuf>, into: PathBuf },
    /// Delete these entries (and what's in them) for good.
    Delete { paths: Vec<PathBuf> },
}

/// The change task.
pub struct Change {
    archives: Arc<Archives>,
    archive: Loc,
    edit: Edit,
    limits: Option<Limits>,
    level: Option<u32>,
}

impl Change {
    pub fn new(archives: Arc<Archives>, archive: Loc, edit: Edit) -> Self {
        Change {
            archives,
            archive,
            edit,
            limits: None,
            level: None,
        }
    }

    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = Some(limits);
        self
    }

    /// The compression level for what is written (as in [`super::CompressOpts`]).
    pub fn level(mut self, level: Option<u32>) -> Self {
        self.level = level;
        self
    }
}

impl CustomJob for Change {
    fn title(&self) -> String {
        let name = self
            .archive
            .name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match &self.edit {
            Edit::Add { sources, .. } => format!("add {} items to {name}", sources.len()),
            Edit::Delete { paths } => format!("delete {} items from {name}", paths.len()),
        }
    }

    fn paths(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self
            .archive
            .as_local()
            .map(Path::to_path_buf)
            .into_iter()
            .collect();
        if let Edit::Add { sources, .. } = &self.edit {
            v.extend(sources.iter().cloned());
        }
        v
    }

    fn run(&mut self, task: &TaskCtx) -> Outcome {
        let mut out = Outcome::default();
        if let Err(e) = self.change(task, &mut out) {
            out.fatal = Some(e);
        }
        out
    }
}

/// One thing to add: a local path and where it goes in the archive.
struct Addition {
    src: PathBuf,
    at: PathBuf,
}

impl Change {
    fn change(&self, task: &TaskCtx, out: &mut Outcome) -> Result<()> {
        let path = match &self.archive {
            Loc::Local(p) => p.clone(),
            other => return Err(Error::unsupported(display(other), NESTED)),
        };
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(Error::unsupported(&path, READ_ONLY_FORMAT));
        };
        let cancel: &Cancel = &task.ctx.cancel;
        let (ix, opened) = self.archives.index(&self.archive, cancel)?;
        let (fmt, filter) = format::writable_like(ix.family, &ix.filters)
            .ok_or_else(|| Error::unsupported(&path, READ_ONLY_FORMAT))?;
        let password = self.archives.password(&self.archive);
        if ix.encrypted && password.is_none() {
            return Err(Error::unsupported(&path, NEEDS_PASSWORD));
        }
        let limits = self.limits.unwrap_or_else(|| self.archives.limits());
        let missing = |p: &Path| {
            Error::io(
                Op::Read,
                path.join(p),
                std::io::Error::from_raw_os_error(libc::ENOENT),
            )
        };

        // what goes, what comes
        let mut drop_trees: Vec<PathBuf> = Vec::new();
        let mut drop_exact: HashSet<PathBuf> = HashSet::new();
        let mut adds: Vec<Addition> = Vec::new();
        match &self.edit {
            Edit::Delete { paths } => {
                for p in paths {
                    let p = browse_path(p.as_os_str());
                    if p.as_os_str().is_empty() {
                        return Err(Error::unsupported(
                            &path,
                            "delete the archive itself from outside it",
                        ));
                    }
                    ix.lookup(&p).ok_or_else(|| missing(&p))?;
                    drop_trees.push(p);
                }
            }
            Edit::Add { sources, into } => {
                let into = browse_path(into.as_os_str());
                let id = ix.lookup(&into).ok_or_else(|| missing(&into))?;
                if ix.children(id).is_none() {
                    return Err(Error::io(
                        Op::Write,
                        path.join(&into),
                        std::io::Error::from_raw_os_error(libc::ENOTDIR),
                    ));
                }
                let mut sticky: Option<Choice> = None;
                for src in sources {
                    let Some(n) = src.file_name() else { continue };
                    let mut at = into.join(n);
                    if let Some(old) = ix.lookup(&at) {
                        let src_entry = Entry::from_path(src)?;
                        let folders = src_entry.is_dir() && ix.children(old).is_some();
                        let choice = match sticky {
                            Some(c) => c,
                            None => {
                                let conflict = Conflict {
                                    src: src.clone(),
                                    dst: display(&self.archive).join(&at),
                                    src_entry: src_entry.clone(),
                                    dst_entry: ix.node(old).entry.clone(),
                                };
                                let r = task.ask(&conflict);
                                if r.apply_to_rest {
                                    sticky = Some(r.choice);
                                }
                                r.choice
                            }
                        };
                        match choice {
                            Choice::Cancel => return Err(Error::Cancelled),
                            Choice::Skip => {
                                out.skipped += 1;
                                continue;
                            }
                            Choice::KeepBoth => {
                                at = into.join(names::keep_both(Path::new(""), n, src_entry.is_dir(), |p| {
                                    ix.lookup(&into.join(p)).is_some()
                                }));
                            }
                            // two folders: the new files replace the old ones with their names
                            Choice::Merge | Choice::Overwrite if folders => {
                                collect(src, &at, &mut drop_exact);
                            }
                            Choice::Merge | Choice::Overwrite => drop_trees.push(at.clone()),
                        }
                    }
                    adds.push(Addition { src: src.clone(), at });
                }
            }
        }
        let dropped = |p: &Path| drop_exact.contains(p) || drop_trees.iter().any(|t| p.starts_with(t));

        let srcs: Vec<PathBuf> = adds.iter().map(|a| a.src.clone()).collect();
        let added = measure(&task.ctx, &srcs)?;
        let p = &task.ctx.progress;
        p.bytes_total
            .store(added.bytes + ix.total_size, Ordering::Relaxed);
        p.files_total.store(added.files + ix.files, Ordering::Relaxed);

        let root = Beneath::open(parent)?;
        let fd = root.root();
        let staged = Staged::new(fd.clone(), &path)?;
        // an archive with a password keeps it (a zip that had ZipCrypto gets AES-256)
        let keep_pw = if ix.encrypted { password.as_deref() } else { None };
        let file = staged.file.try_clone().ctx(Op::Create, &path)?;
        let mut w = writer(fmt, filter, self.level, keep_pw, file, &path)?;

        // the entries that stay, copied as they are
        let mut r = self.archives.reader(&self.archive, &opened, true)?;
        let max = limits.max_bytes(opened.size);
        let mut read = 0u64;
        let mut buf = vec![0u8; 256 * 1024];
        while let Some(h) = r.next().map_err(|e| lib_error(&path, e))? {
            task.ctx.checkpoint()?;
            let bp = browse_path(&h.path);
            if bp.as_os_str().is_empty() || dropped(&bp) {
                continue;
            }
            // a hard link to a file that is going away would be left pointing at nothing
            if let Some(t) = &h.hardlink
                && dropped(&browse_path(t))
            {
                continue;
            }
            r.copy_header_to(&h, &mut w).map_err(|e| werr(&path, e))?;
            loop {
                let n = r.read(&mut buf).map_err(|e| lib_error(&path, e))?;
                if n == 0 {
                    break;
                }
                read += n as u64;
                if read > max {
                    return Err(Error::unsupported(&path, BOMB));
                }
                w.data(&buf[..n]).map_err(|e| werr(&path, e))?;
                p.add_bytes(n as u64);
            }
            w.finish_entry().map_err(|e| werr(&path, e))?;
            p.add_file();
        }
        let utf8_only = fmt == super::ffi::WriteFormat::SevenZip;
        for a in &adds {
            add_tree(&mut w, task, &a.src, &a.at, utf8_only, &mut out.failed, &path)?;
        }
        let f: File = w.close().map_err(|e| werr(&path, e))?;
        f.sync_all().ctx(Op::Sync, &path)?;
        let mode = opened.root.mode & 0o7777 & !0o7000;
        rfs::fchmod(&staged.file, Mode::from_raw_mode(mode)).ok();

        // only if it's still the archive we read
        let now = rfs::openat(
            &*fd,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| Error::errno(Op::Open, &path, e))
        .and_then(|fd| Key::of(&File::from(fd)).ctx(Op::Stat, &path))?;
        if now != opened.key {
            return Err(Error::unsupported(&path, CHANGED_MEANWHILE));
        }
        staged.commit(&OsString::from(name), true, &path)?;
        self.archives.forget(&self.archive);
        Ok(())
    }
}

/// Every path a source will have in the archive (merging folders replaces these only).
fn collect(src: &Path, at: &Path, out: &mut HashSet<PathBuf>) {
    out.insert(at.to_path_buf());
    if let Ok(m) = fs::symlink_metadata(src)
        && m.is_dir()
        && let Ok(rd) = fs::read_dir(src)
    {
        for e in rd.flatten() {
            collect(&e.path(), &at.join(e.file_name()), out);
        }
    }
}
