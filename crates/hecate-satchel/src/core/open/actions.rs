//! The user's own context-menu entries: `[[action]]` in `hecate-satchel.toml` (a name, what it
//! applies to, a command, once per file or once for all of them).
//!
//! The command line uses the desktop entry's file codes: `%f` is one file, `%F` is all of them,
//! `%d` is the folder. With no code the files are appended.
//!
//! A shell gets its files as arguments: `sh -c 'sort "$1" > sorted' sh %f`. A code inside the
//! script itself is refused, since a file named `$(...)` would run there. That can only be told for
//! the usual shells and interpreters: `ssh host 'cat %f'` or `watch 'cat %f'` still run the name.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use hecate_keys::action::split_words;

use crate::core::config::{ActionMode, UserAction};

/// A file an action may apply to.
#[derive(Clone, Copy, Debug)]
pub struct Subject<'a> {
    pub path: &'a Path,
    pub mime: &'a str,
}

/// Does the action apply to this file? With no `match` it applies to every file; with both
/// `mime` and `glob`, either is enough.
pub fn applies(action: &UserAction, file: Subject<'_>) -> bool {
    applies_to_all(action, [file])
}

/// Does the action apply to every one of these files?
pub fn applies_to_all<'a>(action: &UserAction, files: impl IntoIterator<Item = Subject<'a>>) -> bool {
    let rule = &action.r#match;
    if rule.mime.is_empty() && rule.glob.is_empty() {
        return true;
    }
    // compiled once: a selection can be a whole big folder
    let globs: Vec<Glob> = rule.glob.iter().filter_map(|g| Glob::new(g)).collect();
    files
        .into_iter()
        .all(|f| rule.mime.iter().any(|p| mime_matches(p, f.mime)) || globs.iter().any(|g| g.matches(f.path)))
}

fn mime_matches(pattern: &str, mime: &str) -> bool {
    match pattern.strip_suffix("/*") {
        Some(major) => mime.split_once('/').is_some_and(|(m, _)| m == major),
        None => pattern == mime,
    }
}

struct Glob {
    matcher: globset::GlobMatcher,
    whole_path: bool,
}

impl Glob {
    /// A glob with no `/` matches the file name (`*.png`); with one it matches the whole path.
    fn new(glob: &str) -> Option<Glob> {
        let g = globset::GlobBuilder::new(glob).literal_separator(true).build();
        Some(Glob {
            matcher: g.ok()?.compile_matcher(),
            whole_path: glob.contains('/'),
        })
    }

    fn matches(&self, path: &Path) -> bool {
        if self.whole_path {
            self.matcher.is_match(path)
        } else {
            path.file_name().is_some_and(|n| self.matcher.is_match(n))
        }
    }
}

/// The command lines for `files`: one per file in `each` mode, one in `all` mode.
pub fn commands(action: &UserAction, files: &[PathBuf]) -> Result<Vec<Vec<OsString>>, String> {
    let words = split_words(&action.run).map_err(|e| e.to_string())?;
    if words.is_empty() {
        return Err("the action has an empty command".into());
    }
    if let Some(i) = script(&words)
        && ["%f", "%F", "%d"].iter().any(|c| words[i].contains(c))
    {
        return Err(
            "a file's name inside a script could run as a command: put %f after it, as in sh -c 'cat \"$1\"' sh %f"
                .into(),
        );
    }
    let has_one = words.iter().any(|w| w.contains("%f"));
    let has_all = words.iter().any(|w| w.contains("%F"));
    let one = |f: &PathBuf| -> Vec<OsString> { expand(&words, std::slice::from_ref(f), false) };
    Ok(match action.mode {
        ActionMode::Each => files.iter().map(one).collect(),
        ActionMode::All => {
            if has_one && !has_all {
                // `%f` in an "all at once" action takes the first file; the rest would be
                // silently dropped, so say so.
                return Err("an action that runs once for all files must use %F, not %f".into());
            }
            vec![expand(&words, files, true)]
        }
    })
}

/// Which word is a script that a shell or another interpreter runs (`sh -c <this>`), also behind
/// other programs (`env A=b bash -lc <this>`).
fn script(words: &[String]) -> Option<usize> {
    let (at, flags) = words.iter().enumerate().find_map(|(i, w)| {
        let name = Path::new(w).file_name()?.to_str()?;
        let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        let flags = match name {
            "sh" | "bash" | "dash" | "ash" | "zsh" | "ksh" | "mksh" | "fish" | "nu" | "su" | "script"
            | "python" => "c",
            "perl" | "ruby" | "node" | "lua" => "eE",
            "nix-shell" => "",
            _ => return None,
        };
        Some((i, flags))
    })?;
    let asks = |w: &String| match w.strip_prefix("--") {
        Some(long) => ["command", "commands", "eval", "run"].contains(&long),
        None => w
            .strip_prefix('-')
            .is_some_and(|f| f.ends_with(|c| flags.contains(c))),
    };
    let flag = at + 1 + words[at + 1..].iter().position(asks)?;
    // more flags may come before the script
    (flag + 1..words.len()).find(|i| !words[*i].starts_with('-'))
}

fn expand(words: &[String], files: &[PathBuf], all: bool) -> Vec<OsString> {
    let any_code = words.iter().any(|w| w.contains("%f") || w.contains("%F"));
    let dir = files
        .first()
        .and_then(|f| f.parent())
        .map(|p| p.as_os_str().to_owned())
        .unwrap_or_default();
    let mut out: Vec<OsString> = Vec::new();
    for w in words {
        if w == "%F" {
            out.extend(files.iter().map(|f| f.as_os_str().to_owned()));
            continue;
        }
        let mut piece = OsString::new();
        let mut rest = w.as_str();
        while let Some(i) = rest.find('%') {
            piece.push(&rest[..i]);
            match rest[i + 1..].chars().next() {
                Some('f') => piece.push(files.first().map(|f| f.as_os_str()).unwrap_or_default()),
                Some('F') => {
                    for (n, f) in files.iter().enumerate() {
                        if n > 0 {
                            piece.push(" ");
                        }
                        piece.push(f);
                    }
                }
                Some('d') => piece.push(&dir),
                Some('%') => piece.push("%"),
                _ => {
                    piece.push("%");
                    rest = &rest[i + 1..];
                    continue;
                }
            }
            rest = &rest[i + 2..];
        }
        piece.push(rest);
        out.push(piece);
    }
    if !any_code {
        let take: &[PathBuf] = if all { files } else { &files[..files.len().min(1)] };
        out.extend(take.iter().map(|f| f.as_os_str().to_owned()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::ActionRule;

    fn action(run: &str, mode: ActionMode, mime: &[&str], glob: &[&str]) -> UserAction {
        UserAction {
            name: "a".into(),
            run: run.into(),
            r#match: ActionRule {
                mime: mime.iter().map(|s| s.to_string()).collect(),
                glob: glob.iter().map(|s| s.to_string()).collect(),
            },
            mode,
            terminal: false,
        }
    }

    fn files(f: &[&str]) -> Vec<PathBuf> {
        f.iter().map(PathBuf::from).collect()
    }

    fn s(c: &[OsString]) -> Vec<String> {
        c.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn matching() {
        let img = action("x", ActionMode::Each, &["image/*"], &[]);
        let png = action("x", ActionMode::Each, &[], &["*.png"]);
        let pdf = action("x", ActionMode::Each, &["application/pdf"], &[]);
        let any = action("x", ActionMode::Each, &[], &[]);
        let f = Subject {
            path: Path::new("/a/b/pic.png"),
            mime: "image/png",
        };
        assert!(applies(&img, f) && applies(&png, f) && applies(&any, f));
        assert!(!applies(&pdf, f));
        let g = Subject {
            path: Path::new("/a/b/doc.pdf"),
            mime: "application/pdf",
        };
        assert!(applies(&pdf, g) && !applies(&img, g) && !applies(&png, g));
        let both = action("x", ActionMode::Each, &["application/pdf"], &["*.png"]);
        assert!(applies(&both, f) && applies(&both, g));
        let imgtype = Subject {
            path: Path::new("/a/photo"),
            mime: "image/jpeg",
        };
        assert!(applies(&img, imgtype));
        assert!(!applies(
            &action("x", ActionMode::Each, &["imag/*"], &[]),
            imgtype
        ));
    }

    #[test]
    fn a_selection_must_match_as_a_whole() {
        let png = action("x", ActionMode::Each, &["image/*"], &["*.svg"]);
        let f = |path: &'static str, mime| Subject {
            path: Path::new(path),
            mime,
        };
        assert!(applies_to_all(
            &png,
            [f("/a.png", "image/png"), f("/b.svg", "text/xml")]
        ));
        assert!(!applies_to_all(
            &png,
            [f("/a.png", "image/png"), f("/b.txt", "text/plain")]
        ));
    }

    #[test]
    fn glob_with_a_slash_matches_the_path() {
        let a = action("x", ActionMode::Each, &[], &["**/src/*.rs"]);
        assert!(applies(
            &a,
            Subject {
                path: Path::new("/p/src/main.rs"),
                mime: "text/x-rust"
            }
        ));
        assert!(!applies(
            &a,
            Subject {
                path: Path::new("/p/lib/main.rs"),
                mime: "text/x-rust"
            }
        ));
    }

    #[test]
    fn each_runs_once_per_file() {
        let a = action("mogrify -resize 50% %f", ActionMode::Each, &[], &[]);
        let c = commands(&a, &files(&["/a/1.png", "/a/2.png"])).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(s(&c[0]), ["mogrify", "-resize", "50%", "/a/1.png"]);
        assert_eq!(s(&c[1])[3], "/a/2.png");
    }

    #[test]
    fn all_runs_once() {
        let a = action("tar cf out.tar %F", ActionMode::All, &[], &[]);
        let c = commands(&a, &files(&["/a/1", "/a/2 x"])).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(s(&c[0]), ["tar", "cf", "out.tar", "/a/1", "/a/2 x"]);
    }

    #[test]
    fn no_code_appends_the_files() {
        let a = action("shred -u", ActionMode::Each, &[], &[]);
        let c = commands(&a, &files(&["/a/1", "/a/2"])).unwrap();
        assert_eq!(s(&c[0]), ["shred", "-u", "/a/1"]);
        let a = action("sha256sum", ActionMode::All, &[], &[]);
        let c = commands(&a, &files(&["/a/1", "/a/2"])).unwrap();
        assert_eq!(s(&c[0]), ["sha256sum", "/a/1", "/a/2"]);
    }

    #[test]
    fn folder_code_and_literal_percent() {
        let a = action("cp %f %d/backup 100%%", ActionMode::Each, &[], &[]);
        let c = commands(&a, &files(&["/a/1"])).unwrap();
        assert_eq!(s(&c[0]), ["cp", "/a/1", "/a/backup", "100%"]);
        let a = action("echo 50%", ActionMode::Each, &[], &[]);
        let c = commands(&a, &files(&["/a/1"])).unwrap();
        assert_eq!(s(&c[0]), ["echo", "50%", "/a/1"]);
    }

    #[test]
    fn a_name_never_ends_up_inside_a_script() {
        let bad = files(&["/a/x $(touch pwned).txt"]);
        for run in [
            "sh -c 'cat %f > out'",
            "sh -c %f",
            "/usr/bin/env A=b bash -e -lc 'cat %F'",
            "bash -c -e 'cd %d'",
            "kitty -e zsh -ic 'less %f'",
            "python3.12 -c 'open(\"%f\")'",
            "perl -ne 'print \"%f\"'",
            "nu --commands 'open %f'",
            "nix-shell -p jq --run 'jq . %f'",
        ] {
            for mode in [ActionMode::Each, ActionMode::All] {
                let e = commands(&action(run, mode, &[], &[]), &bad).unwrap_err();
                assert!(e.contains("could run as a command"), "{run}: {e}");
            }
        }
        // as an argument it is only a name, and a word that no shell reads takes it anywhere
        for run in [
            "sh -c 'cat \"$1\" > out' sh %f",
            "bash script.sh %f",
            "bash -e %f",
            "gcc -c %f",
            "cp %f %f.bak",
            "notify-send 'sent (%f)'",
            "viewer --file=%f",
            "sh -c 'echo 100%%' sh %f",
        ] {
            let c = commands(&action(run, ActionMode::Each, &[], &[]), &bad).unwrap();
            assert!(
                c[0].iter()
                    .any(|w| w.to_string_lossy().contains("$(touch pwned)")),
                "{run}"
            );
        }
    }

    #[test]
    fn mistakes_are_errors() {
        assert!(commands(&action("", ActionMode::Each, &[], &[]), &files(&["/a"])).is_err());
        assert!(commands(&action("x \"oops", ActionMode::Each, &[], &[]), &files(&["/a"])).is_err());
        assert!(commands(&action("x %f", ActionMode::All, &[], &[]), &files(&["/a", "/b"])).is_err());
    }
}
