//! `file://` URIs from paths and back, byte for byte: a name that isn't UTF-8 survives the
//! trip to Satchel and back to the app.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// Bytes kept as they are in a URI path; everything else is `%XX`.
fn plain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~')
}

/// `file:///a%20b` for `/a b`. `None` for a relative path.
pub fn from_path(path: &Path) -> Option<String> {
    let bytes = path.as_os_str().as_bytes();
    if !bytes.starts_with(b"/") {
        return None;
    }
    let mut out = String::with_capacity(bytes.len() + 7);
    out.push_str("file://");
    for &b in bytes {
        if plain(b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Some(out)
}

/// The local path of a `file://` URI (`file:///p`, `file://localhost/p`). `None` for any
/// other URI, a bad escape or a NUL.
pub fn to_path(uri: &str) -> Option<PathBuf> {
    crate::wallpaper::local_path(uri)
}

/// A path option as the frontend sends it (`ay`, NUL-terminated): `None` when empty or not
/// absolute.
pub fn from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if bytes.is_empty() || !bytes.starts_with(b"/") || bytes.contains(&0) {
        return None;
    }
    Some(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let odd = PathBuf::from(OsString::from_vec(b"/tmp/a b/\xff%#?.txt".to_vec()));
        let uri = from_path(&odd).unwrap();
        assert_eq!(uri, "file:///tmp/a%20b/%FF%25%23%3F.txt");
        assert_eq!(to_path(&uri).unwrap(), odd);
        assert_eq!(from_path(Path::new("relative")), None);
        assert_eq!(from_bytes(b"/home/k\0"), Some(PathBuf::from("/home/k")));
        assert_eq!(from_bytes(b"\0"), None);
        assert_eq!(from_bytes(b"rel\0"), None);
        assert_eq!(from_bytes(b"/a\0b\0"), None);
    }
}
