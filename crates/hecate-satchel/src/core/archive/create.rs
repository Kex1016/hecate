//! "Compress": a new archive from a selection, its format picked by the name's extension.
//! The archive is written unnamed next to where it goes and linked in when complete, so a
//! cancelled or failed task leaves nothing, and the archive never contains itself.

use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use super::beneath::{Beneath, Staged};
use super::engine::Sink;
use super::ffi::{self, NewEntry, WriteFormat};
use super::format;
use super::{NO_PASSWORD_FORMAT, NOT_ADDED, NOT_UTF8_7Z};
use crate::core::ops::{Choice, Conflict, is_temp_name, measure, names};
use crate::core::tasks::{CustomJob, Outcome, TaskCtx};
use crate::core::undo::Record;
use crate::core::vfs::{Entry, Error, IoContext, Op, Result};

/// How to compress.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompressOpts {
    /// The format's own scale (zip, 7z, gzip, xz: 0 to 9; zstd: 1 to 19), clamped; `None`
    /// for the default.
    pub level: Option<u32>,
    /// Encrypts a zip or a 7z (AES-256; a 7z's names too). Other formats refuse a password.
    pub password: Option<String>,
}

/// The compress task.
pub struct Compress {
    sources: Vec<PathBuf>,
    dest: PathBuf,
    opts: CompressOpts,
}

impl Compress {
    /// Compresses `sources` (each under its own name) into the new archive `dest`.
    pub fn new(sources: Vec<PathBuf>, dest: PathBuf, opts: CompressOpts) -> Self {
        Compress { sources, dest, opts }
    }
}

/// The writer for a format into `file`, with the level and password applied: a password
/// makes an AES-256 zip (libarchive) or 7z (`sevenz-rust2`), and no other format takes one.
pub(crate) fn writer(
    fmt: WriteFormat,
    filter: i32,
    level: Option<u32>,
    password: Option<&str>,
    file: File,
    shown: &Path,
) -> Result<Sink> {
    let mut options = format::level_options(fmt, filter, level);
    match (fmt, password) {
        (_, None) | (WriteFormat::SevenZip, Some(_)) => {}
        (WriteFormat::Zip, Some(_)) => options.push("zip:encryption=aes256".into()),
        _ => return Err(Error::unsupported(shown, NO_PASSWORD_FORMAT)),
    }
    Sink::new(fmt, filter, &options, password, level, file).map_err(|e| werr(shown, e))
}

pub(crate) fn werr(shown: &Path, e: ffi::LibError) -> Error {
    Error::io(Op::Write, shown, std::io::Error::other(e.message))
}

fn secs(m: &fs::Metadata) -> (i64, i64) {
    (m.mtime(), m.mtime_nsec())
}

/// Adds `src` (and, for a folder, everything in it) as `name` in the archive. Files that
/// can't be read go to `failed`; a write error ends it.
pub(crate) fn add_tree(
    w: &mut Sink,
    task: &TaskCtx,
    src: &Path,
    name: &Path,
    utf8_only: bool,
    failed: &mut Vec<Error>,
    shown: &Path,
) -> Result<()> {
    task.ctx.checkpoint()?;
    if utf8_only && name.to_str().is_none() {
        failed.push(Error::unsupported(src, NOT_UTF8_7Z));
        return Ok(());
    }
    let meta = match fs::symlink_metadata(src) {
        Ok(m) => m,
        Err(e) => {
            failed.push(Error::io(Op::Stat, src, e));
            return Ok(());
        }
    };
    let ft = meta.file_type();
    let base = NewEntry {
        path: name.as_os_str(),
        filetype: ffi::AE_IFREG,
        perm: meta.mode() & 0o7777,
        size: 0,
        uid: meta.uid(),
        gid: meta.gid(),
        mtime: secs(&meta),
        symlink: None,
        hardlink: None,
    };
    if ft.is_dir() {
        w.header(&NewEntry {
            filetype: ffi::AE_IFDIR,
            ..base
        })
        .map_err(|e| werr(shown, e))?;
        let mut kids: Vec<_> = match fs::read_dir(src) {
            Ok(rd) => rd.filter_map(|e| e.ok().map(|e| e.file_name())).collect(),
            Err(e) => {
                failed.push(Error::io(Op::List, src, e));
                return Ok(());
            }
        };
        kids.sort();
        for k in kids {
            if is_temp_name(&k) {
                continue;
            }
            add_tree(w, task, &src.join(&k), &name.join(&k), utf8_only, failed, shown)?;
        }
    } else if ft.is_symlink() {
        let target = match fs::read_link(src) {
            Ok(t) => t,
            Err(e) => {
                failed.push(Error::io(Op::Read, src, e));
                return Ok(());
            }
        };
        w.header(&NewEntry {
            filetype: ffi::AE_IFLNK,
            symlink: Some(target.as_os_str()),
            ..base
        })
        .map_err(|e| werr(shown, e))?;
        task.ctx.progress.add_file();
    } else if ft.is_file() {
        // O_NOFOLLOW: a file swapped for a link since the walk is not read through
        let mut f = match fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(src)
        {
            Ok(f) => f,
            Err(e) => {
                failed.push(Error::io(Op::Open, src, e));
                return Ok(());
            }
        };
        let m = f.metadata().ctx(Op::Stat, src)?;
        if !m.is_file() {
            return Ok(());
        }
        let size = m.len();
        w.header(&NewEntry {
            size,
            perm: m.mode() & 0o7777,
            mtime: secs(&m),
            ..base
        })
        .map_err(|e| werr(shown, e))?;
        task.ctx.progress.set_current(src);
        let mut left = size;
        let mut buf = vec![0u8; 256 * 1024];
        // why the file ended early: the header promised `size` bytes, so zeros take the rest
        let mut short = None;
        while left > 0 {
            task.ctx.checkpoint()?;
            let want = buf.len().min(left as usize);
            let n = if short.is_some() {
                0
            } else {
                match f.read(&mut buf[..want]) {
                    Ok(0) => {
                        short = Some(Error::Other(format!(
                            "{} got shorter while it was added: what is missing is zeros",
                            src.display()
                        )));
                        0
                    }
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        short = Some(Error::Other(format!(
                            "{} can't be read to its end: what is missing is zeros ({e})",
                            src.display()
                        )));
                        0
                    }
                }
            };
            let n = if n == 0 {
                buf[..want].fill(0);
                want
            } else {
                n
            };
            w.data(&buf[..n]).map_err(|e| werr(shown, e))?;
            left -= n as u64;
            task.ctx.progress.add_bytes(n as u64);
        }
        failed.extend(short);
        task.ctx.progress.add_file();
    } else {
        failed.push(Error::unsupported(src, NOT_ADDED));
    }
    w.finish_entry().map_err(|e| werr(shown, e))
}

impl CustomJob for Compress {
    fn title(&self) -> String {
        let name = self.dest.file_name().map(names::shown).unwrap_or_default();
        format!("compress into {name}")
    }

    fn paths(&self) -> Vec<PathBuf> {
        let mut v = self.sources.clone();
        v.push(self.dest.clone());
        v
    }

    fn run(&mut self, task: &TaskCtx) -> Outcome {
        let mut out = Outcome::default();
        match self.compress(task, &mut out) {
            Ok(record) => out.record = record,
            Err(e) => out.fatal = Some(e),
        }
        out
    }
}

impl Compress {
    fn compress(&self, task: &TaskCtx, out: &mut Outcome) -> Result<Option<Record>> {
        let dest = &self.dest;
        let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) else {
            return Err(Error::unsupported(dest, "an archive needs a name"));
        };
        let Some((fmt, filter)) = format::from_name(name).and_then(|f| f.write) else {
            return Err(Error::unsupported(
                dest,
                "name it .zip, .tar.gz, .tar.xz, .tar.zst, .tar.bz2, .tar.lz4, .tar or .7z",
            ));
        };
        let all = measure(&task.ctx, &self.sources)?;
        task.ctx.progress.bytes_total.store(all.bytes, Ordering::Relaxed);
        task.ctx.progress.files_total.store(all.files, Ordering::Relaxed);

        let root = Beneath::open(parent)?;
        let fd = root.root();
        // the name first, before minutes of compressing
        let mut final_name = name.to_os_string();
        let mut replace = false;
        if Beneath::found(&fd, name).is_some() {
            let conflict = Conflict {
                src: self.sources.first().cloned().unwrap_or_default(),
                dst: dest.clone(),
                src_entry: Entry::from_path(
                    self.sources
                        .first()
                        .map(PathBuf::as_path)
                        .unwrap_or(Path::new("/")),
                )?,
                dst_entry: Entry::from_path(dest)?,
            };
            match task.ask(&conflict).choice {
                Choice::Skip => {
                    out.skipped += 1;
                    return Ok(None);
                }
                Choice::Cancel => return Err(Error::Cancelled),
                Choice::KeepBoth => {
                    final_name = names::keep_both(Path::new(""), name, false, |p| {
                        Beneath::found(&fd, p.as_os_str()).is_some()
                    })
                    .into_os_string()
                }
                Choice::Overwrite | Choice::Merge => replace = true,
            }
        }
        let shown = parent.join(&final_name);
        let staged = Staged::new(fd.clone(), &shown)?;
        let file = staged.file.try_clone().ctx(Op::Create, &shown)?;
        let mut w = writer(
            fmt,
            filter,
            self.opts.level,
            self.opts.password.as_deref(),
            file,
            &shown,
        )?;
        let utf8_only = fmt == WriteFormat::SevenZip;
        for src in &self.sources {
            let Some(n) = src.file_name() else { continue };
            add_tree(
                &mut w,
                task,
                src,
                Path::new(n),
                utf8_only,
                &mut out.failed,
                &shown,
            )?;
        }
        let f: File = w.close().map_err(|e| werr(&shown, e))?;
        f.sync_all().ctx(Op::Sync, &shown)?;
        let mode = 0o666 & !super::beneath::umask();
        rustix::fs::fchmod(&staged.file, rustix::fs::Mode::from_raw_mode(mode)).ok();
        staged.commit(&final_name, replace, &shown)?;
        Ok(Some(if replace {
            Record::Copy {
                created: vec![],
                replaced: vec![shown],
            }
        } else {
            Record::Create { path: shown }
        }))
    }
}
