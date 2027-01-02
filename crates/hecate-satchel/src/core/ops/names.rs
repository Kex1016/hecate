//! Names: "keep both" (`name (1).ext`) and relative link targets.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

/// Extensions that go together and stay together when a number is added
/// (`a.tar.gz` → `a (1).tar.gz`).
const DOUBLE: &[&[u8]] = &[b"tar"];

/// Splits a name into stem and extension (with its dot) the way "keep both" numbers it. A
/// leading dot is part of the stem (`.bashrc` has no extension), and folders have none.
pub fn split_for_numbering(name: &OsStr, is_dir: bool) -> (&[u8], &[u8]) {
    let b = name.as_bytes();
    if is_dir {
        return (b, b"");
    }
    let Some(dot) = b
        .iter()
        .rposition(|&c| c == b'.')
        .filter(|&d| d > 0 && d + 1 < b.len())
    else {
        return (b, b"");
    };
    let stem = &b[..dot];
    if let Some(prev) = stem.iter().rposition(|&c| c == b'.').filter(|&d| d > 0)
        && DOUBLE.contains(&&stem[prev + 1..])
    {
        return (&b[..prev], &b[prev..]);
    }
    (stem, &b[dot..])
}

/// The stem without a trailing ` (n)`, and n.
fn strip_number(stem: &[u8]) -> (&[u8], u64) {
    if stem.last() == Some(&b')')
        && let Some(open) = stem.iter().rposition(|&c| c == b'(')
        && open >= 1
        && stem[open - 1] == b' '
        && let Ok(n) = std::str::from_utf8(&stem[open + 1..stem.len() - 1])
            .unwrap_or("")
            .parse::<u64>()
    {
        return (&stem[..open - 1], n);
    }
    (stem, 0)
}

/// The first `name (n).ext` in `dir` that `exists` says is free, starting after the name's own
/// number (`a (2).txt` → `a (3).txt`). Stays within 255 bytes by shortening the stem.
pub fn keep_both(dir: &Path, name: &OsStr, is_dir: bool, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let (stem, ext) = split_for_numbering(name, is_dir);
    let (base, start) = strip_number(stem);
    let mut n = start + 1;
    loop {
        let suffix = format!(" ({n})");
        let mut base = base.to_vec();
        let room = 255usize.saturating_sub(suffix.len() + ext.len());
        if base.len() > room {
            base.truncate(room);
            // don't end inside a UTF-8 character
            while let Err(e) = std::str::from_utf8(&base) {
                if e.error_len().is_some() {
                    break; // not UTF-8 anyway
                }
                base.pop();
            }
        }
        let mut out = base;
        out.extend_from_slice(suffix.as_bytes());
        out.extend_from_slice(ext);
        let candidate = dir.join(OsString::from_vec(out));
        if !exists(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// `keep_both` against the filesystem (`lstat`).
pub fn keep_both_on_disk(dir: &Path, name: &OsStr, is_dir: bool) -> PathBuf {
    keep_both(dir, name, is_dir, |p| p.symlink_metadata().is_ok())
}

/// `name` in `dir` when nothing has it, else the next number.
pub fn free_on_disk(dir: &Path, name: &OsStr) -> PathBuf {
    let plain = dir.join(name);
    if plain.symlink_metadata().is_ok() {
        keep_both_on_disk(dir, name, false)
    } else {
        plain
    }
}

/// A name as a person reads it: valid UTF-8 as it is, other bytes as `\\xNN`, control characters
/// as `\\n`-style escapes, so a non-UTF-8 name still lists and can be told apart. Characters that
/// turn the text around (`\\u{202e}`) are escaped too, or a name could pass for another; joiners
/// and emoji selectors belong to real names and stay.
pub fn shown(name: &OsStr) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(name.len());
    for chunk in name.as_bytes().utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
                    let _ = write!(out, "\\u{{{:x}}}", c as u32);
                }
                c if c.is_control() => {
                    let _ = write!(out, "\\u{{{:x}}}", c as u32);
                }
                c => out.push(c),
            }
        }
        for b in chunk.invalid() {
            let _ = write!(out, "\\x{b:02x}");
        }
    }
    out
}

/// What a path goes by in a title: its last name, or all of it without one.
pub fn title(path: &Path) -> String {
    shown(path.file_name().unwrap_or(path.as_os_str()))
}

/// Lexically normalised: `.` dropped, `..` applied (no symlinks resolved).
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The relative path from folder `from` to `to` (both absolute), for relative symlinks.
pub fn relative(from: &Path, to: &Path) -> PathBuf {
    let from = normalize(from);
    let to = normalize(to);
    let common = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = PathBuf::new();
    for _ in from.components().skip(common) {
        out.push("..");
    }
    for c in to.components().skip(common) {
        out.push(c);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn kb(name: &str, is_dir: bool, taken: &[&str]) -> String {
        let taken: HashSet<PathBuf> = taken.iter().map(|t| Path::new("/d").join(t)).collect();
        keep_both(Path::new("/d"), OsStr::new(name), is_dir, |p| taken.contains(p))
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn numbering() {
        assert_eq!(kb("a.txt", false, &[]), "a (1).txt");
        assert_eq!(kb("a.txt", false, &["a (1).txt"]), "a (2).txt");
        assert_eq!(kb("a (2).txt", false, &[]), "a (3).txt");
        assert_eq!(kb("photos.tar.gz", false, &[]), "photos (1).tar.gz");
        assert_eq!(kb(".bashrc", false, &[]), ".bashrc (1)");
        assert_eq!(kb("v1.2", true, &[]), "v1.2 (1)");
        assert_eq!(kb("README", false, &[]), "README (1)");
        assert_eq!(kb("x (y)", false, &[]), "x (y) (1)");
        let long = "é".repeat(127) + ".txt"; // 254 + 4 bytes
        let out = kb(&long, false, &[]);
        assert!(out.len() <= 255 && out.ends_with(" (1).txt"), "{out}");
    }

    #[test]
    fn a_free_name_gets_no_number() {
        let d = tempfile::tempdir().unwrap();
        let name = OsStr::new("Pasted text.txt");
        assert_eq!(free_on_disk(d.path(), name), d.path().join(name));
        std::fs::write(d.path().join(name), "").unwrap();
        assert_eq!(free_on_disk(d.path(), name), d.path().join("Pasted text (1).txt"));
    }

    #[test]
    fn relative_paths() {
        assert_eq!(
            relative(Path::new("/a/b"), Path::new("/a/c/d")),
            PathBuf::from("../c/d")
        );
        assert_eq!(relative(Path::new("/a"), Path::new("/a/x")), PathBuf::from("x"));
        assert_eq!(
            relative(Path::new("/a/b/c"), Path::new("/x")),
            PathBuf::from("../../../x")
        );
        assert_eq!(
            relative(Path::new("/a/./b/../c"), Path::new("/a/c/f")),
            PathBuf::from("f")
        );
    }
}
