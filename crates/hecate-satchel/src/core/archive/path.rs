//! What an entry's name means: where it shows when browsing, and whether (and where) it may be
//! extracted. Everything here is lexical: nothing touches the disk.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

/// Why an entry is not extracted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `/etc/passwd`.
    Absolute,
    /// `../x`, `a/../../x`: anything with `..`.
    Parent,
}

/// Where an entry shows when browsing: a leading `/` and `./`, `.` components and a trailing
/// slash are dropped, `..` is applied and stops at the archive's root. An unsafe name still
/// shows (so it can be seen and refused), it just can't climb out of the archive.
pub fn browse_path(raw: &OsStr) -> PathBuf {
    let mut out = PathBuf::new();
    for c in Path::new(raw).components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    out
}

/// The path, relative to the target folder, an entry may be extracted to, or why it may not.
/// An empty path (`./`, the archive's root) is `Ok` and empty: there is nothing to create.
pub fn safe_path(raw: &OsStr) -> Result<PathBuf, Refusal> {
    if raw.as_bytes().first() == Some(&b'/') {
        return Err(Refusal::Absolute);
    }
    let mut out = PathBuf::new();
    for c in Path::new(raw).components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir => {}
            Component::ParentDir => return Err(Refusal::Parent),
            Component::RootDir | Component::Prefix(_) => return Err(Refusal::Absolute),
        }
    }
    Ok(out)
}

/// Whether a symlink at `link` (relative to the target folder) pointing at `target` stays
/// inside the folder at every step of its path, as written. Absolute targets never do, and
/// `..` may only lead: `d/..` climbs from wherever `d` points, so with `d -> .` next to it,
/// `x -> d/..` would leave a folder it looks like it stays in.
pub fn link_stays_inside(link: &Path, target: &OsStr) -> bool {
    if target.is_empty() || target.as_bytes().first() == Some(&b'/') {
        return false;
    }
    let mut depth: usize = link.parent().map(|p| p.components().count()).unwrap_or(0);
    let mut descended = false;
    for c in Path::new(target).components() {
        match c {
            Component::Normal(_) => {
                depth += 1;
                descended = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if depth == 0 || descended {
                    return false;
                }
                depth -= 1;
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

/// Where a symlink's target is inside the archive, if it stays inside (for the kind shown
/// next to it).
pub fn resolve_inside(link: &Path, target: &OsStr) -> Option<PathBuf> {
    if !link_stays_inside(link, target) {
        return None;
    }
    let mut out = link.parent().map(Path::to_path_buf).unwrap_or_default();
    for c in Path::new(target).components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> PathBuf {
        browse_path(OsStr::new(s))
    }
    fn s(x: &str) -> Result<PathBuf, Refusal> {
        safe_path(OsStr::new(x))
    }

    #[test]
    fn browse_paths_never_leave_the_root() {
        assert_eq!(b("./a/b/"), PathBuf::from("a/b"));
        assert_eq!(b("/etc/passwd"), PathBuf::from("etc/passwd"));
        assert_eq!(b("../../x"), PathBuf::from("x"));
        assert_eq!(b("a/../../x"), PathBuf::from("x"));
        assert_eq!(b("./"), PathBuf::new());
        assert_eq!(b("a//b"), PathBuf::from("a/b"));
    }

    #[test]
    fn safe_paths_refuse_absolute_and_parent() {
        assert_eq!(s("a/./b/"), Ok(PathBuf::from("a/b")));
        assert_eq!(s("./"), Ok(PathBuf::new()));
        assert_eq!(s("/etc/passwd"), Err(Refusal::Absolute));
        assert_eq!(s("//x"), Err(Refusal::Absolute));
        assert_eq!(s("../x"), Err(Refusal::Parent));
        assert_eq!(s("a/../b"), Err(Refusal::Parent));
        assert_eq!(s("a/.."), Err(Refusal::Parent));
        // a backslash is a plain character here, not a separator
        assert_eq!(s("..\\x"), Ok(PathBuf::from("..\\x")));
        assert_eq!(s(".hidden/..x"), Ok(PathBuf::from(".hidden/..x")));
    }

    #[test]
    fn links_must_stay_inside() {
        let l = |link: &str, t: &str| link_stays_inside(Path::new(link), OsStr::new(t));
        assert!(l("a", "b"));
        assert!(l("a/b", "../c"));
        assert!(l("a/b/c", "../../d"));
        assert!(!l("a", "../x"));
        assert!(!l("a/b", "../../x"));
        assert!(!l("a", "/etc"));
        assert!(!l("a", ""));
        // up and back down still went outside on the way
        assert!(!l("a", "../dir/x"));
        assert!(l("d/a", "./../e/./f"));
        // `..` after a name climbs from wherever that name points
        assert!(!l("x", "d/.."));
        assert!(!l("a/b/c", "d/../e"));
        assert_eq!(
            resolve_inside(Path::new("a/b"), OsStr::new("../c/d")),
            Some(PathBuf::from("c/d"))
        );
        assert_eq!(resolve_inside(Path::new("a"), OsStr::new("..")), None);
    }
}
