//! `file://` URIs and paths. Paths are bytes, so both directions go through bytes: a name that
//! isn't UTF-8 round-trips.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC};

/// RFC 3986 unreserved characters and `/` stay; everything else is `%XX`.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Percent-encodes bytes, keeping `/`: a name that isn't UTF-8 becomes plain ASCII.
pub fn encode_bytes(bytes: &[u8]) -> String {
    percent_encoding::percent_encode(bytes, PATH).to_string()
}

/// The bytes a percent-encoded string stands for; a bad escape stays as it is.
pub fn percent_decode(s: &str) -> Vec<u8> {
    decode(s.as_bytes())
}

fn decode(b: &[u8]) -> Vec<u8> {
    percent_encoding::percent_decode(b).collect()
}

/// `file:///home/u/a%20b` for an absolute path.
pub fn path_to_uri(path: &Path) -> String {
    format!("file://{}", encode_bytes(path.as_os_str().as_bytes()))
}

/// The path of a `file:` URI: `file:///p`, `file:/p`, `file://localhost/p` or
/// `file://<this host>/p`. A `?query` or `#fragment` is not part of the path. `None` for any
/// other scheme or another machine. Every place a URI comes in (the command line, the bus, the
/// clipboard, drops, bookmarks) goes through here.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    bytes_to_path(uri.as_bytes())
}

/// [`uri_to_path`] of bytes that need not be UTF-8 (a command line argument).
pub fn bytes_to_path(uri: &[u8]) -> Option<PathBuf> {
    let rest = uri.strip_prefix(b"file:")?;
    let path = match rest.strip_prefix(b"//") {
        Some(at) => {
            let slash = at.iter().position(|&b| b == b'/')?;
            let (host, path) = at.split_at(slash);
            if !host.is_empty() && host != b"localhost" && !is_this_host(host) {
                return None;
            }
            path
        }
        None if rest.starts_with(b"/") => rest,
        None => return None,
    };
    let end = path
        .iter()
        .position(|b| matches!(b, b'?' | b'#'))
        .unwrap_or(path.len());
    Some(PathBuf::from(OsString::from_vec(decode(&path[..end]))))
}

/// What a caller hands over as a file: a `file:` URI, or a plain path (as it is).
pub fn path_or_uri(arg: &OsStr) -> PathBuf {
    bytes_to_path(arg.as_bytes()).unwrap_or_else(|| PathBuf::from(arg))
}

fn is_this_host(host: &[u8]) -> bool {
    rustix::system::uname().nodename().to_bytes() == host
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
        assert_eq!(uri_to_path("file:/a%20b").unwrap(), Path::new("/a b"));
        assert_eq!(uri_to_path("file:///a?query#frag").unwrap(), Path::new("/a"));
        let me = rustix::system::uname().nodename().to_string_lossy().into_owned();
        assert_eq!(uri_to_path(&format!("file://{me}/a")).unwrap(), Path::new("/a"));
        assert!(uri_to_path("file://other.invalid/a").is_none());
        assert!(uri_to_path("file:a").is_none());
        assert!(uri_to_path("file://").is_none());
        assert!(uri_to_path("sftp://h/a").is_none());
        assert!(uri_to_path("/a").is_none());
    }

    #[test]
    fn a_path_or_a_uri_and_bytes_that_are_not_utf8() {
        let raw = OsString::from_vec(b"/tmp/\xff%20x".to_vec());
        assert_eq!(
            path_or_uri(&raw),
            PathBuf::from(&raw),
            "a plain path keeps its %20"
        );
        let uri = OsString::from_vec(b"file:///tmp/\xff%20x".to_vec());
        assert_eq!(
            path_or_uri(&uri),
            PathBuf::from(OsString::from_vec(b"/tmp/\xff x".to_vec()))
        );
        assert_eq!(path_or_uri(OsStr::new("smb://nas/a")), Path::new("smb://nas/a"));
    }

    #[test]
    fn bad_escapes_are_kept() {
        assert_eq!(uri_to_path("file:///a%zz%4").unwrap(), Path::new("/a%zz%4"));
    }
}
