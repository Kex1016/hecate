//! Encrypted 7z through `sevenz-rust2` (pure Rust): libarchive reads and writes 7z but none
//! with a password (David, 2026-12-12: a Rust 7z library for that, libarchive for the rest).
//!
//! The library is callback driven; [`SzReader`] turns it into the same pull model as
//! libarchive's reader (next header, read its data) by decoding on a thread of its own into a
//! small bounded channel, and [`SzWriter`] does the reverse for writing. Headers come in the
//! order the library decodes them (block by block, then the entries with no data), in both
//! the listing pass and the data pass, so positions in the index match.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{Archive, ArchiveEntry, ArchiveReader, ArchiveWriter, NtTime, Password};

use super::ffi::{self, ARCHIVE_FAILED, ARCHIVE_FATAL, Header, LibError, NewEntry};
use super::sevenz_check;

/// `FILE_ATTRIBUTE_UNIX_EXTENSION`: the high 16 bits hold the unix mode (p7zip, 7-Zip).
const UNIX_EXTENSION: u32 = 0x8000;
const ATTR_DIRECTORY: u32 = 0x10;

/// The 7z signature.
pub(crate) fn is_7z(f: &mut File) -> bool {
    let mut magic = [0u8; 6];
    let ok = f.seek(SeekFrom::Start(0)).is_ok() && f.read_exact(&mut magic).is_ok();
    let _ = f.seek(SeekFrom::Start(0));
    ok && magic == *b"7z\xbc\xaf\x27\x1c"
}

/// A 7z whose headers or data are encrypted: libarchive can't read it, we can.
pub(crate) fn is_encrypted_7z(f: &mut File) -> bool {
    if !is_7z(f) {
        return false;
    }
    let r = sevenz_check::is_encrypted(f, sevenz_check::memory_limit());
    let _ = f.seek(SeekFrom::Start(0));
    r
}

pub(super) fn err(message: impl Into<String>) -> LibError {
    LibError {
        code: ARCHIVE_FATAL,
        message: message.into(),
    }
}

/// The library's error, worded so `lib_error` sorts it the same as libarchive's.
pub(super) fn sz_error(e: sevenz_rust2::Error, had_password: bool) -> LibError {
    match e {
        sevenz_rust2::Error::PasswordRequired if had_password => err("Incorrect passphrase"),
        sevenz_rust2::Error::PasswordRequired => err("Passphrase required for this entry"),
        // with a wrong key AES decrypts to noise, which fails to decode or to match its CRC
        _ if had_password => err(format!("Incorrect passphrase ({e})")),
        e => err(e.to_string()),
    }
}

fn time(t: NtTime) -> Option<(i64, i64)> {
    let st: SystemTime = t.into();
    match st.duration_since(UNIX_EPOCH) {
        Ok(d) => Some((d.as_secs() as i64, d.subsec_nanos() as i64)),
        Err(e) => Some((-(e.duration().as_secs() as i64), 0)),
    }
}

fn header_of(e: &ArchiveEntry) -> Header {
    let unix = (e.has_windows_attributes && e.windows_attributes & UNIX_EXTENSION != 0)
        .then_some(e.windows_attributes >> 16);
    let filetype = match unix.map(|m| m & ffi::AE_IFMT) {
        Some(t) if t != 0 => t,
        _ if e.is_directory => ffi::AE_IFDIR,
        _ => ffi::AE_IFREG,
    };
    let perm = unix
        .map(|m| m & 0o7777)
        .unwrap_or(if e.is_directory { 0o755 } else { 0o644 });
    Header {
        path: OsString::from(&e.name),
        filetype,
        perm,
        size: Some(e.size),
        uid: 0,
        gid: 0,
        mtime: e
            .has_last_modified_date
            .then(|| time(e.last_modified_date))
            .flatten(),
        atime: e.has_access_date.then(|| time(e.access_date)).flatten(),
        ctime: None,
        btime: e.has_creation_date.then(|| time(e.creation_date)).flatten(),
        // a symlink's target is its data: filled in by the data pass
        symlink: None,
        hardlink: None,
        encrypted: true,
    }
}

/// The order the library decodes entries in: those with data, block by block, then the rest.
fn order(a: &Archive) -> Vec<usize> {
    let map = &a.stream_map.file_block_index;
    let mut v: Vec<usize> = (0..a.files.len()).collect();
    v.sort_by_key(|&i| (map[i].is_none(), map[i].unwrap_or(0), i));
    v
}

enum Msg {
    Header(Box<Header>),
    Data(Vec<u8>),
    End,
    /// The whole archive was decoded. A channel that closes without it means the decoder
    /// stopped (a panic on a damaged archive): an error, never a quiet end.
    Finished,
    Err(LibError),
}

/// Runs the library on untrusted bytes: a panic in it becomes an error.
pub(super) fn guarded<T>(f: impl FnOnce() -> Result<T, LibError>) -> Result<T, LibError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(err("the 7z is damaged (its decoder gave up)")))
}

/// An encrypted 7z, read in the same steps as libarchive's reader.
pub(crate) struct SzReader {
    headers: Vec<Header>,
    pos: usize,
    /// The data pass, when one was asked for.
    stream: Option<Receiver<Msg>>,
    /// What is left of the chunk being read.
    chunk: Vec<u8>,
    at: usize,
    in_entry: bool,
    _thread: Option<JoinHandle<()>>,
}

impl SzReader {
    /// Reads the table of contents; with `data`, also starts decoding on a thread.
    pub fn open(mut file: File, password: Option<&str>, data: bool) -> Result<Self, LibError> {
        let pw = password.map(Password::from).unwrap_or_else(Password::empty);
        let had = password.is_some();
        // the library believes the numbers in the file, so they are checked first
        let checked = sevenz_check::check(&mut file, &pw, had, sevenz_check::memory_limit())?;
        let mut table = checked.with_file(&mut file)?;
        let archive = guarded(|| Archive::read(&mut table, &pw).map_err(|e| sz_error(e, had)))?;
        let order = order(&archive);
        let headers: Vec<Header> = order.iter().map(|&i| header_of(&archive.files[i])).collect();
        let (stream, thread) = if data {
            // a few chunks ahead: decoding runs while the caller writes
            let (tx, rx) = sync_channel::<Msg>(4);
            let t = std::thread::Builder::new()
                .name("satchel-7z".into())
                .spawn(move || decode(archive, file, pw, had, order, tx))
                .map_err(|e| err(e.to_string()))?;
            (Some(rx), Some(t))
        } else {
            (None, None)
        };
        Ok(SzReader {
            headers,
            pos: 0,
            stream,
            chunk: vec![],
            at: 0,
            in_entry: false,
            _thread: thread,
        })
    }

    fn recv(&mut self) -> Result<Option<Msg>, LibError> {
        let Some(rx) = &self.stream else { return Ok(None) };
        match rx.recv() {
            Ok(Msg::Err(e)) => Err(e),
            Ok(Msg::Finished) => {
                self.stream = None;
                self.headers.clear();
                self.pos = 0;
                Ok(None)
            }
            Ok(m) => Ok(Some(m)),
            Err(_) => Err(err("the 7z is damaged (its decoder stopped)")),
        }
    }

    pub fn next(&mut self) -> Result<Option<Header>, LibError> {
        if self.stream.is_none() {
            let h = self.headers.get(self.pos).cloned();
            self.pos += 1;
            return Ok(h);
        }
        // the rest of the current entry, unread
        while self.in_entry {
            match self.recv()? {
                Some(Msg::End) | None => self.in_entry = false,
                _ => {}
            }
        }
        self.chunk.clear();
        self.at = 0;
        match self.recv()? {
            Some(Msg::Header(h)) => {
                self.in_entry = true;
                Ok(Some(*h))
            }
            None => Ok(None),
            Some(_) => Err(err("7z: data without an entry")),
        }
    }

    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, LibError> {
        loop {
            if self.at < self.chunk.len() {
                let n = buf.len().min(self.chunk.len() - self.at);
                buf[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
                self.at += n;
                return Ok(n);
            }
            if !self.in_entry {
                return Ok(0);
            }
            match self.recv()? {
                Some(Msg::Data(d)) => {
                    self.chunk = d;
                    self.at = 0;
                }
                Some(Msg::End) | None => {
                    self.in_entry = false;
                    return Ok(0);
                }
                Some(Msg::Header(_) | Msg::Finished) => {
                    return Err(err("7z: an entry started inside another"));
                }
                Some(Msg::Err(e)) => return Err(e),
            }
        }
    }
}

fn decode(archive: Archive, file: File, pw: Password, had: bool, order: Vec<usize>, tx: SyncSender<Msg>) {
    let base = archive.files.as_ptr() as usize;
    let size = std::mem::size_of::<ArchiveEntry>().max(1);
    let files_len = archive.files.len();
    let mut reader = ArchiveReader::from_archive(archive, file, pw);
    // With more threads the library unpacks each independent run of a stream into memory whole,
    // and most encoders (ours too) write a stream as one run: a big archive, or a small one that
    // unpacks to a lot, would take all there is.
    reader.set_thread_count(1);
    let mut k = 0usize;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        reader.for_each_entries(|entry, r| {
            // which entry this is, to check the order the listing assumed
            let idx = (entry as *const ArchiveEntry as usize).wrapping_sub(base) / size;
            if idx >= files_len || order.get(k) != Some(&idx) {
                let _ = tx.send(Msg::Err(err("7z: entries came in an unexpected order")));
                return Ok(false);
            }
            k += 1;
            let mut h = header_of(entry);
            if h.filetype == ffi::AE_IFLNK {
                // the target is the data
                let mut t = Vec::new();
                r.take(4096).read_to_end(&mut t)?;
                h.symlink = Some(OsString::from(String::from_utf8_lossy(&t).into_owned()));
                h.size = Some(0);
                return Ok(tx.send(Msg::Header(Box::new(h))).is_ok() && tx.send(Msg::End).is_ok());
            }
            if tx.send(Msg::Header(Box::new(h))).is_err() {
                return Ok(false);
            }
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let n = r.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                if tx.send(Msg::Data(buf[..n].to_vec())).is_err() {
                    return Ok(false);
                }
            }
            Ok(tx.send(Msg::End).is_ok())
        })
    }));
    match result {
        Ok(Ok(())) if k == order.len() => {
            let _ = tx.send(Msg::Finished);
        }
        // stopped early: the reader went away, or the order check already said why
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let _ = tx.send(Msg::Err(sz_error(e, had)));
        }
        Err(_) => {
            let _ = tx.send(Msg::Err(err("the 7z is damaged (its decoder gave up)")));
        }
    }
}

enum WMsg {
    Entry(Box<ArchiveEntry>, bool),
    Data(Vec<u8>),
    End,
}

/// A 7z with a password (AES-256, headers encrypted too, as 7-Zip's `-mhe=on`), LZMA2.
pub(crate) struct SzWriter {
    tx: Option<SyncSender<WMsg>>,
    thread: Option<JoinHandle<Result<File, String>>>,
    expects_data: bool,
}

struct ChanReader<'a> {
    rx: &'a Receiver<WMsg>,
    chunk: Vec<u8>,
    at: usize,
    done: bool,
}

impl Read for ChanReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.at < self.chunk.len() {
                let n = buf.len().min(self.chunk.len() - self.at);
                buf[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
                self.at += n;
                return Ok(n);
            }
            if self.done {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(WMsg::Data(d)) => {
                    self.chunk = d;
                    self.at = 0;
                }
                Ok(WMsg::End) => self.done = true,
                Ok(WMsg::Entry(..)) | Err(_) => return Err(io::Error::other("the entry ended early")),
            }
        }
    }
}

fn nt(t: (i64, i64)) -> NtTime {
    let st = if t.0 >= 0 {
        UNIX_EPOCH + Duration::new(t.0 as u64, t.1.clamp(0, 999_999_999) as u32)
    } else {
        UNIX_EPOCH
    };
    NtTime::try_from(st).unwrap_or_default()
}

impl SzWriter {
    pub fn new(file: File, password: &str, level: Option<u32>) -> Result<Self, LibError> {
        let pw = Password::from(password);
        let level = level.unwrap_or(6).min(9);
        let (tx, rx) = sync_channel::<WMsg>(4);
        let thread = std::thread::Builder::new()
            .name("satchel-7z-write".into())
            .spawn(move || -> Result<File, String> {
                let mut w = ArchiveWriter::new(file).map_err(|e| e.to_string())?;
                w.set_content_methods(vec![
                    AesEncoderOptions::new(pw).into(),
                    Lzma2Options::from_level(level).into(),
                ]);
                w.set_encrypt_header(true);
                while let Ok(m) = rx.recv() {
                    match m {
                        WMsg::Entry(e, false) => {
                            w.push_archive_entry::<&[u8]>(*e, None)
                                .map_err(|e| e.to_string())?;
                        }
                        WMsg::Entry(e, true) => {
                            let r = ChanReader {
                                rx: &rx,
                                chunk: vec![],
                                at: 0,
                                done: false,
                            };
                            w.push_archive_entry(*e, Some(r)).map_err(|e| e.to_string())?;
                        }
                        WMsg::Data(_) | WMsg::End => return Err("data without an entry".into()),
                    }
                }
                w.finish().map_err(|e| e.to_string())
            })
            .map_err(|e| err(e.to_string()))?;
        Ok(SzWriter {
            tx: Some(tx),
            thread: Some(thread),
            expects_data: false,
        })
    }

    /// The writer's own error, once it has stopped taking messages.
    fn failed(&mut self) -> LibError {
        self.tx = None;
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(Err(e))) => err(e),
            _ => err("the 7z writer stopped"),
        }
    }

    fn send(&mut self, m: WMsg) -> Result<(), LibError> {
        let ok = self.tx.as_ref().is_some_and(|tx| tx.send(m).is_ok());
        if ok { Ok(()) } else { Err(self.failed()) }
    }

    pub fn header(&mut self, h: &NewEntry<'_>) -> Result<(), LibError> {
        let Some(name) = h.path.to_str() else {
            return Err(LibError {
                code: ARCHIVE_FAILED,
                message: "7z stores UTF-8 names only".into(),
            });
        };
        let dir = h.filetype == ffi::AE_IFDIR;
        let mut e = if dir {
            ArchiveEntry::new_directory(name)
        } else {
            ArchiveEntry::new_file(name)
        };
        e.has_windows_attributes = true;
        e.windows_attributes =
            UNIX_EXTENSION | ((h.filetype | (h.perm & 0o7777)) << 16) | if dir { ATTR_DIRECTORY } else { 0 };
        e.has_last_modified_date = true;
        e.last_modified_date = nt(h.mtime);
        self.expects_data = !dir;
        self.send(WMsg::Entry(Box::new(e), !dir))?;
        if let Some(target) = h.symlink {
            let t = target.as_encoded_bytes().to_vec();
            self.send(WMsg::Data(t))?;
        }
        Ok(())
    }

    pub fn data(&mut self, buf: &[u8]) -> Result<(), LibError> {
        if buf.is_empty() {
            return Ok(());
        }
        self.send(WMsg::Data(buf.to_vec()))
    }

    pub fn finish_entry(&mut self) -> Result<(), LibError> {
        if std::mem::take(&mut self.expects_data) {
            self.send(WMsg::End)?;
        }
        Ok(())
    }

    pub fn close(mut self) -> Result<File, LibError> {
        self.tx = None;
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(Ok(f))) => Ok(f),
            Some(Ok(Err(e))) => Err(err(e)),
            _ => Err(err("the 7z writer stopped")),
        }
    }
}
