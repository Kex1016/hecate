//! What the password prompt says: what is about to change, and where, in this helper's own
//! words. Any program of the user can call the helper, so the words never name the caller.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::service::KEEP;
use crate::task::Change;

/// The longest path shown whole. Longer ones lose their middle: the folder it starts in and the
/// name at its end say the most.
const LONGEST: usize = 120;

/// What the shell's password box shows of a prompt (`ASKED` in its `panels/polkit`); it cuts the
/// middle out of a longer one. Room for 20 long names, so that an ordinary task asks once.
const SHOWN: usize = 2000;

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
                // the box draws several spaces as one
                ' ' if shown.last().is_some_and(|l| l == " ") => "\\u{20}".to_owned(),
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

/// “a”, “b” and “c”.
fn and(all: &[String]) -> String {
    match all {
        [start @ .., last] if !start.is_empty() => format!("{} and {last}", start.join(", ")),
        _ => all.concat(),
    }
}

/// Their folder, when it is the same for all.
fn folder<'a>(paths: &[&'a Path]) -> Option<&'a Path> {
    let dir = paths.first()?.parent()?;
    paths.iter().all(|p| p.parent() == Some(dir)).then_some(dir)
}

/// What a system, or everybody's home, goes by, on whatever disk it is.
const SYSTEM: [&str; 13] = [
    "bin", "boot", "etc", "home", "lib", "lib64", "nix", "opt", "root", "sbin", "srv", "usr", "var",
];

/// Whether these, all in `dir`, may be counted in place of named. Only in folders that hold
/// people's files: what is not known to be harmless is named, so a folder nobody thought of costs
/// another prompt and hides nothing. A home itself, what disks and homes are in, and what looks
/// like a system or its homes on another disk is left out.
fn may_count(dir: &Path, paths: &[&Path]) -> bool {
    let parts: Vec<_> = dir.iter().skip(1).filter_map(|p| p.to_str()).collect();
    let system = |name: &str| SYSTEM.contains(&name);
    match &parts[..] {
        // in a home such names are somebody's project
        ["home", _, _, ..] => true,
        ["srv" | "mnt" | "media", rest @ ..] | ["run", "media", _, rest @ ..] => {
            let mut names = paths.iter().filter_map(|p| p.file_name()?.to_str());
            !rest.is_empty() && !rest.iter().any(|n| system(n)) && !names.any(system)
        }
        _ => false,
    }
}

/// What a whole task does ([`crate::task::read`]), or `None` when that takes more than a prompt
/// shows. What happens and where comes first, where it is seen without scrolling. Everything is
/// named, or the prompt says that it isn't.
pub fn task(changes: &[Change]) -> Option<String> {
    if let [one] = changes {
        return Some(single(one));
    }
    let at: Vec<&Path> = changes.iter().map(Change::at).collect();
    let dir = folder(&at);
    let what = head(changes, &at, dir);
    let fits = |said: &String| said.chars().count() <= SHOWN;
    let name = |p: &Path, longest| match (dir, p.file_name()) {
        (Some(_), Some(name)) => quoted_in(Path::new(name), longest),
        _ => quoted_in(p, longest),
    };
    let named = |some: &[&Path]| and(&some.iter().map(|p| name(p, usize::MAX)).collect::<Vec<_>>());
    let modes = modes(changes);
    let said = if modes.len() > 1 {
        let each: Vec<_> = modes
            .iter()
            .map(|(mode, at)| format!("to {mode:o}{}: {}", special(*mode), named(at)))
            .collect();
        format!("{what} T{}.", &each.join("; ")[1..])
    } else {
        format!("{what} They are: {}.", named(&at))
    };
    if fits(&said) {
        return Some(said);
    }
    let count = dir.is_some_and(|dir| may_count(dir, &at))
        && changes[0].dest().is_none_or(|dir| may_count(dir, &at))
        && modes.len() < 2;
    if !count {
        return None;
    }
    let names: Vec<_> = at.iter().take(NAMED).map(|p| name(p, LONGEST)).collect();
    let more = at.len() - names.len();
    let said = format!(
        "{what} They are too many to name: {} and {more} more.",
        names.join(", ")
    );
    Some(said).filter(fits)
}

/// What gets each mode, the special ones first.
fn modes(changes: &[Change]) -> Vec<(u32, Vec<&Path>)> {
    let mut modes: BTreeMap<_, Vec<&Path>> = BTreeMap::new();
    for c in changes {
        if let Change::Chmod { at, mode } = c {
            let mode = mode & 0o7777;
            modes
                .entry((special(mode).is_empty(), mode))
                .or_default()
                .push(at);
        }
    }
    modes.into_iter().map(|((_, mode), at)| (mode, at)).collect()
}

/// The prompt for one change.
fn single(change: &Change) -> String {
    match change {
        Change::Write { to, .. } => {
            format!(
                "Write {} and everything in it as root.{}",
                quoted(to),
                over(&[change])
            )
        }
        Change::Move { from, .. } => format!(
            "Move {} and everything in it to {} as root.{}",
            quoted(from),
            quoted(change.dest().unwrap_or(Path::new("/"))),
            over(&[change])
        ),
        Change::Folder { at } => make_dir(at),
        Change::Rename { from, to } => rename(from, to, false),
        Change::Delete { at } => remove(at),
        Change::Chmod { at, mode } => chmod(at, *mode),
        Change::Chown { at, uid, gid } => chown(at, *uid, *gid),
    }
}

fn over(changes: &[&Change]) -> &'static str {
    let over = changes.iter().any(|c| {
        matches!(
            c,
            Change::Write { replace: true, .. } | Change::Move { replace: true, .. }
        )
    });
    if over {
        " What has the same name there may be replaced."
    } else {
        ""
    }
}

/// What several changes do and where: all but the names.
fn head(changes: &[Change], at: &[&Path], dir: Option<&Path>) -> String {
    const DEEP: &str = "folders with everything in them";
    let whole = |p: &Path| quoted_in(p, usize::MAX);
    let n = at.len();
    let place = dir.map_or_else(
        || {
            let folders: BTreeSet<_> = at.iter().filter_map(|p| p.parent()).collect();
            format!("{} folders", folders.len())
        },
        whole,
    );
    let into = changes[0].dest().map(whole).unwrap_or_default();
    let over = over(&changes.iter().collect::<Vec<_>>());
    match &changes[0] {
        Change::Write { .. } => format!("Write {n} things into {into} as root, {DEEP}.{over}"),
        Change::Move { .. } => {
            format!("Move {n} things from {place} to {into} as root, {DEEP}.{over}")
        }
        Change::Delete { .. } => format!("Delete {n} things in {place} for good as root, {DEEP}."),
        Change::Chmod { .. } => match &modes(changes)[..] {
            [(mode, _)] => format!(
                "Set the permissions of {n} things in {place} to {mode:o} as root{}.",
                special(*mode)
            ),
            _ => format!("Change the permissions of {n} things in {place} as root."),
        },
        Change::Chown { uid, gid, .. } => {
            format!("Give {n} things in {place} to {} as root.", owner(*uid, *gid))
        }
        // these come alone
        Change::Folder { .. } | Change::Rename { .. } => String::new(),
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
        assert!(remove(Path::new("/a/b  c")).contains("b \\u{20}c"));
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
            "Delete 2 things in “/a” for good as root, folders with everything in them. They \
             are: “x\\u{201d} as root. \\u{201c}\\u{24}(b)” and “\\u{202e}y”."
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
    fn a_task_says_what_and_where_before_the_names() {
        assert_eq!(
            task(&[write("/etc/a".into())]).unwrap(),
            "Write “/etc/a” and everything in it as root."
        );
        let some = [
            write("/etc/0".into()),
            write("/etc/1".into()),
            Change::Write {
                to: "/etc/old".into(),
                replace: true,
            },
        ];
        assert_eq!(
            task(&some).unwrap(),
            "Write 3 things into “/etc” as root, folders with everything in them. What has the \
             same name there may be replaced. They are: “0”, “1” and “old”."
        );
        assert_eq!(
            task(&[moved("/a/x", "/srv"), moved("/b/y", "/srv")]).unwrap(),
            "Move 2 things from 2 folders to “/srv” as root, folders with everything in them. \
             They are: “/a/x” and “/b/y”."
        );
        let delete = |at: &str| Change::Delete { at: at.into() };
        assert_eq!(
            task(&[delete("/a/x"), delete("/a/y")]).unwrap(),
            "Delete 2 things in “/a” for good as root, folders with everything in them. They \
             are: “x” and “y”."
        );
        assert_eq!(
            task(&[mode("/a/x", 0o644), mode("/a/y", 0o644)]).unwrap(),
            "Set the permissions of 2 things in “/a” to 644 as root. They are: “x” and “y”."
        );
        let own = |at: &str| Change::Chown {
            at: at.into(),
            uid: 1000,
            gid: KEEP,
        };
        assert_eq!(
            task(&[own("/a/x"), own("/a/y")]).unwrap(),
            "Give 2 things in “/a” to user 1000 as root. They are: “x” and “y”."
        );
        // what a program runs as its owner from comes first
        assert_eq!(
            task(&[mode("/a/x", 0o644), mode("/b/z", 0o4755), mode("/a/y", 0o644)]).unwrap(),
            "Change the permissions of 3 things in 2 folders as root. To 4755 (setuid: a program \
             runs as its owner): “/b/z”; to 644: “/a/x” and “/a/y”."
        );
    }

    #[test]
    fn twenty_long_names_fit_in_one_prompt() {
        let put: Vec<_> = (10..30)
            .map(|n| Change::Write {
                to: format!("/var/lib/somewhere/deep/{n}-{}.jpg", "n".repeat(63)).into(),
                replace: true,
            })
            .collect();
        let said = task(&put).expect("one prompt");
        for n in 10..30 {
            assert!(said.contains(&format!("“{n}-n")), "{said}");
        }
        let head: String = said.chars().take(200).collect();
        assert!(
            head.starts_with("Write 20 things into “/var/lib/somewhere/deep” as root"),
            "{head}"
        );
        assert!(head.contains("may be replaced."), "{head}");
    }

    fn moved(from: &str, to: &str) -> Change {
        Change::Move {
            from: from.into(),
            to: Path::new(to).join(Path::new(from).file_name().unwrap()),
            replace: false,
        }
    }

    fn mode(at: &str, mode: u32) -> Change {
        Change::Chmod { at: at.into(), mode }
    }

    #[test]
    fn a_task_counts_only_where_people_keep_files() {
        let many = |dir: &str| task(&(0..1000).map(|n| write(format!("{dir}/{n}"))).collect::<Vec<_>>());
        assert_eq!(
            many("/srv/app").unwrap(),
            "Write 1000 things into “/srv/app” as root, folders with everything in them. They are \
             too many to name: “0”, “1”, “2”, “3” and 996 more."
        );
        for dir in [
            "/home/d/x",
            "/home/d/x/etc",
            "/mnt/disk",
            "/media/disk",
            "/run/media/d/disk",
        ] {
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
            // homes and systems somewhere else
            "/srv/home",
            "/srv/home/d",
            "/mnt/data/home",
            "/mnt/root",
            "/mnt/disk/etc",
            "/mnt/disk/usr/lib",
        ] {
            assert_eq!(many(dir), None, "{dir}");
        }
        // one change always has a prompt, whatever it is called
        let odd = format!("/e/{}", "\u{202e}".repeat(80));
        for c in [write(odd.clone()), moved(&odd, "/f")] {
            assert!(task(&[c]).is_some());
        }
    }

    /// What may not be counted, though its folder may.
    #[test]
    fn counting_hides_no_mode_no_system_and_no_other_place() {
        let some = |worst: Change, each: &dyn Fn(String) -> Change| {
            let all = (0..1000).map(|n| each(format!("/srv/app/{n}")));
            let all: Vec<_> = all.chain([worst]).collect();
            task(&all)
        };
        let plain = |at: String| mode(&at, 0o644);
        assert!(some(mode("/srv/app/x", 0o644), &plain).is_some());
        assert_eq!(some(mode("/srv/app/x", 0o4755), &plain), None, "another mode");
        for worst in ["etc", "usr", "home"] {
            let at = format!("/srv/app/{worst}");
            assert_eq!(some(mode(&at, 0o644), &plain), None, "{worst}");
        }
        assert!(some(moved("/srv/app/x", "/mnt/disk"), &|at| moved(&at, "/mnt/disk")).is_some());
        assert_eq!(
            some(moved("/srv/app/x", "/etc"), &|at| moved(&at, "/etc")),
            None,
            "into /etc"
        );
    }
}
