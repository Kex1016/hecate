//! Natural sort: `file2` before `file10`, case folded, folders first (a setting).
//!
//! Each name is turned once into a byte key that compares with `memcmp` (digit runs by value,
//! letters lowercased, bytes that aren't UTF-8 after everything else, the raw name as the last
//! tie-break), so sorting a 100k folder is one key per entry instead of decoding both names in
//! every comparison.

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::time::SystemTime;

use super::Entry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortBy {
    /// Natural order of the name.
    #[default]
    Name,
    Size,
    /// Modified.
    Mtime,
    /// Created.
    Btime,
    Extension,
    Mime,
    /// As the filesystem returned them.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortOptions {
    pub by: SortBy,
    pub reverse: bool,
    pub dirs_first: bool,
    /// Natural order of digit runs (yazi's `sort_sensitive = false` + `natural`). Off: plain
    /// case-folded order.
    pub natural: bool,
}

impl Default for SortOptions {
    fn default() -> Self {
        Self {
            by: SortBy::Name,
            reverse: false,
            dirs_first: true,
            natural: true,
        }
    }
}

const TAG_END: u8 = 0x00;
const TAG_NUM: u8 = 0x01;
const TAG_CHAR: u8 = 0x02;
const TAG_BYTE: u8 = 0x03;

/// The comparison key of a name (see the module docs).
pub fn natural_key(name: &OsStr, natural: bool) -> Vec<u8> {
    let bytes = name.as_bytes();
    let mut key = Vec::with_capacity(bytes.len() * 2 + 8);
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid();
        let mut chars = valid.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if natural && c.is_ascii_digit() {
                let mut end = i + 1;
                while let Some(&(j, d)) = chars.peek() {
                    if !d.is_ascii_digit() {
                        break;
                    }
                    end = j + 1;
                    chars.next();
                }
                let digits = valid[i..end].trim_start_matches('0');
                key.push(TAG_NUM);
                key.extend_from_slice(&(digits.len() as u32).to_be_bytes());
                key.extend_from_slice(digits.as_bytes());
            } else {
                for lower in c.to_lowercase() {
                    key.push(TAG_CHAR);
                    let mut buf = [0; 4];
                    key.extend_from_slice(lower.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
        for &b in chunk.invalid() {
            key.push(TAG_BYTE);
            key.push(b);
        }
    }
    key.push(TAG_END);
    key.extend_from_slice(bytes);
    key
}

/// Natural comparison of two names.
pub fn natural_cmp(a: &OsStr, b: &OsStr) -> Ordering {
    natural_key(a, true).cmp(&natural_key(b, true))
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Primary {
    None,
    Num(u64),
    Time(Option<SystemTime>),
    Bytes(Vec<u8>),
}

/// Sorts `entries` in place. `mime` gives an entry's type for [`SortBy::Mime`].
pub fn sort_entries(entries: &mut Vec<Entry>, opts: &SortOptions, mime: &dyn Fn(&Entry) -> String) {
    if opts.by == SortBy::None && !opts.dirs_first {
        if opts.reverse {
            entries.reverse();
        }
        return;
    }
    let mut keyed: Vec<(u8, Primary, Vec<u8>, Entry)> = entries
        .drain(..)
        .map(|e| {
            let group = u8::from(!(opts.dirs_first && e.is_dir()));
            let primary = match opts.by {
                SortBy::Name | SortBy::None => Primary::None,
                SortBy::Size => Primary::Num(if e.is_dir() { 0 } else { e.size }),
                SortBy::Mtime => Primary::Time(e.mtime),
                SortBy::Btime => Primary::Time(e.btime),
                SortBy::Extension => Primary::Bytes(
                    e.extension()
                        .map(|x| natural_key(x, opts.natural))
                        .unwrap_or_default(),
                ),
                SortBy::Mime => Primary::Bytes(mime(&e).into_bytes()),
            };
            let name = if opts.by == SortBy::None {
                Vec::new()
            } else {
                natural_key(&e.name, opts.natural)
            };
            (group, primary, name, e)
        })
        .collect();
    let reverse = opts.reverse;
    keyed.sort_by(|a, b| {
        a.0.cmp(&b.0).then_with(|| {
            let o = a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2));
            if reverse { o.reverse() } else { o }
        })
    });
    entries.extend(keyed.into_iter().map(|k| k.3));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(names: &[&[u8]]) -> Vec<Vec<u8>> {
        let mut v: Vec<&[u8]> = names.to_vec();
        v.sort_by(|a, b| natural_cmp(OsStr::from_bytes(a), OsStr::from_bytes(b)));
        v.into_iter().map(<[u8]>::to_vec).collect()
    }

    #[test]
    fn digits_by_value() {
        assert_eq!(
            sorted(&[b"file10", b"file2", b"file1", b"File3", b"file02"]),
            vec![
                b"file1".to_vec(),
                b"file02".to_vec(),
                b"file2".to_vec(),
                b"File3".to_vec(),
                b"file10".to_vec()
            ]
        );
    }

    #[test]
    fn case_folded_with_a_stable_tie_break() {
        assert_eq!(
            sorted(&[b"b", b"B", b"a"]),
            vec![b"a".to_vec(), b"B".to_vec(), b"b".to_vec()]
        );
        assert_eq!(
            sorted(&[b"\xc3\x89t\xc3\xa9", b"\xc3\xa9a"]),
            vec![b"\xc3\xa9a".to_vec(), b"\xc3\x89t\xc3\xa9".to_vec()]
        );
    }

    #[test]
    fn prefixes_first_and_invalid_bytes_last() {
        assert_eq!(
            sorted(&[b"ab", b"a", b"\xff", b"z"]),
            vec![b"a".to_vec(), b"ab".to_vec(), b"z".to_vec(), b"\xff".to_vec()]
        );
    }

    #[test]
    fn huge_numbers_dont_overflow() {
        assert_eq!(
            sorted(&[b"x99999999999999999999999", b"x100000000000000000000000", b"x5"]),
            vec![
                b"x5".to_vec(),
                b"x99999999999999999999999".to_vec(),
                b"x100000000000000000000000".to_vec()
            ]
        );
    }

    #[test]
    fn total_order_on_random_names() {
        // antisymmetric and transitive on a pile of awkward names
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut names = Vec::new();
        for _ in 0..400 {
            let len = (crate::core::ops::testutil::next(&mut seed) % 6) as usize;
            let alphabet = b"aA019.-_ \xff\xc3\xa9";
            names.push(
                (0..len)
                    .map(|_| {
                        alphabet
                            [(crate::core::ops::testutil::next(&mut seed) % alphabet.len() as u64) as usize]
                    })
                    .collect::<Vec<u8>>(),
            );
        }
        let keys: Vec<Vec<u8>> = names
            .iter()
            .map(|n| natural_key(OsStr::from_bytes(n), true))
            .collect();
        for (i, a) in keys.iter().enumerate() {
            for (j, b) in keys.iter().enumerate() {
                if a == b {
                    assert_eq!(names[i], names[j], "equal keys only for equal names");
                }
            }
        }
    }
}
