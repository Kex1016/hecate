//! Which files are archives, which of them Satchel can write, and what a name's extension asks
//! for when compressing.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

use super::ffi::{WriteFormat, filter, format};

/// What an archive name's extension says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameFormat {
    /// The extension, with its dot (`.tar.gz`).
    pub ext: &'static str,
    /// How to write one, when Satchel can.
    pub write: Option<(WriteFormat, i32)>,
}

const fn w(ext: &'static str, f: WriteFormat, c: i32) -> NameFormat {
    NameFormat {
        ext,
        write: Some((f, c)),
    }
}

const fn r(ext: &'static str) -> NameFormat {
    NameFormat { ext, write: None }
}

/// Longest first, so `.tar.gz` wins over `.gz`.
const NAMES: &[NameFormat] = &[
    w(".tar.gz", WriteFormat::Tar, filter::GZIP),
    w(".tar.xz", WriteFormat::Tar, filter::XZ),
    w(".tar.zst", WriteFormat::Tar, filter::ZSTD),
    w(".tar.bz2", WriteFormat::Tar, filter::BZIP2),
    w(".tar.lz4", WriteFormat::Tar, filter::LZ4),
    r(".tar.lzma"),
    r(".tar.lz"),
    w(".tgz", WriteFormat::Tar, filter::GZIP),
    w(".txz", WriteFormat::Tar, filter::XZ),
    w(".tzst", WriteFormat::Tar, filter::ZSTD),
    w(".tbz2", WriteFormat::Tar, filter::BZIP2),
    w(".tbz", WriteFormat::Tar, filter::BZIP2),
    w(".tar", WriteFormat::Tar, filter::NONE),
    w(".zip", WriteFormat::Zip, filter::NONE),
    w(".7z", WriteFormat::SevenZip, filter::NONE),
    w(".cpio", WriteFormat::Cpio, filter::NONE),
    r(".rar"),
    r(".iso"),
    r(".deb"),
    r(".rpm"),
    r(".jar"),
    r(".apk"),
    r(".cbz"),
    r(".cbr"),
    r(".cb7"),
    r(".xpi"),
];

/// The archive format a name's extension names (case doesn't matter).
pub fn from_name(name: &OsStr) -> Option<NameFormat> {
    let lower = name.as_bytes().to_ascii_lowercase();
    NAMES
        .iter()
        .find(|f| lower.len() > f.ext.len() && lower.ends_with(f.ext.as_bytes()))
        .copied()
}

/// A name Satchel opens as a folder.
pub fn is_archive_name(name: &OsStr) -> bool {
    from_name(name).is_some()
}

/// MIME types Satchel opens as folders (the shared mime database's names and aliases).
pub const MIME_TYPES: &[&str] = &[
    "application/zip",
    "application/x-zip-compressed",
    "application/x-tar",
    "application/x-compressed-tar",
    "application/x-xz-compressed-tar",
    "application/x-zstd-compressed-tar",
    "application/x-bzip2-compressed-tar",
    "application/x-bzip-compressed-tar",
    "application/x-lz4-compressed-tar",
    "application/x-lzma-compressed-tar",
    "application/x-7z-compressed",
    "application/vnd.rar",
    "application/x-rar",
    "application/x-rar-compressed",
    "application/x-iso9660-image",
    "application/x-cd-image",
    "application/x-cpio",
    "application/vnd.debian.binary-package",
    "application/x-deb",
    "application/x-rpm",
    "application/x-java-archive",
    "application/vnd.android.package-archive",
    "application/vnd.comicbook+zip",
    "application/vnd.comicbook-rar",
];

pub fn is_archive_mime(mime: &str) -> bool {
    MIME_TYPES.contains(&mime)
}

/// The name without its archive extension (`photos.tar.gz` → `photos`), for "extract here".
pub fn stem(name: &OsStr) -> OsString {
    match from_name(name) {
        Some(f) => OsStr::from_bytes(&name.as_bytes()[..name.len() - f.ext.len()]).to_os_string(),
        None => name.to_os_string(),
    }
}

/// How to write an archive like one that was read, if Satchel can: zip, 7z, cpio and tar
/// (plain or with one of the compressions it writes). rar, iso, ar (deb) and rpm stay read
/// only.
pub fn writable_like(family: i32, filters: &[i32]) -> Option<(WriteFormat, i32)> {
    let f = match family & format::BASE_MASK {
        format::ZIP => WriteFormat::Zip,
        format::SEVEN_ZIP => WriteFormat::SevenZip,
        format::TAR => WriteFormat::Tar,
        format::CPIO => WriteFormat::Cpio,
        _ => return None,
    };
    let c = match filters {
        [] => filter::NONE,
        [c @ (filter::GZIP | filter::BZIP2 | filter::XZ | filter::ZSTD | filter::LZ4)] => *c,
        _ => return None,
    };
    // zip and 7z compress inside; a compressed zip is not something we'd write back
    if matches!(f, WriteFormat::Zip | WriteFormat::SevenZip) && c != filter::NONE {
        return None;
    }
    Some((f, c))
}

/// libarchive options for a compression level (`level` is clamped to what the format takes).
pub fn level_options(format: WriteFormat, filter_code: i32, level: Option<u32>) -> Vec<String> {
    let Some(level) = level else { return vec![] };
    let (module, max) = match (format, filter_code) {
        (WriteFormat::Zip, _) => ("zip", 9),
        (WriteFormat::SevenZip, _) => ("7zip", 9),
        (_, filter::GZIP) => ("gzip", 9),
        (_, filter::BZIP2) => ("bzip2", 9),
        (_, filter::XZ) => ("xz", 9),
        (_, filter::ZSTD) => ("zstd", 19),
        (_, filter::LZ4) => ("lz4", 9),
        _ => return vec![],
    };
    let min = if module == "zstd" || module == "lz4" || module == "bzip2" || module == "gzip" {
        1
    } else {
        0
    };
    vec![format!("{module}:compression-level={}", level.clamp(min, max))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let f = from_name(OsStr::new("Photos.TAR.GZ")).unwrap();
        assert_eq!(f.ext, ".tar.gz");
        assert_eq!(f.write, Some((WriteFormat::Tar, filter::GZIP)));
        assert_eq!(from_name(OsStr::new("a.rar")).unwrap().write, None);
        assert!(from_name(OsStr::new(".zip")).is_none());
        assert!(from_name(OsStr::new("notes.txt")).is_none());
        assert_eq!(stem(OsStr::new("photos.tar.zst")), OsString::from("photos"));
        assert_eq!(stem(OsStr::new("a.b.zip")), OsString::from("a.b"));
    }

    #[test]
    fn what_can_be_written_back() {
        assert!(writable_like(format::ZIP, &[]).is_some());
        assert!(writable_like(format::TAR | 1, &[filter::ZSTD]).is_some());
        assert!(writable_like(format::RAR, &[]).is_none());
        assert!(writable_like(format::ISO9660, &[]).is_none());
        assert!(writable_like(format::AR, &[]).is_none());
        assert!(writable_like(format::TAR, &[filter::GZIP, filter::XZ]).is_none());
        assert!(writable_like(format::CPIO, &[8]).is_none());
    }
}
