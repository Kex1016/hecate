//! Real repositories made by git, folders planted to do harm, and both the real carapace and stand-ins
//! for it. Without git, make, nu or carapace on `PATH` they fail.

use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use super::*;
use crate::suggest::{Kind, PlaceKind};

mod branches;
mod hostile;
mod programs;

/// Longer than a look may take by far, and shorter than forever.
const PATIENCE: Duration = Duration::from_secs(10);

fn tool(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("these tests need {name} on PATH"))
}

/// A program written so that no other test's child still holds it open when it is started.
fn program(path: &Path, text: &str) {
    let mut sh = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());
}

fn facts(row: &Suggestion) -> Vec<(&str, &str)> {
    row.facts.iter().map(|(word, says)| (&**word, &**says)).collect()
}

/// Somebody's home, with a folder in it that the shell is in.
struct Desk {
    top: TempDir,
    folder: PathBuf,
    path: Vec<PathBuf>,
    stop: AtomicBool,
}

impl Desk {
    /// Nothing is on its `PATH`.
    fn new() -> Desk {
        let top = tempfile::tempdir().unwrap();
        for dir in ["home", "work", "bin"] {
            fs::create_dir(top.path().join(dir)).unwrap();
        }
        Desk {
            folder: top.path().join("work"),
            top,
            path: vec![],
            stop: AtomicBool::new(false),
        }
    }

    /// The `PATH` of these tests, with the real programs.
    fn real() -> Desk {
        tool("carapace");
        let mut desk = Desk::new();
        desk.path = std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
        desk
    }

    /// `text` is the program that stands in for carapace. `$TOP` in it is this desk's folder.
    fn with(text: &str) -> Desk {
        let mut desk = Desk::new();
        let top = desk.top.path().display().to_string();
        program(&desk.at("bin/carapace"), &text.replace("$TOP", &top));
        desk.path = vec![desk.at("bin")];
        desk
    }

    fn at(&self, name: &str) -> PathBuf {
        self.top.path().join(name)
    }

    fn env(&self) -> Vec<(OsString, OsString)> {
        let path = std::env::join_paths(&self.path).unwrap();
        vec![
            ("PATH".into(), path),
            ("HOME".into(), self.at("home").into()),
            ("XDG_CONFIG_HOME".into(), self.at("home/.config").into()),
            ("XDG_CACHE_HOME".into(), self.at("home/.cache").into()),
        ]
    }

    fn git(&self, folder: &Path, args: &[&str]) {
        let out = Command::new(tool("git"))
            .args([
                "-c",
                "user.name=a",
                "-c",
                "user.email=a@b",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(["-c", "protocol.file.allow=always", "-c", "commit.gpgSign=false"])
            // it would go on behind the test's back, and never end in a file that has no end
            .args(["-c", "maintenance.auto=false"])
            .args(args)
            .current_dir(folder)
            .env("HOME", self.at("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("XDG_CONFIG_HOME")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A repository with a commit, in the folder.
    fn repository() -> Desk {
        let desk = Desk::new();
        desk.start(&desk.folder);
        desk
    }

    fn start(&self, folder: &Path) {
        fs::create_dir_all(folder).unwrap();
        self.git(folder, &["init", "-q"]);
        self.git(folder, &["commit", "-q", "--allow-empty", "-m", "first"]);
    }

    /// What is found for a line of words with one space between them.
    fn look(&self, line: &str) -> List {
        let start = line.rfind(' ').unwrap() + 1;
        let told = Told::new(line, line.len(), &self.folder).unwrap();
        let command: Vec<String> = line.split(' ').map(str::to_owned).collect();
        let place = Place {
            kind: PlaceKind::External(command.len() - 2),
            command,
            word: start..line.len(),
            shape: None,
        };
        let list = look(7, &told, &place, &self.env(), &self.stop);
        assert_eq!((list.number, list.source), (7, Source::Quiet));
        for row in &list.rows {
            assert_eq!(row.replaces.end, line.len(), "{row:?}");
            assert!(row.replaces.start >= start, "{row:?}");
        }
        list
    }

    fn texts(&self, line: &str) -> Vec<String> {
        self.look(line)
            .rows
            .iter()
            .map(|row| row.text.to_string())
            .collect()
    }
}

#[test]
fn nothing_is_looked_for_where_the_shell_knows_the_command_itself() {
    let desk = Desk::repository();
    let told = Told::new("git checkout m", 14, &desk.folder).unwrap();
    for kind in [
        PlaceKind::Command,
        PlaceKind::Flag,
        PlaceKind::Positional(0),
        PlaceKind::Other,
    ] {
        let place = Place {
            kind,
            command: ["git", "checkout", "m"].map(String::from).to_vec(),
            word: 13..14,
            shape: None,
        };
        let list = look(7, &told, &place, &desk.env(), &desk.stop);
        assert_eq!(list, List::new(7, Source::Quiet));
    }
}

#[test]
fn a_place_that_isnt_in_the_line_gives_nothing() {
    let desk = Desk::repository();
    let told = Told::new("git checkout é", 15, &desk.folder).unwrap();
    for word in [13..90, 14..15, 0..3] {
        let place = Place {
            kind: PlaceKind::External(1),
            command: ["git", "checkout", ""].map(String::from).to_vec(),
            word,
            shape: None,
        };
        assert!(look(7, &told, &place, &desk.env(), &desk.stop).rows.is_empty());
    }
}
