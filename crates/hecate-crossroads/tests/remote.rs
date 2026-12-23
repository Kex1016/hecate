//! RemoteDesktop, InputCapture and Clipboard as the portal frontend calls them, on a private
//! D-Bus daemon, with a fake shell and a fake hecate socket (its own test binary: it owns the
//! process environment). Returns early, saying so, without a `dbus-daemon`.

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use hecate_crossroads::{BUS_NAME, PORTAL_PATH, connect, serve};
use hecate_ipc::{Event, Remote, RemoteEvent, RemoteInput, RemoteKind, Request};
use serde_json::{Value as Json, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc};
use zbus::message::Type;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream};

const BUS_CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

struct Daemon {
    address: String,
    child: Child,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn daemon(dir: &Path) -> Option<Daemon> {
    let program = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .chain([
            PathBuf::from("/usr/bin"),
            PathBuf::from("/run/current-system/sw/bin"),
        ])
        .map(|d| d.join("dbus-daemon"))
        .find(|p| p.is_file())?;
    let config = dir.join("bus.conf");
    std::fs::write(&config, BUS_CONFIG.replace("@DIR@", &dir.to_string_lossy())).ok()?;
    let mut child = Command::new(program)
        .arg(format!("--config-file={}", config.display()))
        .args(["--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while out.read(&mut byte).ok()? == 1 && byte[0] != b'\n' {
        buf.push(byte[0]);
    }
    Some(Daemon {
        address: String::from_utf8(buf).ok()?,
        child,
    })
}

// ---- a fake shell: answers `portal ask` from a script ----

type Script = Arc<Mutex<Box<dyn FnMut(&Json) -> Json + Send>>>;

fn fake_shell(path: &Path, script: Script, asked: Arc<Mutex<Vec<Json>>>) {
    let _ = std::fs::remove_file(path);
    let listener = tokio::net::UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (script, asked) = (script.clone(), asked.clone());
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                let Ok(Some(line)) = lines.next_line().await else {
                    return;
                };
                let req: Json = serde_json::from_str(&line).unwrap();
                let call = &req["call"];
                let answer = match (call["target"].as_str(), call["function"].as_str()) {
                    (Some("portal"), Some("ask")) => {
                        let q: Json = serde_json::from_str(call["args"][0].as_str().unwrap()).unwrap();
                        asked.lock().unwrap().push(q.clone());
                        let a = (script.lock().unwrap())(&q);
                        json!({"ok": a.to_string()})
                    }
                    (Some("portal"), _) => json!({"ok": null}),
                    _ => json!({"not_mine": null}),
                };
                let mut text = answer.to_string();
                text.push('\n');
                let _ = write.write_all(text.as_bytes()).await;
            });
        }
    });
}

// ---- a fake hecate ----

#[derive(Default)]
struct Hecate {
    /// Every remote request, in order, with the session it came on (0: none).
    got: Vec<(u64, Remote)>,
    /// Sessions whose connection closed.
    closed: Vec<u64>,
    /// Per open session: where to send its events.
    sessions: HashMap<u64, mpsc::UnboundedSender<RemoteEvent>>,
    next: u64,
}

const OUTPUT: &str = r#"{"DP-1": {"name": "DP-1", "make": "Fake", "model": "One", "serial": null,
  "physical_size": null, "modes": [{"width": 1920, "height": 1080, "refresh_rate": 60000,
  "is_preferred": true}], "current_mode": 0, "vrr_supported": false, "vrr_enabled": false,
  "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"},
  "is_focused": true, "usable_area": null}}"#;

fn fake_hecate(path: &Path, hecate: Arc<Mutex<Hecate>>, lock: broadcast::Sender<bool>) {
    let _ = std::fs::remove_file(path);
    let listener = tokio::net::UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let hecate = hecate.clone();
            let mut lock_rx = lock.subscribe();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                let mut session = 0u64;
                let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<RemoteEvent>();
                loop {
                    let line = tokio::select! {
                        l = lines.next_line() => match l {
                            Ok(Some(l)) => l,
                            _ => break,
                        },
                        e = ev_rx.recv() => {
                            let Some(event) = e else { continue };
                            let mut t = serde_json::to_string(&Event::Remote { session, event }).unwrap();
                            t.push('\n');
                            let _ = write.write_all(t.as_bytes()).await;
                            continue;
                        }
                    };
                    let reply: Option<String> = match serde_json::from_str::<Request>(&line).unwrap() {
                        Request::Outputs => Some(format!(r#"{{"ok": {}}}"#, OUTPUT.replace('\n', " "))),
                        Request::Windows => Some(r#"{"ok": []}"#.into()),
                        Request::EventStream => {
                            let _ = write.write_all(b"{\"ok\": {}}\n").await;
                            let first = serde_json::to_string(&Event::LockChanged { locked: false }).unwrap();
                            let _ = write.write_all(format!("{first}\n").as_bytes()).await;
                            while let Ok(locked) = lock_rx.recv().await {
                                let t = serde_json::to_string(&Event::LockChanged { locked }).unwrap();
                                if write.write_all(format!("{t}\n").as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            return;
                        }
                        Request::Remote(Remote::Eis { session: s }) => {
                            hecate
                                .lock()
                                .unwrap()
                                .got
                                .push((session, Remote::Eis { session: s }));
                            let _ = write.write_all(b"{\"ok\": {}}\nEI-HELLO").await;
                            // the connection is EI now: hold it for the app
                            let _ = lines.next_line().await;
                            return;
                        }
                        Request::Remote(r) => {
                            let mut h = hecate.lock().unwrap();
                            h.got.push((session, r.clone()));
                            match r {
                                Remote::Open { .. } => {
                                    h.next += 1;
                                    session = h.next;
                                    h.sessions.insert(session, ev_tx.clone());
                                    Some(json!({"ok": {"session": session}}).to_string())
                                }
                                Remote::Input(_) => None,
                                Remote::Barriers { barriers } => {
                                    let failed: Vec<u32> =
                                        barriers.iter().map(|b| b.id).filter(|id| *id >= 100).collect();
                                    Some(json!({"ok": {"failed": failed}}).to_string())
                                }
                                _ => Some(r#"{"ok": {}}"#.into()),
                            }
                        }
                        _ => Some(r#"{"error": "fake hecate: not served"}"#.into()),
                    };
                    if let Some(mut r) = reply {
                        r.push('\n');
                        if write.write_all(r.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                }
                if session != 0 {
                    let mut h = hecate.lock().unwrap();
                    h.closed.push(session);
                    h.sessions.remove(&session);
                }
            });
        }
    });
}

// ---- D-Bus helpers ----

const IMPL: &str = "org.freedesktop.impl.portal.";

async fn signals(conn: &Connection, iface: &'static str, member: &'static str) -> MessageStream {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(iface)
        .unwrap()
        .member(member)
        .unwrap()
        .build();
    MessageStream::for_match_rule(rule, conn, Some(64)).await.unwrap()
}

async fn next(stream: &mut MessageStream) -> zbus::Message {
    tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("a signal within 5 s")
        .unwrap()
        .unwrap()
}

type Results = (u32, HashMap<String, OwnedValue>);

async fn call<B>(conn: &Connection, iface: &str, method: &str, body: &B) -> zbus::Result<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let iface = format!("{IMPL}{iface}");
    conn.call_method(Some(BUS_NAME), PORTAL_PATH, Some(iface.as_str()), method, body)
        .await
}

async fn results<B>(conn: &Connection, iface: &str, method: &str, body: &B) -> Results
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    call(conn, iface, method, body)
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap()
}

async fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

fn path(kind: &str, n: u32) -> ObjectPath<'static> {
    ObjectPath::try_from(format!("/org/freedesktop/portal/desktop/{kind}/1_42/t{n}")).unwrap()
}

fn opts(pairs: &[(&str, Value<'_>)]) -> HashMap<String, OwnedValue> {
    pairs
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                OwnedValue::try_from(v.try_clone().unwrap()).unwrap(),
            )
        })
        .collect()
}

fn u(r: &HashMap<String, OwnedValue>, k: &str) -> u32 {
    u32::try_from(r[k].clone()).unwrap()
}

async fn list(conn: &Connection) -> Json {
    let text: String = conn
        .call_method(
            Some(BUS_NAME),
            "/moe/haiiro/hecate/Crossroads",
            Some("moe.haiiro.hecate.ScreenCasts1"),
            "List",
            &(),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_desktop_and_input_capture_walk() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_env("CROSSROADS_TEST_LOG"))
        .with_test_writer()
        .try_init();
    let dir = tempfile::tempdir().unwrap();
    let Some(bus) = daemon(dir.path()) else {
        eprintln!("no dbus-daemon: skipping the D-Bus walk");
        return;
    };
    let home = dir.path().join("home");
    for d in ["config", "data", "state", "run"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    let shell_socket = home.join("run/hecate-shell.sock");
    let hecate_socket = home.join("run/hecate.test.sock");
    // SAFETY: the only test in this binary, before any of Crossroads' tasks exist.
    unsafe {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &bus.address);
        std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &bus.address);
        std::env::set_var("XDG_CONFIG_HOME", home.join("config"));
        std::env::set_var("XDG_CONFIG_DIRS", home.join("none"));
        std::env::set_var("XDG_DATA_HOME", home.join("data"));
        std::env::set_var("XDG_DATA_DIRS", home.join("none"));
        std::env::set_var("XDG_STATE_HOME", home.join("state"));
        std::env::set_var("XDG_RUNTIME_DIR", home.join("run"));
        std::env::set_var("HECATE_SHELL_SOCKET", &shell_socket);
        std::env::set_var("HECATE_SOCKET", &hecate_socket);
        std::env::remove_var("HECATE_SHELL_CONFIG");
        std::env::remove_var("WAYLAND_DISPLAY");
    }
    let hecate = Arc::new(Mutex::new(Hecate::default()));
    let (lock, _) = broadcast::channel(8);
    fake_hecate(&hecate_socket, hecate.clone(), lock.clone());
    let asked = Arc::new(Mutex::new(Vec::<Json>::new()));
    let script: Script = Arc::new(Mutex::new(Box::new(|q: &Json| match q["kind"].as_str() {
        Some("remote_desktop") => json!({"response": 0, "keyboard": true, "pointer": true,
            "touch": true, "clipboard": true, "output": null, "remember": true}),
        Some("input_capture") => json!({"response": 0}),
        _ => json!({"response": 1}),
    })));
    fake_shell(&shell_socket, script.clone(), asked.clone());

    let server = connect(zbus::connection::Builder::address(bus.address.as_str()).unwrap())
        .await
        .unwrap();
    let services = serve(&server).await.unwrap();
    let frontend = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .build()
        .await
        .unwrap();
    eventually("Crossroads to follow the lock", || lock.receiver_count() > 0).await;

    // ---- RemoteDesktop: asked, started, driven, taken back ----
    let rd = "RemoteDesktop";
    let app = "org.example.rd";
    let s1 = path("session", 1);
    let (r, _) = results(
        &frontend,
        rd,
        "CreateSession",
        &(path("request", 1), &s1, app, opts(&[])),
    )
    .await;
    assert_eq!(r, 0);
    call(&frontend, "Clipboard", "RequestClipboard", &(&s1, opts(&[])))
        .await
        .unwrap();
    let (r, _) = results(
        &frontend,
        rd,
        "SelectDevices",
        &(
            path("request", 2),
            &s1,
            app,
            opts(&[("types", Value::U32(3)), ("persist_mode", Value::U32(2))]),
        ),
    )
    .await;
    assert_eq!(r, 0);
    let (r, started) = results(
        &frontend,
        rd,
        "Start",
        &(path("request", 3), &s1, app, "", opts(&[])),
    )
    .await;
    assert_eq!(r, 0, "{started:?}");
    let q = asked.lock().unwrap().last().cloned().unwrap();
    assert_eq!(q["kind"], "remote_desktop");
    assert_eq!(
        (q["keyboard"].clone(), q["pointer"].clone(), q["touch"].clone()),
        (json!(true), json!(true), json!(false))
    );
    assert_eq!(q["clipboard"], true, "it asked for the clipboard");
    assert_eq!(q["screen"], false, "it didn't ask to see a screen");
    assert_eq!(
        u(&started, "devices"),
        3,
        "touch wasn't asked for, so not granted"
    );
    assert!(bool::try_from(started["clipboard_enabled"].clone()).unwrap());
    assert_eq!(u(&started, "persist_mode"), 2);
    let restore = started["restore_data"].try_clone().unwrap();
    {
        let h = hecate.lock().unwrap();
        assert_eq!(
            h.got[0].1,
            Remote::Open {
                app: app.into(),
                kind: RemoteKind::Desktop {
                    keyboard: true,
                    pointer: true,
                    touch: false
                }
            }
        );
    }
    // the bar's gold dot
    let l = list(&frontend).await;
    let row = l
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["session"] == s1.as_str())
        .cloned()
        .unwrap();
    assert_eq!(row["control"]["kind"], "desktop", "{row}");
    assert_eq!(row["control"]["clipboard"], true);

    // Notify*: only what was granted reaches hecate
    call(
        &frontend,
        rd,
        "NotifyPointerMotion",
        &(&s1, opts(&[]), 3.0f64, 4.0f64),
    )
    .await
    .unwrap();
    call(&frontend, rd, "NotifyTouchUp", &(&s1, opts(&[]), 0u32))
        .await
        .unwrap();
    call(
        &frontend,
        rd,
        "NotifyKeyboardKeycode",
        &(&s1, opts(&[]), 30i32, 1u32),
    )
    .await
    .unwrap();
    eventually("the key", || {
        hecate.lock().unwrap().got.iter().any(|(_, r)| {
            *r == Remote::Input(RemoteInput::Key {
                key: 30,
                pressed: true,
            })
        })
    })
    .await;
    {
        let h = hecate.lock().unwrap();
        let inputs: Vec<&Remote> = h
            .got
            .iter()
            .map(|(_, r)| r)
            .filter(|r| matches!(r, Remote::Input(_)))
            .collect();
        assert_eq!(
            inputs,
            [
                &Remote::Input(RemoteInput::PointerMotion { dx: 3.0, dy: 4.0 }),
                &Remote::Input(RemoteInput::Key {
                    key: 30,
                    pressed: true
                })
            ],
            "no touch"
        );
    }

    // ConnectToEIS: a connection hecate made EI, past its reply
    let reply = call(&frontend, rd, "ConnectToEIS", &(&s1, app, opts(&[])))
        .await
        .unwrap();
    let fd: zbus::zvariant::OwnedFd = reply.body().deserialize().unwrap();
    let mut file = std::fs::File::from(OwnedFd::from(fd));
    let mut hello = [0u8; 8];
    file.read_exact(&mut hello).unwrap();
    assert_eq!(&hello, b"EI-HELLO");
    assert!(
        hecate
            .lock()
            .unwrap()
            .got
            .iter()
            .any(|(_, r)| *r == Remote::Eis { session: 1 }),
        "for hecate's session 1"
    );
    // ... and only for who made the session: anyone can guess its path and name the app
    {
        let stranger = zbus::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        assert!(
            call(&stranger, rd, "ConnectToEIS", &(&s1, app, opts(&[])))
                .await
                .is_err()
        );
        let sent = hecate.lock().unwrap().got.len();
        call(
            &stranger,
            rd,
            "NotifyKeyboardKeycode",
            &(&s1, opts(&[]), 31i32, 1u32),
        )
        .await
        .unwrap();
        let err = call(&stranger, "Clipboard", "SetSelection", &(&s1, opts(&[])))
            .await
            .unwrap_err();
        assert!(!err.to_string().contains("Unknown"), "{err}");
        // The frontend's next key is the only one hecate hears of.
        call(
            &frontend,
            rd,
            "NotifyKeyboardKeycode",
            &(&s1, opts(&[]), 30i32, 0u32),
        )
        .await
        .unwrap();
        eventually("the key up", || hecate.lock().unwrap().got.len() > sent).await;
        assert!(
            !hecate
                .lock()
                .unwrap()
                .got
                .iter()
                .any(|(_, r)| matches!(r, Remote::Input(RemoteInput::Key { key: 31, .. }))),
            "a stranger's key"
        );
    }
    // ... and only for the app the session is
    assert!(
        call(
            &frontend,
            rd,
            "ConnectToEIS",
            &(&s1, "org.example.other", opts(&[]))
        )
        .await
        .is_err()
    );

    // hecate takes it back (the release chord): the frontend hears Closed
    let mut closed = signals(&frontend, "org.freedesktop.impl.portal.Session", "Closed").await;
    let tx = hecate.lock().unwrap().sessions[&1].clone();
    tx.send(RemoteEvent::Closed {
        reason: "taken back".into(),
    })
    .unwrap();
    let m = next(&mut closed).await;
    assert_eq!(m.header().path().unwrap().as_str(), s1.as_str());
    eventually("hecate's session to end", || {
        hecate.lock().unwrap().closed.contains(&1)
    })
    .await;
    let l = list(&frontend).await;
    assert!(
        !l.as_array().unwrap().iter().any(|c| c["session"] == s1.as_str()),
        "{l}"
    );

    // A remembered grant starts again without asking
    let before = asked.lock().unwrap().len();
    let s2 = path("session", 2);
    results(
        &frontend,
        rd,
        "CreateSession",
        &(path("request", 4), &s2, app, opts(&[])),
    )
    .await;
    results(
        &frontend,
        rd,
        "SelectDevices",
        &(
            path("request", 5),
            &s2,
            app,
            opts(&[
                ("types", Value::U32(3)),
                ("persist_mode", Value::U32(2)),
                ("restore_data", restore.try_clone().unwrap().into()),
            ]),
        ),
    )
    .await;
    let (r, again) = results(
        &frontend,
        rd,
        "Start",
        &(path("request", 6), &s2, app, "", opts(&[])),
    )
    .await;
    assert_eq!(r, 0);
    assert_eq!(asked.lock().unwrap().len(), before, "not asked again");
    assert_eq!(u(&again, "devices"), 3);
    assert!(
        !bool::try_from(again["clipboard_enabled"].clone()).unwrap(),
        "no RequestClipboard this time"
    );
    // ... but another app's token is nobody's
    let s3 = path("session", 3);
    results(
        &frontend,
        rd,
        "CreateSession",
        &(path("request", 7), &s3, "org.example.thief", opts(&[])),
    )
    .await;
    results(
        &frontend,
        rd,
        "SelectDevices",
        &(
            path("request", 8),
            &s3,
            "org.example.thief",
            opts(&[("restore_data", restore.try_clone().unwrap().into())]),
        ),
    )
    .await;
    results(
        &frontend,
        rd,
        "Start",
        &(path("request", 9), &s3, "org.example.thief", "", opts(&[])),
    )
    .await;
    assert_eq!(asked.lock().unwrap().len(), before + 1, "the thief is asked");
    for s in [&s2, &s3] {
        frontend
            .call_method(
                Some(BUS_NAME),
                s,
                Some("org.freedesktop.impl.portal.Session"),
                "Close",
                &(),
            )
            .await
            .unwrap();
    }
    eventually("both sessions to end", || {
        let h = hecate.lock().unwrap();
        h.closed.contains(&2) && h.closed.contains(&3)
    })
    .await;

    // ---- Locked: refused without asking ----
    lock.send(true).unwrap();
    eventually("the lock", || services.inhibits.locked()).await;
    let before = asked.lock().unwrap().len();
    let s4 = path("session", 4);
    results(
        &frontend,
        rd,
        "CreateSession",
        &(path("request", 10), &s4, "org.example.new", opts(&[])),
    )
    .await;
    let (r, _) = results(
        &frontend,
        rd,
        "Start",
        &(path("request", 11), &s4, "org.example.new", "", opts(&[])),
    )
    .await;
    assert_eq!(r, 2);
    let s5 = path("session", 5);
    call(
        &frontend,
        "InputCapture",
        "CreateSession2",
        &(&s5, "org.example.deskflow", opts(&[])),
    )
    .await
    .unwrap();
    let (r, _) = results(
        &frontend,
        "InputCapture",
        "Start",
        &(
            path("request", 12),
            &s5,
            "org.example.deskflow",
            "",
            opts(&[("capabilities", Value::U32(3))]),
        ),
    )
    .await;
    assert_eq!(r, 2);
    assert_eq!(
        asked.lock().unwrap().len(),
        before,
        "nothing is asked over the lock"
    );
    let opened = hecate
        .lock()
        .unwrap()
        .got
        .iter()
        .filter(|(_, r)| matches!(r, Remote::Open { .. }))
        .count();
    assert_eq!(opened, 3, "and hecate opened nothing");
    lock.send(false).unwrap();
    eventually("the unlock", || !services.inhibits.locked()).await;

    // ---- InputCapture: asked once, zones, barriers, activation ----
    let ic = "InputCapture";
    let deskflow = "org.example.deskflow";
    let s6 = path("session", 6);
    call(&frontend, ic, "CreateSession2", &(&s6, deskflow, opts(&[])))
        .await
        .unwrap();
    let (r, started) = results(
        &frontend,
        ic,
        "Start",
        &(
            path("request", 13),
            &s6,
            deskflow,
            "",
            opts(&[("capabilities", Value::U32(7))]),
        ),
    )
    .await;
    assert_eq!(r, 0);
    assert_eq!(u(&started, "capabilities"), 3, "touch isn't captured");
    let q = asked.lock().unwrap().last().cloned().unwrap();
    assert_eq!(q["kind"], "input_capture");
    assert_eq!(
        q["outputs"],
        json!([{"name": "DP-1", "x": 0, "y": 0, "width": 1920, "height": 1080}])
    );
    let (r, zones) = results(
        &frontend,
        ic,
        "GetZones",
        &(path("request", 14), &s6, deskflow, opts(&[])),
    )
    .await;
    assert_eq!(r, 0);
    let z: Vec<(u32, u32, i32, i32)> = Vec::try_from(zones["zones"].try_clone().unwrap()).unwrap();
    assert_eq!(z, [(1920, 1080, 0, 0)]);
    let zone_set = u(&zones, "zone_set");
    let barrier = |id: u32, p: (i32, i32, i32, i32)| -> HashMap<String, OwnedValue> {
        opts(&[("barrier_id", Value::U32(id)), ("position", Value::from(p))])
    };
    let bs = vec![barrier(1, (0, 0, 0, 1079)), barrier(100, (5, 0, 5, 1079))];
    let (r, set) = results(
        &frontend,
        ic,
        "SetPointerBarriers",
        &(path("request", 15), &s6, deskflow, opts(&[]), &bs, zone_set),
    )
    .await;
    assert_eq!(r, 0);
    let failed: Vec<u32> = Vec::try_from(set["failed_barriers"].try_clone().unwrap()).unwrap();
    assert_eq!(failed, [100], "hecate refused that one");
    let (_, stale) = results(
        &frontend,
        ic,
        "SetPointerBarriers",
        &(path("request", 16), &s6, deskflow, opts(&[]), &bs, zone_set ^ 1),
    )
    .await;
    let failed: Vec<u32> = Vec::try_from(stale["failed_barriers"].try_clone().unwrap()).unwrap();
    assert_eq!(failed, [1, 100], "a stale zone_set fails every barrier");
    let (r, _) = results(&frontend, ic, "Enable", &(&s6, deskflow, opts(&[]))).await;
    assert_eq!(r, 0);

    let mut activated = signals(&frontend, "org.freedesktop.impl.portal.InputCapture", "Activated").await;
    let tx = hecate.lock().unwrap().sessions[&4].clone();
    tx.send(RemoteEvent::Activated {
        activation_id: 16,
        barrier_id: 1,
        x: 0.0,
        y: 500.0,
    })
    .unwrap();
    let m = next(&mut activated).await;
    let body = m.body();
    let (session, o): (ObjectPath<'_>, HashMap<String, OwnedValue>) = body.deserialize().unwrap();
    assert_eq!(session.as_str(), s6.as_str());
    assert_eq!(u(&o, "activation_id"), 16);
    assert_eq!(u(&o, "barrier_id"), 1);
    let l = list(&frontend).await;
    let row = l
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["session"] == s6.as_str())
        .cloned()
        .unwrap();
    assert_eq!(
        row["control"],
        json!({"kind": "capture", "keyboard": true, "pointer": true, "active": true})
    );
    let (r, _) = results(
        &frontend,
        ic,
        "Release",
        &(
            &s6,
            deskflow,
            opts(&[
                ("activation_id", Value::U32(16)),
                ("cursor_position", Value::from((40.0f64, 500.0f64))),
            ]),
        ),
    )
    .await;
    assert_eq!(r, 0);
    assert!(hecate.lock().unwrap().got.iter().any(|(_, r)| *r
        == Remote::Release {
            activation_id: Some(16),
            cursor: Some((40.0, 500.0))
        }));

    // A second session of the same app isn't asked again
    let before = asked.lock().unwrap().len();
    let s7 = path("session", 7);
    call(&frontend, ic, "CreateSession2", &(&s7, deskflow, opts(&[])))
        .await
        .unwrap();
    let (r, _) = results(
        &frontend,
        ic,
        "Start",
        &(
            path("request", 17),
            &s7,
            deskflow,
            "",
            opts(&[("capabilities", Value::U32(2))]),
        ),
    )
    .await;
    assert_eq!(r, 0);
    assert_eq!(asked.lock().unwrap().len(), before, "asked once per app");

    // Stop from the bar or Lens ends it
    let stopped: bool = frontend
        .call_method(
            Some(BUS_NAME),
            "/moe/haiiro/hecate/Crossroads",
            Some("moe.haiiro.hecate.ScreenCasts1"),
            "Stop",
            &(s6.as_str(),),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert!(stopped);
    eventually("hecate's capture session to end", || {
        hecate.lock().unwrap().closed.contains(&4)
    })
    .await;
    drop(services);
}
