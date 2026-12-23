//! What a 7z asks for, read before `sevenz-rust2` acts on it.
//!
//! The library allocates and loops by the numbers in the file: how many files, folders and
//! streams there are, how big a dictionary is, how often a password is hashed. An allocation
//! that fails aborts the whole process, which no `catch_unwind` stops, and a few hundred
//! hostile bytes are enough. So the table of contents is read here first, with every number
//! held against the bytes that are there and against a memory limit, and the library is then
//! given exactly the bytes that were checked ([`Checked::with_file`]).
//!
//! The format is 7-Zip's `7zFormat.txt`. Whatever isn't laid out as it says is refused, so the
//! library never sees something this read differently.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use sevenz_rust2::{ArchiveReader, EncoderMethod, Password};

use super::ffi::LibError;
use super::sevenz::{err, guarded, sz_error};

const SIGNATURE: &[u8; 6] = b"7z\xbc\xaf\x27\x1c";
/// The signature, the version and where the table of contents is.
const START: u64 = 32;

const END: u8 = 0x00;
const HEADER: u8 = 0x01;
const ARCHIVE_PROPERTIES: u8 = 0x02;
const MAIN_STREAMS: u8 = 0x04;
const FILES: u8 = 0x05;
const PACK_INFO: u8 = 0x06;
const UNPACK_INFO: u8 = 0x07;
const SUB_STREAMS: u8 = 0x08;
const SIZE: u8 = 0x09;
const CRC: u8 = 0x0a;
const FOLDER: u8 = 0x0b;
const UNPACK_SIZES: u8 = 0x0c;
const NUM_STREAMS: u8 = 0x0d;
const EMPTY_STREAM: u8 = 0x0e;
const EMPTY_FILE: u8 = 0x0f;
const ANTI: u8 = 0x10;
const NAMES: u8 = 0x11;
const CREATED: u8 = 0x12;
const ACCESSED: u8 = 0x13;
const MODIFIED: u8 = 0x14;
const ATTRIBUTES: u8 = 0x15;
const ENCODED_HEADER: u8 = 0x17;

/// Roughly what the library and the listing keep for one of each.
const PER_FILE: u64 = 1024;
const PER_FOLDER: u64 = 512;
const PER_CODER: u64 = 128;
const PER_STREAM: u64 = 64;
/// Names are kept a few times over, and as UTF-8 may take more than they do in the file.
const PER_NAME_BYTE: u64 = 4;

/// The most coders, or streams between them, in one folder (7-Zip's own limit).
const MAX_CODERS: u64 = 32;
/// The most often a password is hashed, as a power of two (7-Zip's own limit; it writes 19).
/// 63 means it isn't hashed at all.
const MAX_CYCLES: u8 = 24;
/// The largest table of contents: a few million files.
const MAX_HEADER: u64 = 512 << 20;

/// How much one archive may ask for: half of this computer's memory.
pub(super) fn memory_limit() -> u64 {
    let s = rustix::system::sysinfo();
    #[allow(clippy::unnecessary_cast)] // the field's type differs between platforms
    let total = (s.totalram as u64).saturating_mul(s.mem_unit as u64);
    total / 2
}

fn damaged() -> LibError {
    err("the 7z is damaged (its table of contents makes no sense)")
}

fn too_big(needs: u64) -> LibError {
    err(format!(
        "the 7z asks for more memory than it may have ({} MiB)",
        needs >> 20
    ))
}

type Result<T> = std::result::Result<T, LibError>;

/// A table of contents that was read whole and found sane.
pub(super) struct Checked {
    /// The plain table of contents, unpacked and decrypted if it was not plain in the file.
    header: Vec<u8>,
}

impl Checked {
    /// The archive with its plain, checked table of contents in place of the file's own.
    pub fn with_file<'a>(&self, file: &'a mut File) -> Result<Overlay<'a>> {
        Overlay::new(file, self.header.clone())
    }
}

/// Whether the 7z needs a password for anything. One that can't be checked says no: libarchive
/// gets it, and says what is wrong with it.
pub(super) fn is_encrypted(file: &mut File, limit: u64) -> bool {
    let mut encrypted = || -> Result<bool> {
        let header = next_header(file, limit)?;
        if header.first() == Some(&ENCODED_HEADER) {
            let streams = Parse::new(&header[1..], limit).streams()?;
            if streams.encrypted {
                return Ok(true);
            }
        }
        // one that asks for too much is still ours to open, and to refuse
        Ok(plain(file, header, &Password::empty(), false, limit)?.1.encrypted)
    };
    encrypted().unwrap_or(false)
}

/// Reads and checks the table of contents.
pub(super) fn check(file: &mut File, password: &Password, had_password: bool, limit: u64) -> Result<Checked> {
    let header = next_header(file, limit)?;
    let (header, streams) = plain(file, header, password, had_password, limit)?;
    streams.fits(limit)?;
    Ok(Checked { header })
}

/// The table of contents unpacked, and what the archive's own streams need.
fn plain(
    file: &mut File,
    header: Vec<u8>,
    password: &Password,
    had: bool,
    limit: u64,
) -> Result<(Vec<u8>, Streams)> {
    if header.first() != Some(&ENCODED_HEADER) {
        let streams = Parse::new(&header, limit).header()?;
        return Ok((header, streams));
    }
    let packed = Parse::new(&header[1..], limit).streams()?;
    packed.fits(limit)?;
    let unpacked = unpack(file, &header[1..], &packed, password, had, limit)?;
    // a wrong password may well unpack to something
    let streams = Parse::new(&unpacked, limit).header().map_err(|e| {
        if packed.encrypted && had {
            err(format!("Incorrect passphrase ({})", e.message))
        } else {
            e
        }
    })?;
    Ok((unpacked, streams))
}

/// The table of contents as the file has it: plain, or packed.
fn next_header(file: &mut File, limit: u64) -> Result<Vec<u8>> {
    let io = |e: io::Error| err(e.to_string());
    let len = file.seek(SeekFrom::End(0)).map_err(io)?;
    file.seek(SeekFrom::Start(0)).map_err(io)?;
    let mut start = [0u8; START as usize];
    file.read_exact(&mut start).map_err(io)?;
    let u32_at = |i: usize| u32::from_le_bytes(start[i..i + 4].try_into().unwrap());
    let u64_at = |i: usize| u64::from_le_bytes(start[i..i + 8].try_into().unwrap());
    if start[..6] != *SIGNATURE || start[6] != 0 || u32_at(8) != crc32(&start[12..]) {
        return Err(damaged());
    }
    let (offset, size, crc) = (u64_at(12), u64_at(20), u32_at(28));
    let end = START.checked_add(offset).and_then(|o| o.checked_add(size));
    if end.is_none_or(|e| e > len) {
        return Err(err("the 7z is cut short"));
    }
    if size > MAX_HEADER.min(limit) {
        return Err(too_big(size));
    }
    file.seek(SeekFrom::Start(START + offset)).map_err(io)?;
    let mut header = vec![0u8; size as usize];
    file.read_exact(&mut header).map_err(io)?;
    if crc32(&header) != crc {
        return Err(damaged());
    }
    Ok(header)
}

/// Unpacks a packed table of contents: the library reads it as the one file of an archive made
/// up around it.
fn unpack(
    file: &mut File,
    streams: &[u8],
    parsed: &Streams,
    password: &Password,
    had: bool,
    limit: u64,
) -> Result<Vec<u8>> {
    let size = parsed.first_size.ok_or_else(damaged)?;
    if size > MAX_HEADER.min(limit) {
        return Err(too_big(size));
    }
    let mut header = vec![HEADER, MAIN_STREAMS];
    header.extend_from_slice(&streams[..parsed.folders_end]);
    header.extend_from_slice(&[SUB_STREAMS, END, END]);
    // one file, named "h"
    header.extend_from_slice(&[FILES, 1, NAMES, 5, 0, b'h', 0, 0, 0, END, END]);
    let made_up = Overlay::new(file, header)?;
    guarded(|| {
        let mut out = Vec::new();
        let mut reader = ArchiveReader::new(made_up, password.clone()).map_err(|e| sz_error(e, had))?;
        reader.set_thread_count(1);
        reader
            .for_each_entries(|_, r| {
                r.take(size).read_to_end(&mut out)?;
                Ok(false)
            })
            .map_err(|e| sz_error(e, had))?;
        Ok(out)
    })
}

/// An archive's file with another table of contents: the bytes of the file, with a new start
/// and the table after the end.
pub(super) struct Overlay<'a> {
    start: [u8; START as usize],
    file: &'a mut File,
    len: u64,
    header: Vec<u8>,
    at: u64,
}

impl<'a> Overlay<'a> {
    fn new(file: &'a mut File, header: Vec<u8>) -> Result<Self> {
        let len = file.seek(SeekFrom::End(0)).map_err(|e| err(e.to_string()))?;
        let mut start = [0u8; START as usize];
        start[..6].copy_from_slice(SIGNATURE);
        start[7] = 4;
        start[12..20].copy_from_slice(&len.saturating_sub(START).to_le_bytes());
        start[20..28].copy_from_slice(&(header.len() as u64).to_le_bytes());
        start[28..].copy_from_slice(&crc32(&header).to_le_bytes());
        let crc = crc32(&start[12..]);
        start[8..12].copy_from_slice(&crc.to_le_bytes());
        Ok(Overlay {
            start,
            file,
            len,
            header,
            at: 0,
        })
    }
}

impl Read for Overlay<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = if self.at < START {
            (&self.start[self.at as usize..]).read(buf)?
        } else if self.at < self.len {
            let n = buf
                .len()
                .min(usize::try_from(self.len - self.at).unwrap_or(usize::MAX));
            self.file.seek(SeekFrom::Start(self.at))?;
            self.file.read(&mut buf[..n])?
        } else {
            let from = usize::try_from(self.at - self.len).unwrap_or(usize::MAX);
            self.header.get(from..).unwrap_or(&[]).read(buf)?
        };
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Overlay<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(d) => self.at.checked_add_signed(d),
            SeekFrom::End(d) => (self.len + self.header.len() as u64).checked_add_signed(d),
        };
        self.at = to.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

/// What the streams of an archive need.
#[derive(Default)]
struct Streams {
    encrypted: bool,
    /// The most memory one folder's coders take at once (folders are read one by one).
    memory: u64,
    /// A password would be hashed for longer than anyone waits.
    endless_hash: bool,
    /// The unpacked size of the first folder.
    first_size: Option<u64>,
    /// Where the folders end and what is in them starts (or the end mark).
    folders_end: usize,
}

impl Streams {
    fn fits(&self, limit: u64) -> Result<()> {
        if self.memory > limit {
            return Err(too_big(self.memory));
        }
        if self.endless_hash {
            return Err(err("the 7z asks for its password to be hashed far too often"));
        }
        Ok(())
    }
}

struct Folder {
    coders: usize,
    /// The coder whose output is the folder's.
    main: usize,
    size: u64,
    has_crc: bool,
}

/// Walks a table of contents without keeping it.
struct Parse<'a> {
    b: &'a [u8],
    at: usize,
    /// What the library will need for what was read so far.
    cost: u64,
    limit: u64,
}

impl<'a> Parse<'a> {
    fn new(b: &'a [u8], limit: u64) -> Self {
        Parse {
            b,
            at: 0,
            cost: b.len() as u64,
            limit,
        }
    }

    fn take(&mut self, n: u64) -> Result<&'a [u8]> {
        let n = usize::try_from(n).map_err(|_| damaged())?;
        let end = self.at.checked_add(n).ok_or_else(damaged)?;
        let s = self.b.get(self.at..end).ok_or_else(damaged)?;
        self.at = end;
        Ok(s)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn expect(&mut self, b: u8) -> Result<()> {
        if self.byte()? == b { Ok(()) } else { Err(damaged()) }
    }

    /// 7-Zip's variable-length number: the leading ones of the first byte count the bytes after.
    fn number(&mut self) -> Result<u64> {
        let first = self.byte()?;
        let extra = first.leading_ones();
        let mut v = 0u64;
        for (i, &b) in self.take(extra.into())?.iter().enumerate() {
            v |= u64::from(b) << (8 * i);
        }
        if extra < 7 {
            v |= u64::from(first & (0x7f >> extra)) << (8 * extra);
        }
        Ok(v)
    }

    /// Books `n` things of `each` bytes the library is going to allocate.
    fn spend(&mut self, n: u64, each: u64) -> Result<()> {
        self.cost = self.cost.saturating_add(n.saturating_mul(each));
        if self.cost > self.limit {
            return Err(too_big(self.cost));
        }
        Ok(())
    }

    /// `n` bits, and how many are set.
    fn bits(&mut self, n: u64) -> Result<(&'a [u8], u64)> {
        let b = self.take(n.div_ceil(8))?;
        let set = (0..n).filter(|&i| bit(b, i)).count();
        Ok((b, set as u64))
    }

    /// Which of `n` have a value: all of them, or a bit each. Returns the bits and the count.
    fn defined(&mut self, n: u64) -> Result<(Option<&'a [u8]>, u64)> {
        if self.byte()? != 0 {
            return Ok((None, n));
        }
        let (b, set) = self.bits(n)?;
        Ok((Some(b), set))
    }

    /// The checksums of `n` things; returns which have one.
    fn digests(&mut self, n: u64) -> Result<Option<&'a [u8]>> {
        let (which, set) = self.defined(n)?;
        self.take(set.checked_mul(4).ok_or_else(damaged)?)?;
        Ok(which)
    }

    fn header(&mut self) -> Result<Streams> {
        self.expect(HEADER)?;
        let mut id = self.byte()?;
        if id == ARCHIVE_PROPERTIES {
            while self.byte()? != END {
                let n = self.number()?;
                self.take(n)?;
            }
            id = self.byte()?;
        }
        let mut streams = Streams::default();
        if id == MAIN_STREAMS {
            streams = self.streams()?;
            id = self.byte()?;
        }
        if id == FILES {
            self.files()?;
            id = self.byte()?;
        }
        if id == END { Ok(streams) } else { Err(damaged()) }
    }

    fn streams(&mut self) -> Result<Streams> {
        let mut out = Streams::default();
        let mut folders = Vec::new();
        let mut id = self.byte()?;
        if id == PACK_INFO {
            self.pack_info()?;
            id = self.byte()?;
        }
        if id == UNPACK_INFO {
            folders = self.unpack_info(&mut out)?;
            id = self.byte()?;
        }
        out.first_size = folders.first().map(|f| f.size);
        out.folders_end = self.at - 1;
        if id == SUB_STREAMS {
            self.sub_streams(&folders)?;
            id = self.byte()?;
        }
        if id == END { Ok(out) } else { Err(damaged()) }
    }

    fn pack_info(&mut self) -> Result<()> {
        let _position = self.number()?;
        let n = self.number()?;
        self.spend(n, PER_STREAM)?;
        let mut id = self.byte()?;
        if id == SIZE {
            for _ in 0..n {
                self.number()?;
            }
            id = self.byte()?;
        }
        if id == CRC {
            self.digests(n)?;
            id = self.byte()?;
        }
        if id == END { Ok(()) } else { Err(damaged()) }
    }

    fn unpack_info(&mut self, out: &mut Streams) -> Result<Vec<Folder>> {
        self.expect(FOLDER)?;
        let n = self.number()?;
        self.spend(n, PER_FOLDER)?;
        self.expect(0)?; // described here, not elsewhere
        let mut folders = Vec::new();
        for _ in 0..n {
            folders.push(self.folder(out)?);
        }
        self.expect(UNPACK_SIZES)?;
        for f in &mut folders {
            for c in 0..f.coders {
                let size = self.number()?;
                if c == f.main {
                    f.size = size;
                }
            }
        }
        let mut id = self.byte()?;
        if id == CRC {
            let which = self.digests(n)?;
            for (i, f) in folders.iter_mut().enumerate() {
                f.has_crc = which.is_none_or(|b| bit(b, i as u64));
            }
            id = self.byte()?;
        }
        if id == END { Ok(folders) } else { Err(damaged()) }
    }

    /// One folder: its coders, and how their streams are tied together.
    fn folder(&mut self, out: &mut Streams) -> Result<Folder> {
        let coders = self.number()?;
        if !(1..=MAX_CODERS).contains(&coders) {
            return Err(damaged());
        }
        let mut memory = 0u64;
        let mut inputs = 0u64;
        for _ in 0..coders {
            let flags = self.byte()?;
            let id = self.take(u64::from(flags & 0x0f))?;
            let (ins, outs) = if flags & 0x10 != 0 {
                (self.number()?, self.number()?)
            } else {
                (1, 1)
            };
            if flags & 0x80 != 0 || outs != 1 || !(1..=MAX_CODERS).contains(&ins) {
                return Err(damaged());
            }
            inputs += ins;
            let props = if flags & 0x20 != 0 {
                let n = self.number()?;
                self.take(n)?
            } else {
                &[]
            };
            self.spend(1, PER_CODER + props.len() as u64)?;
            memory = memory.saturating_add(coder_memory(id, props)?);
            if id == EncoderMethod::ID_AES256_SHA256 {
                out.encrypted = true;
                let cycles = props.first().ok_or_else(damaged)? & 0x3f;
                out.endless_hash |= cycles > MAX_CYCLES && cycles != 0x3f;
            }
        }
        if inputs > MAX_CODERS {
            return Err(damaged());
        }
        out.memory = out.memory.max(memory);
        // every stream is used once at most, so following them always ends
        let (mut used_in, mut used_out) = (0u64, 0u64);
        for _ in 1..coders {
            let (i, o) = (self.number()?, self.number()?);
            if i >= inputs || o >= coders || used_in & (1 << i) != 0 || used_out & (1 << o) != 0 {
                return Err(damaged());
            }
            used_in |= 1 << i;
            used_out |= 1 << o;
        }
        let packed = inputs - (coders - 1);
        if packed > 1 {
            for _ in 0..packed {
                let i = self.number()?;
                if i >= inputs || used_in & (1 << i) != 0 {
                    return Err(damaged());
                }
                used_in |= 1 << i;
            }
        }
        Ok(Folder {
            coders: coders as usize,
            main: used_out.trailing_ones() as usize,
            size: 0,
            has_crc: false,
        })
    }

    fn sub_streams(&mut self, folders: &[Folder]) -> Result<()> {
        let mut id = self.byte()?;
        let mut counts = vec![1u64; folders.len()];
        if id == NUM_STREAMS {
            for c in &mut counts {
                *c = self.number()?;
                self.spend(*c, PER_STREAM)?;
            }
            id = self.byte()?;
        }
        if id == SIZE {
            for (f, &n) in folders.iter().zip(&counts) {
                let mut left = f.size;
                for _ in 1..n {
                    let size = self.number()?;
                    left = left.checked_sub(size).ok_or_else(damaged)?;
                }
            }
            id = self.byte()?;
        }
        if id == CRC {
            // a folder of one file whose checksum is the folder's has none here
            let n = folders
                .iter()
                .zip(&counts)
                .filter(|(f, n)| **n != 1 || !f.has_crc)
                .map(|(_, n)| n)
                .sum();
            self.digests(n)?;
            id = self.byte()?;
        }
        if id == END { Ok(()) } else { Err(damaged()) }
    }

    fn files(&mut self) -> Result<()> {
        let n = self.number()?;
        self.spend(n, PER_FILE)?;
        let mut empty = None;
        loop {
            let id = self.byte()?;
            if id == END {
                return Ok(());
            }
            let size = self.number()?;
            let from = self.at as u64;
            match id {
                EMPTY_STREAM => empty = Some(self.bits(n)?.1),
                EMPTY_FILE | ANTI => {
                    self.bits(empty.ok_or_else(damaged)?)?;
                }
                NAMES => {
                    self.expect(0)?;
                    let bytes = size.checked_sub(1).ok_or_else(damaged)?;
                    self.spend(bytes, PER_NAME_BYTE)?;
                    self.take(bytes)?;
                }
                CREATED | ACCESSED | MODIFIED | ATTRIBUTES => {
                    let (_, set) = self.defined(n)?;
                    self.expect(0)?;
                    self.take(set * if id == ATTRIBUTES { 4 } else { 8 })?;
                }
                _ => {
                    self.take(size)?;
                }
            }
            if self.at as u64 - from != size {
                return Err(damaged());
            }
        }
    }
}

/// The `i`th bit, from the top of the first byte.
fn bit(b: &[u8], i: u64) -> bool {
    b.get((i / 8) as usize)
        .is_some_and(|b| b & (0x80 >> (i % 8)) != 0)
}

/// The dictionary or model a coder keeps in memory.
fn coder_memory(id: &[u8], props: &[u8]) -> Result<u64> {
    let u32_at_1 = || -> Result<u64> {
        let b = props.get(1..5).ok_or_else(damaged)?;
        Ok(u32::from_le_bytes(b.try_into().unwrap()).into())
    };
    if id == EncoderMethod::ID_LZMA || id == EncoderMethod::ID_PPMD {
        return u32_at_1();
    }
    if id == EncoderMethod::ID_LZMA2 {
        return match props.first() {
            Some(40) => Ok(u32::MAX.into()),
            Some(&b) if b < 40 => Ok((2 | u64::from(b & 1)) << (b / 2 + 11)),
            _ => Err(damaged()),
        };
    }
    Ok(0)
}

/// The checksum 7z uses (IEEE).
fn crc32(b: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut t = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    !b.iter().fold(!0u32, |c, &b| {
        TABLE[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8)
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;

    use super::*;

    const LIMIT: u64 = 1 << 30;

    /// An archive of `packed` and this table of contents, its checksums right.
    fn seven(packed: &[u8], header: &[u8]) -> File {
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(&[0; START as usize]).unwrap();
        f.write_all(packed).unwrap();
        let o = Overlay::new(&mut f, header.to_vec()).unwrap();
        let start = o.start;
        f.write_all(header).unwrap();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.write_all(&start).unwrap();
        f
    }

    fn num(v: u64) -> Vec<u8> {
        let mut b = vec![0xff];
        b.extend(v.to_le_bytes());
        b
    }

    /// A table of contents with one folder of these coders, in a chain, and one file in it.
    fn one_folder(coders: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut h = vec![HEADER, MAIN_STREAMS, PACK_INFO, 0, 1, SIZE, 16, END];
        h.extend([UNPACK_INFO, FOLDER, 1, 0, coders.len() as u8]);
        for (id, props) in coders {
            h.push(0x20 | id.len() as u8);
            h.extend(*id);
            h.push(props.len() as u8);
            h.extend(*props);
        }
        for i in 1..coders.len() as u8 {
            h.extend([i, i - 1]);
        }
        h.push(UNPACK_SIZES);
        h.extend(coders.iter().map(|_| 16));
        h.extend([END, SUB_STREAMS, END, END]);
        h.extend([FILES, 1, NAMES, 5, 0, b'h', 0, 0, 0, END, END]);
        h
    }

    const AES: (&[u8], &[u8]) = (EncoderMethod::ID_AES256_SHA256, &[0x13, 0]);

    fn message(mut f: File) -> String {
        match check(&mut f, &Password::from("x"), true, LIMIT) {
            Ok(_) => "fine".into(),
            Err(e) => e.message,
        }
    }

    #[test]
    fn archives_7_zip_made_are_read() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core/archive/testdata");
        for (name, had) in [("enc.7z", false), ("enc.7z", true), ("enc-headers.7z", true)] {
            let mut f = File::open(dir.join(name)).unwrap();
            assert!(is_encrypted(&mut f, LIMIT), "{name}");
            let pw = if had {
                Password::from("SECRET")
            } else {
                Password::empty()
            };
            if let Err(e) = check(&mut f, &pw, had, LIMIT) {
                panic!("{name}: {}", e.message);
            }
        }
        let mut f = File::open(dir.join("enc-headers.7z")).unwrap();
        let e = check(&mut f, &Password::empty(), false, LIMIT).err().unwrap();
        assert_eq!(e.message, "Passphrase required for this entry");
        let e = check(&mut f, &Password::from("no"), true, LIMIT).err().unwrap();
        assert!(e.message.starts_with("Incorrect passphrase"), "{}", e.message);
    }

    #[test]
    fn a_dictionary_bigger_than_the_limit_is_refused() {
        let ok = one_folder(&[AES, (EncoderMethod::ID_LZMA2, &[24])]);
        assert_eq!(message(seven(&[0; 16], &ok)), "fine");
        for coder in [
            (EncoderMethod::ID_LZMA2, &[40u8][..]),
            (EncoderMethod::ID_LZMA, &[0x5d, 0xff, 0xff, 0xff, 0xff]),
            (EncoderMethod::ID_PPMD, &[6, 0, 0, 0, 0xf0]),
        ] {
            let mut f = seven(&[0; 16], &one_folder(&[AES, coder]));
            // ours to open, and refused for what it is
            assert!(is_encrypted(&mut f, LIMIT));
            let m = message(f);
            assert!(m.contains("more memory"), "{m}");
        }
        // each below the limit, not together
        let c = (EncoderMethod::ID_LZMA2, &[34u8][..]);
        let m = message(seven(&[0; 16], &one_folder(&[AES, c, c, c])));
        assert!(m.contains("more memory"), "{m}");
    }

    #[test]
    fn a_password_hashed_forever_is_refused() {
        let aes = (EncoderMethod::ID_AES256_SHA256, &[62u8, 0][..]);
        let m = message(seven(&[0; 16], &one_folder(&[aes])));
        assert!(m.contains("hashed"), "{m}");
        // not hashed at all is allowed
        let aes = (EncoderMethod::ID_AES256_SHA256, &[63u8, 0][..]);
        assert_eq!(message(seven(&[0; 16], &one_folder(&[aes]))), "fine");
    }

    #[test]
    fn counts_that_would_not_fit_in_memory_are_refused() {
        let huge = num(1 << 40);
        let cat = |parts: &[&[u8]]| parts.concat();
        let files = cat(&[&[HEADER, FILES], &huge, &[END, END]]);
        let packs = cat(&[&[HEADER, MAIN_STREAMS, PACK_INFO, 0], &huge, &[SIZE]]);
        let folders = cat(&[&[HEADER, MAIN_STREAMS, UNPACK_INFO, FOLDER], &huge, &[0]]);
        let mut subs = one_folder(&[AES]);
        let at = subs.iter().rposition(|&b| b == SUB_STREAMS).unwrap();
        subs.splice(at + 1.., cat(&[&[NUM_STREAMS], &huge, &[END, END, END]]));
        for h in [files, packs, folders, subs] {
            let m = message(seven(&[0; 16], &h));
            assert!(m.contains("more memory"), "{h:x?}: {m}");
        }
    }

    #[test]
    fn a_table_of_contents_that_makes_no_sense_is_refused() {
        let good = one_folder(&[AES, (EncoderMethod::ID_LZMA2, &[24])]);
        // cut anywhere, and with any one byte changed: an answer, never a hang or an abort
        for n in 0..good.len() {
            assert_ne!(message(seven(&[0; 16], &good[..n])), "fine", "cut at {n}");
            for v in [0, 1, 0x7f, 0x80, 0xfe, 0xff] {
                let mut h = good.clone();
                h[n] = v;
                message(seven(&[0; 16], &h));
            }
        }
        // streams tied in a ring
        let mut ring = one_folder(&[AES, AES, AES]);
        let at = ring.windows(4).position(|w| w == [1, 0, 2, 1]).unwrap();
        ring[at..at + 4].copy_from_slice(&[1, 0, 0, 1]);
        assert_eq!(
            message(seven(&[0; 16], &ring)),
            "fine",
            "a loop beside the way through"
        );
        ring[at..at + 4].copy_from_slice(&[1, 0, 1, 1]);
        assert!(message(seven(&[0; 16], &ring)).contains("no sense"));
        // a property that walks backwards
        let mut back = vec![HEADER, FILES, 1, 0x19];
        back.extend(num(-2i64 as u64));
        back.extend([END, END]);
        assert!(message(seven(&[], &back)).contains("no sense"));
    }

    #[test]
    fn a_table_of_contents_outside_the_file_is_refused() {
        let f = seven(&[], &one_folder(&[AES]));
        f.set_len(40).unwrap();
        assert!(message(f).contains("cut short"));
    }

    #[test]
    fn a_packed_table_of_contents_is_checked_once_unpacked() {
        // "packed" with nothing but a copy: what comes out asks for 2^40 files
        let inner = [&[HEADER, FILES][..], &num(1 << 40), &[END, END]].concat();
        let n = inner.len() as u8;
        let mut h = vec![ENCODED_HEADER, PACK_INFO, 0, 1, SIZE, n, END];
        h.extend([UNPACK_INFO, FOLDER, 1, 0, 1, 1, 0, UNPACK_SIZES, n, END, END]);
        let mut f = seven(&inner, &h);
        assert!(!is_encrypted(&mut f, LIMIT));
        let m = message(f);
        assert!(m.contains("more memory"), "{m}");
        // and one that says it unpacks to a terabyte is not started on
        let at = h.iter().rposition(|&b| b == UNPACK_SIZES).unwrap();
        h.splice(at + 1..at + 2, num(1 << 40));
        let m = message(seven(&inner, &h));
        assert!(m.contains("more memory"), "{m}");
    }

    #[test]
    fn checksums() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }
}
