// what is lit is a list of ranges, and often one
#![allow(clippy::single_range_in_vec_init)]

use std::ops::Range;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use super::*;
use crate::suggest::{
    Enter, Kind, Look, MOST_ROWS, Parameter, ParameterKind, Past, PlaceKind, Ran, Signature, Source,
    Suggestion, TELL_AGAIN, When, Words,
};

/// A tab whose shell is played by the test.
struct Tab {
    model: Model,
    events: Arc<Mutex<Vec<Event>>>,
}

impl Tab {
    fn with(settings: Settings, history: &[&str]) -> Tab {
        let events = Arc::new(Mutex::new(vec![]));
        let heard = events.clone();
        let model = Model::new(settings, move |event| heard.lock().unwrap().push(event));
        model.hello(Hello {
            nushell: "0.117.0".into(),
            history: history.iter().map(|l| past(l)).collect(),
        });
        Tab { model, events }
    }

    fn new(history: &[&str]) -> Tab {
        Tab::with(Settings::default(), history)
    }

    fn when(when: When) -> Tab {
        Tab::with(
            Settings {
                when,
                ..Settings::default()
            },
            &[],
        )
    }

    fn told(&self, line: &str, pos: usize) -> Reply {
        self.model.told(Told::new(line, pos, "/home").unwrap())
    }

    /// A key, and the line after it.
    fn types(&self, line: &str) -> Reply {
        assert_eq!(self.model.key(Key::Other), Did::Pass);
        self.told(line, line.len())
    }

    fn answer(&self, number: u64, source: Source, start: usize, end: usize, rows: &[(&str, Kind)]) {
        let rows = rows
            .iter()
            .map(|(text, kind)| Suggestion::new(text, *kind, start..end))
            .collect();
        self.model.list(List {
            rows,
            ..List::new(number, source)
        });
    }

    /// Types `line`, and the shell answers with commands for what stands from `start` on.
    fn typed(&self, line: &str, start: usize, rows: &[&str]) -> u64 {
        let number = self.types(line).number;
        let rows: Vec<_> = rows.iter().map(|r| (*r, Kind::Command)).collect();
        self.answer(number, Source::Shell, start, line.len(), &rows);
        number
    }

    fn rows(&self) -> Vec<String> {
        let popover = self.model.popover();
        let rows = popover.iter().flat_map(|p| &p.rows);
        rows.map(|r| r.suggestion.text.to_string()).collect()
    }

    fn see(&self) -> Arc<Popover> {
        self.model.popover().expect("the list is open")
    }

    fn open(&self) -> bool {
        self.model.popover().is_some()
    }

    fn sent(&self) -> Vec<String> {
        let mut events = self.events.lock().unwrap();
        let sent = events.iter().filter_map(|event| match event {
            Event::Type(bytes) => Some(String::from_utf8(bytes.clone()).unwrap()),
            _ => None,
        });
        let sent = sent.collect();
        events.clear();
        sent
    }

    fn lookups(&self) -> Vec<Lookup> {
        let mut events = self.events.lock().unwrap();
        let found = events.drain(..).filter_map(|event| match event {
            Event::Look(lookup) => Some(lookup),
            _ => None,
        });
        found.collect()
    }
}

fn past(line: &str) -> Past {
    Past {
        line: line.to_owned(),
        ran: Ran::default(),
    }
}

fn paste(text: &str) -> Did {
    Did::Type(format!("\x1b[200~{text}\x1b[201~").into_bytes())
}

fn again() -> Did {
    Did::Type(TELL_AGAIN.into())
}

fn place(kind: PlaceKind, word: Range<usize>) -> Place {
    Place {
        kind,
        word,
        ..Place::default()
    }
}

fn only(number: u64, program: &str) -> List {
    List {
        only: Some(Words::new(program, 20)),
        ..List::new(number, Source::Quiet)
    }
}

// what is open

#[test]
fn it_opens_under_the_word_that_is_typed() {
    let tab = Tab::new(&[]);
    assert_eq!(tab.types("").look, Look::No);
    let reply = tab.types("ls | so");
    assert_eq!(reply.look, Look::Quiet);
    assert!(!tab.open(), "nothing is known yet");
    tab.answer(reply.number, Source::Shell, 5, 7, &[("sort", Kind::Command)]);
    let list = tab.see();
    assert_eq!(
        (list.under, list.chosen, list.moved, list.details),
        (5, 0, false, true)
    );
    assert_eq!(list.rows[0].lit, [0..2]);
    assert!(matches!(tab.events.lock().unwrap()[..], [Event::Changed]));
}

#[test]
fn nothing_opens_where_any_command_could_stand() {
    let tab = Tab::new(&["ls | sort"]);
    for line in ["", "  ", "ls | ", "ls; "] {
        assert_eq!(tab.types(line).look, Look::No, "{line:?}");
        assert!(!tab.open(), "{line:?}");
    }
    assert_eq!(tab.types("ls ").look, Look::Quiet);
}

#[test]
fn an_answer_for_an_older_line_counts_for_nothing() {
    let tab = Tab::new(&[]);
    let old = tab.types("so").number;
    let new = tab.types("sor").number;
    assert!(new > old);
    tab.answer(old, Source::Shell, 0, 2, &[("source", Kind::Command)]);
    assert!(!tab.open());
    tab.answer(new + 1, Source::Shell, 0, 3, &[("source", Kind::Command)]);
    assert!(!tab.open());
}

#[test]
fn rows_that_dont_fit_the_line_never_get_in() {
    let tab = Tab::new(&[]);
    let number = tab.types("é so").number;
    tab.answer(number, Source::Shell, 1, 5, &[("x", Kind::Command)]);
    tab.answer(number, Source::Shell, 3, 90, &[("y", Kind::Command)]);
    assert!(!tab.open());
}

#[test]
fn the_old_rows_are_narrowed_while_the_new_ones_are_on_their_way() {
    let tab = Tab::new(&[]);
    tab.typed("s", 0, &["sort", "source", "ls"]);
    let first = tab.see().list;
    let number = tab.types("so").number;
    assert_eq!(tab.rows(), ["sort", "source"]);
    let second = tab.see();
    assert_eq!(second.rows[0].suggestion.replaces, 0..2);
    assert_eq!(second.rows[0].lit, [0..2]);
    assert_ne!(second.list, first);
    tab.types("sou");
    assert_eq!(tab.rows(), ["source"]);
    // and back, as far as they were known
    let number = number + 2;
    assert_eq!(tab.types("so").number, number);
    assert_eq!(tab.rows(), ["sort", "source"]);
    tab.answer(number, Source::Shell, 0, 2, &[("some", Kind::Command)]);
    assert_eq!(tab.rows(), ["some"]);
}

#[test]
fn a_new_word_begins_without_the_old_rows() {
    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort", "some thing"]);
    tab.types("so ");
    assert!(!tab.open());
    // a command of two words goes on
    tab.typed("str", 0, &["str trim", "str join"]);
    tab.types("str t");
    assert_eq!(tab.rows(), ["str trim"]);
    assert_eq!(tab.see().under, 0);
}

#[test]
fn another_folder_has_other_files() {
    let tab = Tab::new(&[]);
    tab.typed("open c", 5, &["crates"]);
    tab.model.key(Key::Other);
    tab.model.told(Told::new("open cr", 7, "/etc").unwrap());
    assert!(!tab.open());
}

#[test]
fn a_word_that_is_whole_needs_no_list() {
    let tab = Tab::new(&[]);
    tab.typed("ls", 0, &["ls"]);
    assert!(!tab.open());
    tab.typed("ls", 0, &["ls", "lsof"]);
    assert_eq!(tab.rows(), ["ls", "lsof"]);
}

#[test]
fn a_line_that_runs_closes_it() {
    let tab = Tab::new(&[]);
    let number = tab.typed("so", 0, &["sort"]);
    tab.model.ran(Some("so".into()));
    assert!(!tab.open());
    tab.answer(number, Source::Shell, 0, 2, &[("sort", Kind::Command)]);
    assert!(!tab.open(), "a late answer doesn't open it over the output");
    for key in [Key::Tab, Key::Ask, Key::Down, Key::Up, Key::Enter, Key::Escape] {
        assert_eq!(tab.model.key(key), Did::Pass, "{key:?} is the program's");
    }
    assert!(tab.types("x").number > number);
}

#[test]
fn a_new_prompt_forgets_what_was_closed() {
    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort"]);
    tab.model.key(Key::Escape);
    tab.model.ran(None);
    tab.typed("so", 0, &["sort"]);
    assert!(tab.open());
}

#[test]
fn escape_closes_it_until_the_next_word() {
    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort"]);
    assert_eq!(tab.model.key(Key::Escape), Did::Keep);
    assert!(!tab.open());
    assert_eq!(tab.model.key(Key::Escape), Did::Pass);
    assert_eq!(tab.types("sor").look, Look::No);
    assert!(!tab.open());
    tab.typed("sor -", 4, &["--reverse"]);
    assert!(tab.open());
}

#[test]
fn moving_the_cursor_opens_nothing() {
    let tab = Tab::new(&[]);
    tab.typed("open ab", 5, &["abc"]);
    tab.model.key(Key::Other);
    assert_eq!(tab.told("open ab", 6).look, Look::No);
    assert!(!tab.open());
    tab.model.key(Key::Other);
    assert_eq!(tab.told("open acb", 7).look, Look::Quiet);
}

#[test]
fn walking_through_the_history_opens_nothing() {
    let tab = Tab::new(&["git log", "ls -l"]);
    tab.typed("g", 0, &["git"]);
    assert_eq!(tab.model.key(Key::Up), Did::Pass);
    assert!(!tab.open());
    assert_eq!(tab.told("git log", 7).look, Look::No);
    assert_eq!(tab.model.key(Key::Up), Did::Pass);
    // nushell may tell less often than keys are pressed
    assert_eq!(tab.model.key(Key::Up), Did::Pass);
    assert_eq!(tab.told("ls -l", 5).look, Look::No);
    assert_eq!(tab.model.key(Key::Down), Did::Pass);
    assert_eq!(tab.told("git log", 7).look, Look::No);
    assert_eq!(tab.types("git log ").look, Look::Quiet);
}

#[test]
fn it_hides_until_the_line_is_changed() {
    let tab = Tab::new(&[]);
    let number = tab.typed("so", 0, &["sort"]);
    tab.model.hide();
    assert!(!tab.open());
    tab.answer(number, Source::Shell, 0, 2, &[("sort", Kind::Command)]);
    assert!(!tab.open());
    tab.told("so", 2);
    assert!(!tab.open());
    tab.typed("sor", 0, &["sort"]);
    assert!(tab.open());
}

#[test]
fn what_vi_does_to_a_line_opens_nothing() {
    let tab = Tab::new(&[]);
    tab.typed("open abc", 5, &["abcd"]);
    tab.model.key(Key::Escape);
    for (line, pos) in [("open abc", 7), ("open ab", 7), ("open ab", 5), ("open b", 5)] {
        tab.model.key(Key::Other);
        assert_eq!(tab.told(line, pos).look, Look::No, "{line} {pos}");
    }
    tab.model.key(Key::Other);
    assert_eq!(tab.told("open xb", 6).look, Look::Quiet);
}

#[test]
fn the_same_rows_with_their_signatures_change_nothing_else() {
    let tab = Tab::new(&[]);
    let number = tab.types("so").number;
    let list = |signature: Option<Signature>| {
        let row = |text| Suggestion {
            signature: signature.clone().map(Box::new),
            ..Suggestion::new(text, Kind::Command, 0..2)
        };
        List {
            rows: vec![row("sort"), row("sort-by")],
            place: Some(place(PlaceKind::Command, 0..2)),
            ..List::new(number, Source::Shell)
        }
    };
    tab.model.list(list(None));
    tab.model.key(Key::Down);
    tab.model.key(Key::Down);
    let id = tab.see().id(1);
    tab.model.list(list(Some(signature())));
    let now = tab.see();
    assert_eq!((now.chosen, now.moved), (1, true));
    assert!(now.row(id).unwrap().suggestion.signature.is_some());
    assert_eq!(tab.lookups().len(), 1, "it is looked up once");
}

#[test]
fn a_command_is_there_once_however_it_can_be_called() {
    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort", "^sort", "%sort", "^sops"]);
    assert_eq!(tab.rows(), ["sort", "^sops"]);
    tab.typed("^so", 0, &["^sort", "^sops"]);
    assert_eq!(tab.rows(), ["^sort", "^sops"]);
}

// the order

#[test]
fn the_whole_word_then_what_was_used_then_lines_then_the_rest() {
    let tab = Tab::new(&[
        "sort-by size",
        "source x",
        "ls | so",
        "ls | sort-by modified --reverse",
        "ls | sort-by size",
    ]);
    tab.typed(
        "ls | so",
        5,
        &["view source", "sops", "sort", "sort-by", "source", "so"],
    );
    assert_eq!(
        tab.rows(),
        [
            "so",
            "sort-by",
            "source",
            "sort-by size",
            "sort-by modified --reverse",
            "sops",
            "sort",
            "view source"
        ]
    );
    let list = tab.see();
    assert_eq!(list.rows[3].suggestion.kind, Kind::History);
    assert_eq!(list.rows[3].lit, [0..2]);
    assert_eq!(list.rows[7].lit, [5..7]);
}

#[test]
fn before_a_word_is_typed_earlier_lines_come_first() {
    let tab = Tab::new(&["sort-by size", "sort-by name --reverse"]);
    tab.typed("sort-by ", 8, &["--custom", "--reverse"]);
    assert_eq!(tab.rows(), ["name --reverse", "size", "--reverse", "--custom"]);
}

#[test]
fn what_was_used_with_another_command_is_not_ahead() {
    let tab = Tab::new(&["git switch", "git show", "cargo search"]);
    tab.typed("git s", 4, &["search", "show", "switch"]);
    assert_eq!(tab.rows()[..2], ["show", "switch"]);
}

#[test]
fn only_a_few_lines_of_history_and_none_twice() {
    let lines: Vec<String> = (0..50).map(|n| format!("git log {n}")).collect();
    let mut lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    lines.push("git log");
    let tab = Tab::new(&lines);
    tab.typed("git l", 4, &["log"]);
    let rows = tab.rows();
    assert_eq!(rows[..3], ["log", "log 49", "log 48"]);
    assert_eq!(rows.len(), 1 + rank::MOST_LINES);
}

#[test]
fn letters_are_lit_in_any_case_and_behind_any_sign() {
    let tab = Tab::new(&[]);
    let number = tab.types("open CaÉ").number;
    tab.answer(
        number,
        Source::Shell,
        5,
        9,
        &[("`my café`", Kind::File), ("other", Kind::File)],
    );
    let list = tab.see();
    // what the shell says fits stays, even if nobody sees why
    assert_eq!(tab.rows(), ["`my café`", "other"]);
    let label = &*list.rows[0].suggestion.label;
    let lit: Vec<&str> = list.rows[0].lit.iter().map(|l| &label[l.clone()]).collect();
    assert_eq!(lit.concat(), "caé");
    assert!(list.rows[1].lit.is_empty());
}

#[test]
fn a_quote_that_was_opened_isnt_looked_for() {
    let tab = Tab::new(&[]);
    let number = tab.types("open \"my").number;
    tab.answer(number, Source::Shell, 5, 8, &[("`my file`", Kind::File)]);
    tab.types("open \"my f");
    assert_eq!(tab.rows(), ["`my file`"]);
    assert_eq!(tab.model.key(Key::Tab), {
        let text = format!("{}\x1b[200~`my file`\x1b[201~", "\x7f".repeat(5));
        Did::Type(text.into_bytes())
    });
}

#[test]
fn both_sources_are_one_list() {
    let tab = Tab::new(&[]);
    let number = tab.types("git switch ma").number;
    tab.answer(number, Source::Quiet, 11, 13, &[("main", Kind::Branch)]);
    tab.answer(
        number,
        Source::Shell,
        11,
        13,
        &[("main", Kind::Value), ("map", Kind::File)],
    );
    // the shell can answer twice, and the other source stays
    tab.answer(
        number,
        Source::Shell,
        11,
        13,
        &[("main", Kind::Value), ("make", Kind::File)],
    );
    assert_eq!(tab.rows(), ["main", "make"]);
    assert_eq!(tab.see().rows[0].suggestion.kind, Kind::Branch);
}

#[test]
fn a_long_list_is_cut_and_says_so() {
    let tab = Tab::new(&[]);
    let number = tab.types("x").number;
    let names: Vec<String> = (0..MOST_ROWS).map(|n| format!("x{n}")).collect();
    let rows: Vec<_> = names.iter().map(|n| (n.as_str(), Kind::File)).collect();
    tab.answer(number, Source::Shell, 0, 1, &rows);
    assert!(!tab.see().more);
    tab.answer(number, Source::Quiet, 0, 1, &[("xyz", Kind::Branch)]);
    assert_eq!((tab.rows().len(), tab.see().more), (MOST_ROWS, true));
}

#[test]
fn an_earlier_line_says_when_where_and_how_it_ran() {
    let tab = Tab::new(&[]);
    let old = Ran {
        when: Some(SystemTime::UNIX_EPOCH),
        status: Some(3),
        ..Ran::default()
    };
    let lines = ["git log -1", "git log -2"].map(|line| Past {
        ran: old.clone(),
        ..past(line)
    });
    tab.model.hello(Hello {
        history: lines.to_vec(),
        ..Hello::default()
    });
    let known = |line: &str| {
        tab.typed("git l", 4, &["ls-files"]);
        let list = tab.see();
        let row = list.rows.iter().find(|r| *r.suggestion.text == *line);
        row.unwrap().suggestion.ran.as_deref().unwrap().clone()
    };
    assert_eq!(known("log -1"), old);
    // the newest time counts, and what isn't over has no end
    let start = SystemTime::now();
    tab.told("git log -1", 10);
    tab.model.ran(Some("git log -1".into()));
    let now = known("log -1");
    assert!(now.when.unwrap() >= start);
    assert_eq!(now.folder.as_deref(), Some("/home"));
    assert_eq!((now.took, now.status), (None, None));
    tab.model.ended(Duration::from_secs(2), Some(1));
    let now = known("log -1");
    assert_eq!((now.took, now.status), (Some(Duration::from_secs(2)), Some(1)));
    assert_eq!(known("log -2"), old);
    // the end of a line that isn't kept is nobody else's
    tab.model.ran(None);
    tab.model.ended(Duration::from_secs(9), Some(9));
    tab.model.ended(Duration::from_secs(9), Some(9));
    assert_eq!(known("log -1"), now);
}

// moving

#[test]
fn down_goes_into_the_list_and_up_is_the_shells_until_then() {
    let tab = Tab::new(&[]);
    tab.typed("s", 0, &["sab", "sbb", "scb"]);
    let at = || (tab.see().chosen, tab.see().moved);
    assert_eq!(tab.model.key(Key::Down), Did::Keep);
    assert_eq!(at(), (0, true));
    for (key, chosen) in [
        (Key::Down, 1),
        (Key::Up, 0),
        (Key::Up, 2),
        (Key::Down, 0),
        (Key::Down, 1),
    ] {
        assert_eq!(tab.model.key(key), Did::Keep);
        assert_eq!(at(), (chosen, true));
    }
    tab.types("sb");
    assert_eq!(at(), (0, false));
}

#[test]
fn enter_runs_the_line_until_you_moved() {
    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort"]);
    assert_eq!(tab.model.key(Key::Enter), Did::Pass);
    assert!(!tab.open());

    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort"]);
    tab.model.key(Key::Down);
    assert_eq!(tab.model.key(Key::Enter), paste("rt"));
    assert!(!tab.open());

    let tab = Tab::with(
        Settings {
            enter: Enter::Run,
            ..Settings::default()
        },
        &[],
    );
    tab.typed("so", 0, &["sort"]);
    tab.model.key(Key::Down);
    assert_eq!(tab.model.key(Key::Enter), Did::Pass);
}

#[test]
fn enter_right_after_a_letter_runs_the_line() {
    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort"]);
    tab.model.key(Key::Down);
    // the shell hasn't told the new line yet
    assert_eq!(tab.model.key(Key::Other), Did::Pass);
    assert!(!tab.see().moved);
    assert_eq!(tab.model.key(Key::Enter), Did::Pass);
}

#[test]
fn a_list_you_moved_in_holds_still() {
    let tab = Tab::new(&["git switch map"]);
    let number = tab.typed("git switch ma", 11, &["main", "make"]);
    tab.model.key(Key::Down);
    tab.model.key(Key::Down);
    let before = tab.see();
    let chosen = before.chosen().unwrap().suggestion.text.clone();
    tab.answer(
        number,
        Source::Quiet,
        11,
        13,
        &[("ma", Kind::Branch), ("mast", Kind::Branch)],
    );
    tab.answer(number, Source::Shell, 11, 13, &[("maximum", Kind::Command)]);
    let after = tab.see();
    assert_eq!(after.chosen().unwrap().suggestion.text, chosen);
    assert_eq!(after.chosen, before.chosen);
    assert_eq!(after.rows[..before.rows.len()], before.rows[..]);
    assert_eq!(tab.rows()[before.rows.len()..], ["ma", "mast", "maximum"]);
    assert!(after.moved && after.list != before.list);
}

// taking

#[test]
fn a_row_is_typed_as_a_paste_that_ends_what_is_there() {
    let tab = Tab::new(&[]);
    tab.typed("ls | so", 5, &["sort"]);
    assert_eq!(tab.model.key(Key::Tab), paste("rt"));
    assert!(!tab.open());
    tab.told("ls | sort", 9);
    // letters of another case, or others, are taken back first
    tab.typed("ls | SE\u{301}x", 5, &["sort"]);
    assert_eq!(
        tab.model.key(Key::Tab),
        // e with its accent is one letter
        Did::Type(b"\x7f\x7f\x7f\x1b[200~sort\x1b[201~".to_vec())
    );
}

#[test]
fn nothing_that_is_taken_can_run_or_leave_the_paste() {
    let tab = Tab::new(&["x; rm\nls"]);
    tab.typed("x", 0, &["x\r\n\x1b[201~\rrm"]);
    assert_eq!(tab.rows().len(), 1);
    assert_eq!(tab.model.key(Key::Tab), paste("[201~rm"));
}

#[test]
fn a_space_follows_where_one_belongs() {
    let row = Suggestion {
        space: true,
        ..Suggestion::new("sort", Kind::Command, 0..2)
    };
    for (line, typed) in [("so", "rt "), ("so x", "rt"), ("so| x", "rt ")] {
        let tab = Tab::new(&[]);
        tab.model.key(Key::Other);
        let list = List {
            rows: vec![row.clone()],
            ..List::new(tab.told(line, 2).number, Source::Shell)
        };
        tab.model.list(list);
        assert_eq!(tab.model.key(Key::Tab), paste(typed), "{line}");
    }
}

#[test]
fn after_a_file_it_stays_closed_and_after_a_folder_it_goes_on() {
    let tab = Tab::new(&[]);
    tab.typed("open c", 5, &["cargo.toml", "cargo.toml.bak"]);
    assert_eq!(tab.model.key(Key::Tab), paste("argo.toml"));
    // what the shell tells on the way there
    assert_eq!(tab.told("open ", 5).look, Look::No);
    assert_eq!(tab.told("open cargo.toml", 15).look, Look::No);
    assert!(!tab.open());
    assert_eq!(tab.types("open cargo.toml.").look, Look::Quiet);

    let tab = Tab::new(&[]);
    tab.typed("open c", 5, &["crates/"]);
    tab.model.key(Key::Tab);
    assert_eq!(tab.told("open crates/", 12).look, Look::Quiet);
}

#[test]
fn a_shell_that_types_something_else_is_not_waited_for() {
    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort"]);
    tab.model.key(Key::Tab);
    assert_eq!(tab.told("soRT", 4).look, Look::No);
    assert_eq!(tab.types("soRTx").look, Look::Quiet);
}

#[test]
fn a_row_waits_for_a_letter_that_is_on_its_way() {
    let tab = Tab::new(&[]);
    tab.typed("s", 0, &["sort", "source"]);
    tab.model.key(Key::Other);
    tab.sent();
    // typed by the clock: the shell has "sou", the model knows "s"
    assert_eq!(tab.model.key(Key::Tab), again());
    assert_eq!(tab.told("so", 2).look, Look::Quiet);
    assert_eq!(tab.sent(), [TELL_AGAIN], "more may be on its way");
    tab.told("sou", 3);
    assert_eq!(tab.sent(), [TELL_AGAIN]);
    assert_eq!(tab.told("sou", 3).look, Look::No);
    assert_eq!(tab.sent(), ["\x1b[200~rce\x1b[201~"]);
    assert!(!tab.open());
}

#[test]
fn a_chosen_row_waits_too() {
    for key in [Key::Tab, Key::Enter] {
        let tab = Tab::new(&[]);
        tab.typed("s", 0, &["sort", "source"]);
        for before in [Key::Other, Key::Down, Key::Down] {
            tab.model.key(before);
        }
        assert_eq!(tab.model.key(key), again());
        tab.told("so", 2);
        tab.sent();
        tab.told("so", 2);
        assert_eq!(tab.sent(), ["\x1b[200~urce\x1b[201~"]);
    }
}

#[test]
fn keys_for_a_program_are_not_waited_for() {
    let tab = Tab::new(&[]);
    tab.typed("cat", 0, &["cat"]);
    tab.model.ran(Some("cat".into()));
    for _ in 0..9 {
        tab.model.key(Key::Other);
    }
    tab.told("", 0);
    tab.typed("so", 0, &["sort"]);
    assert_eq!(tab.model.key(Key::Tab), paste("rt"));
}

#[test]
fn a_row_that_waits_is_forgotten_when_typing_goes_on() {
    let tab = Tab::new(&[]);
    tab.typed("s", 0, &["sort", "source"]);
    tab.model.key(Key::Other);
    tab.model.key(Key::Tab);
    tab.model.key(Key::Other);
    tab.sent();
    tab.told("sox", 3);
    tab.told("sox", 3);
    assert_eq!(tab.sent(), [""; 0]);
}

#[test]
fn a_click_takes_the_row_it_went_down_on() {
    let tab = Tab::new(&[]);
    let number = tab.typed("s", 0, &["sort", "source"]);
    let id = tab.see().id(1);
    assert_eq!(tab.model.act(Act::Take(id)), paste("ource"));
    assert_eq!(tab.model.act(Act::Take(id)), Did::Keep, "it is closed");

    let tab = Tab::new(&[]);
    tab.typed("s", 0, &["sort", "source"]);
    let id = tab.see().id(1);
    tab.answer(
        number,
        Source::Shell,
        0,
        1,
        &[("sort", Kind::Command), ("say", Kind::Command)],
    );
    assert_eq!(tab.model.act(Act::Take(id)), Did::Keep);
    assert!(tab.open());
}

#[test]
fn the_same_rows_are_the_same_list_and_one_that_opens_again_is_not() {
    let tab = Tab::new(&[]);
    let number = tab.typed("s", 0, &["sort"]);
    let first = tab.see().list;
    tab.answer(number, Source::Shell, 0, 1, &[("sort", Kind::Command)]);
    assert_eq!(tab.see().list, first);
    tab.model.hide();
    tab.typed("so", 0, &["sort"]);
    assert_ne!(tab.see().list, first);
}

// asking

#[test]
fn tab_opens_it_and_asks_everything() {
    for when in [When::Typing, When::Asked, When::Never] {
        let tab = Tab::when(when);
        tab.types("gi");
        if when != When::Typing {
            assert_eq!(tab.types("git").look, Look::No, "{when:?}");
        }
        tab.told("git", 3);
        for key in [Key::Tab, Key::Ask] {
            assert_eq!(tab.model.key(key), again_or_kept(key), "{when:?}");
        }
        let reply = tab.told("git", 3);
        assert_eq!(reply.look, Look::Asked, "{when:?}");
        tab.answer(reply.number, Source::Shell, 0, 3, &[("gitk", Kind::Command)]);
        assert_eq!(tab.rows(), ["gitk"], "{when:?}");
        // and it follows the word, without asking again
        assert_eq!(tab.types("gitk").look, Look::Quiet, "{when:?}");
        // but the next word is as before
        let next = tab.types("gitk -").look;
        assert_eq!(next == Look::Quiet, when == When::Typing, "{when:?}");
    }

    /// A second key while the first is being answered doesn't start it again.
    fn again_or_kept(key: Key) -> Did {
        if key == Key::Tab { again() } else { Did::Keep }
    }
}

#[test]
fn a_letter_on_its_way_doesnt_take_the_question_away() {
    let tab = Tab::when(When::Asked);
    tab.types("gi");
    tab.model.key(Key::Other);
    tab.model.key(Key::Tab);
    assert_eq!(tab.told("git", 3).look, Look::No);
    assert_eq!(tab.told("git", 3).look, Look::Asked);
    // the line can come once more, which stops what was begun
    assert_eq!(tab.told("git", 3).look, Look::Asked);
    assert_eq!(tab.types("gitk").look, Look::Quiet);
}

/// Types `letters` behind "only-" faster than the shell tells them.
fn fast(tab: &Tab, letters: usize) {
    tab.types("only-");
    for _ in 0..letters {
        tab.model.key(Key::Other);
    }
    tab.sent();
}

#[test]
fn a_question_is_for_the_line_it_was_asked_for() {
    for key in [Key::Tab, Key::Ask] {
        let tab = Tab::new(&[]);
        fast(&tab, 5);
        assert_eq!(tab.model.key(key), again());
        for line in ["only-t", "only-th", "only-thi", "only-this", "only-this-"] {
            assert_eq!(tab.told(line, line.len()).look, Look::Quiet, "{line}");
        }
        assert_eq!(tab.told("only-this-", 10).look, Look::Asked);
        tab.sent();
        // and only for that one
        assert_eq!(tab.types("only-this-x").look, Look::Quiet);
        assert_eq!(tab.told("only-this-x", 11).look, Look::Quiet);
        assert_eq!(tab.sent(), [""; 0]);
    }
}

#[test]
fn a_question_that_came_with_the_letters_is_asked_again() {
    let tab = Tab::new(&[]);
    fast(&tab, 5);
    tab.model.key(Key::Tab);
    // the shell read all of it at once, so it tells it once
    assert_eq!(tab.told("only-this-", 10).look, Look::Quiet);
    assert_eq!(tab.sent(), [TELL_AGAIN]);
    assert_eq!(tab.told("only-this-", 10).look, Look::Asked);
    assert_eq!(tab.sent(), [""; 0]);
}

#[test]
fn a_question_whose_line_never_comes_twice_is_over_after_a_while() {
    let tab = Tab::new(&[]);
    fast(&tab, 2);
    tab.model.key(Key::Tab);
    tab.told("only-t", 6);
    tab.sent();
    tab.model.lock().asked_long_ago();
    assert_eq!(tab.told("only-th", 7).look, Look::Quiet);
    assert_eq!(tab.told("only-th", 7).look, Look::Quiet);
    assert_eq!(tab.sent(), [""; 0]);
    // and it can be asked anew
    assert_eq!(tab.model.key(Key::Tab), again());
    assert_eq!(tab.told("only-th", 7).look, Look::Asked);
}

#[test]
fn the_answer_to_an_older_question_settles_nothing() {
    let tab = Tab::new(&[]);
    fast(&tab, 1);
    for key in [Key::Tab, Key::Other, Key::Tab] {
        tab.model.key(key);
    }
    tab.told("only-t", 6);
    assert_eq!(
        tab.told("only-t", 6).look,
        Look::Quiet,
        "that was the first tab's"
    );
    assert_eq!(tab.told("only-th", 7).look, Look::Quiet);
    assert_eq!(tab.told("only-th", 7).look, Look::Asked);

    // if the first came along with its letter, the count is made good
    let tab = Tab::new(&[]);
    fast(&tab, 1);
    for key in [Key::Tab, Key::Other, Key::Tab] {
        tab.model.key(key);
    }
    assert_eq!(tab.told("only-th", 7).look, Look::Quiet);
    tab.sent();
    assert_eq!(tab.told("only-th", 7).look, Look::Quiet);
    assert_eq!(tab.sent(), [TELL_AGAIN]);
    assert_eq!(tab.told("only-th", 7).look, Look::Asked);
}

#[test]
fn a_row_isnt_typed_for_the_line_before() {
    let tab = Tab::new(&[]);
    tab.typed("s", 0, &["sort", "source"]);
    for key in [Key::Other, Key::Tab, Key::Other, Key::Tab] {
        tab.model.key(key);
    }
    tab.told("so", 2);
    tab.told("so", 2);
    assert!(tab.sent().iter().all(|sent| sent == TELL_AGAIN));
    tab.told("sou", 3);
    tab.sent();
    tab.told("sou", 3);
    assert_eq!(tab.sent(), ["\x1b[200~rce\x1b[201~"]);
    // what was sent to be sure is answered before the row arrives, and isn't the next question's
    tab.model.key(Key::Tab);
    assert_eq!(tab.told("sou", 3).look, Look::No);
}

#[test]
fn a_question_right_behind_a_row_waits_until_that_has_arrived() {
    for when in [When::Typing, When::Asked] {
        let tab = Tab::when(when);
        tab.types("open C");
        tab.model.key(Key::Tab);
        tab.told("open C", 6);
        let number = tab.told("open C", 6).number;
        tab.answer(number, Source::Shell, 5, 6, &[("crates/", Kind::Folder)]);
        assert_ne!(tab.model.key(Key::Tab), again());
        assert_eq!(tab.model.key(Key::Tab), again());
        assert_eq!(tab.told("open ", 5).look, Look::No);
        assert_ne!(tab.told("open crates/", 12).look, Look::Asked);
        assert_eq!(tab.told("open crates/", 12).look, Look::Asked);
    }
}

#[test]
fn a_hidden_list_forgets_the_question() {
    let tab = Tab::when(When::Asked);
    tab.types("git");
    tab.model.key(Key::Tab);
    tab.model.hide();
    assert_eq!(tab.told("git", 3).look, Look::No);
}

#[test]
fn asking_ends_with_the_line_it_was_for() {
    let tab = Tab::new(&[]);
    tab.types("mak");
    tab.model.key(Key::Tab);
    tab.model.ran(None);
    assert_eq!(tab.types("make ").look, Look::Quiet);
    // typing on ends it, too
    tab.model.key(Key::Tab);
    assert_eq!(tab.types("make x").look, Look::Quiet);
    // and a shell that doesn't answer at once
    tab.model.key(Key::Tab);
    tab.model.lock().asked_long_ago();
    assert_eq!(tab.told("make xy", 7).look, Look::Quiet);
}

#[test]
fn what_only_a_program_knows_waits_until_it_is_asked() {
    for ask in [Some(Key::Tab), Some(Key::Ask), None] {
        let tab = Tab::new(&[]);
        let number = tab.types("make ").number;
        tab.answer(number, Source::Shell, 5, 5, &[]);
        tab.model.list(only(number, "make"));
        let list = tab.see();
        assert_eq!((list.only.as_deref(), list.asking), (Some("make"), false));
        let did = match ask {
            Some(key) => tab.model.key(key),
            None => tab.model.act(Act::Ask),
        };
        assert_eq!(did, again());
        assert!(tab.see().asking);
        let reply = tab.told("make ", 5);
        assert_eq!(reply.look, Look::Asked);
        assert!(tab.see().asking);
        let targets = [("all", Kind::Value), ("install", Kind::Value)];
        tab.answer(reply.number, Source::Shell, 5, 5, &targets);
        tab.model.list(only(reply.number, "make"));
        let list = tab.see();
        assert_eq!((list.only.as_deref(), list.asking), (None, false));
        // the targets stay while the word is typed, though make isn't asked again
        let reply = tab.types("make i");
        assert_eq!(reply.look, Look::Quiet);
        tab.answer(reply.number, Source::Shell, 5, 6, &[("include/", Kind::Folder)]);
        tab.model.list(only(reply.number, "make"));
        assert_eq!(tab.rows(), ["install", "include/"]);
        assert_eq!(tab.see().only, None);
        // but not for the next word
        let number = tab.types("make install ").number;
        tab.answer(number, Source::Shell, 13, 13, &[]);
        tab.model.list(only(number, "make"));
        assert!(tab.see().only.is_some());
    }
}

#[test]
fn escape_stops_the_asking() {
    let tab = Tab::new(&[]);
    let number = tab.types("make ").number;
    tab.answer(number, Source::Shell, 5, 5, &[]);
    tab.model.list(only(number, "make"));
    tab.model.key(Key::Tab);
    assert_eq!(tab.model.key(Key::Escape), Did::Keep);
    let reply = tab.told("make ", 5);
    assert_eq!(reply.look, Look::No);
    assert!(!tab.open());
}

#[test]
fn a_row_is_taken_even_where_a_program_could_be_asked_once_you_moved() {
    let tab = Tab::new(&[]);
    let number = tab.types("make ").number;
    tab.answer(number, Source::Shell, 5, 5, &[("src/", Kind::Folder)]);
    tab.model.list(only(number, "make"));
    tab.model.key(Key::Down);
    assert_eq!(tab.model.key(Key::Tab), paste("src/"));
}

#[test]
fn the_other_sources_are_looked_up_when_the_place_is_known() {
    let tab = Tab::new(&[]);
    let number = tab.types("git switch m").number;
    assert!(tab.lookups().is_empty());
    tab.model.list(List {
        place: Some(place(PlaceKind::External(1), 11..12)),
        ..List::new(number, Source::Shell)
    });
    let lookups = tab.lookups();
    let [lookup] = &lookups[..] else {
        panic!("{lookups:?}")
    };
    assert_eq!((lookup.number, lookup.told.line()), (number, "git switch m"));
    assert_eq!(lookup.place.word, 11..12);
    assert!(!lookup.stop.load(Ordering::Relaxed));
    tab.answer(number, Source::Quiet, 11, 12, &[("main", Kind::Branch)]);
    assert!(
        tab.lookups().is_empty(),
        "its answer isn't a reason to look again"
    );
    assert_eq!(tab.rows(), ["main"]);
    tab.types("git switch ma");
    assert!(lookup.stop.load(Ordering::Relaxed));
}

// details and arguments

#[test]
fn ctrl_space_folds_the_details() {
    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort"]);
    assert_eq!(tab.model.key(Key::Ask), Did::Keep);
    assert!(!tab.see().details);
    let kept = |on| {
        let mut events = tab.events.lock().unwrap();
        let found = events
            .iter()
            .any(|e| matches!(e, Event::Details(now) if *now == on));
        events.clear();
        found
    };
    assert!(kept(false));
    tab.typed("sor", 0, &["sort"]);
    assert!(!tab.see().details);
    assert_eq!(tab.model.act(Act::Details), Did::Keep);
    assert!(tab.see().details && kept(true));
    tab.model.set(Settings {
        details: false,
        ..Settings::default()
    });
    assert!(!tab.see().details);
    assert!(!kept(false), "the settings know it already");
}

fn signature() -> Signature {
    let parameter = |name, kind| Parameter {
        name: Words::new(name, 20),
        kind,
        short: (kind == ParameterKind::Switch).then_some('r'),
        shape: None,
        optional: true,
        about: Words::default(),
    };
    Signature {
        name: Words::new("sort-by", 20),
        parameters: vec![
            parameter("comparator", ParameterKind::Rest),
            parameter("reverse", ParameterKind::Switch),
        ],
        ..Signature::default()
    }
}

#[test]
fn the_argument_you_are_at_is_known() {
    let tab = Tab::new(&[]);
    let answer = |line: &str, start: usize, kind, rows: &[&str]| {
        let number = tab.types(line).number;
        tab.model.list(List {
            rows: rows
                .iter()
                .map(|r| Suggestion::new(r, Kind::Flag, start..line.len()))
                .collect(),
            place: Some(place(kind, start..line.len())),
            signature: Some(signature()),
            ..List::new(number, Source::Shell)
        });
    };
    let at = || tab.see().arguments.as_ref().unwrap().at;
    answer("sort-by ", 8, PlaceKind::Positional(0), &[]);
    assert_eq!(at(), Some(0), "it is shown without rows, too");
    assert_eq!(tab.model.key(Key::Down), Did::Pass);
    answer("sort-by size -", 13, PlaceKind::Flag, &["--reverse", "-r"]);
    assert_eq!(at(), None);
    tab.model.key(Key::Down);
    assert_eq!(at(), Some(1), "a flag you chose is the one");
    tab.model.key(Key::Down);
    assert_eq!(at(), Some(1), "by its letter, too");
    // it stays while the next answer is on its way
    tab.types("sort-by size --");
    assert!(tab.see().arguments.is_some());
    answer("sort-by size -x", 13, PlaceKind::Flag, &[]);
    assert!(!tab.open(), "nothing to say");
}

// the grey rest, and the settings

#[test]
fn the_grey_rest_is_of_the_newest_line_that_begins_so() {
    let tab = Tab::new(&["cargo test -p a", "cargo test -p b", "cargo tree\nls"]);
    let rest = |line: &str, pos| tab.told(line, pos).rest.map(|r| r.to_string());
    assert_eq!(rest("cargo te", 8).as_deref(), Some("st -p b"));
    assert_eq!(rest("cargo te", 7), None, "the cursor isn't at the end");
    assert_eq!(rest("cargo tr", 8), None, "it has a break");
    assert_eq!(rest("", 0), None);
    assert_eq!(rest("  ", 2), None);
    tab.model.ran(Some("cargo test -p c".into()));
    tab.model.ran(None);
    assert_eq!(rest("cargo te", 8).as_deref(), Some("st -p c"));
    // also where no list opens
    tab.model.key(Key::Escape);
    tab.model.set(Settings {
        when: When::Asked,
        ..Settings::default()
    });
    assert!(rest("cargo tes", 9).is_some());
}

#[test]
fn the_settings_count_at_once() {
    let tab = Tab::new(&[]);
    tab.typed("so", 0, &["sort"]);
    tab.model.set(Settings {
        when: When::Never,
        ..Settings::default()
    });
    assert!(!tab.open());
    assert_eq!(tab.types("sor").look, Look::No);
    tab.model.set(Settings::default());
    assert_eq!(tab.types("sort").look, Look::Quiet);
}

#[test]
fn a_key_never_waits_for_long() {
    let lines: Vec<String> = (0..5000)
        .map(|n| format!("git log --format={n} | lines"))
        .collect();
    let tab = Tab::new(&lines.iter().map(String::as_str).collect::<Vec<_>>());
    let names: Vec<String> = (0..MOST_ROWS)
        .map(|n| format!("{n}-{}", "gl".repeat(90)))
        .collect();
    let rows: Vec<_> = names.iter().map(|n| (n.as_str(), Kind::File)).collect();
    let number = tab.types("git lo").number;
    tab.answer(number, Source::Shell, 4, 6, &rows);
    let start = std::time::Instant::now();
    let many = 20;
    for n in 0..many {
        tab.types(if n % 2 == 0 { "git l" } else { "git lo" });
    }
    let each = start.elapsed() / many;
    assert!(each < crate::suggest::REPLY_WAIT, "{each:?}");
}

#[test]
fn a_row_of_two_sources_has_the_facts_of_either() {
    let tab = Tab::new(&[]);
    let number = tab.typed("open C", 5, &["Cargo.toml"]);
    let found = Suggestion::new("Cargo.toml", Kind::File, 5..6).fact("size", "3.1 kB");
    tab.model.list(List {
        rows: vec![found],
        ..List::new(number, Source::Quiet)
    });
    let list = tab.see();
    assert_eq!(list.rows.len(), 1);
    assert_eq!(&*list.rows[0].suggestion.facts[0].1, "3.1 kB");
    assert_eq!(list.told.line(), "open C");
}

// what a program takes, and the files of the folder

/// Types a line with the argument of a program, and the shell answers with the folder's files.
fn files(tab: &Tab, line: &str, start: usize, files: &[(&str, Kind)]) -> u64 {
    let number = tab.types(line).number;
    the_shell_has(tab, number, start..line.len(), files);
    number
}

fn the_shell_has(tab: &Tab, number: u64, word: Range<usize>, rows: &[(&str, Kind)]) {
    tab.model.list(List {
        place: Some(place(PlaceKind::External(1), word.clone())),
        rows: rows
            .iter()
            .map(|(text, kind)| Suggestion::new(text, *kind, word.clone()))
            .collect(),
        ..List::new(number, Source::Shell)
    });
}

const CHECKOUT: &str = "git checkout ";
const FOLDER: [(&str, Kind); 2] = [("Cargo.toml", Kind::File), ("crates/", Kind::Folder)];
const BRANCHES: [(&str, Kind); 2] = [("main", Kind::Branch), ("next", Kind::Branch)];

#[test]
fn files_come_after_what_the_program_takes() {
    // also one that was used here before
    let tab = Tab::new(&["git checkout Cargo.toml x"]);
    let number = files(&tab, "git checkout c", 13, &[("Cargo.toml", Kind::File)]);
    tab.answer(number, Source::Quiet, 13, 14, &[("fix-cache", Kind::Branch)]);
    assert_eq!(tab.rows(), ["fix-cache", "Cargo.toml"]);

    let number = files(&tab, "git re", 4, &[("README.md", Kind::File)]);
    assert_eq!(tab.rows(), ["README.md"], "straight away");
    tab.answer(number, Source::Quiet, 4, 6, &[("rebase", Kind::Program)]);
    assert_eq!(tab.rows(), ["rebase", "README.md"]);

    // somebody who wrote all of it means it
    let number = files(&tab, "git checkout next", 13, &[("next", Kind::File)]);
    tab.answer(number, Source::Quiet, 13, 17, &[("next-one", Kind::Branch)]);
    assert_eq!(tab.rows(), ["next", "next-one"]);
}

#[test]
fn a_branch_with_the_name_of_a_file_is_a_branch() {
    let tab = Tab::new(&[]);
    let number = files(
        &tab,
        CHECKOUT,
        13,
        &[("Makefile", Kind::File), ("docs", Kind::File)],
    );
    tab.answer(
        number,
        Source::Quiet,
        13,
        13,
        &[("main", Kind::Branch), ("docs", Kind::Branch)],
    );
    assert_eq!(tab.rows(), ["main", "docs", "Makefile"]);
    assert_eq!(tab.see().rows[1].suggestion.kind, Kind::Branch);
}

#[test]
fn files_come_after_what_was_answered_when_asked() {
    let tab = Tab::new(&[]);
    files(&tab, CHECKOUT, 13, &[]);
    assert_eq!(tab.model.key(Key::Ask), again());
    let reply = tab.told(CHECKOUT, 13);
    assert_eq!(reply.look, Look::Asked);
    the_shell_has(
        &tab,
        reply.number,
        13..13,
        &[("main", Kind::Value), ("maintain", Kind::Value)],
    );
    // the next letter brings the files back
    files(&tab, "git checkout m", 13, &[("Makefile", Kind::File)]);
    assert_eq!(tab.rows(), ["main", "maintain", "Makefile"]);
}

#[test]
fn a_command_of_the_shell_has_its_files_where_they_were() {
    let tab = Tab::new(&[]);
    let number = tab.types("open ").number;
    tab.answer(
        number,
        Source::Shell,
        5,
        5,
        &[("a.txt", Kind::File), ("--raw", Kind::Flag)],
    );
    assert_eq!(tab.rows(), ["a.txt", "--raw"]);
    assert_eq!(tab.model.key(Key::Tab), paste("a.txt"));
}

#[test]
fn a_fast_tab_waits_for_what_comes_before_the_files() {
    let tab = Tab::new(&[]);
    let number = files(&tab, CHECKOUT, 13, &FOLDER);
    assert_eq!(tab.rows(), ["Cargo.toml", "crates/"]);
    assert_eq!(tab.model.key(Key::Tab), Did::Keep);
    assert_eq!(tab.model.key(Key::Tab), Did::Keep, "once more changes nothing");
    assert!(tab.sent().is_empty());
    tab.answer(number, Source::Quiet, 13, 13, &BRANCHES);
    assert_eq!(tab.sent(), ["\x1b[200~main\x1b[201~"]);
}

#[test]
fn a_fast_tab_takes_a_file_where_files_belong() {
    let tab = Tab::new(&[]);
    let number = files(&tab, "cat ", 4, &FOLDER);
    assert_eq!(tab.model.key(Key::Tab), Did::Keep);
    tab.answer(number, Source::Quiet, 4, 4, &[]);
    assert_eq!(tab.sent(), ["\x1b[200~Cargo.toml\x1b[201~"]);
    // and with no wait once that is known
    let tab = Tab::new(&[]);
    let number = files(&tab, "cat Cargo.toml c", 15, &[("crates/", Kind::Folder)]);
    tab.answer(number, Source::Quiet, 15, 16, &[]);
    assert_eq!(tab.model.key(Key::Tab), paste("rates/"));
}

#[test]
fn a_fast_tab_asks_the_program_that_has_to_be_asked() {
    let tab = Tab::new(&[]);
    let number = files(&tab, CHECKOUT, 13, &FOLDER);
    assert_eq!(tab.model.key(Key::Tab), Did::Keep);
    tab.model.list(only(number, "git"));
    assert_eq!(tab.sent(), [TELL_AGAIN]);
    assert_eq!(tab.told(CHECKOUT, 13).look, Look::Asked);
}

#[test]
fn a_fast_tab_behind_a_fast_letter_waits_for_both() {
    let tab = Tab::new(&[]);
    let number = files(&tab, CHECKOUT, 13, &FOLDER);
    tab.answer(number, Source::Quiet, 13, 13, &[]);
    let line = "git checkout c";
    tab.model.key(Key::Other);
    assert_eq!(tab.model.key(Key::Tab), again());
    tab.told(line, 14);
    let number = tab.told(line, 14).number;
    tab.sent();
    the_shell_has(&tab, number, 13..14, &FOLDER);
    assert!(
        tab.sent().is_empty(),
        "what was found for the line before doesn't count"
    );
    // told once more: the lookup begins again
    let number = tab.told(line, 14).number;
    the_shell_has(&tab, number, 13..14, &FOLDER);
    assert!(tab.sent().is_empty());
    tab.answer(number, Source::Quiet, 13, 14, &[("cache", Kind::Branch)]);
    assert_eq!(tab.sent(), ["\x1b[200~ache\x1b[201~"]);
}

#[test]
fn a_tab_that_waits_is_over_with_the_next_thing_done() {
    let others: [fn(&Tab); 7] = [
        |tab| drop(tab.types("git checkout x")),
        |tab| drop(tab.model.key(Key::Other)),
        |tab| drop(tab.model.key(Key::Down)),
        |tab| drop(tab.model.key(Key::Escape)),
        |tab| drop(tab.model.key(Key::Enter)),
        |tab| tab.model.hide(),
        |tab| tab.model.ran(None),
    ];
    for (n, other) in others.into_iter().enumerate() {
        let tab = Tab::new(&[]);
        let number = files(&tab, CHECKOUT, 13, &FOLDER);
        assert_eq!(tab.model.key(Key::Tab), Did::Keep);
        other(&tab);
        tab.answer(number, Source::Quiet, 13, 13, &BRANCHES);
        assert!(tab.sent().is_empty(), "{n}");
    }
}

#[test]
fn a_tab_doesnt_wait_forever() {
    let tab = Tab::new(&[]);
    let number = files(&tab, CHECKOUT, 13, &FOLDER);
    assert_eq!(tab.model.key(Key::Tab), Did::Keep);
    tab.model.lock().waited_long();
    tab.answer(number, Source::Quiet, 13, 13, &BRANCHES);
    assert!(tab.sent().is_empty(), "nothing is typed out of the blue");

    let tab = Tab::new(&[]);
    files(&tab, CHECKOUT, 13, &FOLDER);
    assert_eq!(tab.model.key(Key::Tab), Did::Keep);
    tab.model.lock().waited_long();
    assert_eq!(tab.model.key(Key::Tab), paste("Cargo.toml"));
}

#[test]
fn files_you_moved_in_stay_where_they_are() {
    let tab = Tab::new(&[]);
    let number = files(&tab, CHECKOUT, 13, &FOLDER);
    tab.model.key(Key::Down);
    tab.answer(number, Source::Quiet, 13, 13, &BRANCHES);
    assert_eq!(tab.rows(), ["Cargo.toml", "crates/", "main", "next"]);
    assert_eq!(
        tab.model.key(Key::Tab),
        paste("Cargo.toml"),
        "that one was chosen"
    );
}
