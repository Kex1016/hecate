//! carapace, which may start nothing.

use std::net::TcpListener;

use super::*;

const ROWS: &str = r#"echo '{"values":[{"value":"one"},{"value":"two"}],"messages":[],"nospace":""}'"#;

#[test]
fn subcommands_and_flags_come_from_carapace() {
    let desk = Desk::real();
    let list = desk.look("git checko");
    let row = &list.rows[0];
    assert_eq!(
        (&*row.text, row.kind, row.space),
        ("checkout", Kind::Program, true)
    );
    assert_eq!(facts(row), [("from", "carapace")]);
    assert!(row.about.starts_with("Switch branches"), "{row:?}");
    let list = desk.look("git checkout --det");
    assert_eq!((&*list.rows[0].text, list.rows[0].kind), ("--detach", Kind::Flag));
    let nothing = [("from", "carapace, which starts nothing here")];
    assert_eq!(facts(&list.rows[0]), nothing);
    assert!(
        desk.texts("git log --decorate=sh")
            .contains(&"--decorate=short".into())
    );
    assert!(desk.texts("sudo git che").contains(&"checkout".into()));
    assert!(
        desk.texts("git -C $nobody_knows che")
            .contains(&"checkout".into())
    );
    assert!(desk.texts("surely-no-such-program ").is_empty());
}

#[test]
fn a_program_that_would_have_to_run_is_named() {
    let desk = Desk::real();
    fs::write(desk.folder.join("Makefile"), "all:\n").unwrap();
    for (line, program) in [
        ("make ", "make"),
        ("make al", "make"),
        ("docker stop ", "docker"),
        ("git add ", "git"),
    ] {
        let list = desk.look(line);
        assert_eq!(
            (list.rows.len(), list.only.as_deref()),
            (0, Some(program)),
            "{line:?}"
        );
    }
    assert_eq!(desk.look("make --").only, None);
}

#[test]
fn files_are_left_to_the_shell() {
    let desk = Desk::real();
    fs::write(desk.folder.join("file"), "").unwrap();
    for line in ["cat ", "nix build ", "cat /", "sudo b"] {
        assert!(desk.texts(line).is_empty(), "{line:?}");
    }
}

/// What carapace is asked is found in the process list by everybody, and a password is a word like others.
#[test]
fn the_word_being_typed_stays_here() {
    let desk = Desk::with(&format!("#!/bin/sh\necho \"$@\" >> $TOP/log\n{ROWS}"));
    desk.look("tool login secret");
    desk.look("tool login --password=secret");
    desk.look("tool login -psecret");
    let log = fs::read_to_string(desk.at("log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "tool export tool login ",
            "tool export tool login --password=",
            "tool export tool login -"
        ]
    );
}

#[test]
fn the_next_letter_of_a_word_starts_nothing() {
    let desk = Desk::with(&format!("#!/bin/sh\necho x >> $TOP/log\n{ROWS}"));
    assert_eq!(desk.texts("tool "), ["one", "two"]);
    assert_eq!(desk.texts("tool t"), ["two"]);
    assert_eq!(desk.texts("tool tw"), ["two"]);
    assert_eq!(fs::read_to_string(desk.at("log")).unwrap().lines().count(), 1);
    desk.look("tool two ");
    assert_eq!(fs::read_to_string(desk.at("log")).unwrap().lines().count(), 2);
}

#[test]
fn quotes_come_off_before_carapace_sees_a_word() {
    let desk = Desk::with(&format!("#!/bin/sh\nprintf '<%s>' \"$@\" > $TOP/log\n{ROWS}"));
    let told = Told::new("x", 1, &desk.folder).unwrap();
    let words = ["tool", "'a b'", "\"c\\\"d\"", "--e='f g'", "$h", "(i)", "`j`", ""];
    let place = Place {
        kind: PlaceKind::External(7),
        command: words.map(String::from).to_vec(),
        word: 1..1,
        shape: None,
    };
    look(7, &told, &place, &desk.env(), &desk.stop);
    let log = fs::read_to_string(desk.at("log")).unwrap();
    assert_eq!(log, "<tool><export><tool><a b><c\"d><--e=f g><_><_><j><>");
}

/// `carapace --run x` runs a file, and `./tool` is the folder's own.
#[test]
fn only_a_plain_name_is_handed_to_carapace() {
    let desk = Desk::with(&format!("#!/bin/sh\necho \"$1\" >> $TOP/log\n{ROWS}"));
    for name in [
        "--run",
        "-x",
        "_carapace",
        "./tool",
        "../tool",
        "a/b",
        "$tool",
        "(tool)",
        "",
        ".tool",
        "a\nb",
        "^tool",
    ] {
        desk.look(&format!("{name} x "));
    }
    assert!(
        !desk.at("log").exists(),
        "{}",
        fs::read_to_string(desk.at("log")).unwrap()
    );
    desk.look("/opt/some/tool x ");
    assert_eq!(fs::read_to_string(desk.at("log")).unwrap(), "tool\n");
}

/// A part of `PATH` such as `.` or `node_modules/.bin` means another folder wherever one goes.
#[test]
fn the_folders_own_carapace_is_never_started() {
    let mut desk = Desk::new();
    let ran = desk.at("ran").display().to_string();
    program(
        &desk.folder.join("carapace"),
        &format!("#!/bin/sh\n{ROWS}\n: > {ran}\n"),
    );
    let up = std::env::current_dir()
        .unwrap()
        .components()
        .skip(1)
        .map(|_| "..")
        .collect::<PathBuf>();
    desk.path = vec![up.join(desk.folder.strip_prefix("/").unwrap())];
    assert!(desk.path[0].join("carapace").is_file());
    assert!(desk.texts("tool ").is_empty());
    assert!(!desk.at("ran").exists());
    desk.path = vec![desk.folder.clone()];
    assert_eq!(desk.texts("tool "), ["one", "two"], "it works by its whole path");
}

#[test]
fn carapace_gets_no_path_and_isnt_in_the_folder() {
    let desk = Desk::with(&format!(
        "#!/bin/sh\necho \"[$PATH] $PWD [$SECRET]\" > $TOP/log\n{ROWS}"
    ));
    let told = Told::new("tool ", 5, &desk.folder).unwrap();
    let place = Place {
        kind: PlaceKind::External(0),
        command: vec!["tool".into(), String::new()],
        word: 5..5,
        shape: None,
    };
    let mut env = desk.env();
    env.push(("SECRET".into(), "x".into()));
    look(7, &told, &place, &env, &desk.stop);
    assert_eq!(fs::read_to_string(desk.at("log")).unwrap(), "[/dev/null] / []\n");
}

/// Without that a program is still started by its whole name, so the kernel refuses that.
#[test]
fn carapace_cant_start_a_program_by_its_whole_name() {
    let touch = tool("touch").display().to_string();
    let desk = Desk::with(&format!("#!/bin/sh\n{ROWS}\n{touch} $TOP/ran\n"));
    // the trap works where nothing holds it
    assert!(
        Command::new(desk.at("bin/carapace"))
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::remove_file(desk.at("ran")).unwrap();
    desk.look("tool ");
    assert!(!desk.at("ran").exists());
}

/// The filter refuses new connections, not one that is open already.
#[test]
fn carapace_gets_no_open_file_of_ours() {
    let desk = Desk::with("");
    let ours = fs::File::create(desk.at("ours")).unwrap();
    // one without the mark that closes it, as a library could open it
    let open = rustix::io::fcntl_dupfd_cloexec(&ours, 200).unwrap();
    rustix::io::fcntl_setfd(&open, rustix::io::FdFlags::empty()).unwrap();
    let n = std::os::fd::AsRawFd::as_raw_fd(&open);
    let text = format!(
        "#!/bin/sh\n[ -e /proc/$$/fd/{n} ] && echo open > $TOP/log || echo closed > $TOP/log\n{ROWS}\n"
    );
    program(
        &desk.at("bin/carapace"),
        &text.replace("$TOP", &desk.top.path().display().to_string()),
    );
    assert!(
        Command::new(desk.at("bin/carapace"))
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(
        fs::read_to_string(desk.at("log")).unwrap(),
        "open\n",
        "it would be handed along"
    );
    desk.look("tool ");
    assert_eq!(fs::read_to_string(desk.at("log")).unwrap(), "closed\n");
}

/// A wrapper that hands over to the real one is no new process.
#[test]
fn carapace_may_be_a_script_in_front_of_the_real_one() {
    let desk =
        Desk::with("#!/bin/sh\nif command -v git >/dev/null; then exit 1; fi\nexec $TOP/bin/real \"$@\"\n");
    program(&desk.at("bin/real"), &format!("#!/bin/sh\n{ROWS}\n"));
    assert_eq!(desk.texts("tool "), ["one", "two"]);
}

#[test]
fn carapace_reaches_no_network() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let bash = tool("bash").display().to_string();
    let desk = Desk::with(&format!("#!{bash}\nexec 3<>/dev/tcp/127.0.0.1/{port}\n{ROWS}\n"));
    assert!(
        Command::new(desk.at("bin/carapace"))
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(listener.accept().is_ok());
    desk.look("tool ");
    assert!(listener.accept().is_err());
}

#[test]
fn what_carapace_says_is_checked() {
    let long = "l".repeat(300);
    let desk = Desk::with(&format!(
        r#"#!/bin/sh
printf '%s' '{{"values":[{{"value":"ERR","display":"ERR"}},{{"value":"_"}},{{"value":"a\u202eb"}},{{"value":"c\nd"}},{{"value":"{long}"}},
{{"value":"x y","description":"two\nlines"}},{{"value":"(rm)"}},{{"value":"dir/","tag":"directories"}},{{"value":"f","tag":"files"}},
{{"nothing":1}},{{"value":"key="}}],"messages":["exec: \"m\u202eake\": executable file not found in $PATH"],"nospace":"="}}'"#
    ));
    let list = desk.look("tool ");
    let rows: Vec<_> = list
        .rows
        .iter()
        .map(|row| (&*row.text, &*row.about, row.space))
        .collect();
    assert_eq!(
        rows,
        [
            ("'x y'", "two lines", true),
            ("'(rm)'", "", true),
            ("key=", "", false)
        ]
    );
    for row in &list.rows {
        assert_eq!((row.kind, facts(row)), (Kind::Value, vec![("from", "carapace")]));
    }
    assert_eq!(list.only, None, "not a name");
    for nonsense in ["", "[]", "{", "{\"values\":3}", "null"] {
        let desk = Desk::with(&format!("#!/bin/sh\necho '{nonsense}'"));
        assert!(desk.texts("tool ").is_empty());
    }
}
