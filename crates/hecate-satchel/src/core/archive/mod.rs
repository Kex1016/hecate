//! The archive explorer (F1c): archives as folders, through libarchive (no Ark, no `7z`
//! process).
//!
//! - [`Archives`] is the [`Backend`] for [`Loc::Archive`]: install it with
//!   [`Vfs::set_archive`](crate::core::vfs::Vfs::set_archive) and keep a clone for the jobs.
//!   Listing streams: the first pass over an archive hands rows over as their headers come and
//!   keeps an index, so walking around inside afterwards doesn't read the archive again. A file
//!   inside reads without extracting anything else; an archive inside an archive is copied to
//!   an unnamed temporary file once and opened from there, so they nest.
//! - [`Extract`], [`Compress`] and [`Change`] are [`CustomJob`](crate::core::tasks::CustomJob)s:
//!   submit them as `Job::Custom(Box::new(..))`.
//! - Passwords: a listing or read that needs one fails with an error that [`problem`] names
//!   [`Problem::NeedsPassword`] (or `WrongPassword`); ask in the prompt line, hand it to
//!   [`Archives::set_password`] and list again.
//!
//! Safety (the entries are untrusted input that writes to disk): see [`extract`]. Entries with
//! absolute paths, `..`, or links that point outside the target are refused; devices, pipes,
//! sockets and setuid/setgid/sticky bits are never extracted; every file is created through
//! descriptors opened beneath the target without following a symlink, so nothing an archive
//! (or anyone racing it) puts in place steers a write elsewhere; and [`Limits`] stops an
//! archive bomb.

mod beneath;
mod change;
mod create;
mod engine;
mod extract;
mod ffi;
mod format;
mod index;
mod path;
mod sevenz;
mod sevenz_check;
mod spool;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub use change::{Change, Edit};
pub use create::{Compress, CompressOpts};
pub use extract::{Extract, Layout, Selection};
pub use format::{MIME_TYPES, NameFormat, from_name, is_archive_mime, is_archive_name, stem};

use self::engine::Source;
use self::ffi::LibError;
use self::index::{Index, NodeId};
use self::path::browse_path;
use crate::core::vfs::{
    Backend, Cancel, Caps, Entry, Error, IoContext, Kind, Loc, LocalBackend, Op, Result, WatchMode,
    open_regular,
};

/// Rows per batch while listing.
const BATCH: usize = 512;
/// Archives whose index is kept.
const KEEP_INDICES: usize = 8;

/// Sizes past which extracting (or opening a nested archive, or rewriting one) stops: an
/// archive bomb unpacks to far more than its own size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Stop when the output passes this many times the archive's size...
    pub max_ratio: u64,
    /// ...but never below this many bytes.
    pub ratio_floor: u64,
    /// Stop past this many entries...
    pub entries_floor: u64,
    /// ...or one entry per this many bytes of archive, whichever allows more...
    pub bytes_per_entry: u64,
    /// ...but never more than this many (the index of each costs memory).
    pub entries_ceiling: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_ratio: 1000,
            ratio_floor: 2 << 30,
            entries_floor: 200_000,
            bytes_per_entry: 16,
            entries_ceiling: 5_000_000,
        }
    }
}

impl Limits {
    /// No limits ("extract anyway" after the user saw the warning).
    pub fn none() -> Self {
        Limits {
            max_ratio: u64::MAX,
            ratio_floor: u64::MAX,
            entries_floor: u64::MAX,
            bytes_per_entry: 1,
            entries_ceiling: u64::MAX,
        }
    }

    pub fn max_bytes(&self, archive_size: u64) -> u64 {
        archive_size.saturating_mul(self.max_ratio).max(self.ratio_floor)
    }

    pub fn max_entries(&self, archive_size: u64) -> u64 {
        (archive_size / self.bytes_per_entry.max(1))
            .min(self.entries_ceiling)
            .max(self.entries_floor)
    }
}

/// What the archive explorer refused or needs, for the UI to word (from [`problem`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Ask for the password and [`Archives::set_password`].
    NeedsPassword,
    WrongPassword,
    /// An encryption we can't read (encrypted rar), or a password for a format without
    /// encryption.
    EncryptionUnsupported,
    /// A name the format can't store (7z keeps UTF-8 names only).
    NameNotStorable,
    /// An entry with an absolute path.
    Absolute,
    /// An entry with `..` in its path.
    ParentDir,
    /// A symlink (or hard link) pointing outside the target.
    LinkOutside,
    /// A device, pipe or socket.
    Special,
    /// A symlink or file sits where a folder of the archive must go: never followed.
    InTheWay,
    /// More output than [`Limits`] allows: an archive bomb, or a huge archive.
    Bomb,
    /// An entry with more folders in its path than any real one has.
    TooDeep,
    /// rar, iso, deb, rpm: read only.
    ReadOnlyFormat,
    /// An archive inside an archive: read only.
    Nested,
    /// The archive changed on disk while it was being rewritten.
    ChangedMeanwhile,
}

const NEEDS_PASSWORD: &str = "a password is needed";
const WRONG_PASSWORD: &str = "the password is wrong";
const ENCRYPTION_UNSUPPORTED: &str = "this archive's encryption isn't supported";
const ABSOLUTE: &str = "not extracted: the archive gives it an absolute path";
const PARENT_DIR: &str = "not extracted: its path in the archive leaves the folder (..)";
const LINK_OUTSIDE: &str = "not extracted: a link pointing outside the folder";
const SPECIAL: &str = "not extracted: devices, pipes and sockets never are";
const NO_PASSWORD_FORMAT: &str = "only zip and 7z archives take a password";
const NOT_UTF8_7Z: &str = "not added: 7z stores UTF-8 names only";
const NOT_ADDED: &str = "not added: devices, pipes and sockets don't go in archives";
const IN_THE_WAY: &str = "not extracted: a link or file is in the way";
const BOMB: &str = "stopped: it unpacks to far more than its own size (an archive bomb?)";
const TOO_DEEP: &str = "not opened: it has a path of more than two thousand folders";
const READ_ONLY_FORMAT: &str = "this kind of archive can't be changed";
const NESTED: &str = "an archive inside an archive can't be changed";
const CHANGED_MEANWHILE: &str = "the archive changed while it was being rewritten";

/// What an error from the archive explorer is about, when it is one of its own.
pub fn problem(e: &Error) -> Option<Problem> {
    let Error::Unsupported { what, .. } = e else {
        return None;
    };
    Some(match *what {
        NEEDS_PASSWORD => Problem::NeedsPassword,
        WRONG_PASSWORD => Problem::WrongPassword,
        ENCRYPTION_UNSUPPORTED | NO_PASSWORD_FORMAT => Problem::EncryptionUnsupported,
        ABSOLUTE => Problem::Absolute,
        PARENT_DIR => Problem::ParentDir,
        LINK_OUTSIDE => Problem::LinkOutside,
        SPECIAL | NOT_ADDED => Problem::Special,
        NOT_UTF8_7Z => Problem::NameNotStorable,
        IN_THE_WAY => Problem::InTheWay,
        BOMB => Problem::Bomb,
        TOO_DEEP => Problem::TooDeep,
        READ_ONLY_FORMAT => Problem::ReadOnlyFormat,
        NESTED => Problem::Nested,
        CHANGED_MEANWHILE => Problem::ChangedMeanwhile,
        _ => return None,
    })
}

/// The same for an error from reading a file inside an archive (through [`Backend::read`]'s
/// `Read`): the engine's error travels inside the `io::Error`.
pub fn io_problem(e: &io::Error) -> Option<Problem> {
    e.get_ref()
        .and_then(|inner| inner.downcast_ref::<Error>())
        .and_then(problem)
}

/// libarchive's error, as the engine's.
pub(crate) fn lib_error(path: &Path, e: LibError) -> Error {
    if e.code == ffi::ARCHIVE_WARN {
        // this entry only: not a failed read, which ends the whole task
        return Error::Other(format!("{} is damaged: {}", path.display(), e.message));
    }
    let m = e.message.as_str();
    let what = if m.contains("Passphrase required") || m.contains("needs passphrase") {
        NEEDS_PASSWORD
    } else if m.contains("Incorrect passphrase") || m.contains("incorrect passphrases") {
        WRONG_PASSWORD
    } else if m.contains("encrypted, but currently not supported")
        || m.contains("encryption support unavailable")
        || m.contains("Reading encrypted data is not currently supported")
        || m.contains("Encryption is not supported")
    {
        ENCRYPTION_UNSUPPORTED
    } else {
        return Error::io(Op::Read, path, io::Error::other(e.message));
    };
    Error::unsupported(path, what)
}

/// An entry's name exactly as the archive has it, after the archive's path (`a.tar/../x`),
/// for refusals: the browse path would hide what was wrong with it.
pub(crate) fn raw_shown(archive: &Path, raw: &std::ffi::OsStr) -> PathBuf {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let mut v = archive.as_os_str().as_bytes().to_vec();
    v.push(b'/');
    v.extend_from_slice(raw.as_bytes());
    PathBuf::from(std::ffi::OsString::from_vec(v))
}

/// Where a location is, as one path for messages (`~/a.zip/inner.tar/x`).
pub fn display(loc: &Loc) -> PathBuf {
    match loc {
        Loc::Local(p) => p.clone(),
        Loc::Trash(p) => Path::new("trash:").join(p),
        Loc::Archive { archive, inner } => display(archive).join(inner.strip_prefix("/").unwrap_or(inner)),
    }
}

/// Who an archive file is, so a changed one isn't read from an old index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl Key {
    pub(crate) fn of(f: &File) -> io::Result<Self> {
        let m = f.metadata()?;
        Ok(Key {
            dev: m.dev(),
            ino: m.ino(),
            size: m.size(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
        })
    }
}

/// An archive file, open.
pub(crate) struct Opened {
    pub file: File,
    pub key: Key,
    pub size: u64,
    /// For messages.
    pub path: PathBuf,
    /// The row the archive itself shows as (its root, as a folder).
    pub root: Entry,
}

#[derive(Default)]
struct State {
    /// Most recently used last.
    indices: Vec<(Key, Arc<Index>)>,
    passwords: HashMap<Loc, String>,
    /// Whether an archive is an encrypted 7z (read with `sevenz-rust2`).
    engines: HashMap<Key, bool>,
}

/// The archive backend and what it keeps between calls.
pub struct Archives {
    state: Mutex<State>,
    spools: spool::Spools,
    limits: Mutex<Limits>,
}

impl Default for Archives {
    fn default() -> Self {
        Archives {
            state: Mutex::default(),
            spools: spool::Spools::new(spool::default_dir()),
            limits: Mutex::new(Limits::default()),
        }
    }
}

impl Archives {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Spools nested archives into `dir` instead of `$XDG_CACHE_HOME/hecate-satchel`.
    pub fn with_spool_dir(dir: PathBuf) -> Arc<Self> {
        Arc::new(Archives {
            spools: spool::Spools::new(dir),
            ..Self::default()
        })
    }

    pub fn set_limits(&self, limits: Limits) {
        *self.limits.lock().unwrap() = limits;
    }

    pub fn limits(&self) -> Limits {
        *self.limits.lock().unwrap()
    }

    /// The password for `archive` (the archive itself: `Loc::Local(path)` for a top-level
    /// one). It is kept in memory for the session only; a new one replaces it and drops what
    /// was read with the old.
    pub fn set_password(&self, archive: &Loc, password: String) {
        let mut st = self.state.lock().unwrap();
        st.passwords.insert(archive.clone(), password);
        // an index read without the password may be missing an encrypted header's entries
        st.indices.clear();
        drop(st);
        self.spools.forget_under(archive);
    }

    pub fn forget_password(&self, archive: &Loc) {
        self.state.lock().unwrap().passwords.remove(archive);
    }

    pub(crate) fn password(&self, archive: &Loc) -> Option<String> {
        self.state.lock().unwrap().passwords.get(archive).cloned()
    }

    fn passwords(&self, archive: &Loc) -> Vec<String> {
        self.password(archive).into_iter().collect()
    }

    /// Drops what is kept for an archive (after it was changed).
    pub fn forget(&self, archive: &Loc) {
        self.spools.forget_under(archive);
    }

    /// Opens the archive file at `archive`: a local file, or a nested archive spooled out of
    /// its parent.
    pub(crate) fn open(&self, archive: &Loc, cancel: &Cancel) -> Result<Opened> {
        match archive {
            Loc::Local(p) => {
                let file = open_regular(p).ctx(Op::Open, p)?;
                let meta = file.metadata().ctx(Op::Stat, p)?;
                let key = Key::of(&file).ctx(Op::Stat, p)?;
                let name = p.file_name().map(|n| n.to_os_string()).unwrap_or_default();
                let root = Entry::from_meta(name, &meta, None);
                Ok(Opened {
                    file,
                    key,
                    size: meta.len(),
                    path: p.clone(),
                    root,
                })
            }
            Loc::Archive { .. } => self.spools.open(self, archive, cancel),
            Loc::Trash(_) => Err(Error::unsupported(
                display(archive),
                "open it from the trash first",
            )),
        }
    }

    /// Opens the archive for reading: libarchive, or `sevenz-rust2` for an encrypted 7z.
    /// `data`: entries will be read, not just listed.
    pub(crate) fn reader(&self, archive: &Loc, opened: &Opened, data: bool) -> Result<Source> {
        let mut file = opened.file.try_clone().ctx(Op::Open, &opened.path)?;
        // a clone shares the offset, and libarchive starts where the descriptor is
        io::Seek::seek(&mut file, io::SeekFrom::Start(0)).ctx(Op::Read, &opened.path)?;
        if self.encrypted_7z(opened, &mut file) {
            let pw = self.password(archive);
            return sevenz::SzReader::open(file, pw.as_deref(), data)
                .map(Source::Sz)
                .map_err(|e| lib_error(&opened.path, e));
        }
        ffi::Reader::open(file, &self.passwords(archive))
            .map(Source::Lib)
            .map_err(|e| lib_error(&opened.path, e))
    }

    fn encrypted_7z(&self, opened: &Opened, file: &mut File) -> bool {
        if let Some(&known) = self.state.lock().unwrap().engines.get(&opened.key) {
            return known;
        }
        let sz = sevenz::is_encrypted_7z(file);
        let mut st = self.state.lock().unwrap();
        if st.engines.len() > 64 {
            st.engines.clear();
        }
        st.engines.insert(opened.key, sz);
        sz
    }

    fn cached(&self, key: &Key) -> Option<Arc<Index>> {
        let mut st = self.state.lock().unwrap();
        let i = st.indices.iter().position(|(k, _)| k == key)?;
        let hit = st.indices.remove(i);
        let ix = hit.1.clone();
        st.indices.push(hit);
        Some(ix)
    }

    fn keep(&self, key: Key, ix: Arc<Index>) {
        let mut st = self.state.lock().unwrap();
        st.indices.retain(|(k, _)| *k != key);
        st.indices.push((key, ix));
        if st.indices.len() > KEEP_INDICES {
            st.indices.remove(0);
        }
    }

    /// The whole index of an archive (read once, then kept).
    pub(crate) fn index(&self, archive: &Loc, cancel: &Cancel) -> Result<(Arc<Index>, Opened)> {
        let opened = self.open(archive, cancel)?;
        if let Some(ix) = self.cached(&opened.key) {
            return Ok((ix, opened));
        }
        let ix = self.scan(archive, &opened, cancel, &mut |_, _, _| true)?;
        Ok((ix, opened))
    }

    /// Reads every header once, building the index; `seen` gets each new node as it's made,
    /// after the folder it is in, and may stop the scan (then nothing is kept).
    fn scan(
        &self,
        archive: &Loc,
        opened: &Opened,
        cancel: &Cancel,
        seen: &mut dyn FnMut(&Index, NodeId, NodeId) -> bool,
    ) -> Result<Arc<Index>> {
        let mut r = self.reader(archive, opened, false)?;
        let mut ix = Index::new(opened.root.clone());
        let max_entries = self.limits().max_entries(opened.size);
        let mut ordinal = 0u64;
        loop {
            cancel.check()?;
            let Some(h) = r.next().map_err(|e| lib_error(&opened.path, e))? else {
                break;
            };
            if ordinal >= max_entries {
                return Err(Error::unsupported(&opened.path, BOMB));
            }
            let created = ix
                .insert(&h, ordinal)
                .map_err(|_| Error::unsupported(&opened.path, TOO_DEEP))?;
            ordinal += 1;
            if ix.implied > max_entries {
                return Err(Error::unsupported(&opened.path, BOMB));
            }
            for (parent, id) in created {
                if !seen(&ix, parent, id) {
                    return Err(Error::Cancelled);
                }
            }
        }
        ix.family = r.format();
        ix.filters = r.filters();
        ix.encrypted |= r.has_encrypted() > 0;
        ix.finish();
        let ix = Arc::new(ix);
        self.keep(opened.key, ix.clone());
        Ok(ix)
    }

    /// Reads one entry's data from the start: `reader` is positioned on the header at
    /// `ordinal` (counting from 0) when this returns.
    pub(crate) fn seek_to(&self, r: &mut Source, ordinal: u64, path: &Path) -> Result<ffi::Header> {
        let mut i = 0u64;
        loop {
            let Some(h) = r.next().map_err(|e| lib_error(path, e))? else {
                return Err(Error::io(
                    Op::Read,
                    path,
                    io::Error::from_raw_os_error(libc::ENOENT),
                ));
            };
            if i == ordinal {
                return Ok(h);
            }
            i += 1;
        }
    }

    /// Opens the file at `inner` of `archive` for reading, following a hard link to the
    /// entry with its data. Returns the reader positioned on it, the entry and the archive.
    pub(crate) fn open_entry(
        &self,
        archive: &Loc,
        inner: &Path,
        cancel: &Cancel,
    ) -> Result<(Source, Entry, Opened)> {
        let (ix, opened) = self.index(archive, cancel)?;
        let shown = display(archive).join(inner);
        let id = ix
            .lookup(inner)
            .ok_or_else(|| Error::io(Op::Open, &shown, io::Error::from_raw_os_error(libc::ENOENT)))?;
        let mut node = ix.node(id);
        let entry = node.entry.clone();
        if let Some(t) = node.hardlink.as_ref().and_then(|t| ix.lookup(t)) {
            node = ix.node(t);
        }
        match node.entry.kind {
            Kind::File => {}
            Kind::Dir => {
                return Err(Error::io(
                    Op::Open,
                    &shown,
                    io::Error::from_raw_os_error(libc::EISDIR),
                ));
            }
            _ => {
                return Err(Error::unsupported(
                    &shown,
                    "only files can be read from an archive",
                ));
            }
        }
        let ordinal = node.header.expect("a file has a header");
        let mut r = self.reader(archive, &opened, true)?;
        self.seek_to(&mut r, ordinal, &opened.path)?;
        Ok((r, entry, opened))
    }
}

/// A file inside an archive, read in place.
pub struct EntryReader {
    reader: Source,
    path: PathBuf,
    left: u64,
}

impl Read for EntryReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(io::Error::other(Error::unsupported(&self.path, BOMB)));
        }
        let want = buf.len().min(self.left.min(usize::MAX as u64) as usize);
        let n = self
            .reader
            .read(&mut buf[..want])
            .map_err(|e| io::Error::other(lib_error(&self.path, e)))?;
        self.left -= n as u64;
        Ok(n)
    }
}

impl Backend for Archives {
    fn caps(&self, dir: &Loc) -> Caps {
        // the outermost local file decides whether it's on a remote mount
        let mut outer = dir;
        let mut nested = 0;
        while let Loc::Archive { archive, .. } = outer {
            outer = archive;
            nested += 1;
        }
        let local = LocalBackend.caps(outer);
        let writable = nested == 1
            && local.writable
            && match dir {
                Loc::Archive { archive, .. } => archive
                    .name()
                    .and_then(format::from_name)
                    .is_some_and(|f| f.write.is_some()),
                _ => false,
            };
        Caps {
            writable,
            watch: WatchMode::None,
            remote: local.remote,
        }
    }

    fn list(&self, dir: &Loc, cancel: &Cancel, sink: &mut dyn FnMut(Vec<Entry>) -> bool) -> Result<()> {
        let Loc::Archive { archive, inner } = dir else {
            return Err(Error::unsupported(display(dir), "not inside an archive"));
        };
        let target = browse_path(inner.as_os_str());
        let opened = self.open(archive, cancel)?;
        let shown = display(dir);
        let not_found = || Error::io(Op::List, &shown, io::Error::from_raw_os_error(libc::ENOENT));
        let not_dir = || Error::io(Op::List, &shown, io::Error::from_raw_os_error(libc::ENOTDIR));

        if let Some(ix) = self.cached(&opened.key) {
            let id = ix.lookup(&target).ok_or_else(not_found)?;
            let children = ix.children(id).ok_or_else(not_dir)?;
            let mut out = Vec::with_capacity(BATCH);
            for c in children {
                out.push(ix.node(c).entry.clone());
                if out.len() >= BATCH && !sink(std::mem::take(&mut out)) {
                    return Ok(());
                }
            }
            if !out.is_empty() {
                sink(out);
            }
            return Ok(());
        }

        // first visit: rows go out as their headers come
        let mut out = Vec::with_capacity(BATCH);
        let mut links: Vec<(NodeId, Entry)> = Vec::new();
        let mut stopped = false;
        let mut shown_folder = None;
        let ix = self.scan(archive, &opened, cancel, &mut |ix, parent, id| {
            if shown_folder.is_none() {
                shown_folder = ix.lookup(&target);
            }
            if shown_folder != Some(parent) {
                return true;
            }
            let entry = ix.node(id).entry.clone();
            if entry.kind == Kind::Symlink {
                // what it points at is known at the end
                links.push((id, entry));
                return true;
            }
            out.push(entry);
            if out.len() >= BATCH && !sink(std::mem::take(&mut out)) {
                stopped = true;
                return false;
            }
            true
        });
        let ix = match ix {
            Err(Error::Cancelled) if stopped => return Ok(()),
            other => other?,
        };
        let id = ix.lookup(&target).ok_or_else(not_found)?;
        if ix.children(id).is_none() {
            return Err(not_dir());
        }
        for (id, mut e) in links {
            e.target_kind = ix.node(id).entry.target_kind;
            out.push(e);
        }
        if !out.is_empty() {
            sink(out);
        }
        Ok(())
    }

    fn stat(&self, loc: &Loc) -> Result<Entry> {
        let Loc::Archive { archive, inner } = loc else {
            return Err(Error::unsupported(display(loc), "not inside an archive"));
        };
        let (ix, _) = self.index(archive, &Cancel::new())?;
        let id = ix
            .lookup(&browse_path(inner.as_os_str()))
            .ok_or_else(|| Error::io(Op::Stat, display(loc), io::Error::from_raw_os_error(libc::ENOENT)))?;
        Ok(ix.node(id).entry.clone())
    }

    fn read(&self, loc: &Loc) -> Result<Box<dyn Read + Send>> {
        let Loc::Archive { archive, inner } = loc else {
            return Err(Error::unsupported(display(loc), "not inside an archive"));
        };
        let (reader, _, opened) =
            self.open_entry(archive, &browse_path(inner.as_os_str()), &Cancel::new())?;
        Ok(Box::new(EntryReader {
            reader,
            path: display(loc),
            left: self.limits().max_bytes(opened.size),
        }))
    }
}
