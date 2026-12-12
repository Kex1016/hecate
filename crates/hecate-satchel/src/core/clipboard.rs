//! The file clipboard, the way other apps read and write it.
//!
//! Satchel's `y`/`x` put files on the Wayland clipboard in every format the usual file
//! managers read (F0 and X0 checked Dolphin, Nautilus, Thunar and Firefox):
//!
//! - `x-special/gnome-copied-files`: `copy` or `cut`, then one URI per line (GTK, Nautilus,
//!   Thunar);
//! - `text/uri-list`: one URI per line, CRLF (everyone);
//! - `application/x-kde-cutselection`: `1` for cut, `0` for copy (Dolphin);
//! - `text/plain`: the paths, one per line (terminals, text fields).
//!
//! Reading prefers GNOME's format (it carries the operation), then the URI list with KDE's
//! flag. The Wayland side (offers, pipes) is F2a's; this module only turns paths into bytes
//! and back. URIs percent-encode every byte that isn't unreserved, so names that aren't UTF-8
//! survive the trip.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode, percent_encode};

pub const GNOME: &str = "x-special/gnome-copied-files";
pub const URI_LIST: &str = "text/uri-list";
pub const KDE_CUT: &str = "application/x-kde-cutselection";
pub const TEXT: &str = "text/plain";
pub const TEXT_UTF8: &str = "text/plain;charset=utf-8";
pub const UTF8_STRING: &str = "UTF8_STRING";

/// What we offer, in order of preference.
pub const OFFER: &[&str] = &[GNOME, URI_LIST, KDE_CUT, TEXT_UTF8, TEXT, UTF8_STRING];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipOp {
    Copy,
    Cut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipFiles {
    pub op: ClipOp,
    pub paths: Vec<PathBuf>,
}

/// RFC 3986 unreserved characters and `/` stay; everything else is `%XX`.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// `file:///path` for an absolute path.
pub fn file_uri(path: &Path) -> String {
    format!("file://{}", percent_encode(path.as_os_str().as_bytes(), PATH))
}

/// The path of a `file:` URI: `file:///p`, `file://localhost/p`, or `file://<this host>/p`.
pub fn uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.trim().strip_prefix("file://")?;
    let (host, path) = match rest.find('/') {
        Some(0) => ("", rest),
        Some(i) => (&rest[..i], &rest[i..]),
        None => return None,
    };
    if !host.is_empty() && host != "localhost" && Some(host) != hostname().as_deref() {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let bytes: Vec<u8> = percent_decode(path.as_bytes()).collect();
    Some(PathBuf::from(OsStr::from_bytes(&bytes)))
}

fn hostname() -> Option<String> {
    rustix::system::uname()
        .nodename()
        .to_str()
        .ok()
        .map(str::to_owned)
}

impl ClipFiles {
    pub fn new(op: ClipOp, paths: Vec<PathBuf>) -> Self {
        Self { op, paths }
    }

    /// The bytes for one of the [`OFFER`] types.
    pub fn encode(&self, mime: &str) -> Option<Vec<u8>> {
        let uris = || self.paths.iter().map(|p| file_uri(p));
        Some(match mime {
            GNOME => {
                let mut s = String::from(match self.op {
                    ClipOp::Copy => "copy",
                    ClipOp::Cut => "cut",
                });
                for u in uris() {
                    s.push('\n');
                    s.push_str(&u);
                }
                s.into_bytes()
            }
            URI_LIST => uris()
                .flat_map(|u| [u, "\r\n".to_owned()])
                .collect::<String>()
                .into_bytes(),
            KDE_CUT => match self.op {
                ClipOp::Cut => b"1".to_vec(),
                ClipOp::Copy => b"0".to_vec(),
            },
            TEXT | TEXT_UTF8 | UTF8_STRING => {
                let mut out = Vec::new();
                for (i, p) in self.paths.iter().enumerate() {
                    if i > 0 {
                        out.push(b'\n');
                    }
                    out.extend_from_slice(p.as_os_str().as_bytes());
                }
                out
            }
            _ => return None,
        })
    }

    /// Reads files from a clipboard (or a drop) that offers `offered`. `read` fetches one type's
    /// bytes. Returns `None` when there are no files (text or an image: "paste as file").
    pub fn decode(offered: &[String], mut read: impl FnMut(&str) -> Option<Vec<u8>>) -> Option<Self> {
        let has = |m: &str| offered.iter().any(|o| o == m);
        if has(GNOME)
            && let Some(bytes) = read(GNOME)
            && let Some(files) = Self::parse_gnome(&bytes)
        {
            return Some(files);
        }
        if has(URI_LIST)
            && let Some(bytes) = read(URI_LIST)
        {
            let paths = parse_uri_list(&bytes);
            if !paths.is_empty() {
                let cut = has(KDE_CUT) && read(KDE_CUT).is_some_and(|b| b.trim_ascii() == b"1");
                return Some(Self {
                    op: if cut { ClipOp::Cut } else { ClipOp::Copy },
                    paths,
                });
            }
        }
        None
    }

    pub fn parse_gnome(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut lines = text.lines();
        let op = match lines.next()?.trim() {
            "copy" => ClipOp::Copy,
            "cut" => ClipOp::Cut,
            _ => return None,
        };
        let paths: Vec<PathBuf> = lines.filter_map(uri_path).collect();
        (!paths.is_empty()).then_some(Self { op, paths })
    }
}

/// The `file:` paths of a `text/uri-list` (comments and other schemes skipped).
pub fn parse_uri_list(bytes: &[u8]) -> Vec<PathBuf> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(uri_path)
        .collect()
}

/// For "paste as file" (`p` with text or an image and no files): the name to suggest for a
/// clipboard that offers `offered`, and the type to read. Images first (a screenshot), then
/// text.
pub fn paste_as_file(offered: &[String]) -> Option<(&'static str, String)> {
    const IMAGES: &[(&str, &str)] = &[
        ("image/png", "Pasted image.png"),
        ("image/jpeg", "Pasted image.jpg"),
        ("image/webp", "Pasted image.webp"),
        ("image/gif", "Pasted image.gif"),
        ("image/avif", "Pasted image.avif"),
        ("image/bmp", "Pasted image.bmp"),
        ("image/svg+xml", "Pasted image.svg"),
    ];
    for (mime, name) in IMAGES {
        if offered.iter().any(|o| o == mime) {
            return Some((name, (*mime).to_owned()));
        }
    }
    [TEXT_UTF8, TEXT, UTF8_STRING, "TEXT", "STRING"]
        .iter()
        .find(|m| offered.iter().any(|o| o == *m))
        .map(|m| ("Pasted text.txt", (*m).to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(types: &[&str]) -> Vec<String> {
        types.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn round_trips_every_format_with_awkward_names() {
        let paths = vec![
            PathBuf::from("/home/d/My File (1).txt"),
            PathBuf::from(OsStr::from_bytes(b"/tmp/caf\xe9/%20#?.bin")),
            PathBuf::from("/tmp/日本語"),
        ];
        let clip = ClipFiles::new(ClipOp::Cut, paths.clone());
        let gnome = clip.encode(GNOME).unwrap();
        assert!(gnome.starts_with(b"cut\nfile:///home/d/My%20File%20%281%29.txt\n"));
        assert_eq!(ClipFiles::parse_gnome(&gnome).unwrap(), clip);
        let list = clip.encode(URI_LIST).unwrap();
        assert_eq!(parse_uri_list(&list), paths);
        assert_eq!(clip.encode(KDE_CUT).unwrap(), b"1");
        // reading as Dolphin offers it: uri-list + the KDE flag
        let back = ClipFiles::decode(&offered(&[URI_LIST, KDE_CUT]), |m| clip.encode(m)).unwrap();
        assert_eq!(back, clip);
        // GNOME's format wins when both are there
        let copy = ClipFiles::new(ClipOp::Copy, paths.clone());
        let back = ClipFiles::decode(&offered(&[URI_LIST, GNOME, KDE_CUT]), |m| {
            if m == KDE_CUT {
                Some(b"1".to_vec())
            } else {
                copy.encode(m)
            }
        })
        .unwrap();
        assert_eq!(back.op, ClipOp::Copy);
    }

    #[test]
    fn reads_what_others_write() {
        // Dolphin writes file:/// with UTF-8 percent-encoded; Firefox may send comments
        let list = b"# from firefox\r\nfile:///home/d/a%20b\r\nhttps://example.com/x\r\nfile://localhost/etc/hosts\r\n";
        assert_eq!(
            parse_uri_list(list),
            vec![PathBuf::from("/home/d/a b"), PathBuf::from("/etc/hosts")]
        );
        assert_eq!(uri_path("file://otherhost.invalid/x"), None);
        assert_eq!(uri_path("file:///a?query#frag"), Some(PathBuf::from("/a")));
        assert!(ClipFiles::decode(&offered(&[TEXT]), |_| Some(b"hello".to_vec())).is_none());
    }

    #[test]
    fn paste_as_file_names() {
        assert_eq!(
            paste_as_file(&offered(&[TEXT, "image/png"])).unwrap().0,
            "Pasted image.png"
        );
        assert_eq!(
            paste_as_file(&offered(&[TEXT_UTF8])).unwrap(),
            ("Pasted text.txt", TEXT_UTF8.to_owned())
        );
        assert!(paste_as_file(&offered(&["application/x-thing"])).is_none());
    }
}
