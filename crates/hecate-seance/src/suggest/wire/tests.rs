use std::io;
use std::sync::{Arc, Mutex};

use super::*;
use crate::suggest::Typed;

/// What both versions of nushell really gave, as the script is to send it: a line with its `/list`.
const NEW: &str = include_str!("nushell-0.117.0.jsonl");
const OLD: &str = include_str!("nushell-0.115.1.jsonl");

fn list(body: &Value) -> List {
    match read(LIST, body.to_string().as_bytes()).unwrap() {
        Said::List(list) => list,
        other => panic!("{other:?}"),
    }
}

/// The list for `line`, cut to what fits it.
fn recorded(all: &str, line: &str) -> List {
    let entry = all
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|entry| entry["line"] == line)
        .unwrap();
    let told = Told::new(line, line.len(), "/").unwrap();
    let list = list(&entry["body"]);
    let fit = list.clone().fit(&told);
    assert_eq!(fit, list, "something of nushell's was left out");
    assert_eq!(list.rows.len(), entry["body"]["rows"].as_array().unwrap().len());
    fit
}

fn kinds(list: &List) -> Vec<Kind> {
    list.rows.iter().map(|r| r.kind).collect()
}

#[test]
fn rows_of_both_versions_are_read() {
    for all in [NEW, OLD] {
        let so = recorded(all, "so");
        assert_eq!(&*so.rows[0].text, "sort");
        assert_eq!(&*so.rows[0].about, "Sort the input in increasing order.");
        assert_eq!(so.rows[0].replaces, 0..2);
        let by = so.rows[1].signature.as_ref().unwrap();
        assert_eq!(&*by.parameters[0].name, "comparator");
        assert_eq!((&*by.types[1].0, &*by.types[1].1), ("record", "table"));
        for (line, kind) in [
            ("gg", Kind::Alias),
            ("$foo.", Kind::Field),
            ("cat /et", Kind::Folder),
            ("ec", Kind::Command),
        ] {
            assert_eq!(kinds(&recorded(all, line))[0], kind, "{line}");
        }
    }
    assert!(recorded(NEW, "so").rows[0].space);
    assert_eq!(kinds(&recorded(NEW, "greet --l")), [Kind::Flag]);
    assert_eq!(kinds(&recorded(NEW, "ls | where name ="))[0], Kind::Operator);
    assert_eq!(kinds(&recorded(NEW, "use std"))[0], Kind::Module);
}

#[test]
fn the_place_says_which_parameter_is_next() {
    for (line, kind, name) in [
        ("greet a ", PlaceKind::Positional(1), Some("rest")),
        (
            "greet a b --times ",
            PlaceKind::FlagValue("times".into()),
            Some("times"),
        ),
        ("greet --l", PlaceKind::Flag, None),
        ("use std", PlaceKind::Positional(0), Some("module")),
    ] {
        let list = recorded(NEW, line);
        let (place, signature) = (list.place.unwrap(), list.signature.unwrap());
        assert_eq!(place.kind, kind, "{line}");
        let at = signature.at(&place).map(|at| &*signature.parameters[at].name);
        assert_eq!(at, name, "{line}");
    }
    let cat = recorded(NEW, "cat /et").place.unwrap();
    assert_eq!((cat.kind, cat.word), (PlaceKind::External(0), 4..7));
    assert_eq!(cat.command, ["cat", "/et"]);
    // an alias is followed
    assert_eq!(recorded(NEW, "gg").place.unwrap().command, ["git"]);
    assert_eq!(recorded(OLD, "cat /et").place, None);
}

#[test]
fn a_bad_row_costs_only_itself() {
    let list = list(&serde_json::json!({
        "number": 3, "surprise": true, "more": null,
        "rows": [
            {"value": "a", "span": {"start": 0, "end": 1}, "kind": "something new"},
            {"value": "b"},
            {"value": "c", "span": {"start": -1, "end": 1}},
            "d",
            {"value": "e", "span": {"start": 0, "end": 1}, "signature": "none", "description": null},
        ],
        "place": {"kind": "command"},
        "signature": {"name": "x", "parameters": [{"parameter_type": "new"}, {"parameter_type": "rest", "parameter_name": null}]},
    }));
    let texts: Vec<&str> = list.rows.iter().map(|r| &*r.text).collect();
    assert_eq!((list.number, texts), (3, vec!["a", "e"]));
    assert_eq!(list.rows[0].kind, Kind::Value);
    assert_eq!((list.more, list.place), (false, None));
    assert_eq!(list.signature.unwrap().parameters, []);
}

#[test]
fn a_program_is_told_from_a_command() {
    let row = |r#type: &str| serde_json::json!({"value": "sops", "span": {"start": 0, "end": 2}, "kind": "command", "type": r#type});
    let body = serde_json::json!({"number": 1, "rows": [row("external"), row("custom")]});
    assert_eq!(kinds(&list(&body)), [Kind::Program, Kind::Command]);
}

#[test]
fn what_is_too_long_is_refused_or_cut() {
    let long = vec![b' '; MOST_BODY + 1];
    for path in [LINE, LIST, RAN] {
        assert!(matches!(read(path, &long), Err(Wrong::Long(MOST_BODY))), "{path}");
    }
    assert!(matches!(
        read(HELLO, &vec![b' '; MOST_HELLO + 1]),
        Err(Wrong::Long(MOST_HELLO))
    ));
    assert!(matches!(read("/", b"{}"), Err(Wrong::Path)));
    let row = serde_json::json!({"value": "a", "span": {"start": 0, "end": 0}});
    let rows = list(&serde_json::json!({"number": 1, "rows": vec![row; MOST_ROWS + 1]}));
    assert_eq!((rows.rows.len(), rows.more), (MOST_ROWS, true));
    let lines: Vec<String> = (0..=MOST_HISTORY).map(|n| n.to_string()).collect();
    let body = serde_json::json!({"nushell": "0.117.0", "history": lines}).to_string();
    match read(HELLO, body.as_bytes()).unwrap() {
        Said::Hello(hello) => {
            // the oldest goes
            assert_eq!(
                (hello.history.len(), &*hello.history[0].line),
                (MOST_HISTORY, "1")
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn what_is_known_of_an_earlier_line_is_read() {
    // the first two are what nushell 0.115.1 and 0.117.0 give with each kind of history
    let body = r#"{"nushell": "0.117.0", "history": [
        {"line": "^false", "when": 1798902470926000000, "cwd": "/t\u202emp", "took": 9000000, "status": 1},
        {"line": "cd /tmp", "when": null, "cwd": null, "took": null, "status": null},
        "ls",
        {"line": "x", "when": -1, "took": -1},
        {"when": 1},
        7
    ]}"#;
    let Ok(Said::Hello(hello)) = read(HELLO, body.as_bytes()) else {
        panic!()
    };
    let lines: Vec<&str> = hello.history.iter().map(|past| &*past.line).collect();
    assert_eq!(lines, ["^false", "cd /tmp", "ls", "x"]);
    let known = Ran {
        when: Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1_798_902_470_926)),
        folder: Some(Words::new("/tmp", 9)),
        took: Some(Duration::from_millis(9)),
        status: Some(1),
    };
    assert_eq!(hello.history[0].ran, known);
    for past in &hello.history[1..] {
        assert_eq!(past.ran, Ran::default(), "{}", past.line);
    }
}

#[test]
fn a_cursor_outside_the_line_or_inside_a_letter_is_refused() {
    let line = |pos: i64| {
        let body = serde_json::json!({"line": "é", "pos": pos, "cwd": "/tmp"}).to_string();
        read(LINE, body.as_bytes())
    };
    match line(2) {
        Ok(Said::Told(told)) => assert_eq!((told.before(), told.pos()), ("é", 2)),
        other => panic!("{other:?}"),
    }
    assert!(matches!(line(1), Err(Wrong::Cursor)));
    assert!(matches!(line(3), Err(Wrong::Cursor)));
    assert!(matches!(line(-1), Err(Wrong::Json(..))));
}

#[test]
fn a_line_that_is_not_kept_has_no_words() {
    for (body, line) in [(r#"{"line": "ls"}"#, Some("ls")), (r#"{"line": null}"#, None)] {
        let said = read(RAN, body.as_bytes()).unwrap();
        assert_eq!(said, Said::Ran(line.map(str::to_owned)));
    }
}

#[test]
fn a_reply_is_what_the_script_expects() {
    let reply = Reply {
        number: 4,
        rest: Some(Typed::new("t --all")),
        look: Look::Quiet,
    };
    assert_eq!(write(&reply), br#"{"number":4,"rest":"t --all","look":"quiet"}"#);
    assert_eq!(
        write(&Reply::default()),
        br#"{"number":0,"rest":null,"look":"no"}"#
    );
    let asked = Reply {
        look: Look::Asked,
        ..Reply::default()
    };
    assert_eq!(write(&asked), br#"{"number":0,"rest":null,"look":"asked"}"#);
}

/// What is logged meanwhile, at every level.
fn logged(what: impl FnOnce()) -> String {
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Log {
        fn write(&mut self, some: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(some);
            Ok(some.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let log = Log::default();
    let writer = log.clone();
    let all = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(all, what);
    let log = log.0.lock().unwrap().clone();
    String::from_utf8(log).unwrap()
}

#[test]
fn what_was_typed_is_in_no_log_and_in_no_message() {
    let secret = "hunter2";
    // parts that make no sense cost only themselves, and that is logged
    for (path, body) in [
        (
            LIST,
            serde_json::json!({"number": 1, "rows": [secret, {"value": {secret: 1}, "span": secret}]}),
        ),
        (
            LIST,
            serde_json::json!({"number": 1, "rows": [], "place": secret, "signature": secret}),
        ),
        (
            HELLO,
            serde_json::json!({"nushell": "0.117.0", "history": [{"line": "ls", "when": secret}, [secret]]}),
        ),
    ] {
        let log = logged(|| assert!(read(path, body.to_string().as_bytes()).is_ok()));
        assert!(log.contains("passed over"), "{body}: {log}");
        assert!(!log.contains(secret), "{log}");
    }
    for (path, body) in [
        (HELLO, r#"{"nushell": {"hunter2": 1}}"#),
        (LINE, r#"{"line": "hunter2", "pos": "hunter2", "cwd": "/"}"#),
        (LINE, r#"{"line": "hunter2", "pos": 99, "cwd": "/"}"#),
        (LIST, r#"{"number": "hunter2"}"#),
        (RAN, r#"{"line": ["hunter2"]}"#),
        (RAN, r#"{"line": "hunter2"#),
    ] {
        let mut said = String::new();
        let log = logged(|| {
            let wrong = read(path, body.as_bytes()).unwrap_err();
            said = format!("{wrong} {wrong:?}");
        });
        assert!(!format!("{said} {log}").contains(secret), "{said} {log}");
    }
}
