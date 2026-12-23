//! How much a folder holds, counted in the background for the spot.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// What was counted so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub files: u64,
    pub folders: u64,
    /// The files' sizes together. One with several names counts once.
    pub bytes: u64,
    /// What they take on the disk (less with holes or compression).
    pub on_disk: u64,
    /// Folders that couldn't be read.
    pub unread: u64,
    /// Other drives mounted inside, which aren't counted.
    pub mounts: u64,
    pub done: bool,
}

/// How often the count so far is handed on.
const EVERY: Duration = Duration::from_millis(150);

/// Counts what is under `dir`, staying on its drive and not following links. `report` gets the
/// count now and then, and at the end with `done`; `cancel` stops it without one.
pub fn tally(dir: &Path, cancel: &AtomicBool, mut report: impl FnMut(Tally)) {
    let mut t = Tally::default();
    let dev = fs::symlink_metadata(dir).map(|m| m.dev()).ok();
    let mut seen = HashSet::new();
    let mut stack = vec![dir.to_path_buf()];
    let mut last = Instant::now();
    while let Some(d) = stack.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            t.unread += 1;
            continue;
        };
        for e in entries.flatten() {
            if cancel.load(Relaxed) {
                return;
            }
            // `lstat`: a link is counted as itself
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if Some(m.dev()) == dev {
                    t.folders += 1;
                    stack.push(e.path());
                } else {
                    t.mounts += 1;
                }
            } else {
                t.files += 1;
                if m.nlink() < 2 || seen.insert(m.ino()) {
                    t.bytes += m.len();
                    t.on_disk += m.blocks() * 512;
                }
            }
            if last.elapsed() > EVERY {
                last = Instant::now();
                report(t);
            }
        }
    }
    t.done = true;
    report(t);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(dir: &Path) -> Tally {
        let mut last = Tally::default();
        tally(dir, &AtomicBool::new(false), |t| last = t);
        last
    }

    #[test]
    fn everything_below_counts_once() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("a/b")).unwrap();
        fs::write(d.path().join("one"), [0; 1000]).unwrap();
        fs::write(d.path().join("a/b/two"), [0; 500]).unwrap();
        fs::hard_link(d.path().join("one"), d.path().join("a/again")).unwrap();
        // a link to the folder above would go round for ever
        std::os::unix::fs::symlink("..", d.path().join("a/up")).unwrap();
        let t = count(d.path());
        assert_eq!((t.files, t.folders, t.unread), (4, 2, 0));
        assert_eq!(t.bytes, 1000 + 500 + 2);
        assert!(t.done);
        assert_eq!(count(&d.path().join("gone")).unread, 1);
    }

    #[test]
    fn a_cancelled_count_says_nothing_more() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("f"), "x").unwrap();
        tally(d.path(), &AtomicBool::new(true), |t| panic!("{t:?}"));
    }
}
