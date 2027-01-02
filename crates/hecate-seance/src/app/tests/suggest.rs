//! The suggestions in a whole window over a real nushell: what the keys, the mouse and the gamepad do, and
//! that no key is lost, doubled or held back. The shells are those of `crate::shell::suggest`'s tests.
//!
//! The socket needs a runtime folder, which is a variable of the process, so each test runs in one of its
//! own.

use std::path::PathBuf;
use std::sync::mpsc;

use haiiro_iced::iced::{Event as Heard, Point, mouse};
use haiiro_iced::testing::{Ui, redraw};
use hecate_seance::input::Shown;
use hecate_seance::suggest::Kind as Is;
use hecate_seance::vt::fmt::{Format, Formatter};
use hecate_seance::vt::point::{Coordinate, Point as Place};
use hecate_seance::vt::terminal::ScrollViewport;
use hecate_seance::widget::Grid;

use super::sight::Live;
use super::*;

const NONE: Modifiers = Modifiers::empty();

/// Runs `test` with each nushell, in a process with a runtime folder of its own.
fn with_each(test: impl Fn(&Path)) {
    const ALONE: &str = "SEANCE_TEST_ALONE";
    if std::env::var_os(ALONE).is_some() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let first = std::env::split_paths(&path)
            .map(|p| p.join("nu"))
            .find(|p| p.exists());
        let first = first.expect("these tests need nushell on PATH (nix shell nixpkgs#nushell)");
        test(&first);
        if let Some(other) = std::env::var_os("SEANCE_TEST_NU") {
            test(Path::new(&other));
        }
        return;
    }
    let runtime = tempfile::tempdir().unwrap();
    let name = std::thread::current().name().unwrap().to_owned();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--nocapture"])
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env(ALONE, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{name}:\n{said}"
    );
    let left = runtime.path().join("hecate-seance");
    let left = std::fs::read_dir(left).map_or(0, Iterator::count);
    assert_eq!(left, 0, "{name} left sockets behind");
}

struct Nu {
    live: Live,
    /// What was typed last.
    typed: String,
}

impl Nu {
    fn new(nu: &Path, settings: &str, config: &str) -> Nu {
        let mut this = Nu {
            live: Live::empty(settings),
            typed: String::new(),
        };
        this.opens(nu, config);
        this
    }

    fn opens(&mut self, nu: &Path, config: &str) {
        let home = self.live.rig.dir.path().to_owned();
        let folder = home.join("nushell");
        std::fs::create_dir_all(&folder).unwrap();
        let plain = "$env.config.show_banner = false\n$env.PROMPT_COMMAND = ''\n\
                     $env.PROMPT_COMMAND_RIGHT = ''\n";
        std::fs::write(folder.join("config.nu"), format!("{plain}{config}\n")).unwrap();
        let env: Vec<(OsString, OsString)> = vec![
            ("SHELL".into(), nu.into()),
            ("HOME".into(), home.clone().into()),
            ("XDG_CONFIG_HOME".into(), home.clone().into()),
            ("XDG_DATA_HOME".into(), home.join("data").into()),
            ("PATH".into(), std::env::var_os("PATH").unwrap()),
            ("LANG".into(), "C.UTF-8".into()),
        ];
        self.live.starts(&[], env);
        self.shows(">");
        // the first line is told once the first prompt is drawn
        self.live.for_ms(150);
    }

    fn home(&self) -> PathBuf {
        self.live.rig.dir.path().to_owned()
    }

    fn text(&self) -> String {
        let (tell, told) = mpsc::channel();
        self.live.win().tab().unwrap().term().unwrap().with(move |core| {
            let mut plain = Formatter::new(core.vt()).unwrap();
            plain.set_format(Format::Plain).unwrap();
            let _ = tell.send(String::from_utf8(plain.format_alloc(None).unwrap().to_vec()).unwrap());
        });
        told.recv().unwrap()
    }

    /// The line up to the cursor, with the prompt.
    fn line(&self) -> String {
        let (tell, told) = mpsc::channel();
        self.live.win().tab().unwrap().term().unwrap().with(move |core| {
            let vt = core.vt();
            let mut row = vt.scrollback_rows().unwrap() as u32 + u32::from(vt.cursor_y().unwrap());
            let mut cols = vt.cursor_x().unwrap();
            if cols == 0 && row > 0 {
                // it fills the row above
                (cols, row) = (vt.cols().unwrap(), row - 1);
            }
            let all = (0..cols).map(|x| {
                let at = Coordinate { x, y: row };
                let cell = vt.grid_ref(Place::Screen(at)).unwrap().cell().unwrap();
                cell.codepoint().ok().filter(|c| *c != '\0').unwrap_or(' ')
            });
            let _ = tell.send(all.collect());
        });
        told.recv().unwrap()
    }

    /// Something was done past [`App::update`], which ends with this.
    fn settle(&mut self) {
        let _ = self.live.rig.app.settle();
    }

    fn until(&mut self, what: &str, done: impl Fn(&Nu) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(
                Instant::now() < end,
                "never: {what}; {:?}\n{}",
                self.rows(),
                self.text()
            );
            self.live.step();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn shows(&mut self, text: &str) {
        self.until(text, |nu| nu.text().contains(text));
    }

    fn shown(&self) -> Option<&Shown> {
        self.live.win().tab()?.hand()?.suggested()
    }

    fn rows(&self) -> Vec<String> {
        let list = self.shown().map(|s| s.list.clone());
        let list = list.iter().flat_map(|list| &list.rows);
        list.map(|row| row.suggestion.text.to_string()).collect()
    }

    /// A list with this row, for the line as it is now.
    fn list(&mut self, row: &str) {
        self.until(row, |nu| {
            let there = nu.rows().iter().any(|r| r == row);
            let line = nu.line();
            // a long one has its end in this row
            let is = |text: &str| line.ends_with(text) || text.ends_with(&line);
            there && is(&nu.typed) && is(nu.shown().unwrap().list.told.before())
        });
    }

    fn gone(&mut self) {
        self.until("no list", |nu| nu.shown().is_none());
    }

    /// No list for as long as one could take.
    fn none_comes(&mut self) {
        for _ in 0..40 {
            self.live.step();
            assert!(self.shown().is_none(), "{:?}", self.rows());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn key(&mut self, key: Named) {
        self.live.press(one(key));
    }

    fn ctrl(&mut self, at: Code, letter: &str) {
        self.live.press(press(at, letter, letter, Modifiers::CTRL));
    }

    /// As fast as it goes, without looking at anything in between.
    fn types(&mut self, text: &str) {
        self.typed = text.to_owned();
        for c in text.chars() {
            let c = c.to_string();
            let at = match &*c {
                " " => Code::Space,
                _ => Code::KeyA,
            };
            self.live.press(press(at, &c, &c, NONE));
        }
    }

    fn action(&mut self, key: KeyPress, action: Action) {
        let key = KeyPress { action, ..key };
        self.live.say(Message::Key(self.live.id, key));
    }

    /// What nushell made of everything that was typed before, by running it.
    fn answers(&mut self, text: &str) {
        self.key(Named::Enter);
        let text = format!("\n{text}\n");
        self.shows(&text);
    }
}

fn one(key: Named) -> KeyPress {
    let at = match key {
        Named::Tab => Code::Tab,
        Named::Enter => Code::Enter,
        Named::Escape => Code::Escape,
        Named::ArrowDown => Code::ArrowDown,
        Named::ArrowUp => Code::ArrowUp,
        Named::Backspace => Code::Backspace,
        Named::F1 => Code::F1,
        _ => Code::F24,
    };
    KeyPress {
        physical: Physical::Code(at),
        text: None,
        ..named(key, NONE)
    }
}

#[test]
fn a_list_opens_while_typing_and_tab_takes_a_row() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        nu.types("sort-");
        nu.list("sort-by");
        // where the word begins, under the cursor's line
        let shown = nu.shown().unwrap().clone();
        assert_eq!((shown.list.told.before(), shown.list.under), ("sort-", 0));
        nu.key(Named::Tab);
        nu.shows("sort-by");
        nu.ctrl(Code::KeyU, "u");
        nu.types("'taken' | str upc");
        nu.list("str upcase");
        nu.key(Named::Tab);
        nu.shows("str upcase");
        nu.answers("TAKEN");
        nu.gone();
    });
}

#[test]
fn enter_runs_the_line_until_somebody_moved() {
    with_each(|nu| {
        let mut nu = Nu::new(
            nu,
            "",
            "def greet-one [] { 'one' }\ndef greet-two [] { 'two' }\ndef greet [] { 'plain' }",
        );
        nu.types("greet");
        nu.list("greet-one");
        nu.answers("plain");
        nu.types("greet-");
        nu.list("greet-two");
        nu.key(Named::ArrowDown);
        nu.key(Named::ArrowDown);
        let list = nu.shown().unwrap().list.clone();
        let chosen = list.chosen().unwrap().suggestion.text.to_string();
        let says = chosen.trim_start_matches("greet-").to_owned();
        // held down for long
        let enter = one(Named::Enter);
        nu.action(enter.clone(), Action::Press);
        for _ in 0..30 {
            nu.action(enter.clone(), Action::Repeat);
            nu.live.step();
        }
        nu.live.for_ms(200);
        nu.action(enter, Action::Release);
        nu.shows(&chosen);
        nu.live.for_ms(100);
        assert!(
            !nu.text().contains(&format!("\n{says}\n")),
            "it ran\n{}",
            nu.text()
        );
        nu.answers(&says);
    });
}

#[test]
fn a_held_arrow_goes_on_in_the_list_and_never_in_the_shell() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        nu.types("'before'");
        nu.answers("before");
        nu.types("str ");
        nu.list("str upcase");
        let down = one(Named::ArrowDown);
        nu.action(down.clone(), Action::Press);
        for n in 1..4 {
            assert_eq!(nu.shown().unwrap().list.chosen, n - 1);
            nu.action(down.clone(), Action::Repeat);
        }
        // it closes, and the key is still down
        nu.key(Named::Escape);
        for _ in 0..3 {
            nu.action(down.clone(), Action::Repeat);
        }
        nu.action(down.clone(), Action::Release);
        nu.live.for_ms(50);
        assert_eq!(nu.line(), "> str ");
        // the other way round: one that began in the shell stays there
        nu.ctrl(Code::KeyU, "u");
        nu.live.for_ms(50);
        nu.action(one(Named::ArrowUp), Action::Press);
        nu.action(one(Named::ArrowUp), Action::Repeat);
        nu.action(one(Named::ArrowUp), Action::Release);
        nu.none_comes();
        assert_eq!(nu.line(), "> 'before'");
    });
}

/// Everything at once, as fast as it goes, while lists come and go.
#[test]
fn no_letter_is_lost_doubled_or_moved() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        let words = "sort-by where str upcase git checkout ls each first open";
        for round in 0..12u64 {
            nu.types("print '");
            for (n, letter) in words.chars().enumerate() {
                nu.types(&letter.to_string());
                // at another place each time: the shell has told some of it, all of it or nothing
                if (n as u64 * 7 + round).is_multiple_of(5) {
                    nu.live.step();
                    std::thread::sleep(Duration::from_millis(round % 4));
                }
            }
            nu.types(&format!(" {round}'"));
            nu.answers(&format!("{words} {round}"));
        }
    });
}

#[test]
fn tab_right_after_a_burst_takes_what_fits_all_of_it() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "def only-this-one [] { 'only' }");
        for round in 0..10u64 {
            nu.types("only-");
            nu.live.step();
            std::thread::sleep(Duration::from_millis(round * 2));
            nu.types("this-");
            nu.key(Named::Tab);
            // where no list was there yet, Tab asked for one
            nu.until("all of it", |nu| nu.line().starts_with("> only-this-"));
            nu.live.for_ms(50);
            if nu.line() == "> only-this-" {
                nu.list("only-this-one");
                nu.key(Named::Tab);
            }
            nu.until("the row", |nu| nu.line().trim_end() == "> only-this-one");
            nu.types(" | str upcase");
            nu.answers("ONLY");
            nu.types("clear");
            nu.key(Named::Enter);
            nu.until("a clean screen", |nu| !nu.text().contains("ONLY"));
        }
    });
}

/// Tab takes the first row, and `git checkout Cargo.toml` throws work away. This needs carapace on `PATH`.
#[test]
fn what_a_program_takes_comes_before_the_folders_files_however_fast_tab_is() {
    with_each(|nu| {
        // an older one can't say that the word is for a program, so nothing is looked up for it
        let version = std::process::Command::new(nu).arg("--version").output().unwrap();
        if String::from_utf8_lossy(&version.stdout).starts_with("0.115") {
            return;
        }
        let mut nu = Nu::new(nu, "", "");
        let home = nu.home();
        for file in ["Cargo.toml", "README.md"] {
            std::fs::write(home.join(file), "").unwrap();
        }
        std::fs::create_dir_all(home.join(".git/refs/heads")).unwrap();
        std::fs::create_dir_all(home.join(".git/objects")).unwrap();
        std::fs::write(home.join(".git/HEAD"), "ref: refs/heads/topic\n").unwrap();
        std::fs::write(home.join(".git/refs/heads/topic"), format!("{:040}\n", 1)).unwrap();
        nu.types(&format!("cd '{}'", home.display()));
        nu.key(Named::Enter);
        nu.live.for_ms(150);

        let is_file = |nu: &Nu| {
            let first = nu.shown().and_then(|s| s.list.rows.first().cloned());
            first.is_some_and(|row| matches!(row.suggestion.kind, Is::File | Is::Folder))
        };
        for (line, better, file) in [
            ("git checkout ", "topic", "Cargo.toml"),
            ("git re", "rebase", "README.md"),
        ] {
            nu.types(line);
            nu.list(better);
            nu.list(file);
            assert!(!is_file(&nu), "{line}: {:?}", nu.rows());
            nu.ctrl(Code::KeyU, "u");
            nu.live.for_ms(50);
        }

        // as soon as there is a list, and a little later each time
        for round in 0..12 {
            nu.types("git checkout ");
            nu.until("a list", |nu| {
                nu.shown()
                    .is_some_and(|s| s.list.told.before() == "git checkout " && !s.list.rows.is_empty())
            });
            nu.live.for_ms(round % 4);
            nu.key(Named::Tab);
            nu.until("the branch", |nu| nu.line().trim_end() == "> git checkout topic");
            nu.ctrl(Code::KeyU, "u");
            nu.live.for_ms(50);
        }

        nu.types("cat Ca");
        nu.list("Cargo.toml");
        assert!(is_file(&nu));
        nu.key(Named::Tab);
        nu.until("the file", |nu| nu.line().trim_end() == "> cat Cargo.toml");
    });
}

/// Writes each byte it gets to a file, as `od` has them, until `q`.
fn recorder(nu: &Nu, screen: bool) -> (PathBuf, PathBuf) {
    let (program, out) = (nu.home().join("records"), nu.home().join("bytes"));
    let (on, off) = if screen {
        ("printf '\\033[?1049h'", "printf '\\033[?1049l'")
    } else {
        (":", ":")
    };
    let script = format!(
        "#!/bin/sh\nold=$(stty -g); stty raw -echo; {on}\nprintf 'records'\n: > {out}\n\
         while :; do b=$(dd bs=1 count=1 2>/dev/null | od -An -tx1 | tr -d ' \\n'); [ \"$b\" = 71 ] && break; \
         printf '%s ' \"$b\" >> {out}; done\n{off}; stty \"$old\"\n",
        out = out.display()
    );
    std::fs::write(&program, script).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&program, mode).unwrap();
    (program, out)
}

/// The keys that could be the list's, and the bytes a program gets for them.
fn all_arrive(nu: &mut Nu, out: &Path) {
    for key in [
        Named::Tab,
        Named::ArrowDown,
        Named::ArrowUp,
        Named::Enter,
        Named::Escape,
    ] {
        nu.key(key);
        nu.live.step();
    }
    nu.live.press(KeyPress {
        physical: Physical::Code(Code::Space),
        ..named(Named::Space, Modifiers::CTRL)
    });
    let all = || {
        let all = std::fs::read_to_string(out).unwrap_or_default();
        all.replace("1b 4f", "1b 5b")
    };
    let end = Instant::now() + Duration::from_secs(5);
    while all() != "09 1b 5b 42 1b 5b 41 0d 1b 00 " {
        assert!(Instant::now() < end, "the program got {}", all());
        nu.live.for_ms(5);
    }
}

#[test]
fn a_program_gets_all_keys_and_no_list_lies_over_it() {
    with_each(|nu| {
        for screen in [true, false] {
            let mut nu = Nu::new(nu, "", "");
            let (program, out) = recorder(&nu, screen);
            nu.types(&format!("^{}", program.display()));
            nu.key(Named::Enter);
            nu.until("the program", |_| out.exists());
            nu.shows("records");
            all_arrive(&mut nu, &out);
            nu.none_comes();
            nu.types("q");
            nu.live.for_ms(200);
            nu.types("sort-");
            nu.list("sort-by");
        }
    });
}

#[test]
fn an_editor_for_the_line_gets_all_keys() {
    with_each(|nu| {
        for screen in [true, false] {
            for burst in [false, true] {
                // also before the prompt is there
                let ahead = burst && screen;
                let mut nu = Nu::new(nu, "", "");
                let (program, out) = recorder(&nu, screen);
                nu.types(&format!("$env.config.buffer_editor = '{}'", program.display()));
                nu.key(Named::Enter);
                if !ahead {
                    nu.live.for_ms(200);
                }
                nu.types("sort-");
                if !burst {
                    nu.list("sort-by");
                }
                nu.ctrl(Code::KeyO, "o");
                nu.gone();
                nu.until("the editor", |_| out.exists());
                all_arrive(&mut nu, &out);
                nu.none_comes();
                nu.types("q");
                nu.live.for_ms(1500);
                // the list is there again, at the latest with the word after this
                nu.ctrl(Code::KeyU, "u");
                nu.types("sort-");
                nu.live.for_ms(100);
                nu.ctrl(Code::KeyU, "u");
                nu.live.for_ms(600);
                nu.types("str ");
                nu.list("str upcase");
            }
        }
    });
}

/// Letters that were typed before the prompt was there are on their way too.
#[test]
fn tab_after_a_line_was_typed_ahead_puts_nothing_in_the_middle() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        let long = format!("'{}'", "abcdefghij".repeat(6));
        nu.types(&long);
        nu.answers(long.trim_matches('\''));
        nu.until("the next prompt", |nu| nu.line() == "> ");
        let typed = &long[..50];
        for wait in (0..120).step_by(4) {
            nu.types("clear");
            nu.key(Named::Enter);
            nu.types(typed);
            nu.live.for_ms(wait);
            nu.key(Named::Tab);
            nu.until("the line", |nu| {
                let line = nu.line();
                line.strip_prefix("> ")
                    .is_some_and(|line| line.starts_with(typed))
            });
            nu.live.for_ms(200);
            let line = nu.line();
            let line = line.trim_start_matches("> ").trim_end();
            assert!(line == typed || line == long, "{wait}: {line}");
            nu.ctrl(Code::KeyC, "c");
            nu.until("the next prompt", |nu| nu.line() == "> ");
        }
    });
}

/// What Tab takes comes on another thread than the letter after it.
#[test]
fn a_letter_right_after_tab_comes_after_all_that_tab_took() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        nu.types("'only-this'");
        nu.answers("only-this");
        let mut took = 0;
        for round in 0..60 {
            nu.until("the next prompt", |nu| nu.line() == "> ");
            nu.types("'on");
            nu.list("'only-this'");
            nu.types("l");
            nu.key(Named::Tab);
            std::thread::sleep(Duration::from_micros(500 * (round % 30)));
            nu.types("Z");
            nu.until("the letter", |nu| nu.line().ends_with('Z'));
            nu.live.for_ms(20);
            let line = nu.line();
            assert!(matches!(&*line, "> 'onlZ" | "> 'only-this'Z"), "{round}: {line}");
            took += u32::from(line.contains("this"));
            nu.ctrl(Code::KeyU, "u");
        }
        assert!(took > 0, "it never came first");
    });
}

#[test]
fn a_line_over_several_rows_has_its_list() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        let cols = nu.live.win().tab().unwrap().term().unwrap().frame().size.cols;
        for more in 0..3 {
            // the word begins before the last column, on it and after it
            let long = "x".repeat(2 * usize::from(cols) - 14 + more);
            nu.types(&format!("'{long}' | str len"));
            nu.list("str length");
            nu.key(Named::Tab);
            // wherever its row ends
            nu.until("the row", |nu| {
                let text = nu.text().replace('\n', "");
                let line = text.rsplit("> ").next();
                line.is_some_and(|line| line.contains("| str length"))
            });
            nu.answers(&long.len().to_string());
        }
    });
}

/// What is known of the line is worth nothing once the screen says otherwise.
#[test]
fn a_list_that_is_not_over_its_line_any_more_gets_no_keys() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "def greet-one [] { 'one' }\ndef greet [] { 'plain' }");
        let (wipe, tty) = (nu.home().join("wipe"), nu.home().join("tty"));
        nu.types(&format!(
            "^sh -c \"(while ! [ -e {} ]; do sleep 0.02; done; printf '\\\\033[2J\\\\033[Hwiped ' > /dev/tty; : > {}) &\"",
            wipe.display(),
            tty.display()
        ));
        nu.key(Named::Enter);
        nu.live.for_ms(300);
        nu.types("greet");
        nu.list("greet-one");
        std::fs::write(&wipe, "").unwrap();
        nu.until("a wiped screen", |_| tty.exists());
        nu.gone();
        nu.key(Named::ArrowDown);
        nu.answers("plain");
    });
}

#[test]
fn nothing_is_drawn_or_taken_while_the_end_is_out_of_view() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        nu.types("for n in 1..200 { print $n }");
        nu.key(Named::Enter);
        nu.until("its end", |nu| nu.text().contains("\n200\n") && nu.line() == "> ");
        nu.types("sort-");
        nu.list("sort-by");
        let term = nu.live.win().tab().unwrap().term().unwrap();
        term.with(|core| core.scroll(ScrollViewport::Top));
        nu.until("the top", |nu| {
            !nu.live
                .win()
                .tab()
                .unwrap()
                .term()
                .unwrap()
                .frame()
                .scroll
                .at_bottom()
        });
        nu.live.step();
        nu.settle();
        assert!(nu.shown().is_none());
        nu.none_comes();
    });
}

#[test]
fn nothing_opens_at_a_question_or_a_password() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        for (line, echo) in [
            (
                "let x = (input --suppress-output 'word? '); $x | str length",
                false,
            ),
            (
                "^sh -c \"stty -echo; printf 'word? '; read x; stty echo; echo; echo \\${#x}\"",
                false,
            ),
            ("^sh -c \"printf 'word? '; read x; echo \\${#x}\"", true),
        ] {
            nu.types("clear");
            nu.key(Named::Enter);
            nu.live.for_ms(150);
            nu.types(line);
            nu.key(Named::Enter);
            nu.until("the question", |nu| nu.text().trim_end().ends_with("\nword?"));
            nu.types("sort-by");
            nu.none_comes();
            assert_eq!(nu.text().contains("word? sort-by"), echo);
            nu.answers("7");
        }
    });
}

#[test]
fn a_shell_in_the_shell_keeps_its_own_menu() {
    with_each(|nu| {
        let path = nu.to_owned();
        let mut nu = Nu::new(nu, "", "");
        nu.types(&format!("^{} -n", path.display()));
        nu.key(Named::Enter);
        nu.live.for_ms(1500);
        nu.types("sort-");
        nu.none_comes();
        nu.key(Named::Tab);
        // its menu has both
        nu.shows("sort-by");
        nu.none_comes();
    });
}

#[test]
fn nushells_own_history_and_help_have_their_keys() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        for line in ["'sort-first'", "'sort-second'"] {
            nu.types(line);
            nu.answers(line.trim_matches('\''));
        }
        nu.types("clear");
        nu.key(Named::Enter);
        nu.live.for_ms(200);
        nu.ctrl(Code::KeyR, "r");
        nu.shows("sort-second");
        nu.types("'sort-");
        nu.none_comes();
        nu.key(Named::ArrowDown);
        nu.none_comes();
        nu.key(Named::Enter);
        nu.live.for_ms(200);
        // one was taken from it and didn't run
        assert!(!nu.text().contains("\nsort-"), "{}", nu.text());
        nu.key(Named::Enter);
        nu.until("the line of the history", |nu| {
            nu.text().contains("\nsort-first\n") || nu.text().contains("\nsort-second\n")
        });
        nu.types("sort-");
        nu.list("sort-by");
    });
}

#[test]
fn never_leaves_nushell_as_it_is_and_an_open_tab_acts_as_when_asked() {
    with_each(|path| {
        let mut nu = Nu::new(path, "suggestions = \"never\"", "");
        assert!(!nu.live.win().tab().unwrap().hand().unwrap().suggests());
        nu.types("sort-");
        nu.none_comes();
        nu.key(Named::Tab);
        nu.shows("sort-by");

        let mut nu = Nu::new(path, "", "");
        let file = nu.home().join("config/hecate-seance/config.toml");
        std::fs::write(file, "suggestions = \"never\"").unwrap();
        nu.live.say(Message::Changed);
        nu.types("sort-");
        nu.none_comes();
        nu.key(Named::Tab);
        nu.list("sort-by");
    });
}

#[test]
fn it_goes_when_something_else_has_the_keys_and_comes_with_the_next_letter() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        let id = nu.live.id;
        type Do = fn(&mut Nu, window::Id);
        let does: [(&str, Do, Do); 5] = [
            (
                "focus",
                |nu, id| nu.live.say(Message::Window(id, window::Event::Unfocused)),
                |nu, id| nu.live.say(Message::Window(id, window::Event::Focused)),
            ),
            (
                "a mode",
                |nu, id| {
                    let task = nu.live.rig.app.run(
                        id,
                        Command::parse(&hecate_keys::Action::parse("scroll").unwrap()).unwrap(),
                    );
                    nu.live.run(task);
                },
                |nu, _| nu.key(Named::Escape),
            ),
            (
                "help",
                |nu, id| {
                    let task = nu.live.rig.app.run(id, Command::Help);
                    nu.live.run(task);
                },
                |nu, _| nu.key(Named::Escape),
            ),
            (
                "size",
                |nu, id| {
                    let size = Size::new(900., 500.);
                    nu.live.say(Message::Window(id, window::Event::Resized(size)));
                },
                |_, _| {},
            ),
            (
                "another tab",
                |nu, id| {
                    let task = nu.live.rig.app.add(id, vec!["cat".into()], None);
                    nu.live.run(task);
                },
                |nu, id| {
                    let task = nu.live.rig.app.show(id, 0);
                    nu.live.run(task);
                },
            ),
        ];
        for (what, away, back) in does {
            nu.types("sort-");
            nu.list("sort-by");
            away(&mut nu, id);
            nu.settle();
            nu.live.step();
            nu.live.step();
            assert!(nu.shown().is_none(), "{what}");
            back(&mut nu, id);
            nu.settle();
            nu.none_comes();
            nu.types("b");
            nu.list("sort-by");
            nu.ctrl(Code::KeyU, "u");
            nu.gone();
        }
    });
}

#[test]
fn a_click_takes_the_row_it_went_down_on() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        nu.types("'ab' | str upc");
        nu.list("str upcase");
        let (col, row) = nu.shown().unwrap().cursor;
        let size = nu.live.win().size;
        let corner = Point::new(super::super::view::EDGE, super::super::view::EDGE);
        let cell = Grid::at(corner, nu.live.win().zoom).cells(row, col..col + 1);
        let button = |down: bool| {
            Heard::Mouse(if down {
                mouse::Event::ButtonPressed(mouse::Button::Left)
            } else {
                mouse::Event::ButtonReleased(mouse::Button::Left)
            })
        };
        // somewhere in the first row, whatever stands above it
        let mut down = 0;
        let mut clicks = 0;
        while !nu.line().contains("str upcase") {
            down = (down + 1) % 8;
            let at = Point::new(cell.x, cell.y + cell.height + 12. * down as f32);
            let mut ui = Ui::sized(nu.live.rig.app.view(nu.live.id), size);
            let _ = ui.send_at(mouse::Cursor::Available(at), &[redraw()]);
            let said = ui.send_at(mouse::Cursor::Available(at), &[button(true), button(false)]);
            drop(ui);
            // one on a list that is another by now does nothing
            for message in said.into_iter().filter(|m| format!("{m:?}").contains("Take")) {
                nu.live.say(message);
            }
            nu.live.for_ms(20);
            clicks += 1;
            assert!(clicks < 200, "no click took it\n{}", nu.text());
        }
        nu.answers("AB");
    });
}

#[test]
fn a_gamepad_moves_takes_and_closes() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        nu.live.pad();
        // the text is larger now, and nushell has to hear of that first
        nu.live.for_ms(200);
        nu.types("'ab' | str upc");
        nu.list("str upcase");
        nu.live.cmd(Cmd::B);
        nu.gone();
        nu.ctrl(Code::KeyU, "u");
        nu.until("an empty line", |nu| nu.line() == "> ");
        nu.types("'ab' | str upc");
        nu.list("str upcase");
        nu.live.cmd(Cmd::Move(Dir::Down));
        nu.live.step();
        assert!(nu.shown().unwrap().list.moved);
        nu.live.cmd(Cmd::A);
        nu.gone();
        nu.shows("str upcase");
        assert!(!nu.text().contains("\nAB"));
        nu.live.cmd(Cmd::A);
        nu.shows("\nAB\n");
    });
}

#[test]
fn a_line_that_ran_knows_how_it_ended() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        nu.types("^sh -c 'exit 3'");
        nu.key(Named::Enter);
        nu.live.for_ms(400);
        nu.types("^sh -");
        nu.until("the line", |nu| {
            let list = nu.shown().map(|s| s.list.clone());
            let ran = list
                .iter()
                .flat_map(|l| &l.rows)
                .find(|r| r.suggestion.kind == Is::History);
            ran.and_then(|r| r.suggestion.ran.as_ref()?.status) == Some(3)
        });
    });
}

#[test]
fn another_language_and_a_paste_are_typed_as_they_are() {
    with_each(|nu| {
        let mut nu = Nu::new(nu, "", "");
        let id = nu.live.id;
        let tab = nu.live.win().tab().unwrap().id;
        let text = |text: &str| {
            Message::Hand(
                tab,
                hand::Message::Input(hecate_seance::widget::Input::Text(text.into())),
            )
        };
        nu.types("print '");
        nu.live.say(text("日本"));
        nu.types("x");
        nu.live.say(text("語"));
        let _ = id;
        nu.types("'");
        nu.answers("日本x語");
    });
}

/// How often the threads of a process went to sleep and were woken again.
fn woken(pid: u32) -> u64 {
    let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).unwrap();
    let count = |task: std::io::Result<std::fs::DirEntry>| -> Option<u64> {
        let status = std::fs::read_to_string(task.ok()?.path().join("status")).ok()?;
        let line = status
            .lines()
            .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"))?;
        line.trim().parse().ok()
    };
    tasks.filter_map(count).sum()
}

/// From a key that goes down until its letter is in a frame, with the list and without, and what wakes up
/// while nobody types. To be run with `--release`, on a machine that does nothing else.
#[test]
#[ignore = "a measurement"]
fn how_long_a_letter_takes() {
    with_each(|path| {
        let mut all = [vec![], vec![]];
        let mut quiet = [vec![], vec![]];
        for _ in 0..3 {
            for (settings, (all, quiet)) in ["suggestions = \"never\"", ""]
                .into_iter()
                .zip(all.iter_mut().zip(&mut quiet))
            {
                let mut nu = Nu::new(path, settings, "");
                let pid = nu.live.win().tab().unwrap().term().unwrap().pid();
                let column = |nu: &Nu| {
                    let frame = nu.live.win().tab().unwrap().term().unwrap().frame();
                    frame.cursor.as_ref().filter(|c| !c.hidden).map(|c| c.col)
                };
                for line in [
                    "git checkout main",
                    "ls | sort-by name",
                    "str upcase",
                    "open config.nu",
                ] {
                    for (n, c) in line.chars().enumerate() {
                        let began = Instant::now();
                        nu.types(&c.to_string());
                        while column(&nu) != Some(3 + n as u16) {
                            assert!(began.elapsed() < Duration::from_secs(5), "{line}: {c}");
                            nu.live.hears();
                            std::hint::spin_loop();
                        }
                        all.push(began.elapsed());
                        // as somebody types who is fast
                        nu.live.for_ms(70);
                    }
                    nu.ctrl(Code::KeyU, "u");
                    nu.live.for_ms(200);
                }
                nu.live.for_ms(1500);
                let pids = [std::process::id(), pid];
                let before = pids.map(woken);
                std::thread::sleep(Duration::from_secs(4));
                let after = pids.map(woken);
                quiet.push([after[0] - before[0], after[1] - before[1]]);
            }
        }
        for (what, (mut all, quiet)) in ["without", "with"].into_iter().zip(all.into_iter().zip(quiet)) {
            all.sort();
            let at = |part: usize| all[all.len() * part / 100];
            eprintln!(
                "{} {what}: median {:?}, 95% {:?}, most {:?}; woken in 4 s, Seance and nushell: {quiet:?}",
                path.display(),
                at(50),
                at(95),
                all.last().unwrap()
            );
        }
    });
}
