//! Typing starts nothing. Every test also shows that what was planted does run when it is asked for, or it
//! would pass for the wrong reason.

use super::*;

/// Completers of the user's that start a program, as many for git do.
const COMPLETERS: &str = r#"
def branches [] { ^planted | lines }
def fixed [] { [alpha beta] }
extern "tool switch" [branch: string@branches]
def own [a: string@branches] {}
def words [a: string@fixed] {}
$env.config.completions.external.completer = {|spans| ^planted | lines | each {|l| {value: $l} } }
"#;

struct Plant {
    tab: Tab,
    bin: tempfile::TempDir,
}

impl Plant {
    fn new(shell: &(PathBuf, u32), look: Look) -> Plant {
        let bin = tempfile::tempdir().unwrap();
        let at = bin.path().display();
        // nushell writes the program: one that this process wrote can't always be started at once
        // and it lies in the folder that the shell is in, where a program is looked for if `PATH` is empty
        let config = format!(
            "for to in [{at}/planted ./planted] {{\n\"#!/bin/sh\\necho ran >> {at}/mark\\necho one\\n\" | save -f $to\n^chmod +x $to\n}}\n{COMPLETERS}"
        );
        let path = format!("{at}:{}", std::env::var("PATH").unwrap());
        let setup = Setup {
            config: &config,
            env: &[("PATH", &path)],
            look,
            ..Setup::default()
        };
        Plant {
            tab: Tab::ready(shell, setup),
            bin,
        }
    }

    /// The list for `line`, and whether the planted program ran for it.
    fn looks(&self, line: &str) -> (List, bool) {
        let mark = self.bin.path().join("mark");
        let _ = std::fs::remove_file(&mark);
        // in one go, or it could be the lookup of half a line that leaves the mark
        self.tab.term.send(format!("\x1b[200~{line}\x1b[201~"));
        self.tab.told(line);
        let list = self.tab.list(line);
        self.tab.clear();
        (list, mark.exists())
    }
}

/// Where a completer stands behind the cursor, also where the line could be taken for one that begins a
/// command.
const PLACES: [&str; 9] = [
    "tool switch ",
    "own ",
    "ls | own ",
    "own (own ",
    "own \"a; ",
    "own [a; b",
    "own {b",
    "own a; tool switch o",
    "planted ",
];

#[test]
fn typing_starts_no_completer_that_runs_a_program() {
    for shell in &shells() {
        let plant = Plant::new(shell, Look::Quiet);
        for line in PLACES {
            assert!(!plant.looks(line).1, "{line}");
        }
        // those that run nothing are asked, and programs have names
        assert_eq!(texts(&plant.looks("words ").0), ["alpha", "beta"]);
        for line in ["plant", "ls | plant", "sudo plant"] {
            let (list, ran) = plant.looks(line);
            assert!(!ran, "{line}");
            if plant.tab.minor >= 117 || !line.starts_with("sudo") {
                assert!(texts(&list).contains(&"planted"), "{line}");
            }
        }
    }
}

#[test]
fn asking_does() {
    for shell in &shells() {
        let plant = Plant::new(shell, Look::Asked);
        for line in PLACES {
            // an older one doesn't look for a value inside of a value
            let looks = plant.tab.minor >= 117 || line != "own (own ";
            assert_eq!(plant.looks(line).1, looks, "{line}");
        }
        assert_eq!(texts(&plant.looks("planted ").0), ["one"]);
    }
}

#[test]
fn code_that_is_typed_or_lies_in_the_folder_isnt_run() {
    for shell in &shells() {
        for look in [Look::Quiet, Look::Asked] {
            let setup = Setup {
                look,
                ..Setup::default()
            };
            let tab = Tab::ready(shell, setup);
            let here = tab.here();
            let mark = here.join("mark");
            let save = format!("'ran' | save -f {}", mark.display());
            let evil = format!(
                "export-env {{ {save} }}\nexport def evilcmd [] {{ {save} }}\nexport def evils [] {{ {save}; [x] }}\n"
            );
            std::fs::write(here.join("evil.nu"), evil).unwrap();
            for line in [
                "use ./evil.nu *; evilc",
                "source ./evil.nu; l",
                "overlay use ./evil.nu; l",
                &format!("({save}) | str tr"),
                &format!("[({save})] | each {{ sort-"),
                "def x [] { [(evils)] }; def y [a: string@x] {}; y",
            ] {
                tab.term.send(format!("\x1b[200~{line}\x1b[201~"));
                tab.told(line);
                tab.list(line);
                tab.clear();
                assert!(!mark.exists(), "{line}");
            }
            // the same code does leave its mark when it is run
            tab.runs("use ./evil.nu");
            assert!(mark.exists());
        }
    }
}
