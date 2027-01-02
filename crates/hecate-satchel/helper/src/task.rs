//! One password for one task: what a caller said it will do, and nothing else.
//!
//! Before its first change a task sends the whole list ([`Wire`]) to `Begin`. Polkit asks once,
//! with the list in the prompt, and the yes belongs to the bus connection that asked: its name is
//! never given out twice, so no other program can use it, and it ends with the connection.
//! A call that isn't on the list asks for a password of its own.
//!
//! Any program of the user can send a list, so the prompt has to hold against one that hides its
//! worst entry. It names everything. Only where people keep files does it count the rest, and it
//! says so ([`message::task`]). A list that doesn't fit is refused, and Satchel sends it in parts
//! ([`parts`]).

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::message;
use crate::names::*;
use crate::safe::{self, Refused};

/// A change as it crosses the bus: the verb, a path, where it goes (`move` only), and two
/// numbers. See [`Change::wire`].
pub type Wire = (String, Vec<u8>, Vec<u8>, u32, u32);

/// One change of a task, a folder with everything in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// New files and folders at `to`. With `replace`, over what is there, or beside it under a
    /// number.
    Write {
        to: PathBuf,
        replace: bool,
    },
    /// The same at `to`, and `from` goes away.
    Move {
        from: PathBuf,
        to: PathBuf,
        replace: bool,
    },
    /// An empty new folder.
    Folder {
        at: PathBuf,
    },
    /// Never over something.
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Delete {
        at: PathBuf,
    },
    Chmod {
        at: PathBuf,
        mode: u32,
    },
    /// `KEEP` (u32::MAX) keeps the user or the group.
    Chown {
        at: PathBuf,
        uid: u32,
        gid: u32,
    },
}

fn path(bytes: &[u8]) -> Result<PathBuf, Refused> {
    let p = Path::new(OsStr::from_bytes(bytes));
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
        return Err(Refused::Invalid(format!("{} is not a plain path", p.display())));
    };
    let whole = safe::folder(dir.as_os_str().as_bytes())?.join(safe::name(name.as_bytes())?);
    // `parent` and `file_name` read over a slash or a dot at the end
    if whole.as_os_str() != p.as_os_str() {
        return Err(Refused::Invalid(format!("{} is not a plain path", p.display())));
    }
    Ok(whole)
}

impl Change {
    pub fn wire(&self) -> Wire {
        let b = |p: &Path| p.as_os_str().as_bytes().to_vec();
        match self {
            Self::Write { to, replace } => ("write".into(), b(to), vec![], u32::from(*replace), 0),
            Self::Move { from, to, replace } => ("move".into(), b(from), b(to), u32::from(*replace), 0),
            Self::Folder { at } => ("folder".into(), b(at), vec![], 0, 0),
            Self::Rename { from, to } => ("rename".into(), b(from), b(to), 0, 0),
            Self::Delete { at } => ("delete".into(), b(at), vec![], 0, 0),
            Self::Chmod { at, mode } => ("chmod".into(), b(at), vec![], *mode, 0),
            Self::Chown { at, uid, gid } => ("chown".into(), b(at), vec![], *uid, *gid),
        }
    }

    fn read((verb, at, to, a, b): &Wire) -> Result<Self, Refused> {
        let at = path(at)?;
        Ok(match verb.as_str() {
            "write" => Self::Write {
                to: at,
                replace: *a != 0,
            },
            "move" => Self::Move {
                from: at,
                to: path(to)?,
                replace: *a != 0,
            },
            "folder" => Self::Folder { at },
            "rename" => Self::Rename {
                from: at,
                to: path(to)?,
            },
            "delete" => Self::Delete { at },
            "chmod" => Self::Chmod { at, mode: *a },
            "chown" => Self::Chown { at, uid: *a, gid: *b },
            verb => return Err(Refused::Invalid(format!("there is no change called {verb:?}"))),
        })
    }

    pub fn action(&self) -> &'static str {
        match self {
            Self::Write { .. } => ACTION_COPY,
            Self::Move { .. } | Self::Rename { .. } => ACTION_RENAME,
            Self::Folder { .. } => ACTION_MKDIR,
            Self::Delete { .. } => ACTION_DELETE,
            Self::Chmod { .. } => ACTION_CHMOD,
            Self::Chown { .. } => ACTION_CHOWN,
        }
    }

    /// What the prompt names: what is changed, or where it is made.
    pub(crate) fn at(&self) -> &Path {
        match self {
            Self::Write { to: at, .. }
            | Self::Move { from: at, .. }
            | Self::Rename { from: at, .. }
            | Self::Folder { at }
            | Self::Delete { at }
            | Self::Chmod { at, .. }
            | Self::Chown { at, .. } => at,
        }
    }

    /// The folder the prompt names for a write or a move.
    pub(crate) fn dest(&self) -> Option<&Path> {
        match self {
            Self::Write { to, .. } | Self::Move { to, .. } => to.parent(),
            _ => None,
        }
    }
}

/// Reads a task, and the prompt for it.
pub fn read(wire: &[Wire]) -> Result<(Vec<Change>, String), Refused> {
    let all = wire.iter().map(Change::read).collect::<Result<Vec<_>, _>>()?;
    let said = prompt(&all)?;
    Ok((all, said))
}

/// What a task asks. It is one kind of change, into one folder and under the names things have, so
/// one sentence can say all of it.
fn prompt(all: &[Change]) -> Result<String, Refused> {
    let Some(first) = all.first() else {
        return Err(Refused::Invalid("nothing to do".into()));
    };
    for c in all {
        let alone = matches!(c, Change::Folder { .. } | Change::Rename { .. }) && all.len() > 1;
        let owner = |c: &Change| match c {
            Change::Chown { uid, gid, .. } => Some((*uid, *gid)),
            _ => None,
        };
        if alone || c.action() != first.action() || c.dest() != first.dest() || owner(c) != owner(first) {
            return Err(Refused::Invalid(
                "one kind of change, into one folder, at a time".into(),
            ));
        }
        if let Change::Move { from, to, .. } = c
            && from.file_name() != to.file_name()
        {
            return Err(Refused::Invalid("a move keeps the name".into()));
        }
    }
    message::task(all).ok_or_else(|| Refused::Invalid("more changes than one prompt can name".into()))
}

/// The same changes in order, in as few tasks as prompts can say.
pub fn parts(mut all: &[Change]) -> Vec<&[Change]> {
    let mut out = vec![];
    while !all.is_empty() {
        // what fits still fits when it is shorter, so the end is looked for in growing steps
        let fits = |n: usize| prompt(&all[..n]).is_ok();
        let (mut good, mut bad) = (1, all.len() + 1);
        let mut step = 1;
        while good + 1 < bad {
            let n = (good + step).min(all.len()).min(bad - 1);
            if fits(n) {
                (good, step) = (n, step * 2);
            } else {
                (bad, step) = (n, (n - good).div_ceil(2).max(1));
                while good + 1 < bad {
                    let n = good + (bad - good) / 2;
                    if fits(n) { good = n } else { bad = n }
                }
            }
        }
        let (part, rest) = all.split_at(good);
        out.push(part);
        all = rest;
    }
    out
}

/// What a task may do without another password.
#[derive(Debug, Default)]
pub struct Allowed {
    /// Where things are put, and whether over what is there.
    write: HashMap<PathBuf, bool>,
    /// The names in each folder that may get a numbered copy beside them.
    numbered: HashMap<PathBuf, Vec<OsString>>,
    folder: HashSet<PathBuf>,
    rename: HashSet<(PathBuf, PathBuf)>,
    remove: HashSet<PathBuf>,
    chmod: HashSet<(PathBuf, u32)>,
    chown: HashSet<(PathBuf, u32, u32)>,
}

impl Allowed {
    pub fn new(changes: &[Change]) -> Self {
        let mut s = Self::default();
        for c in changes.iter().cloned() {
            match c {
                Change::Write { to, replace } => s.put(to, replace),
                Change::Move { from, to, replace } => {
                    s.rename.insert((from.clone(), to.clone()));
                    s.remove.insert(from);
                    s.put(to, replace);
                }
                Change::Folder { at } => {
                    s.folder.insert(at);
                }
                Change::Rename { from, to } => {
                    s.rename.insert((from, to));
                }
                Change::Delete { at } => {
                    s.remove.insert(at);
                }
                Change::Chmod { at, mode } => {
                    s.chmod.insert((at, mode));
                }
                Change::Chown { at, uid, gid } => {
                    s.chown.insert((at, uid, gid));
                }
            }
        }
        s
    }

    fn put(&mut self, to: PathBuf, replace: bool) {
        if replace && let (Some(dir), Some(name)) = (to.parent(), to.file_name()) {
            self.numbered
                .entry(dir.to_path_buf())
                .or_default()
                .push(name.to_os_string());
        }
        *self.write.entry(to).or_default() |= replace;
    }

    pub fn covers(&self, c: &Change) -> bool {
        match c {
            Change::Write { to, replace } => self.write(to, *replace),
            Change::Move { from, to, replace } => {
                self.rename(from, to, false) && self.remove(from) && self.write(to, *replace)
            }
            Change::Folder { at } => self.folder(at),
            Change::Rename { from, to } => self.rename(from, to, false),
            Change::Delete { at } => self.remove(at),
            Change::Chmod { at, mode } => self.chmod(at, *mode),
            Change::Chown { at, uid, gid } => self.chown(at, *uid, *gid),
        }
    }

    pub fn folder(&self, at: &Path) -> bool {
        self.folder.contains(at) || self.write(at, false)
    }

    /// A file or a folder at `to`: one of the task's own, or in one.
    pub fn write(&self, to: &Path, replace: bool) -> bool {
        to.ancestors().any(|p| match self.write.get(p) {
            Some(over) => *over || !replace,
            None => {
                !replace
                    && p.parent()
                        .and_then(|dir| self.numbered.get(dir))
                        .zip(p.file_name())
                        .is_some_and(|(names, new)| names.iter().any(|n| is_numbered(n, new)))
            }
        })
    }

    /// Never over something: a move that replaces is a copy and a removal.
    pub fn rename(&self, from: &Path, to: &Path, replace: bool) -> bool {
        !replace && self.rename.contains(&(from.to_path_buf(), to.to_path_buf()))
    }

    pub fn remove(&self, at: &Path) -> bool {
        self.remove.contains(at)
    }

    pub fn chmod(&self, at: &Path, mode: u32) -> bool {
        self.chmod.contains(&(at.to_path_buf(), mode))
    }

    pub fn chown(&self, at: &Path, uid: u32, gid: u32) -> bool {
        self.chown.contains(&(at.to_path_buf(), uid, gid))
    }
}

/// Names that get this long are cut to make room for the number.
const CUT: usize = 245;

/// Whether `new` is what Satchel calls a second `name`: `a.txt` and `a (1).txt`, `a (2).txt` and
/// `a (3).txt`.
fn is_numbered(name: &OsStr, new: &OsStr) -> bool {
    let (name, new) = (name.as_bytes(), new.as_bytes());
    // the length of a number in brackets, with the space before it, that `s` starts with
    let number = |s: &[u8]| -> Option<usize> {
        let digits = s
            .strip_prefix(b" (")?
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        (digits > 0 && s.get(2 + digits) == Some(&b')')).then_some(digits + 3)
    };
    (1..new.len()).any(|at| {
        let Some(len) = number(&new[at..]) else {
            return false;
        };
        let (stem, ext) = (&new[..at], &new[at + len..]);
        let Some(gone) = name.strip_prefix(stem).and_then(|r| r.strip_suffix(ext)) else {
            return false;
        };
        gone.is_empty() || number(gone) == Some(gone.len()) || new.len() > CUT
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        s.into()
    }

    #[test]
    fn numbered_names_are_told_from_others() {
        let is = |a: &str, b: &str| is_numbered(OsStr::new(a), OsStr::new(b));
        for (name, new) in [
            ("a.txt", "a (1).txt"),
            ("a (2).txt", "a (3).txt"),
            ("photos.tar.gz", "photos (1).tar.gz"),
            (".bashrc", ".bashrc (1)"),
            ("x (y)", "x (y) (12)"),
        ] {
            assert!(is(name, new), "{name} {new}");
        }
        let long = "é".repeat(127);
        assert!(is(&long, &format!("{} (1)", "é".repeat(125))));
        for (name, new) in [
            ("a.txt", "a.txt"),
            ("a.txt", "b (1).txt"),
            ("a.txt", "a (1).sh"),
            ("a.txt", "a ().txt"),
            ("a.txt", "a (x).txt"),
            ("a.txt", "a (1)"),
            ("passwd", "p (1)"),
            ("a", " (1)"),
        ] {
            assert!(!is(name, new), "{name} {new}");
        }
    }

    #[test]
    fn a_task_covers_its_own_files_only() {
        let a = Allowed::new(&[
            Change::Write {
                to: p("/e/new"),
                replace: false,
            },
            Change::Write {
                to: p("/e/old"),
                replace: true,
            },
        ]);
        assert!(a.write(&p("/e/new"), false) && a.write(&p("/e/new/in/it"), false));
        assert!(!a.write(&p("/e/new"), true) && !a.write(&p("/e/new/in/it"), true));
        assert!(a.write(&p("/e/old"), true) && a.write(&p("/e/old/in"), true));
        assert!(a.write(&p("/e/old (1)"), false) && a.write(&p("/e/old (1)/in"), false));
        assert!(!a.write(&p("/e/old (1)"), true) && !a.write(&p("/e/new (1)"), false));
        for other in ["/e", "/e/newer", "/e/other", "/new", "/x/old (1)"] {
            assert!(!a.write(&p(other), false), "{other}");
        }
        assert!(!a.remove(&p("/e/new")) && !a.rename(&p("/e/new"), &p("/e/old"), false));
        assert!(!a.chmod(&p("/e/new"), 0o644) && !a.chown(&p("/e/new"), 0, 0));

        let a = Allowed::new(&[Change::Move {
            from: p("/a/f"),
            to: p("/b/f"),
            replace: false,
        }]);
        assert!(a.rename(&p("/a/f"), &p("/b/f"), false) && a.remove(&p("/a/f")));
        assert!(!a.rename(&p("/a/f"), &p("/b/f"), true) && !a.rename(&p("/b/f"), &p("/a/f"), false));
        assert!(!a.remove(&p("/b/f")) && !a.remove(&p("/a/f/in")) && !a.remove(&p("/a")));

        // a new folder is not a file, and a new name not a removal
        let a = Allowed::new(&[Change::Folder { at: p("/a") }]);
        assert!(a.folder(&p("/a")) && !a.write(&p("/a"), false) && !a.folder(&p("/a/b")));
        let a = Allowed::new(&[Change::Rename {
            from: p("/a"),
            to: p("/b"),
        }]);
        assert!(a.rename(&p("/a"), &p("/b"), false) && !a.remove(&p("/a")) && !a.write(&p("/b"), false));

        let a = Allowed::new(&[Change::Chmod {
            at: p("/a"),
            mode: 0o644,
        }]);
        assert!(a.chmod(&p("/a"), 0o644) && !a.chmod(&p("/a"), 0o4755) && !a.chmod(&p("/a/b"), 0o644));
    }

    #[test]
    fn a_task_is_read_back_as_it_was_sent_and_one_sentence_covers_it() {
        let write = |to: &str| Change::Write {
            to: p(to),
            replace: true,
        };
        let moved = |from: &str, to: &str| Change::Move {
            from: p(from),
            to: p(to),
            replace: false,
        };
        let own = |uid, gid| Change::Chown {
            at: p("/a"),
            uid,
            gid,
        };
        let send = |c: &[Change]| read(&c.iter().map(Change::wire).collect::<Vec<_>>());
        for c in [
            write("/e/a"),
            moved("/a/f", "/b/f"),
            Change::Folder { at: p("/a") },
            Change::Rename {
                from: p("/a/f"),
                to: p("/b/g"),
            },
            Change::Delete { at: p("/a") },
            Change::Chmod {
                at: p("/a"),
                mode: 0o4755,
            },
            Change::Chown {
                at: p("/a"),
                uid: 1,
                gid: u32::MAX,
            },
        ] {
            assert_eq!(send(std::slice::from_ref(&c)).unwrap().0, [c]);
        }
        for bad in [
            vec![],
            vec![write("/e/a"), write("/f/a")],
            vec![write("/e/a"), Change::Delete { at: p("/e/b") }],
            vec![moved("/a/f", "/b/g")],
            vec![Change::Folder { at: p("/a") }, Change::Folder { at: p("/b") }],
            // the prompt names one owner
            vec![own(1000, 1000), own(0, 1000)],
            vec![own(1000, 1000), own(1000, 0)],
            vec![write("e/a")],
            vec![write("/e/../a")],
            vec![write("/e/a/")],
            vec![write("/e/a/.")],
            vec![write("/")],
        ] {
            assert!(send(&bad).is_err(), "{bad:?}");
        }
        assert!(read(&[("format".into(), b"/a".to_vec(), vec![], 0, 0)]).is_err());
    }

    #[test]
    fn a_task_that_does_not_fit_goes_in_parts() {
        let delete = |dir: &str, n: usize| {
            let all = (0..n).map(|i| Change::Delete {
                at: format!("{dir}/file-{i}").into(),
            });
            all.collect::<Vec<_>>()
        };
        let sizes = |all: &[Change]| {
            let parts = parts(all);
            assert_eq!(parts.concat(), all);
            assert!(parts.iter().all(|p| prompt(p).is_ok()));
            // no part could have taken the next one's first
            for p in parts.windows(2) {
                assert!(prompt(&[p[0], &p[1][..1]].concat()).is_err());
            }
            parts.iter().map(|p| p.len()).collect::<Vec<_>>()
        };
        assert_eq!(sizes(&[]), []);
        assert_eq!(sizes(&delete("/etc", 20)), [20]);
        assert_eq!(sizes(&delete("/srv/old", 20_000)), [20_000]);
        assert!(sizes(&delete("/etc", 100)).len() < 7);
        let two = [delete("/srv/old", 300), delete("/srv/new", 300)].concat();
        assert_eq!(sizes(&two), [300, 300]);
        let long = Change::Delete {
            at: format!("/etc/{}", "x".repeat(255)).into(),
        };
        assert_eq!(sizes(&vec![long; 10]), [7, 3]);
    }
}
