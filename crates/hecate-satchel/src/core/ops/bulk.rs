//! Bulk rename (`r` on a selection, F2b): the names as edited, one per line, checked for
//! clashes ([`plan`]), then applied as one task ([`BulkRename`]) that one undo reverses.
//!
//! Every file is first renamed to a temporary name beside it and only then to its new name, so
//! swaps and rotations (`a` → `b`, `b` → `a`) work, and nothing is ever replaced: both steps
//! refuse an existing name. A failure part way puts back what was done.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::core::tasks::{CustomJob, Outcome, TaskCtx};
use crate::core::undo::Record;
use crate::core::vfs::Result;

use super::rename_noreplace;

/// Why a new name can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clash {
    /// Two lines give the same name.
    Twice,
    /// A file of that name is in the folder and isn't being renamed away.
    Exists,
    Empty,
    /// `/`, a NUL, `.` or `..`.
    Invalid,
}

impl Clash {
    pub fn describe(self) -> &'static str {
        match self {
            Clash::Twice => "same name twice",
            Clash::Exists => "a file has that name",
            Clash::Empty => "no name",
            Clash::Invalid => "not a file name",
        }
    }
}

/// One line of the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub from: OsString,
    pub to: OsString,
    pub clash: Option<Clash>,
}

impl Change {
    pub fn renames(&self) -> bool {
        self.from != self.to
    }
}

/// The edited names checked against the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub changes: Vec<Change>,
}

impl Plan {
    pub fn renames(&self) -> usize {
        self.changes.iter().filter(|c| c.renames()).count()
    }

    pub fn clashes(&self) -> usize {
        self.changes.iter().filter(|c| c.clash.is_some()).count()
    }

    /// The renames to make, once there is no clash.
    pub fn pairs(&self) -> Option<Vec<(OsString, OsString)>> {
        (self.clashes() == 0).then(|| {
            self.changes
                .iter()
                .filter(|c| c.renames())
                .map(|c| (c.from.clone(), c.to.clone()))
                .collect()
        })
    }
}

/// The text the editor starts with: one shown name per line.
pub fn text_of(shown: &[String]) -> String {
    let mut s = shown.join("\n");
    s.push('\n');
    s
}

/// Checks the edited `text` against the old names. `shown` is how each old name was written in
/// the editor (escapes for bytes that aren't UTF-8): a line left as shown keeps the old bytes.
/// `exists` says whether a name is taken in the folder. A line count that doesn't match is an
/// error (lines must not be added or removed).
pub fn plan(
    olds: &[OsString],
    shown: &[String],
    text: &str,
    exists: impl Fn(&OsStr) -> bool,
) -> std::result::Result<Plan, String> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let mut lines: Vec<&str> = text.split('\n').collect();
    // the editor's last line ends with a newline (or doesn't): one empty tail line is no name
    while lines.len() > olds.len() && lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.len() != olds.len() {
        return Err(format!(
            "{} names for {} files: keep one line per file",
            lines.len(),
            olds.len()
        ));
    }
    let news: Vec<OsString> = lines
        .iter()
        .zip(olds.iter().zip(shown))
        .map(|(line, (old, shown))| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line == shown {
                old.clone()
            } else {
                OsString::from(line)
            }
        })
        .collect();
    let mut changes = Vec::with_capacity(olds.len());
    for (i, (from, to)) in olds.iter().zip(&news).enumerate() {
        let b = to.as_bytes();
        let clash = if b.is_empty() {
            Some(Clash::Empty)
        } else if b.contains(&b'/') || b.contains(&0) || b == b"." || b == b".." {
            Some(Clash::Invalid)
        } else if news.iter().enumerate().any(|(j, n)| j != i && n == to) {
            Some(Clash::Twice)
        } else if from != to && !olds.contains(to) && exists(to) {
            Some(Clash::Exists)
        } else {
            None
        };
        changes.push(Change {
            from: from.clone(),
            to: to.clone(),
            clash,
        });
    }
    Ok(Plan { changes })
}

static SERIAL: AtomicU64 = AtomicU64::new(0);

fn temp_name(dir: &Path) -> PathBuf {
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".satchel-rename-{}-{n}", std::process::id()))
}

/// The renames in one folder, as one task.
pub struct BulkRename {
    pub dir: PathBuf,
    pub pairs: Vec<(OsString, OsString)>,
}

impl BulkRename {
    /// Runs the renames; on an error, puts back what was done. Returns the steps made (each a
    /// `(from, to)` rename, in order), which undo reverses last first.
    pub fn apply(&self, check: impl Fn() -> Result<()>) -> Result<Vec<(PathBuf, PathBuf)>> {
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
        let run = |done: &mut Vec<(PathBuf, PathBuf)>| -> Result<()> {
            let mut temps = Vec::with_capacity(self.pairs.len());
            for (from, _) in &self.pairs {
                check()?;
                let a = self.dir.join(from);
                let t = temp_name(&self.dir);
                rename_noreplace(&a, &t)?;
                done.push((a, t.clone()));
                temps.push(t);
            }
            for ((_, to), t) in self.pairs.iter().zip(temps) {
                let b = self.dir.join(to);
                rename_noreplace(&t, &b)?;
                done.push((t, b));
            }
            Ok(())
        };
        match run(&mut done) {
            Ok(()) => Ok(done),
            Err(e) => {
                for (a, b) in done.iter().rev() {
                    if let Err(back) = rename_noreplace(b, a) {
                        tracing::warn!("bulk rename: putting back {}: {back}", a.display());
                    }
                }
                Err(e)
            }
        }
    }
}

impl CustomJob for BulkRename {
    fn title(&self) -> String {
        format!("rename {} files", self.pairs.len())
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.pairs.iter().map(|(f, _)| self.dir.join(f)).collect()
    }

    fn run(&mut self, task: &TaskCtx) -> Outcome {
        task.progress()
            .files_total
            .store(self.pairs.len() as u64, Ordering::Relaxed);
        match self.apply(|| task.ctx.checkpoint()) {
            Ok(steps) => {
                task.progress()
                    .files_done
                    .store(self.pairs.len() as u64, Ordering::Relaxed);
                Outcome {
                    record: (!steps.is_empty()).then(|| {
                        Record::Batch(
                            steps
                                .into_iter()
                                .map(|(from, to)| Record::Rename { from, to })
                                .collect(),
                        )
                    }),
                    ..Outcome::default()
                }
            }
            Err(e) => Outcome {
                fatal: Some(e),
                ..Outcome::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    fn shown(v: &[OsString]) -> Vec<String> {
        v.iter().map(|n| n.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn clashes_are_found_before_anything_moves() {
        let olds = os(&["aurora.png", "pines.png", "ridge.jpg", "tarn.png"]);
        let taken = ["keep.txt"];
        let p = plan(
            &olds,
            &shown(&olds),
            "night-01.png\nnight-06-pines.png\nnight-06-pines.png\nkeep.txt\n",
            |n| taken.iter().any(|t| OsStr::new(t) == n),
        )
        .unwrap();
        let c: Vec<_> = p.changes.iter().map(|c| c.clash).collect();
        assert_eq!(
            c,
            [None, Some(Clash::Twice), Some(Clash::Twice), Some(Clash::Exists)]
        );
        assert_eq!(p.clashes(), 3);
        assert!(p.pairs().is_none());
    }

    #[test]
    fn a_swap_is_no_clash_and_unchanged_lines_keep_their_bytes() {
        let odd = OsString::from_vec(b"b\xff".to_vec());
        let olds = vec![OsString::from("a"), odd.clone(), OsString::from("c")];
        let sh = vec!["a".to_string(), "b\\xff".to_string(), "c".to_string()];
        // every old name exists in the folder
        let p = plan(&olds, &sh, "c\nb\\xff\na", |n| olds.iter().any(|o| o == n)).unwrap();
        assert_eq!(p.clashes(), 0);
        assert_eq!(p.changes[1].to, odd);
        assert_eq!(p.renames(), 2);
        assert_eq!(
            p.pairs().unwrap(),
            [
                (OsString::from("a"), OsString::from("c")),
                (OsString::from("c"), OsString::from("a"))
            ]
        );
    }

    #[test]
    fn lines_must_match_files() {
        let olds = os(&["a", "b"]);
        assert!(plan(&olds, &shown(&olds), "a\n", |_| false).is_err());
        assert!(plan(&olds, &shown(&olds), "a\nb\nc\n", |_| false).is_err());
        assert!(plan(&olds, &shown(&olds), "a\nb\n\n", |_| false).is_ok());
        let p = plan(&olds, &shown(&olds), "\nx/y\n", |_| false).unwrap();
        assert_eq!(p.changes[0].clash, Some(Clash::Empty));
        assert_eq!(p.changes[1].clash, Some(Clash::Invalid));
    }

    #[test]
    fn a_rotation_applies_and_undoes() {
        let d = tempfile::tempdir().unwrap();
        for (n, body) in [("a", "1"), ("b", "2"), ("c", "3")] {
            std::fs::write(d.path().join(n), body).unwrap();
        }
        let job = BulkRename {
            dir: d.path().to_path_buf(),
            pairs: vec![
                ("a".into(), "b".into()),
                ("b".into(), "c".into()),
                ("c".into(), "a".into()),
            ],
        };
        let steps = job.apply(|| Ok(())).unwrap();
        let read = |n: &str| std::fs::read_to_string(d.path().join(n)).unwrap();
        assert_eq!(
            (read("a"), read("b"), read("c")),
            ("3".into(), "1".into(), "2".into())
        );
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 3);
        // what undo does: each step reversed, last first
        for (from, to) in steps.iter().rev() {
            rename_noreplace(to, from).unwrap();
        }
        assert_eq!(
            (read("a"), read("b"), read("c")),
            ("1".into(), "2".into(), "3".into())
        );
    }

    #[test]
    fn a_failure_part_way_puts_everything_back() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a"), "1").unwrap();
        std::fs::write(d.path().join("b"), "2").unwrap();
        // "x" appears after the plan was made: the second rename must not replace it
        std::fs::write(d.path().join("x"), "keep").unwrap();
        let job = BulkRename {
            dir: d.path().to_path_buf(),
            pairs: vec![("a".into(), "z".into()), ("b".into(), "x".into())],
        };
        assert!(job.apply(|| Ok(())).is_err());
        let mut names: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["a", "b", "x"]);
        assert_eq!(std::fs::read_to_string(d.path().join("x")).unwrap(), "keep");
    }
}
