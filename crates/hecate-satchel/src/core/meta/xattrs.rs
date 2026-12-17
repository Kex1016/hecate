use std::ffi::OsStr;
use std::io;
use std::path::Path;

const TAGS: &str = "user.xdg.tags";
const COMMENT: &str = "user.xdg.comment";
const RATING: &str = "user.baloo.rating";

/// A star rating, 0 to 5. Baloo stores twice that (so half stars can exist); half stars read
/// as the star below.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rating(u8);

impl Rating {
    pub const NONE: Rating = Rating(0);

    /// `stars` is clamped to 5.
    pub fn stars(stars: u8) -> Rating {
        Rating(stars.min(5))
    }

    pub fn get(self) -> u8 {
        self.0
    }

    fn to_baloo(self) -> String {
        (u16::from(self.0) * 2).to_string()
    }

    fn from_baloo(raw: &[u8]) -> Rating {
        let n = std::str::from_utf8(raw)
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok());
        Rating::stars((n.unwrap_or(0).min(10) / 2) as u8)
    }
}

/// What a file carries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub tags: Vec<String>,
    pub comment: Option<String>,
    pub rating: Rating,
}

impl Meta {
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.comment.is_none() && self.rating == Rating::NONE
    }
}

/// True when the file system cannot hold user xattrs.
pub fn is_unsupported(e: &io::Error) -> bool {
    // EOPNOTSUPP, ENOSYS
    e.kind() == io::ErrorKind::Unsupported || matches!(e.raw_os_error(), Some(95 | 38))
}

fn get(path: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    match xattr::get_deref(path, name) {
        Ok(v) => Ok(v),
        // No such attribute is Ok(None) already; these mean this file can't have any.
        Err(e) if is_unsupported(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn put(path: &Path, name: &str, value: Option<&[u8]>) -> io::Result<()> {
    let r = match value {
        Some(v) => xattr::set_deref(path, name, v),
        None => match xattr::remove_deref(path, name) {
            // Removing what isn't there is what was asked for.
            Err(e) if e.raw_os_error() == Some(61) => Ok(()), // ENODATA
            r => r,
        },
    };
    r.map_err(|e| {
        if is_unsupported(&e) {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "this file system can't store tags and ratings",
            )
        } else {
            e
        }
    })
}

fn clean_tag(t: &str) -> String {
    t.replace(',', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Tags from `a,b,c`, trimmed, without empties or repeats.
fn parse_tags(raw: &[u8]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in String::from_utf8_lossy(raw).split(',') {
        let t = t.trim();
        if !t.is_empty() && !out.iter().any(|o| o == t) {
            out.push(t.to_string());
        }
    }
    out
}

/// What `path` carries (symlinks are followed). Never fails for want of xattr support.
pub fn read(path: &Path) -> io::Result<Meta> {
    // A missing file is an error everywhere: some sandboxes refuse the xattr calls before they
    // look at the path, which would make it read as a file with nothing on it.
    std::fs::metadata(path)?;
    let tags = get(path, TAGS)?.map(|v| parse_tags(&v)).unwrap_or_default();
    let comment = get(path, COMMENT)?
        .map(|v| String::from_utf8_lossy(&v).into_owned())
        .filter(|c| !c.is_empty());
    let rating = get(path, RATING)?
        .map(|v| Rating::from_baloo(&v))
        .unwrap_or_default();
    Ok(Meta {
        tags,
        comment,
        rating,
    })
}

/// `read` for a listing: one result per path, an unreadable file counting as having none.
pub fn read_many<P: AsRef<OsStr>>(paths: &[P]) -> Vec<Meta> {
    paths
        .iter()
        .map(|p| read(Path::new(p)).unwrap_or_default())
        .collect()
}

/// Replaces the tags. Commas are not allowed in a tag (they separate them) and become spaces;
/// no tags removes the attribute.
pub fn set_tags(path: &Path, tags: &[String]) -> io::Result<()> {
    let mut clean: Vec<String> = Vec::new();
    for t in tags.iter().map(|t| clean_tag(t)) {
        if !t.is_empty() && !clean.contains(&t) {
            clean.push(t);
        }
    }
    let joined = clean.join(",");
    put(
        path,
        TAGS,
        if clean.is_empty() {
            None
        } else {
            Some(joined.as_bytes())
        },
    )
}

/// Adds a tag unless the file has it. Returns the tags after.
pub fn add_tag(path: &Path, tag: &str) -> io::Result<Vec<String>> {
    let mut tags = read(path)?.tags;
    let t = clean_tag(tag);
    if !t.is_empty() && !tags.contains(&t) {
        tags.push(t);
        set_tags(path, &tags)?;
    }
    Ok(tags)
}

/// Removes a tag. Returns the tags after.
pub fn remove_tag(path: &Path, tag: &str) -> io::Result<Vec<String>> {
    let mut tags = read(path)?.tags;
    let before = tags.len();
    tags.retain(|t| t != tag.trim());
    if tags.len() != before {
        set_tags(path, &tags)?;
    }
    Ok(tags)
}

/// An empty comment removes it.
pub fn set_comment(path: &Path, comment: &str) -> io::Result<()> {
    let c = comment.trim();
    put(
        path,
        COMMENT,
        if c.is_empty() { None } else { Some(c.as_bytes()) },
    )
}

/// No rating removes the attribute.
pub fn set_rating(path: &Path, rating: Rating) -> io::Result<()> {
    let raw = rating.to_baloo();
    put(
        path,
        RATING,
        if rating == Rating::NONE {
            None
        } else {
            Some(raw.as_bytes())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file to put attributes on, or None where the sandbox's file system can't (the test
    /// is then skipped, not failed).
    fn file() -> Option<(tempfile::TempDir, std::path::PathBuf)> {
        for base in [std::env::temp_dir(), std::env::current_dir().unwrap()] {
            let d = tempfile::tempdir_in(base).unwrap();
            let p = d.path().join("f");
            std::fs::write(&p, b"x").unwrap();
            if xattr::set(&p, "user.hecate.probe", b"1").is_ok() {
                return Some((d, p));
            }
        }
        eprintln!("no user xattrs here: skipped");
        None
    }

    #[test]
    fn parsing_never_needs_a_file_system() {
        assert_eq!(parse_tags(b"a, b,,a,c d"), ["a", "b", "c d"]);
        assert!(parse_tags(b"").is_empty());
        assert_eq!(Rating::from_baloo(b"10"), Rating::stars(5));
        assert_eq!(
            Rating::from_baloo(b"7"),
            Rating::stars(3),
            "half stars round down"
        );
        assert_eq!(Rating::from_baloo(b"99"), Rating::stars(5));
        assert_eq!(Rating::from_baloo(b"junk"), Rating::NONE);
        assert_eq!(Rating::stars(9).get(), 5);
        assert_eq!(Rating::stars(4).to_baloo(), "8");
        assert_eq!(clean_tag("  a,b  c "), "a b c");
        assert!(is_unsupported(&io::Error::from_raw_os_error(95)));
        assert!(!is_unsupported(&io::Error::from_raw_os_error(13)));
    }

    #[test]
    fn a_plain_file_has_nothing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        std::fs::write(&p, b"").unwrap();
        assert!(read(&p).unwrap().is_empty());
        assert!(read(&d.path().join("missing")).is_err());
        assert_eq!(
            read_many(&[p.as_os_str(), d.path().join("missing").as_os_str()]).len(),
            2
        );
    }

    #[test]
    fn tags_comments_and_ratings_round_trip_in_kdes_format() {
        let Some((_d, p)) = file() else { return };
        set_tags(&p, &["red".into(), "to, do".into(), "red".into(), " ".into()]).unwrap();
        assert_eq!(xattr::get(&p, TAGS).unwrap().unwrap(), b"red,to do");
        set_comment(&p, "  from Anna ").unwrap();
        assert_eq!(xattr::get(&p, COMMENT).unwrap().unwrap(), b"from Anna");
        set_rating(&p, Rating::stars(4)).unwrap();
        assert_eq!(xattr::get(&p, RATING).unwrap().unwrap(), b"8");
        let m = read(&p).unwrap();
        assert_eq!(m.tags, ["red", "to do"]);
        assert_eq!(m.comment.as_deref(), Some("from Anna"));
        assert_eq!(m.rating, Rating::stars(4));

        assert_eq!(add_tag(&p, "new").unwrap(), ["red", "to do", "new"]);
        assert_eq!(add_tag(&p, "red").unwrap().len(), 3, "no duplicates");
        assert_eq!(remove_tag(&p, "red").unwrap(), ["to do", "new"]);
        assert_eq!(remove_tag(&p, "absent").unwrap().len(), 2);
    }

    #[test]
    fn empty_values_remove_the_attributes() {
        let Some((_d, p)) = file() else { return };
        set_tags(&p, &["a".into()]).unwrap();
        set_comment(&p, "c").unwrap();
        set_rating(&p, Rating::stars(1)).unwrap();
        set_tags(&p, &[]).unwrap();
        set_comment(&p, "  ").unwrap();
        set_rating(&p, Rating::NONE).unwrap();
        assert!(read(&p).unwrap().is_empty());
        assert!(xattr::get(&p, TAGS).unwrap().is_none());
        // Removing again is not an error.
        set_tags(&p, &[]).unwrap();
        set_rating(&p, Rating::NONE).unwrap();
    }

    #[test]
    fn symlinks_follow_to_their_target() {
        let Some((d, p)) = file() else { return };
        set_tags(&p, &["t".into()]).unwrap();
        let l = d.path().join("l");
        std::os::unix::fs::symlink(&p, &l).unwrap();
        assert_eq!(read(&l).unwrap().tags, ["t"]);
    }
}
