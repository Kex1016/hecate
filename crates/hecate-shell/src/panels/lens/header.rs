//! A finished MP4's length and picture size, read from its header (`moov` › `mvhd` and the
//! first `tkhd` with a picture) without a media library. The file is untrusted input as far as
//! this goes (a name in the recordings folder is all it takes): it is opened without following
//! a symlink or blocking on a pipe, must be a regular file, and every size read from it is
//! checked against a cap before anything is allocated or walked.

use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// The largest `moov` read into memory.
const MOOV_MAX: u64 = 16 << 20;
/// Top-level boxes looked at before giving up.
const TOP_BOXES: usize = 64;

/// What the header says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Header {
    pub seconds: f64,
    pub size: Option<(u32, u32)>,
}

/// The header of the MP4 at `path`, or `None` when it isn't one (or isn't readable).
pub fn mp4(path: &Path) -> Option<Header> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    if ext != "mp4" {
        return None;
    }
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let meta = f.metadata().ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let len = meta.len();
    let mut at = 0u64;
    for _ in 0..TOP_BOXES {
        if at + 8 > len {
            return None;
        }
        f.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0u8; 16];
        let n = f.read(&mut head).ok()?;
        if n < 8 {
            return None;
        }
        let size32 = u32::from_be_bytes(head[0..4].try_into().ok()?) as u64;
        let kind = &head[4..8];
        let (header_len, size) = match size32 {
            0 => (8, len - at),
            1 if n >= 16 => (16, u64::from_be_bytes(head[8..16].try_into().ok()?)),
            1 => return None,
            s => (8, s),
        };
        if size < header_len || at.checked_add(size)? > len {
            return None;
        }
        if kind == b"moov" {
            let body = size - header_len;
            if body > MOOV_MAX {
                return None;
            }
            f.seek(SeekFrom::Start(at + header_len)).ok()?;
            let mut buf = vec![0u8; body as usize];
            f.read_exact(&mut buf).ok()?;
            return parse_moov(&buf);
        }
        at += size;
    }
    None
}

/// The boxes of `data`: (type, body).
fn boxes(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        let head = data.get(at..at + 8)?;
        let size = u32::from_be_bytes(head[0..4].try_into().ok()?) as usize;
        let size = if size == 0 { data.len() - at } else { size };
        if size < 8 || at + size > data.len() {
            return None;
        }
        let item = (&data[at + 4..at + 8], &data[at + 8..at + size]);
        at += size;
        Some(item)
    })
}

fn parse_moov(moov: &[u8]) -> Option<Header> {
    let mut seconds = None;
    let mut size = None;
    for (kind, body) in boxes(moov) {
        match kind {
            b"mvhd" => seconds = mvhd(body),
            b"trak" if size.is_none() => {
                size = boxes(body)
                    .find(|(k, _)| *k == b"tkhd")
                    .and_then(|(_, b)| tkhd(b))
                    .filter(|(w, h)| *w > 0 && *h > 0);
            }
            _ => {}
        }
    }
    Some(Header {
        seconds: seconds?,
        size,
    })
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// `mvhd`'s length in seconds.
fn mvhd(b: &[u8]) -> Option<f64> {
    let (scale, duration) = match *b.first()? {
        0 => (be32(b, 12)?, be32(b, 16)? as u64),
        1 => (be32(b, 20)?, be64(b, 24)?),
        _ => return None,
    };
    (scale > 0).then(|| duration as f64 / scale as f64)
}

/// `tkhd`'s picture size (16.16 fixed point; 0×0 for sound).
fn tkhd(b: &[u8]) -> Option<(u32, u32)> {
    let at = match *b.first()? {
        0 => 76,
        1 => 88,
        _ => return None,
    };
    Some((be32(b, at)? >> 16, be32(b, at + 4)? >> 16))
}
