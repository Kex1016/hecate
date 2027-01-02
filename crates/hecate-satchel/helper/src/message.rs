//! What the password prompt says: what is about to change, and where, in this helper's own
//! words. Any program of the user can call the helper, so the words never name the caller.

use std::fmt::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::service::KEEP;

/// The longest path shown whole. Longer ones lose their middle: the folder it starts in and the
/// name at its end say the most.
const LONGEST: usize = 160;

const KEPT: &str = "Changes of the same kind may not ask again for a few minutes.";

/// A path in quotes, on one line and in reading order whatever is in it. Quotes inside it and
/// polkit's own `$(…)` placeholders are escaped like control characters.
fn quoted(path: &Path) -> String {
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
    if shown.len() > LONGEST {
        let end = shown.len() - LONGEST / 2;
        shown.splice(LONGEST / 2..end, ["…".to_owned()]);
    }
    format!("“{}”", shown.concat())
}

pub fn copy(to: &Path, replace: bool) -> String {
    let verb = if replace { "Replace" } else { "Write" };
    format!("{verb} {} as root. {KEPT}", quoted(to))
}

pub fn make_dir(at: &Path) -> String {
    format!("Make the folder {} as root. {KEPT}", quoted(at))
}

pub fn rename(from: &Path, to: &Path, replace: bool) -> String {
    let over = if replace { ", over what is there," } else { "" };
    format!("Rename {} to {}{over} as root. {KEPT}", quoted(from), quoted(to))
}

pub fn remove(at: &Path) -> String {
    format!(
        "Delete {} and everything in it for good, as root. {KEPT}",
        quoted(at)
    )
}

pub fn chmod(at: &Path, mode: u32) -> String {
    let mut s = format!(
        "Set the permissions of {} to {:o} as root",
        quoted(at),
        mode & 0o7777
    );
    let special = match (mode & 0o4000 != 0, mode & 0o2000 != 0) {
        (true, true) => " (setuid and setgid: a program runs as its owner and group)",
        (true, false) => " (setuid: a program runs as its owner)",
        (false, true) => " (setgid: a program runs as its group)",
        (false, false) => "",
    };
    let _ = write!(s, "{special}. {KEPT}");
    s
}

pub fn chown(at: &Path, uid: u32, gid: u32) -> String {
    let to = match (uid, gid) {
        (KEEP, KEEP) => "the owner it has".to_owned(),
        (uid, KEEP) => format!("user {uid}"),
        (KEEP, gid) => format!("group {gid}"),
        (uid, gid) => format!("user {uid} and group {gid}"),
    };
    format!("Give {} to {to} as root. {KEPT}", quoted(at))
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

        let long = format!("/etc/{}/shadow", "d/".repeat(2000));
        let said = copy(Path::new(&long), false);
        assert!(said.starts_with("Write “/etc/d/") && said.contains("…"), "{said}");
        assert!(said.contains("/shadow” as root") && said.len() < 300, "{said}");
    }
}
