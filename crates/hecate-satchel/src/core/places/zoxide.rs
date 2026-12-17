//! zoxide's database, read directly: no `zoxide` process (plan, part 8: builtins over external
//! apps). The file is `db.zo`: a little-endian u32 version (3), then a u64 count and for each
//! folder a u64-length path, an f64 rank and a u64 last-access time, all fixed width.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::core::config::Dirs;

const VERSION: u32 = 3;
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;
/// zoxide refuses a database larger than this.
const MAX_BYTES: u64 = 32 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub rank: f64,
    pub last_accessed: u64,
}

impl Entry {
    /// zoxide's "frecency": the rank, weighted by how long ago the folder was last used.
    pub fn score(&self, now: u64) -> f64 {
        let age = now.saturating_sub(self.last_accessed);
        let w = if age < HOUR {
            4.0
        } else if age < DAY {
            2.0
        } else if age < WEEK {
            0.5
        } else {
            0.25
        };
        self.rank * w
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Missing,
    Corrupt(&'static str),
    Version(u32),
    TooLarge,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Missing => write!(f, "no zoxide database"),
            Error::Corrupt(w) => write!(f, "zoxide database is corrupt: {w}"),
            Error::Version(v) => write!(f, "zoxide database version {v} is not supported (3)"),
            Error::TooLarge => write!(f, "zoxide database is too large"),
        }
    }
}

impl std::error::Error for Error {}

/// `$_ZO_DATA_DIR/db.zo`, else `$XDG_DATA_HOME/zoxide/db.zo`.
pub fn db_path(dirs: &Dirs, env: &dyn Fn(&str) -> Option<OsString>) -> PathBuf {
    match env("_ZO_DATA_DIR").map(PathBuf::from).filter(|p| p.is_absolute()) {
        Some(d) => d.join("db.zo"),
        None => dirs.data.join("zoxide/db.zo"),
    }
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Entry>, Error> {
    struct R<'a>(&'a [u8]);
    impl<'a> R<'a> {
        fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
            if self.0.len() < n {
                return Err(Error::Corrupt("ends early"));
            }
            let (a, b) = self.0.split_at(n);
            self.0 = b;
            Ok(a)
        }
        fn u64(&mut self) -> Result<u64, Error> {
            Ok(u64::from_le_bytes(self.take(8)?.try_into().expect("8 bytes")))
        }
    }
    let mut r = R(bytes);
    let v = u32::from_le_bytes(r.take(4)?.try_into().expect("4 bytes"));
    if v != VERSION {
        return Err(Error::Version(v));
    }
    let n = r.u64()?;
    // Each entry is at least 24 bytes: a count that can't fit is corrupt, not a reason to
    // allocate.
    if n > (r.0.len() / 24) as u64 {
        return Err(Error::Corrupt("count is larger than the file"));
    }
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let len = r.u64()?;
        if len > r.0.len() as u64 {
            return Err(Error::Corrupt("path is longer than the file"));
        }
        let path =
            std::str::from_utf8(r.take(len as usize)?).map_err(|_| Error::Corrupt("path is not UTF-8"))?;
        let rank = f64::from_bits(r.u64()?);
        let last = r.u64()?;
        if !rank.is_finite() {
            return Err(Error::Corrupt("rank is not a number"));
        }
        out.push(Entry {
            path: PathBuf::from(path),
            rank,
            last_accessed: last,
        });
    }
    Ok(out)
}

pub fn load(path: &Path) -> Result<Vec<Entry>, Error> {
    let meta = std::fs::metadata(path).map_err(|_| Error::Missing)?;
    if meta.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    parse(&std::fs::read(path).map_err(|_| Error::Missing)?)
}

/// Does a folder match the keywords the way zoxide's `query` does: all of them, in order, and
/// the last one in the last component of the path. Case is ignored.
pub fn matches(path: &str, keywords: &[String]) -> bool {
    let hay = path.to_lowercase();
    let kws: Vec<String> = keywords.iter().map(|k| k.to_lowercase()).collect();
    let Some((last, rest)) = kws.split_last() else {
        return true;
    };
    let comp_start = hay.trim_end_matches('/').rfind('/').map(|i| i + 1).unwrap_or(0);
    let comp_end = hay.trim_end_matches('/').len();
    let Some(at) = hay[comp_start..comp_end].rfind(last.as_str()) else {
        return false;
    };
    let mut from = 0;
    let before = &hay[..comp_start + at];
    for k in rest {
        match before[from..].find(k.as_str()) {
            Some(i) => from += i + k.len(),
            None => return false,
        }
    }
    true
}

/// Folders matching `keywords`, best first, as `zoxide query` ranks them; `exists` drops folders
/// that are gone.
pub fn query(entries: &[Entry], keywords: &[String], now: u64, exists: impl Fn(&Path) -> bool) -> Vec<Entry> {
    let mut v: Vec<(f64, &Entry)> = entries
        .iter()
        .filter(|e| e.path.to_str().is_some_and(|p| matches(p, keywords)))
        .map(|e| (e.score(now), e))
        .collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v.into_iter()
        .map(|(_, e)| e)
        .filter(|e| exists(&e.path))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn encode(entries: &[(&str, f64, u64)]) -> Vec<u8> {
        let mut b = VERSION.to_le_bytes().to_vec();
        b.extend((entries.len() as u64).to_le_bytes());
        for (p, r, t) in entries {
            b.extend((p.len() as u64).to_le_bytes());
            b.extend(p.as_bytes());
            b.extend(r.to_le_bytes());
            b.extend(t.to_le_bytes());
        }
        b
    }

    fn kw(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn parses_the_format() {
        let b = encode(&[("/home/u/code", 12.5, 1000), ("/tmp", 1.0, 5)]);
        let e = parse(&b).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].path, Path::new("/home/u/code"));
        assert_eq!(e[0].rank, 12.5);
        assert_eq!(e[1].last_accessed, 5);
        assert_eq!(parse(&encode(&[])).unwrap(), vec![]);
    }

    #[test]
    fn rejects_bad_files_without_panicking() {
        assert_eq!(parse(&[]), Err(Error::Corrupt("ends early")));
        let mut b = encode(&[("/a", 1.0, 1)]);
        b[0] = 2;
        assert_eq!(parse(&b), Err(Error::Version(2)));
        let good = encode(&[("/a", 1.0, 1)]);
        for cut in 0..good.len() {
            assert!(parse(&good[..cut]).is_err(), "cut at {cut}");
        }
        // A huge count must not allocate.
        let mut b = VERSION.to_le_bytes().to_vec();
        b.extend(u64::MAX.to_le_bytes());
        assert!(matches!(parse(&b), Err(Error::Corrupt(_))));
        // A path that claims to be longer than the file.
        let mut b = encode(&[("/a", 1.0, 1)]);
        b[12..20].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(matches!(parse(&b), Err(Error::Corrupt(_))));
        // NaN rank.
        let b = encode(&[("/a", f64::NAN, 1)]);
        assert!(matches!(parse(&b), Err(Error::Corrupt(_))));
        // Not UTF-8.
        let mut b = encode(&[("/a", 1.0, 1)]);
        b[20] = 0xff;
        assert!(matches!(parse(&b), Err(Error::Corrupt(_))));
    }

    #[test]
    fn frecency_weights() {
        let e = |t| Entry {
            path: "/a".into(),
            rank: 8.0,
            last_accessed: t,
        };
        let now = 10 * WEEK;
        assert_eq!(e(now - 10).score(now), 32.0);
        assert_eq!(e(now - 2 * HOUR).score(now), 16.0);
        assert_eq!(e(now - 2 * DAY).score(now), 4.0);
        assert_eq!(e(now - 2 * WEEK).score(now), 2.0);
        assert_eq!(e(now + 99).score(now), 32.0, "a future time counts as just now");
    }

    #[test]
    fn keyword_matching_follows_zoxide() {
        assert!(matches("/home/u/projects/hecate", &kw("hecate")));
        assert!(matches("/home/u/projects/hecate", &kw("proj hec")));
        assert!(matches("/home/u/Projects/Hecate", &kw("PROJ hec")));
        // The last keyword must be in the last component.
        assert!(!matches("/home/u/hecate/src", &kw("hecate")));
        assert!(matches("/home/u/hecate/src", &kw("hecate src")));
        // Keywords must come in order.
        assert!(!matches("/home/u/projects/hecate", &kw("hecate proj")));
        assert!(matches("/anything", &[]));
        assert!(matches("/trailing/slash/", &kw("slash")));
    }

    #[test]
    fn query_ranks_by_frecency_and_drops_the_missing() {
        let now = 10 * WEEK;
        let e = vec![
            Entry {
                path: "/a/code".into(),
                rank: 1.0,
                last_accessed: now,
            },
            Entry {
                path: "/b/code".into(),
                rank: 50.0,
                last_accessed: now - 3 * WEEK,
            },
            Entry {
                path: "/c/code".into(),
                rank: 100.0,
                last_accessed: now,
            },
            Entry {
                path: "/d/other".into(),
                rank: 999.0,
                last_accessed: now,
            },
        ];
        let got: Vec<_> = query(&e, &kw("code"), now, |p| p != Path::new("/c/code"))
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(got, [PathBuf::from("/b/code"), PathBuf::from("/a/code")]);
    }

    #[test]
    fn load_from_disk_and_paths() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        assert_eq!(db_path(&d, &|_| None), d.data.join("zoxide/db.zo"));
        assert_eq!(
            db_path(&d, &|k| (k == "_ZO_DATA_DIR").then(|| OsString::from("/custom"))),
            Path::new("/custom/db.zo")
        );
        let p = d.data.join("zoxide/db.zo");
        assert_eq!(load(&p), Err(Error::Missing));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, encode(&[("/x", 2.0, 3)])).unwrap();
        assert_eq!(load(&p).unwrap().len(), 1);
    }
}
