use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use md5::Md5;
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha512};

use crate::core::vfs::open_regular;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Algo {
    Md5,
    Sha1,
    Sha256,
    Sha512,
}

impl Algo {
    pub const ALL: [Algo; 4] = [Algo::Sha256, Algo::Sha1, Algo::Md5, Algo::Sha512];

    pub fn name(self) -> &'static str {
        match self {
            Algo::Md5 => "MD5",
            Algo::Sha1 => "SHA-1",
            Algo::Sha256 => "SHA-256",
            Algo::Sha512 => "SHA-512",
        }
    }

    /// As the keymap writes it, and as `<id>sum` is called.
    pub fn id(self) -> &'static str {
        match self {
            Algo::Md5 => "md5",
            Algo::Sha1 => "sha1",
            Algo::Sha256 => "sha256",
            Algo::Sha512 => "sha512",
        }
    }

    /// The algorithm whose hex digest is `hex.len()` characters, as in a pasted checksum
    /// (SHA-256 first for none: lengths are unique).
    pub fn from_hex_len(len: usize) -> Option<Algo> {
        match len {
            32 => Some(Algo::Md5),
            40 => Some(Algo::Sha1),
            64 => Some(Algo::Sha256),
            128 => Some(Algo::Sha512),
            _ => None,
        }
    }
}

/// A running checksum's counters, for a progress bar; the task layer shares one with the UI.
#[derive(Debug, Default)]
pub struct Checksum {
    pub done: AtomicU64,
    pub cancel: AtomicBool,
}

const CHUNK: usize = 256 * 1024;

fn feed<D: Digest>(mut d: D, mut f: impl Read, state: &Checksum) -> io::Result<String> {
    let mut buf = vec![0u8; CHUNK];
    loop {
        if state.cancel.load(Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        d.update(&buf[..n]);
        state.done.fetch_add(n as u64, Relaxed);
    }
    Ok(hex(&d.finalize()))
}

fn hex(b: &[u8]) -> String {
    use std::fmt::Write;
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

/// The hex digest of the file, read in chunks; stops with `ErrorKind::Interrupted` when
/// `state.cancel` is set. Run it on the task scheduler's threads, not the UI's.
pub fn file_digest(path: &Path, algo: Algo, state: &Checksum) -> io::Result<String> {
    let f = open_regular(path)?;
    match algo {
        Algo::Md5 => feed(Md5::new(), f, state),
        Algo::Sha1 => feed(Sha1::new(), f, state),
        Algo::Sha256 => feed(Sha256::new(), f, state),
        Algo::Sha512 => feed(Sha512::new(), f, state),
    }
}

impl Checksum {
    /// Whether `typed` (a pasted checksum, any case, with or without spaces) is `digest`.
    pub fn matches(typed: &str, digest: &str) -> bool {
        let t: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
        !t.is_empty() && t.eq_ignore_ascii_case(digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(bytes: &[u8], algo: Algo) -> String {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        std::fs::write(&p, bytes).unwrap();
        file_digest(&p, algo, &Checksum::default()).unwrap()
    }

    #[test]
    fn known_digests() {
        assert_eq!(digest(b"abc", Algo::Md5), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            digest(b"abc", Algo::Sha1),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            digest(b"abc", Algo::Sha256),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(digest(b"abc", Algo::Sha512).starts_with("ddaf35a193617aba"));
        assert_eq!(digest(b"", Algo::Md5), "d41d8cd98f00b204e9800998ecf8427e");
    }

    #[test]
    fn big_files_stream_and_count() {
        let data = vec![7u8; CHUNK * 3 + 5];
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        std::fs::write(&p, &data).unwrap();
        let st = Checksum::default();
        let a = file_digest(&p, Algo::Sha256, &st).unwrap();
        assert_eq!(st.done.load(Relaxed), data.len() as u64);
        let one_shot = hex(&Sha256::digest(&data));
        assert_eq!(a, one_shot);
    }

    #[test]
    fn cancelling_stops_and_errors_are_errors() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        std::fs::write(&p, b"x").unwrap();
        let st = Checksum::default();
        st.cancel.store(true, Relaxed);
        let e = file_digest(&p, Algo::Md5, &st).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Interrupted);
        assert!(file_digest(&d.path().join("nope"), Algo::Md5, &Checksum::default()).is_err());
        assert!(
            file_digest(d.path(), Algo::Md5, &Checksum::default()).is_err(),
            "a directory"
        );
    }

    #[test]
    fn pasted_checksums_compare_loosely() {
        assert!(Checksum::matches(" BA78 16bf ", "ba7816bf"));
        assert!(!Checksum::matches("", ""));
        assert!(!Checksum::matches("ba78", "ba7816bf"));
        assert_eq!(Algo::from_hex_len(64), Some(Algo::Sha256));
        assert_eq!(Algo::from_hex_len(10), None);
        assert_eq!(Algo::ALL.len(), 4);
    }
}
