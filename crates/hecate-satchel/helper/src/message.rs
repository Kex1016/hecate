//! What the password prompt says: what is about to change, and where, in this helper's own
//! words. Any program of the user can call the helper, so the words never name the caller.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::service::KEEP;
use crate::task::Change;

/// The longest path shown whole. Longer ones lose their middle: the folder it starts in and the
/// name at its end say the most.
const LONGEST: usize = 160;

/// How many things, and modes, a prompt for a whole task names.
const NAMED: usize = 4;

/// A path in quotes, on one line and in reading order whatever is in it. Quotes inside it and
/// polkit's own `$(…)` placeholders are escaped like control characters.
fn quoted(path: &Path) -> String {
    quoted_in(path, LONGEST)
}

fn quoted_in(path: &Path, longest: usize) -> String {
    let mut shown = vec![];
    for chunk in path.as_os_str().as_bytes().utf8_chunks() {
        for c in chunk.valid().chars() {
            shown.push(match c {
                '\n' => "\\n".to_owned(),
                '\t' => "\\t".to_owned(),
                '\r' => "\\r".to_owned(),
                '“' | '”' | '$' | '\u{2028}' | '\u{2029}' => format!("\\u{{{:x}}}", c as u32),
                // turning the text around, or nothing to see at all
                '\u{61c}'
                | '\u{200b}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}' => format!("\\u{{{:x}}}", c as u32),
                c if c.is_control() => format!("\\u{{{:x}}}", c as u32),
                c => c.to_string(),
            });
        }
        shown.extend(chunk.invalid().iter().map(|b| format!("\\x{b:02x}")));
    }
    if shown.len() > longest {
        let end = shown.len() - longest / 2;
        shown.splice(longest / 2..end, ["…".to_owned()]);
    }
    format!("“{}”", shown.concat())
}

pub fn copy(to: &Path, replace: bool) -> String {
    let verb = if replace { "Replace" } else { "Write" };
    format!("{verb} {} as root.", quoted(to))
}

pub fn make_dir(at: &Path) -> String {
    format!("Make the folder {} as root.", quoted(at))
}

pub fn rename(from: &Path, to: &Path, replace: bool) -> String {
    let over = if replace { ", over what is there," } else { "" };
    format!("Rename {} to {}{over} as root.", quoted(from), quoted(to))
}

pub fn remove(at: &Path) -> String {
    format!("Delete {} and everything in it for good, as root.", quoted(at))
}

pub fn chmod(at: &Path, mode: u32) -> String {
    let mut s = format!(
        "Set the permissions of {} to {:o} as root",
        quoted(at),
        mode & 0o7777
    );
    let _ = write!(s, "{}.", special(mode));
    s
}

fn special(mode: u32) -> &'static str {
    match (mode & 0o4000 != 0, mode & 0o2000 != 0) {
        (true, true) => " (setuid and setgid: a program runs as its owner and group)",
        (true, false) => " (setuid: a program runs as its owner)",
        (false, true) => " (setgid: a program runs as its group)",
        (false, false) => "",
    }
}

fn owner(uid: u32, gid: u32) -> String {
    match (uid, gid) {
        (KEEP, KEEP) => "the owner it has".to_owned(),
        (uid, KEEP) => format!("user {uid}"),
        (KEEP, gid) => format!("group {gid}"),
        (uid, gid) => format!("user {uid} and group {gid}"),
    }
}

pub fn chown(at: &Path, uid: u32, gid: u32) -> String {
    format!("Give {} to {} as root.", quoted(at), owner(uid, gid))
}

/// The first few of `all`, and how many more there are.
fn few(all: &[String], what: &str) -> String {
    let (named, rest) = all.split_at(all.len().min(NAMED));
    match (named, rest.len()) {
        ([one], 0) => one.clone(),
        ([start @ .., last], 0) => format!("{} and {last}", start.join(", ")),
        (_, more) => format!("{} and {more} more{what}", named.join(", ")),
    }
}

/// Several paths: by their names when they are in one folder, and that folder.
fn listed(paths: &[&Path]) -> String {
    let folders: BTreeSet<_> = paths.iter().filter_map(|p| p.parent()).collect();
    if let (Some(dir), 1, 2..) = (folders.first(), folders.len(), paths.len()) {
        let names: Vec<_> = paths
            .iter()
            .filter_map(|p| Some(quoted_in(Path::new(p.file_name()?), LONGEST / 2)))
            .collect();
        return format!("{} in {}", few(&names, ""), quoted(dir));
    }
    let longest = if paths.len() == 1 { LONGEST } else { LONGEST / 2 };
    let all: Vec<_> = paths.iter().map(|p| quoted_in(p, longest)).collect();
    few(&all, &format!(" (from {} folders in all)", folders.len()))
}

/// A whole task ([`crate::task::read`]: one kind of change, into one folder).
pub fn task(changes: &[Change]) -> String {
    let (mut at, mut into, mut over) = (vec![], Path::new("/"), false);
    let (mut modes, mut owners) = (BTreeSet::new(), BTreeSet::new());
    for c in changes {
        at.push(match c {
            Change::Write { to, replace } => {
                over |= replace;
                to.as_path()
            }
            Change::Move { from, to, replace } => {
                over |= replace;
                into = to.parent().unwrap_or(into);
                from
            }
            Change::Delete { at } => at,
            Change::Chmod { at, mode } => {
                modes.insert(mode & 0o7777);
                at
            }
            Change::Chown { at, uid, gid } => {
                owners.insert((*uid, *gid));
                at
            }
        });
    }
    let what = listed(&at);
    let over = if over {
        " What has the same name there may be replaced."
    } else {
        ""
    };
    match changes.first() {
        None => String::new(),
        Some(Change::Write { .. }) => format!("Write {what} and everything in it as root.{over}"),
        Some(Change::Move { .. }) => {
            format!(
                "Move {what} and everything in it to {} as root.{over}",
                quoted(into)
            )
        }
        Some(Change::Delete { .. }) => format!("Delete {what} and everything in it for good, as root."),
        Some(Change::Chmod { .. }) => {
            let any = modes.iter().fold(0, |a, m| a | m);
            let modes: Vec<_> = modes.iter().map(|m| format!("{m:o}")).collect();
            format!(
                "Set the permissions of {what} to {} as root{}.",
                few(&modes, ""),
                special(any)
            )
        }
        Some(Change::Chown { .. }) => {
            let owners: Vec<_> = owners.iter().map(|(u, g)| owner(*u, *g)).collect();
            format!("Give {what} to {} as root.", few(&owners, ""))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_can_not_rewrite_the_prompt() {
        let said = remove(Path::new("/a/x” as root. “$(b)"));
        assert!(
            said.starts_with("Delete “/a/x\\u{201d} as root. \\u{201c}\\u{24}(b)” and"),
            "{said}"
        );

        // two names that differ in something nobody sees don't read the same
        for c in ['\u{200b}', '\u{200e}', '\u{61c}', '\u{2060}', '\u{feff}'] {
            assert!(!remove(&Path::new("/a").join(format!("x{c}"))).contains(c));
        }

        // nor one in a whole task
        let said = task(&[
            Change::Delete {
                at: "/a/x” as root. “$(b)".into(),
            },
            Change::Delete {
                at: "/a/\u{202e}y".into(),
            },
        ]);
        assert_eq!(
            said,
            "Delete “x\\u{201d} as root. \\u{201c}\\u{24}(b)” and “\\u{202e}y” in “/a” \
             and everything in it for good, as root."
        );

        let long = format!("/etc/{}/shadow", "d/".repeat(2000));
        let said = copy(Path::new(&long), false);
        assert!(said.starts_with("Write “/etc/d/") && said.contains("…"), "{said}");
        assert!(said.contains("/shadow” as root") && said.len() < 300, "{said}");
    }

    #[test]
    fn a_task_says_what_kind_where_and_how_many() {
        let write = |to: &str, replace| Change::Write {
            to: to.into(),
            replace,
        };
        assert_eq!(
            task(&[write("/etc/a", false)]),
            "Write “/etc/a” and everything in it as root."
        );
        let many: Vec<_> = (0..20).map(|n| write(&format!("/etc/{n}"), n == 19)).collect();
        assert_eq!(
            task(&many),
            "Write “0”, “1”, “2”, “3” and 16 more in “/etc” and everything in it as root. \
             What has the same name there may be replaced."
        );
        let moved = |from: &str| Change::Move {
            from: from.into(),
            to: Path::new("/srv").join(Path::new(from).file_name().unwrap()),
            replace: false,
        };
        assert_eq!(
            task(&[moved("/a/x"), moved("/b/y")]),
            "Move “/a/x” and “/b/y” and everything in it to “/srv” as root."
        );
        let mode = |n: u32, mode| Change::Chmod {
            at: format!("/{n}/f").into(),
            mode,
        };
        let many: Vec<_> = (0..6)
            .map(|n| mode(n, if n == 5 { 0o4755 } else { 0o644 }))
            .collect();
        assert_eq!(
            task(&many),
            "Set the permissions of “/0/f”, “/1/f”, “/2/f”, “/3/f” and 2 more (from 6 folders in all) \
             to 644 and 4755 as root (setuid: a program runs as its owner)."
        );
    }
}
