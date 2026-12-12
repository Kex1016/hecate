//! Filtering the current folder as you type (`f`), finding in it (`/`, `n`) and jumping among
//! the matches.

use std::ffi::OsStr;

/// A literal, smart-case substring match on file names (names that aren't UTF-8 are matched on
/// their lossy form).
#[derive(Clone, Debug)]
pub struct NameFilter {
    needle: String,
    insensitive: bool,
}

impl NameFilter {
    /// `smart`: case is ignored unless the input has a capital. `insensitive` forces it off.
    /// With neither, case matters.
    pub fn new(input: &str, smart: bool, insensitive: bool) -> NameFilter {
        let insensitive = insensitive || (smart && !input.chars().any(char::is_uppercase));
        NameFilter {
            needle: if insensitive {
                input.to_lowercase()
            } else {
                input.to_string()
            },
            insensitive,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.needle.is_empty()
    }

    pub fn is_match(&self, name: &OsStr) -> bool {
        if self.needle.is_empty() {
            return true;
        }
        let n = name.to_string_lossy();
        if self.insensitive {
            n.to_lowercase().contains(&self.needle)
        } else {
            n.contains(&self.needle)
        }
    }
}

/// The index of the next entry for which `is_match` holds, moving from `cursor` (exclusive)
/// forward or backward and wrapping round; `None` if nothing else matches. If only the
/// cursor's own entry matches it is returned, so `n` with one match stays put.
pub fn next_match(
    len: usize,
    cursor: usize,
    forward: bool,
    is_match: impl Fn(usize) -> bool,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    for step in 1..=len {
        let i = if forward {
            (cursor + step) % len
        } else {
            (cursor + len - step % len) % len
        };
        if is_match(i) {
            return Some(i);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn smart_case() {
        let f = NameFilter::new("read", true, false);
        assert!(f.is_match("README.md".as_ref()) && f.is_match("readme".as_ref()));
        let f = NameFilter::new("Read", true, false);
        assert!(!f.is_match("README.md".as_ref()) && f.is_match("Readme".as_ref()));
        let f = NameFilter::new("Read", true, true);
        assert!(f.is_match("readme".as_ref()), "forced insensitive");
        let f = NameFilter::new("read", false, false);
        assert!(!f.is_match("README".as_ref()), "case matters");
        assert!(NameFilter::new("", true, false).is_match("x".as_ref()));
        assert!(NameFilter::new("", true, false).is_empty());
    }

    #[test]
    fn regex_characters_are_literal() {
        let f = NameFilter::new("a.b", true, false);
        assert!(f.is_match("xa.bx".as_ref()) && !f.is_match("xaxbx".as_ref()));
        assert!(NameFilter::new("(", true, false).is_match("f(x)".as_ref()));
    }

    #[test]
    fn non_utf8_names() {
        let f = NameFilter::new("caf", true, false);
        assert!(f.is_match(OsStr::from_bytes(b"caf\xe9")));
    }

    #[test]
    fn jumping_wraps() {
        let m = |hits: &'static [usize]| move |i: usize| hits.contains(&i);
        assert_eq!(next_match(10, 2, true, m(&[1, 5, 8])), Some(5));
        assert_eq!(next_match(10, 8, true, m(&[1, 5, 8])), Some(1));
        assert_eq!(next_match(10, 5, false, m(&[1, 5, 8])), Some(1));
        assert_eq!(next_match(10, 1, false, m(&[1, 5, 8])), Some(8));
        assert_eq!(next_match(10, 5, true, m(&[5])), Some(5));
        assert_eq!(next_match(10, 5, true, m(&[])), None);
        assert_eq!(next_match(0, 0, true, m(&[0])), None);
        assert_eq!(next_match(1, 0, false, m(&[0])), Some(0));
    }
}
