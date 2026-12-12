//! Where `/proc` and `/sys` are, and small readers over them. Everything the sampler reads goes
//! through [`Roots`], so a test points it at a fixture tree.

use std::fs;
use std::path::{Path, PathBuf};

/// The trees the sampler reads.
#[derive(Debug, Clone)]
pub struct Roots {
    pub proc: PathBuf,
    pub sys: PathBuf,
    /// Where `passwd` is.
    pub etc: PathBuf,
}

impl Default for Roots {
    fn default() -> Self {
        Self {
            proc: "/proc".into(),
            sys: "/sys".into(),
            etc: "/etc".into(),
        }
    }
}

impl Roots {
    /// A fixture tree with `proc/`, `sys/` and `etc/` in it.
    pub fn under(dir: impl AsRef<Path>) -> Self {
        Self {
            proc: dir.as_ref().join("proc"),
            sys: dir.as_ref().join("sys"),
            etc: dir.as_ref().join("etc"),
        }
    }
}

/// A whole file as text, nothing when it is missing or unreadable.
pub(crate) fn read(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// A file as text, trimmed.
pub(crate) fn read_trim(path: impl AsRef<Path>) -> Option<String> {
    read(path).map(|s| s.trim().to_owned())
}

/// A file holding one number.
pub(crate) fn read_num<T: std::str::FromStr>(path: impl AsRef<Path>) -> Option<T> {
    read_trim(path)?.parse().ok()
}

/// The names in a directory, sorted.
pub(crate) fn list(dir: impl AsRef<Path>) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// `5` out of `card5`.
pub(crate) fn suffix_number(name: &str, prefix: &str) -> Option<u32> {
    let rest = name.strip_prefix(prefix)?;
    (!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        .then(|| rest.parse().ok())
        .flatten()
}
