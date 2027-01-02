//! What the password prompt says: what is about to change, and where, in this helper's own
//! words. Any program of the user can call the helper, so the words never name the caller.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::service::KEEP;
use crate::task::Change;

/// The longest path shown whole. Longer ones lose their middle: the folder it starts in and the
/// name at its end say the most.
const LONGEST: usize = 120;

/// What the shell's password box shows of a prompt; it cuts the middle out of a longer one.
const SHOWN: usize = 400;

/// How many things a prompt names as an example, when they don't all fit.
const NAMED: usize = 4;

/// Characters that turn the text around, or that there is nothing to see of.
fn unseen(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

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
                '“' | '”' | '„' | '‟' | '″' | '〃' | '＂' | '$' | '\u{2028}' | '\u{2029}' => {
                    format!("\\u{{{:x}}}", c as u32)
                }
                c if c != ' ' && (c.is_whitespace() || unseen(c)) => format!("\\u{{{:x}}}", c as u32),
                c if c.is_control() => format!("\\u{{{:x}}}", c as u32),
                c => c.to_string(),
            });
        }
        shown.extend(chunk.invalid().iter().map(|b| format!("\\x{b:02x}")));
    }
    let length = |s: &String| s.chars().count();
    if shown.iter().map(length).sum::<usize>() > longest {
        let half = |room: &mut usize, s: &String| {
            let left = room.checked_sub(length(s))?;
            *room = left;
            Some(())
        };
        let start = shown.iter().scan(longest / 2, half).count();
        let end = shown.iter().rev().scan(longest / 2, half).count();
        shown.splice(start..shown.len() - end, ["…".to_owned()]);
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

/// Several things: all of them, by their names when they are in one folder.
fn all(paths: &[&Path]) -> String {
    let whole = |p: &Path| quoted_in(p, usize::MAX);
    let and = |all: Vec<String>| match &all[..] {
        [start @ .., last] if !start.is_empty() => format!("{} and {last}", start.join(", ")),
        _ => all.concat(),
    };
    match (paths, folder(paths)) {
        ([one], _) => quoted(one),
        (_, Some(dir)) => {
            let names = paths.iter().filter_map(|p| p.file_name());
            format!(
                "{} in {}",
                and(names.map(|n| whole(Path::new(n))).collect()),
                whole(dir)
            )
        }
        _ => and(paths.iter().map(|p| whole(p)).collect()),
    }
}

/// Their folder, when it is the same for all.
fn folder<'a>(paths: &[&'a Path]) -> Option<&'a Path> {
    let dir = paths.first()?.parent()?;
    paths.iter().all(|p| p.parent() == Some(dir)).then_some(dir)
}

/// Whether the things in `dir` may be counted in place of named. Only in folders that hold
/// people's files: what is not known to be harmless is named, so a folder nobody thought of costs
/// another prompt and hides nothing. A home itself, and what disks and homes are in, is left out.
fn may_count(dir: &Path) -> bool {
    let parts: Vec<_> = dir.iter().skip(1).filter_map(|p| p.to_str()).collect();
    matches!(
        parts[..],
        ["home", _, _, ..] | ["srv" | "mnt" | "media", _, ..] | ["run", "media", _, _, ..]
    )
}

/// What a whole task does ([`crate::task::read`]), or `None` when that takes more than a prompt
/// shows. Everything is named, or the prompt says that it isn't and in which folder the rest is.
pub fn task(changes: &[Change]) -> Option<String> {
    let at: Vec<&Path> = changes.iter().map(Change::at).collect();
    let fits = |said: &String| said.chars().count() <= SHOWN;
    let said = say(changes, &all(&at));
    if fits(&said) {
        return Some(said);
    }
    let mode = |c: &Change| match c {
        Change::Chmod { mode, .. } => Some(*mode),
        _ => None,
    };
    let dir = folder(&at).filter(|dir| may_count(dir))?;
    if changes.iter().any(|c| mode(c) != mode(&changes[0]))
        || changes[0].dest().is_some_and(|dir| !may_count(dir))
    {
        return None;
    }
    let names = at
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| quoted(Path::new(n)));
    let names: Vec<_> = names.take(NAMED).collect();
    (0..=names.len()).rev().find_map(|n| {
        let some = match n {
            0 => String::new(),
            n => format!(": {} and {} more", names[..n].join(", "), at.len() - n),
        };
        let dir = quoted_in(dir, usize::MAX);
        let what = format!("{} things in {dir} (too many to name{some})", at.len());
        Some(say(changes, &what)).filter(fits)
    })
}

/// The sentence around `what` the changes are to.
fn say(changes: &[Change], what: &str) -> String {
    let over = changes.iter().any(|c| {
        matches!(
            c,
            Change::Write { replace: true, .. } | Change::Move { replace: true, .. }
        )
    });
    let over = if over {
        " What has the same name there may be replaced."
    } else {
        ""
    };
    match changes.first() {
        None => String::new(),
        Some(Change::Write { .. }) => format!("Write {what} and everything in it as root.{over}"),
        Some(c @ Change::Move { .. }) => {
            let into = quoted(c.dest().unwrap_or(Path::new("/")));
            format!("Move {what} and everything in it to {into} as root.{over}")
        }
        Some(Change::Folder { at }) => make_dir(at),
        Some(Change::Rename { from, to }) => rename(from, to, false),
        Some(Change::Delete { .. }) => format!("Delete {what} and everything in it for good, as root."),
        Some(Change::Chmod { .. }) => {
            // each mode with what gets it
            let mut modes: BTreeMap<u32, Vec<&Path>> = BTreeMap::new();
            for c in changes {
                if let Change::Chmod { at, mode } = c {
                    modes.entry(mode & 0o7777).or_default().push(at);
                }
            }
            if let (1, Some(mode)) = (modes.len(), modes.keys().next()) {
                return format!(
                    "Set the permissions of {what} to {mode:o} as root{}.",
                    special(*mode)
                );
            }
            let each: Vec<_> = modes
                .iter()
                .map(|(mode, at)| format!("{} to {mode:o}{}", all(at), special(*mode)))
                .collect();
            format!("Set permissions as root: {}.", each.join("; "))
        }
        Some(Change::Chown { uid, gid, .. }) => format!("Give {what} to {} as root.", owner(*uid, *gid)),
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
        let unseen = "\u{200b}\u{200e}\u{61c}\u{2060}\u{feff}\u{ad}\u{200c}\u{200d}\u{115f}\u{3164}\u{ffa0}\u{2800}\u{fe0f}\u{e0041}\u{a0}\u{2003}″‟";
        for c in unseen.chars() {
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
        ])
        .unwrap();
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

    fn write(to: String) -> Change {
        Change::Write {
            to: to.into(),
            replace: false,
        }
    }

    #[test]
    fn a_task_names_what_it_changes() {
        assert_eq!(
            task(&[write("/etc/a".into())]).unwrap(),
            "Write “/etc/a” and everything in it as root."
        );
        let mut some: Vec<_> = (0..6).map(|n| write(format!("/etc/{n}"))).collect();
        some.push(Change::Write {
            to: "/etc/old".into(),
            replace: true,
        });
        assert_eq!(
            task(&some).unwrap(),
            "Write “0”, “1”, “2”, “3”, “4”, “5” and “old” in “/etc” and everything in it as root. \
             What has the same name there may be replaced."
        );
        let moved = |from: &str| Change::Move {
            from: from.into(),
            to: Path::new("/srv").join(Path::new(from).file_name().unwrap()),
            replace: false,
        };
        assert_eq!(
            task(&[moved("/a/x"), moved("/b/y")]).unwrap(),
            "Move “/a/x” and “/b/y” and everything in it to “/srv” as root."
        );
        let mode = |at: &str, mode| Change::Chmod { at: at.into(), mode };
        assert_eq!(
            task(&[mode("/a/x", 0o644), mode("/b/z", 0o4755), mode("/a/y", 0o644)]).unwrap(),
            "Set permissions as root: “x” and “y” in “/a” to 644; “/b/z” to 4755 (setuid: a \
             program runs as its owner)."
        );
    }

    #[test]
    fn a_task_counts_only_where_people_keep_files() {
        let many = |dir: &str| task(&(0..200).map(|n| write(format!("{dir}/{n}"))).collect::<Vec<_>>());
        assert_eq!(
            many("/srv/app").unwrap(),
            "Write 200 things in “/srv/app” (too many to name: “0”, “1”, “2”, “3” and 196 more) \
             and everything in it as root."
        );
        for dir in ["/home/d/x", "/mnt/disk", "/media/disk", "/run/media/d/disk"] {
            assert!(many(dir).is_some(), "{dir}");
        }
        for dir in [
            "",
            "/etc",
            "/etc/x",
            "/home",
            "/home/d",
            "/srv",
            "/mnt",
            "/run/media/d",
            "/var/lib",
            "/data/x",
            "/srvx/y",
        ] {
            assert_eq!(many(dir), None, "{dir}");
        }
        // one change always has a prompt, whatever it is called
        let odd = format!("/e/{}", "\u{202e}".repeat(80));
        for c in [
            write(odd.clone()),
            Change::Move {
                from: odd.clone().into(),
                to: format!("/f/{}", &odd[3..]).into(),
                replace: true,
            },
        ] {
            assert!(task(&[c]).is_some());
        }
    }
}
