use std::time::SystemTime;

use super::*;

#[test]
fn a_line_is_told_as_it_is() {
    for shell in &shells() {
        let tab = Tab::ready(shell, Setup::default());
        tab.types("echo é");
        // left of the é, which has two bytes
        tab.term.send("\x1b[D");
        let told = Heard::Told(Told::new("echo é", 5, tab.here()).unwrap());
        until("the cursor", || {
            (tab.ear.all().last() == Some(&told)).then_some(())
        });
        tab.term.send(END);
        tab.clear();
        tab.term.send("\x1b[200~for x in 1..2 {\nprint $x\n}\x1b[201~");
        tab.told("for x in 1..2 {\nprint $x\n}");
        tab.clear();
        // what was known before one that is too long is over
        tab.types("echo ");
        tab.term.send(format!("\x1b[200~{}\x1b[201~", "x".repeat(8_001)));
        tab.told("");
    }
}

#[test]
fn a_lookup_gives_rows_first_and_what_they_take_after_that() {
    for shell in &shells() {
        let setup = Setup {
            look: Look::Quiet,
            config: "def greet [name: string, --loud(-l)] {}\n",
            ..Setup::default()
        };
        let tab = Tab::ready(shell, setup);
        let new = tab.minor >= 117;
        tab.types("sort-");
        let lists = until("both", || Some(tab.ear.lists("sort-")).filter(|l| l.len() == 2));
        assert_eq!(texts(&lists[0]), ["sort-by"]);
        assert_eq!(texts(&lists[1]), ["sort-by"]);
        assert!(lists[0].rows[0].signature.is_none());
        let signature = lists[1].rows[0].signature.as_ref().unwrap();
        assert_eq!(&*signature.parameters[0].name, "comparator");
        assert!(signature.types.len() > 1, "{signature:?}");
        let place = lists[0].place.as_ref().map(|p| &p.kind);
        assert_eq!(place, new.then_some(&PlaceKind::Command));
        tab.clear();

        // made a moment ago
        tab.runs("let moon = {phase: 1, age: 2}");
        tab.types("$moon.");
        let mut fields = tab.list("$moon.");
        fields.rows.sort_by(|a, b| a.text.cmp(&b.text));
        assert_eq!(texts(&fields), ["age", "phase"]);
        tab.clear();

        tab.types("greet ");
        if new {
            let list = until("the signature", || {
                tab.ear.lists("greet ").pop().filter(|l| l.signature.is_some())
            });
            let place = list.place.unwrap();
            assert_eq!(place.kind, PlaceKind::Positional(0));
            assert_eq!(list.signature.unwrap().at(&place), Some(0));
        } else {
            assert_eq!(tab.list("greet ").place, None);
        }
        tab.clear();

        // everything there is
        tab.types(" ");
        let list = until("all with signatures", || {
            let list = tab.ear.lists(" ").pop()?;
            list.rows.iter().any(|r| r.signature.is_some()).then_some(list)
        });
        assert_eq!((list.rows.len(), list.more), (200, true));
        assert!(
            list.rows.iter().any(|r| r.signature.is_none()),
            "there is no room for all"
        );
    }
}

#[test]
fn rows_that_are_too_much_for_one_answer_are_cut_and_it_says_so() {
    for shell in &shells() {
        let setup = Setup {
            look: Look::Quiet,
            ..Setup::default()
        };
        let tab = Tab::ready(shell, setup);
        // 150 names of 240 letters, which take six bytes each in JSON
        for n in 100..250 {
            let name = format!("{n}{}", "\u{1}".repeat(237));
            std::fs::write(tab.here().join(name), "").unwrap();
        }
        tab.types("open ");
        let list = tab.list("open ");
        assert!(list.more);
        assert!(
            !list.rows.is_empty() && list.rows.len() < 150,
            "{}",
            list.rows.len()
        );
    }
}

#[test]
fn the_newest_line_gets_its_list() {
    for shell in &shells() {
        let setup = Setup {
            look: Look::Quiet,
            ..Setup::default()
        };
        let tab = Tab::ready(shell, setup);
        for letter in "ls | sort-b".chars() {
            tab.term.send(letter.to_string());
            std::thread::sleep(Duration::from_millis(3));
        }
        tab.told("ls | sort-b");
        assert_eq!(texts(&tab.list("ls | sort-b")), ["sort-by"]);
    }
}

#[test]
fn nothing_typed_into_a_question_or_a_program_is_told() {
    for shell in &shells() {
        let tab = Tab::ready(shell, Setup::default());
        for (command, secret) in [
            ("let x = (input --suppress-output 'word? ')", true),
            ("let x = (input 'word? ')", false),
            ("let x = (input --reedline 'word? ')", false),
            ("^sh -c 'stty -echo; printf \"word? \"; read x; stty echo'", true),
            ("^sh -c 'printf \"word? \"; read x'", false),
        ] {
            tab.runs("clear");
            tab.types(command);
            tab.term.send(ENTER);
            until("the question", || {
                let text = tab.text();
                text.lines().any(|l| l.trim_end() == "word?").then_some(())
            });
            let before = tab.ear.all().len();
            tab.term.send("hunter2");
            if secret {
                std::thread::sleep(Duration::from_millis(150));
            } else {
                tab.shows("hunter2");
            }
            tab.term.send(ENTER);
            until("the prompt", || {
                let lines = tab.ear.lines();
                (tab.ear.all().len() > before && lines.last()?.is_empty()).then_some(())
            });
            assert!(!format!("{:?}", tab.ear.all()).contains("hunter"), "{command}");
        }
    }
}

/// There is none for a key whose answer came too late, which happens on a busy machine.
fn types_with_grey(tab: &Tab, line: &str, rest: &str) {
    until("the grey rest", || {
        tab.clear();
        tab.types(line);
        std::thread::sleep(Duration::from_millis(20));
        tab.text().contains(&format!("{line}{rest}")).then_some(())
    });
}

#[test]
fn the_grey_rest_is_drawn_and_taken_with_the_right_arrow() {
    for shell in &shells() {
        let tab = Tab::ready(shell, Setup::default());
        *tab.ear.rest.lock().unwrap() = Some(Typed::new("oro"));
        types_with_grey(&tab, "echo t", "oro");
        *tab.ear.rest.lock().unwrap() = None;
        tab.term.send(RIGHT);
        tab.told("echo toro");
    }
}

#[test]
fn a_user_who_wants_nothing_grey_or_their_own_gets_that() {
    for shell in &shells() {
        for (config, shown) in [
            ("$env.config.show_hints = false", "echo t"),
            (
                "$env.config.hinter.closure = {|told| $'<($told.line)>' }",
                "echo t<echo t>",
            ),
        ] {
            let setup = Setup {
                config,
                ..Setup::default()
            };
            let tab = Tab::ready(shell, setup);
            *tab.ear.rest.lock().unwrap() = Some(Typed::new("oro"));
            tab.types("echo t");
            tab.shows(shown);
            std::thread::sleep(Duration::from_millis(50));
            assert!(!tab.text().contains("oro"), "{config}");
        }
    }
}

#[test]
fn what_ran_is_told_by_nushells_own_rule_for_its_history() {
    for shell in &shells() {
        let tab = Tab::ready(shell, Setup::default());
        tab.runs("echo one");
        tab.runs(" echo secret");
        tab.runs("$env.config.history.ignore_space_prefixed = false");
        tab.runs(" echo kept");
        let ran = tab.ear.ran();
        let ran: Vec<_> = ran.iter().map(Option::as_deref).collect();
        assert_eq!(
            (ran[0], ran[1], ran[3]),
            (Some("echo one"), None, Some(" echo kept"))
        );
    }
}

#[test]
fn a_run_is_told_though_a_hook_of_the_users_fails_or_is_slow() {
    let config = "$env.config.hooks.pre_execution = [{|| sleep 1sec; error make {msg: 'broken'} }]
$env.config.hooks.pre_prompt = [{|| 'x' | save -a prompts; error make {msg: 'broken'} }]";
    for shell in &shells() {
        let setup = Setup {
            config,
            ..Setup::default()
        };
        let tab = Tab::ready(shell, setup);
        tab.types("echo one");
        let begin = Instant::now();
        tab.term.send(ENTER);
        until("the run", || tab.ear.ran().pop());
        assert!(
            begin.elapsed() < Duration::from_millis(900),
            "after the slow hook"
        );
        tab.told("");
        // the user's own hooks still run
        tab.shows("broken");
        assert_eq!(std::fs::read_to_string(tab.here().join("prompts")).unwrap(), "xx");
    }
}

#[test]
fn the_history_comes_once_the_newest_last() {
    let hello = |tab: &Tab| {
        until("hello", || {
            tab.ear.all().into_iter().find_map(|h| match h {
                Heard::Hello(hello) => Some(hello),
                _ => None,
            })
        })
    };
    for shell in &shells() {
        let tab = Tab::open(shell, Setup::default());
        assert_eq!(hello(&tab).history, []);

        // longer than what may be sent
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("history.txt");
        let lines = (0..3000).map(|n| format!("echo {n} {}\n", "x".repeat(500)));
        std::fs::write(&path, lines.collect::<String>()).unwrap();
        let config = format!("$env.config.history.path = '{}'", path.display());
        let setup = Setup {
            config: &config,
            ..Setup::default()
        };
        let long = hello(&Tab::open(shell, setup));
        assert!(long.nushell.starts_with(&format!("0.{}.", shell.1)));
        assert!(long.history.len() > 1000 && long.history.len() < 3000);
        assert!(long.history.last().unwrap().line.starts_with("echo 2999 "));

        // in a database, which knows more
        let path = home.path().join("history.sqlite3");
        let config = format!(
            "$env.config.history.file_format = 'sqlite'\n$env.config.history.path = '{}'",
            path.display()
        );
        let setup = || Setup {
            config: &config,
            ..Setup::default()
        };
        let before = SystemTime::now();
        let tab = Tab::ready(shell, setup());
        tab.runs("echo one");
        tab.runs("^sh -c 'sleep 0.02; exit 3'");
        let known = hello(&Tab::open(shell, setup())).history;
        let lines: Vec<_> = known.iter().map(|past| &*past.line).collect();
        assert_eq!(lines, ["echo one", "^sh -c 'sleep 0.02; exit 3'"]);
        let ran = &known[1].ran;
        assert!(ran.when.unwrap() > before && ran.when.unwrap() < SystemTime::now());
        assert!(ran.took.unwrap() >= Duration::from_millis(20), "{ran:?}");
        assert_eq!(ran.folder.as_deref(), tab.here().to_str());
        assert_eq!((known[0].ran.status, ran.status), (Some(0), Some(3)));
    }
}

/// Seance can be stopped or busy. That may cost one wait for every prompt, and not one for every key.
#[test]
fn a_seance_that_doesnt_answer_holds_up_one_key() {
    for shell in &shells() {
        let tab = Tab::ready(shell, Setup::default());
        *tab.ear.slow.lock().unwrap() = Duration::from_millis(400);
        let line = "echo abcdefghijklmnopqrstuvwxyz";
        let mut waits = vec![];
        for end in 1..=line.len() {
            let begin = Instant::now();
            tab.term.send(&line[end - 1..end]);
            if !line[..end].ends_with(' ') {
                tab.shows(&line[..end]);
                waits.push(begin.elapsed());
            }
        }
        // Not one of them would be faster than 50 ms. Many can be slower for another reason, on a busy machine.
        waits.sort();
        assert!(waits[waits.len() / 4] < Duration::from_millis(40), "{waits:?}");
        // it is heard once there is time
        *tab.ear.slow.lock().unwrap() = Duration::ZERO;
        tab.told(line);
        // and then keys wait for the grey rest again
        *tab.ear.rest.lock().unwrap() = Some(Typed::new("oro"));
        types_with_grey(&tab, "echo t", "oro");
        tab.clear();
        tab.runs("echo one");
        assert_eq!(tab.ear.ran(), [Some("echo one".to_owned())]);
    }
}

#[test]
fn nothing_of_it_is_seen_in_the_session() {
    for shell in &shells() {
        let setup = Setup {
            look: Look::Quiet,
            ..Setup::default()
        };
        let tab = Tab::ready(shell, setup);
        let names = tab.asks(
            "scope variables | get name | append (scope commands | get name) | where $it =~ '(?i)seance|lookup|beside|is-late|is-name|socket'",
        );
        assert_eq!(names.trim(), "");
        let env = tab.asks("^env | lines | where $it !~ '^(TERM_PROGRAM|PWD|OLDPWD)'");
        assert!(env.contains("HOME="), "{env}");
        assert!(!env.to_lowercase().contains("seance"), "{env}");
        // on a busy machine one may still tell of the line that runs here
        let jobs = "for _ in 1..200 { if (job list | is-empty) { break }; sleep 10ms }; job list | length";
        assert_eq!(tab.asks(jobs).trim(), "0");
        // it ends without a word about jobs
        tab.types("exit");
        tab.term.send(ENTER);
        until("the end", || tab.term.front().is_none().then_some(()));
        assert!(!tab.text().contains("still"), "{}", tab.text());
    }
}

#[test]
fn nushells_menu_makes_room_only_where_there_is_a_list() {
    let menu = |tab: &Tab| {
        tab.term.send("sort\t");
        tab.shows("sort");
        std::thread::sleep(Duration::from_millis(400));
        tab.text().contains("sort-by")
    };
    // the prompt of one that says nothing
    let prompt = |tab: &Tab, count: usize| {
        until("a prompt", || {
            let text = tab.text();
            (text.lines().filter(|l| l.starts_with('>')).count() == count).then_some(())
        });
    };
    for shell in &shells() {
        let tab = Tab::ready(shell, Setup::default());
        assert!(!menu(&tab), "{}", tab.text());
        tab.clear();
        // a shell in the shell
        tab.types("^$nu.current-exe");
        tab.term.send(ENTER);
        prompt(&tab, 2);
        let before = tab.ear.all().len();
        assert!(menu(&tab), "{}", tab.text());
        assert_eq!(tab.ear.all().len(), before);

        let never = Setup {
            suggestions: false,
            ..Setup::default()
        };
        let never = Tab::open(shell, never);
        prompt(&never, 1);
        assert!(menu(&never), "{}", never.text());

        // without colours nushell tells nothing
        let plain = Setup {
            env: &[("NO_COLOR", "1")],
            ..Setup::default()
        };
        let plain = Tab::open(shell, plain);
        prompt(&plain, 1);
        assert!(menu(&plain), "{}", plain.text());
        assert_eq!(plain.ear.all(), []);
    }
}

/// Times that one of nushell's threads went to sleep.
fn sleeps(tab: &Tab) -> u64 {
    let threads = std::fs::read_dir(format!("/proc/{}/task", tab.term.pid())).unwrap();
    let sleeps = |status: String| {
        let line = status
            .lines()
            .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"));
        line.unwrap().trim().parse::<u64>().unwrap()
    };
    let status = threads.filter_map(|t| std::fs::read_to_string(t.unwrap().path().join("status")).ok());
    status.map(sleeps).sum()
}

#[test]
fn a_quiet_prompt_sleeps() {
    for shell in &shells() {
        let setup = Setup {
            look: Look::Quiet,
            ..Setup::default()
        };
        let tab = Tab::ready(shell, setup);
        let wakes = || {
            std::thread::sleep(Duration::from_millis(300));
            let before = sleeps(&tab);
            std::thread::sleep(Duration::from_millis(700));
            sleeps(&tab).saturating_sub(before)
        };
        // the first prompt, one with a lookup, and the next one
        assert!(wakes() < 3);
        tab.types("sort-");
        tab.list("sort-");
        assert!(wakes() < 3);
        tab.clear();
        tab.runs("echo one");
        assert!(wakes() < 3);
    }
}
