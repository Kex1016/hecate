//! `file://` URIs and paths. Paths are bytes, so both directions go through bytes: a name that
//! isn't UTF-8 round-trips.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

fn unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/')
}

/// Percent-encodes bytes, keeping `/`: a name that isn't UTF-8 becomes plain ASCII.
pub fn encode_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if unreserved(b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `file:///home/u/a%20b` for an absolute path.
pub fn path_to_uri(path: &Path) -> String {
    format!("file://{}", encode_bytes(path.as_os_str().as_bytes()))
}

/// The path of a `file://` URI (host empty or `localhost`), or `None` for any other scheme or
/// a remote host.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = if rest.starts_with('/') {
        rest
    } else {
        rest.strip_prefix("localhost")?
    };
    if !path.starts_with('/') {
        return None;
    }
    Some(PathBuf::from(OsString::from_vec(percent_decode(path))))
}

pub fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for p in ["/home/u/a b", "/tmp/ü", "/x/100%", "/a#b?c", "/"] {
            let uri = path_to_uri(Path::new(p));
            assert_eq!(uri_to_path(&uri).unwrap(), Path::new(p), "{uri}");
        }
        assert_eq!(path_to_uri(Path::new("/a b")), "file:///a%20b");
    }

    #[test]
    fn non_utf8_names_survive() {
        let p = PathBuf::from(OsString::from_vec(b"/tmp/\xff\xfe.txt".to_vec()));
        let uri = path_to_uri(&p);
        assert_eq!(uri, "file:///tmp/%FF%FE.txt");
        assert_eq!(uri_to_path(&uri).unwrap(), p);
    }

    #[test]
    fn hosts_and_schemes() {
        assert_eq!(uri_to_path("file://localhost/a").unwrap(), Path::new("/a"));
        assert_eq!(uri_to_path("file:///a").unwrap(), Path::new("/a"));
        assert!(uri_to_path("file://other/a").is_none());
        assert!(uri_to_path("sftp://h/a").is_none());
        assert!(uri_to_path("/a").is_none());
    }

    #[test]
    fn bad_escapes_are_kept() {
        assert_eq!(uri_to_path("file:///a%zz%4").unwrap(), Path::new("/a%zz%4"));
    }
}
