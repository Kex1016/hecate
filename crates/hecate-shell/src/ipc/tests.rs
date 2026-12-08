use std::collections::BTreeSet;
use std::path::PathBuf;

use super::*;

#[test]
fn twenty_seven_targets() {
    assert_eq!(TARGETS.len(), 27);
    let names: BTreeSet<&str> = TARGETS.iter().map(|t| t.name).collect();
    assert_eq!(names.len(), 27, "a target is listed twice");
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

/// Every `IpcHandler` in the QML shell, with its functions and argument types.
fn qml_handlers() -> Option<BTreeSet<String>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../shell/end4-pC");
    if !root.exists() {
        return None;
    }
    let mut out = BTreeSet::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "qml") {
                let src = std::fs::read_to_string(&path).ok()?;
                out.extend(handlers_in(&src));
            }
        }
    }
    Some(out)
}

/// `target.function(type,type):ret` for each function of each IpcHandler in `src`.
fn handlers_in(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(i) = rest.find("IpcHandler {") {
        let body_start = i + "IpcHandler {".len();
        let mut depth = 1;
        let mut end = body_start;
        for (j, c) in rest[body_start..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                end = body_start + j;
                break;
            }
        }
        let body = &rest[body_start..end];
        let target = body
            .split("target:")
            .nth(1)
            .and_then(|s| s.split('"').nth(1))
            .unwrap_or("?");
        for f in body.split("function ").skip(1) {
            let name = f.split('(').next().unwrap().trim();
            let args = f.split('(').nth(1).unwrap().split(')').next().unwrap();
            let types: Vec<&str> = args
                .split(',')
                .filter(|a| !a.trim().is_empty())
                .map(|a| a.split(':').nth(1).unwrap_or("?").trim())
                .collect();
            let after = f.split(')').nth(1).unwrap_or("");
            let ret = after
                .trim_start()
                .strip_prefix(':')
                .map(|r| r.split('{').next().unwrap().trim())
                .filter(|r| *r != "void")
                .unwrap_or("void");
            out.push(format!("{target}.{name}({}):{ret}", types.join(",")));
        }
        rest = &rest[end..];
    }
    out
}

#[test]
fn targets_match_the_qml_shell() {
    let Some(qml) = qml_handlers() else {
        eprintln!("the QML shell is not in the build sources; skipped");
        return;
    };
    let ours: BTreeSet<String> = TARGETS
        .iter()
        .flat_map(|t| {
            t.functions.iter().map(move |f| {
                let types: Vec<&str> = f.args.iter().map(|(_, ty)| ty.name()).collect();
                format!(
                    "{}.{}({}):{}",
                    t.name,
                    f.name,
                    types.join(","),
                    f.returns.map_or("void", Ty::name)
                )
            })
        })
        .collect();
    let missing: Vec<_> = qml.difference(&ours).collect();
    let extra: Vec<_> = ours.difference(&qml).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "missing {missing:#?}\nextra {extra:#?}"
    );
}

#[test]
fn check_types_arguments() {
    let c = Call::new("wallpapers", "moveWallpaper", &["2", " 5"])
        .check()
        .unwrap();
    assert_eq!(c.args, [Arg::Int(2), Arg::Int(5)]);
    let c = Call::new("search", "query", &["v 12"]).check().unwrap();
    assert_eq!(c.str_arg(0), "v 12");
    let e = Call::new("wallpapers", "moveWallpaper", &["two", "5"])
        .check()
        .unwrap_err();
    assert!(e.contains("fromIndex") && e.contains("int"), "{e}");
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
