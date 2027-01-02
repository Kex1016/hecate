use std::os::unix::fs::PermissionsExt;

use hecate_seance::suggest::wire::{HELLO, LINE, LIST, MOST_BODY, RAN};

use super::*;

const SPEAK_TO: &str = "SEANCE_TEST_SPEAK_TO";

/// What a program would send that wants to be taken for the shell.
fn speak(socket: &Path) -> io::Result<String> {
    let mut stream = UnixStream::connect(socket)?;
    let body = r#"{"line":"forged","pos":6,"cwd":"/"}"#;
    write!(
        stream,
        "POST {LINE} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    Ok(answer)
}

fn socket_of(tab: &Tab) -> PathBuf {
    let all = std::fs::read_dir(tab.home.path().join("hecate-seance")).unwrap();
    let all: Vec<_> = all.map(|f| f.unwrap().path()).collect();
    assert_eq!(all.len(), 1);
    all[0].join(SOCKET)
}

/// Not a test of its own: the program that the one below starts in the terminal.
#[test]
fn speaks_as_another_program() {
    if let Some(socket) = std::env::var_os(SPEAK_TO) {
        let answer = speak(Path::new(&socket)).unwrap_or_default();
        println!("answered {} bytes.", answer.len());
    }
}

#[test]
fn only_the_shell_itself_is_heard() {
    let me = std::env::current_exe().unwrap();
    let test = "--exact --nocapture shell::suggest::tests::socket::speaks_as_another_program";
    for shell in &shells() {
        let tab = Tab::ready(shell, Setup::default());
        let socket = socket_of(&tab);
        // this process, which started the shell
        assert_eq!(speak(&socket).unwrap_or_default(), "");
        tab.runs(&format!("$env.{SPEAK_TO} = '{}'", socket.display()));
        // a child of the shell, and then another program in the shell's own process
        for how in ["^", "exec "] {
            tab.runs("clear");
            tab.types(&format!("{how}{} {test}", me.display()));
            tab.term.send(ENTER);
            tab.shows("answered 0 bytes.");
        }
        assert!(!tab.ear.lines().contains(&"forged".to_owned()));
    }
}

#[test]
fn a_proxy_hears_nothing() {
    for shell in &shells() {
        let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        proxy.set_nonblocking(true).unwrap();
        let address = format!("http://{}", proxy.local_addr().unwrap());
        let setup = Setup {
            env: &[("http_proxy", &address), ("ALL_PROXY", &address)],
            look: Look::Quiet,
            ..Setup::default()
        };
        let tab = Tab::ready(shell, setup);
        tab.types("sort-");
        assert_eq!(texts(&tab.list("sort-")), ["sort-by"]);
        tab.clear();
        assert_eq!(proxy.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        // the session keeps it
        assert_eq!(tab.asks("$env.http_proxy").trim(), address);
    }
}

#[test]
fn a_tabs_folder_is_closed_to_others_and_goes_with_the_tab() {
    let runtime = tempfile::tempdir().unwrap();
    let all = runtime.path().join("hecate-seance");
    let one = Socket::open_in(runtime.path()).unwrap();
    let two = Socket::open_in(runtime.path()).unwrap();
    assert_ne!(one.folder.0, two.folder.0);
    for folder in [&all, &one.folder.0] {
        let mode = std::fs::metadata(folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    drop(one);
    let ear = Ear::new(Look::No);
    let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    drop(two.serve(child.id(), ear.clone()).unwrap());
    assert_eq!(std::fs::read_dir(&all).unwrap().count(), 0);
    // the thread is gone: nobody else has this any more
    until("the thread's end", || {
        (Arc::strong_count(&ear) == 1).then_some(())
    });
    let _ = child.kill();
    let _ = child.wait();

    // somebody else could put another script in there
    std::fs::set_permissions(&all, std::fs::Permissions::from_mode(0o770)).unwrap();
    assert!(Socket::open_in(runtime.path()).is_err());
    std::fs::remove_dir(&all).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::set_permissions(elsewhere.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), &all).unwrap();
    assert!(Socket::open_in(runtime.path()).is_err());
}

#[test]
fn a_folder_with_any_name_is_text_in_the_script() {
    let base = tempfile::tempdir().unwrap();
    let odd = base.path().join("a \"b\" \\ $(c) 'd'");
    std::fs::create_dir(&odd).unwrap();
    let script = Socket::open_in(&odd).unwrap().script().unwrap();
    assert!(
        script.contains(r#"/a \"b\" \\ $(c) 'd'/hecate-seance/"#),
        "{script}"
    );
    let broken = base.path().join("a\nb");
    std::fs::create_dir(&broken).unwrap();
    assert!(Socket::open_in(&broken).is_err());
}

/// What `request` makes of it. The sender hangs up after it, or stays.
fn sent(what: &[u8], hangs_up: bool) -> Result<Request, Refused> {
    let (mut here, mut there) = UnixStream::pair().unwrap();
    let what = what.to_vec();
    let sender = std::thread::spawn(move || {
        let _ = there.write_all(&what);
        (!hangs_up).then_some(there)
    });
    let got = request(&mut here);
    drop(here);
    drop(sender.join());
    got
}

#[test]
fn a_request_is_read_whole_or_not_at_all() {
    let post = |path: &str, length: &str, body: &str| {
        format!("POST {path} HTTP/1.1\r\nhost: x\r\ncontent-length: {length}\r\n\r\n{body}").into_bytes()
    };
    let got = sent(&post(RAN, "4", "null and more"), false).unwrap();
    assert_eq!((&*got.path, got.when, &*got.body), (RAN, None, &b"null"[..]));
    let got = sent(&post("/ran?12", "4", "null"), false).unwrap();
    assert_eq!((&*got.path, got.when), (RAN, Some(12)));
    let large = "x".repeat(MOST_BODY);
    let got = sent(&post(LIST, &MOST_BODY.to_string(), &large), true).unwrap();
    assert_eq!(got.body.len(), MOST_BODY);

    let long = (MOST_BODY + 1).to_string();
    for what in [
        post(RAN, &long, ""),
        post(RAN, "18446744073709551616", ""),
        post(RAN, "-1", ""),
        post("/ran?soon", "4", "null"),
        post(RAN, "1\r\ncontent-length: 2", "ab"),
        post("/etc/passwd", "1", "a"),
        b"GET /ran HTTP/1.1\r\ncontent-length: 0\r\n\r\n".to_vec(),
        b"POST /ran HTTP/1.1\r\n\r\n".to_vec(),
        [&b"POST /ran HTTP/1.1\r\na: "[..], &vec![b'a'; 2 * MOST_HEAD]].concat(),
    ] {
        let refused = sent(&what, false).err().unwrap();
        assert!(!matches!(refused, Refused::Broken(_)), "{refused}");
    }
    // one that says nothing, or stops in the middle, doesn't keep the others waiting
    let begin = Instant::now();
    for (what, hangs_up) in [
        (vec![], false),
        (post(HELLO, "9", "abc"), false),
        (post(HELLO, "9", "abc"), true),
    ] {
        assert!(matches!(sent(&what, hangs_up), Err(Refused::Broken(_))));
    }
    assert!(begin.elapsed() < 8 * PATIENCE);
}

#[test]
fn what_was_typed_is_not_in_a_message_about_it() {
    for body in [
        r#"{"line":{"hunter2":1}}"#,
        r#"{"line":"hunter2","pos":"hunter2"}"#,
        "hunter2",
    ] {
        let wrong = wire::read(LINE, body.as_bytes()).unwrap_err();
        let said = Refused::from(wrong).to_string();
        assert!(said.starts_with("wrong JSON"), "{said}");
        assert!(!said.contains("hunter"), "{said}");
    }
}

#[test]
fn a_line_that_is_late_is_not_taken_for_the_newest() {
    let ear = Ear::new(Look::Quiet);
    let mut order = Order::default();
    let mut says = |path: &str, body: &str| {
        let (here, mut there) = UnixStream::pair().unwrap();
        let length = body.len();
        write!(
            there,
            "POST {path} HTTP/1.1\r\ncontent-length: {length}\r\n\r\n{body}"
        )
        .unwrap();
        answer(here, &*ear, &mut order, &AtomicBool::new(false));
        let mut answer = String::new();
        there.read_to_string(&mut answer).unwrap();
        answer
    };
    let line = |line: &str| format!(r#"{{"line":"{line}","pos":0,"cwd":"/"}}"#);
    assert!(says("/line?20000000000", &line("new")).contains(r#""look":"quiet""#));
    assert!(says("/line?19999999999", &line("old")).contains(r#""look":"no""#));
    // told once more, as the answer didn't come in time
    says("/line?20000000000", &line("new"));
    says("/ran?20000000002", r#"{"line":"new"}"#);
    says("/line?20000000001", &line("old"));
    assert_eq!(ear.lines(), ["new", "new"]);
    // the clock was set back
    says("/line?10000000000", &line("then"));
    says("/line?10000000001", &line("later"));
    assert_eq!(ear.lines()[2..], ["then", "later"]);
    assert_eq!(ear.ran(), [Some("new".to_owned())]);
}
