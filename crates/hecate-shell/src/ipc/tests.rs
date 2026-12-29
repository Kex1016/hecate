use std::collections::BTreeSet;

use super::*;

#[test]
fn thirty_seven_targets() {
    assert_eq!(TARGETS.len(), 37);
    let names: BTreeSet<&str> = TARGETS.iter().map(|t| t.name).collect();
    assert_eq!(names.len(), 37, "a target is listed twice");
    let mut sorted: Vec<&str> = TARGETS.iter().map(|t| t.name).collect();
    sorted.sort_unstable();
    assert_eq!(sorted, TARGETS.iter().map(|t| t.name).collect::<Vec<_>>());
}

#[test]
fn every_panel_name_is_a_switch_name() {
    for t in TARGETS {
        if let Some(p) = t.panel {
            assert!(crate::core::panels::known(p), "{}: unknown panel {p}", t.name);
        }
    }
}

#[test]
fn check_types_arguments() {
    let c = Call::new("claudeAsk", "region", &["/tmp/a.png", "2", " 5"])
        .check()
        .unwrap();
    assert_eq!(c.args, [Arg::Str("/tmp/a.png".into()), Arg::Int(2), Arg::Int(5)]);
    let c = Call::new("search", "query", &["v 12"]).check().unwrap();
    assert_eq!(c.str_arg(0), "v 12");
    let e = Call::new("claudeAsk", "region", &["/tmp/a.png", "two", "5"])
        .check()
        .unwrap_err();
    assert!(e.contains("width") && e.contains("int"), "{e}");
    let e = Call::new("bar", "toggle", &["x"]).check().unwrap_err();
    assert!(e.contains("takes 0"), "{e}");
    assert!(
        Call::new("bar", "fly", &[])
            .check()
            .unwrap_err()
            .contains("no function")
    );
    assert!(
        Call::new("nope", "x", &[])
            .check()
            .unwrap_err()
            .contains("no target")
    );
}

#[test]
fn signatures_print_like_qs_ipc_show() {
    let t = targets::target("claudeAsk").unwrap();
    assert_eq!(
        t.function("region").unwrap().to_string(),
        "function region(path: string, width: int, height: int): void"
    );
    let t = targets::target("gameMode").unwrap();
    assert_eq!(t.function("isOn").unwrap().to_string(), "function isOn(): bool");
}

#[test]
fn wire_shapes() {
    let r = Request::Call(Call::new("bar", "toggle", &[]));
    assert_eq!(
        serde_json::to_string(&r).unwrap(),
        r#"{"call":{"target":"bar","function":"toggle","args":[]}}"#
    );
    assert_eq!(serde_json::to_string(&Request::Targets).unwrap(), r#""targets""#);
    assert_eq!(
        serde_json::to_string(&Response::Ok(None)).unwrap(),
        r#"{"ok":null}"#
    );
    assert_eq!(
        serde_json::to_string(&Response::NotMine).unwrap(),
        r#""not_mine""#
    );
    let r: Request = serde_json::from_str(r#"{"call":{"target":"bar","function":"open"}}"#).unwrap();
    assert_eq!(r, Request::Call(Call::new("bar", "open", &[])));
}

/// The server and the blocking client over a real socket, with a stand-in app answering.
#[test]
fn server_and_client_talk() {
    use futures::StreamExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shell.sock");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .unwrap();
    let server_path = path.clone();
    rt.spawn(async move {
        let mut events = std::pin::pin!(server::serve(server_path));
        while let Some(event) = events.next().await {
            if let server::ServerEvent::Request(incoming) = event {
                let answer = match &incoming.request {
                    Request::Targets => Response::Targets(vec!["bar".into()]),
                    Request::Call(c) if c.target == "bar" => Response::Ok(Some(c.function.clone())),
                    Request::Call(c) if c.target == "drop" => {
                        drop(incoming);
                        continue;
                    }
                    Request::Call(_) => Response::NotMine,
                };
                incoming.responder.send(answer);
            }
        }
    });
    // Wait for the socket.
    for _ in 0..100 {
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // SAFETY: tests in this module don't read the variable concurrently.
    unsafe { std::env::set_var(SOCKET_ENV, &path) };
    let ask = |r: Request| client::request(&r).expect("listening").expect("answer");
    assert_eq!(ask(Request::Targets), Response::Targets(vec!["bar".into()]));
    assert_eq!(
        ask(Request::Call(Call::new("bar", "toggle", &[]))),
        Response::Ok(Some("toggle".into()))
    );
    assert_eq!(
        ask(Request::Call(Call::new("settings", "open", &[]))),
        Response::NotMine
    );
    // An app that drops the request unanswered answers not_mine.
    assert_eq!(ask(Request::Call(Call::new("drop", "x", &[]))), Response::NotMine);
    // A second shell can't take a live socket.
    let second = rt.block_on(async {
        let mut s = std::pin::pin!(server::serve(path.clone()));
        s.next().await
    });
    assert!(
        matches!(second, Some(server::ServerEvent::Failed(_))),
        "{second:?}"
    );
    unsafe { std::env::remove_var(SOCKET_ENV) };
    rt.shutdown_background();
}

/// The table and the panels agree: every target (but `shortcut` and `portal`, which the core
/// answers) is answered by some panel, and no panel answers a name the table lacks.
#[test]
fn every_target_has_a_panel_that_answers_it() {
    let panels = crate::panels::all();
    let answered: BTreeSet<&str> = panels.iter().flat_map(|p| p.targets().iter().copied()).collect();
    for t in TARGETS {
        if t.name != "shortcut" && t.name != "portal" {
            assert!(answered.contains(t.name), "no panel answers {}", t.name);
        }
    }
    for name in &answered {
        assert!(
            targets::target(name).is_some(),
            "a panel answers {name}, which the table lacks"
        );
    }
}

/// A held request (`portal ask`) learns that its caller hung up, and a caller that sends a
/// second line while the first waits still gets both answers in order.
#[test]
fn held_requests_see_their_caller_hang_up() {
    use futures::StreamExt;
    use std::io::{BufRead, Write};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shell.sock");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .unwrap();
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (told_tx, told_rx) = std::sync::mpsc::channel();
    let server_path = path.clone();
    rt.spawn(async move {
        let mut events = std::pin::pin!(server::serve(server_path));
        while let Some(event) = events.next().await {
            if let server::ServerEvent::HungUp = event {
                let _ = told_tx.send(());
            } else if let server::ServerEvent::Request(incoming) = event {
                match &incoming.request {
                    Request::Call(c) if c.target == "hold" => {
                        let _ = held_tx.send(incoming.responder);
                    }
                    Request::Call(c) => incoming.responder.send(Response::Ok(Some(c.function.clone()))),
                    Request::Targets => incoming.responder.send(Response::NotMine),
                }
            }
        }
    });
    for _ in 0..100 {
        if std::os::unix::net::UnixStream::connect(&path).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let line = |target: &str, function: &str| {
        let mut l = serde_json::to_string(&Request::Call(Call::new(target, function, &[]))).unwrap();
        l.push('\n');
        l
    };
    let wait_gone = |r: &server::Responder| {
        for _ in 0..100 {
            if r.is_gone() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    };

    // A second line while the first is held: answered after it, in order.
    let mut s = std::os::unix::net::UnixStream::connect(&path).unwrap();
    s.write_all(line("hold", "a").as_bytes()).unwrap();
    let held = held_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    s.write_all(line("bar", "b").as_bytes()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!held.is_gone());
    held.send(Response::Ok(Some("a".into())));
    let mut answers = std::io::BufReader::new(s.try_clone().unwrap()).lines();
    assert!(answers.next().unwrap().unwrap().contains("\"a\""));
    assert!(answers.next().unwrap().unwrap().contains("\"b\""));

    // Hung up while held: gone.
    let mut s = std::os::unix::net::UnixStream::connect(&path).unwrap();
    s.write_all(line("hold", "c").as_bytes()).unwrap();
    let held = held_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    assert!(!held.is_gone());
    drop(s);
    assert!(wait_gone(&held), "the hang-up was not seen");
    let told = told_rx.recv_timeout(std::time::Duration::from_secs(5));
    assert!(told.is_ok(), "the app was not told");
    rt.shutdown_background();
}

#[test]
fn an_optional_argument_may_be_left_out() {
    assert!(Call::new("settings", "open", &[]).check().is_ok());
    let c = Call::new("settings", "open", &["network"]).check().unwrap();
    assert_eq!(c.str_arg(0), "network");
    let e = Call::new("settings", "open", &["a", "b"]).check().unwrap_err();
    assert!(e.contains("0 to 1"), "{e}");
    let f = targets::target("settings").unwrap().function("open").unwrap();
    assert_eq!(f.to_string(), "function open(page?: string): void");
    // a plain function still wants every argument
    assert!(Call::new("settings", "page", &[]).check().is_err());
}
