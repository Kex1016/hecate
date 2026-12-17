//! GlobalShortcuts, Background and Wallpaper on a private D-Bus daemon, called as the portal
//! frontend calls them, with a fake shell socket answering the dialogs and a fake hecate
//! socket taking registrations and sending presses and window lists. Returns early (saying
//! so) without a `dbus-daemon`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use hecate_crossroads::{BUS_NAME, PORTAL_PATH, connect, serve};
use serde_json::{Value as Json, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::Mutex as AsyncMutex;
use zbus::message::Type;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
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
    use std::io::Read;
    while out.read(&mut byte).ok()? == 1 && byte[0] != b'\n' {
        buf.push(byte[0]);
    }
    Some(Daemon {
        address: String::from_utf8(buf).ok()?,
        child,
    })
}

// ---- the fake shell ----

type Answerer = Box<dyn FnOnce(&Json) -> Json + Send>;

#[derive(Default)]
struct Shell {
    /// Answers for the next questions, in order.
    answers: VecDeque<Answerer>,
    /// Every question asked.
    asked: Vec<Json>,
    /// `portal close` calls.
    closed: Vec<String>,
}

fn fake_shell(path: &Path, shell: Arc<Mutex<Shell>>) {
    let _ = std::fs::remove_file(path);
    let listener = tokio::net::UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let shell = shell.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                let Ok(Some(line)) = lines.next_line().await else {
                    return;
                };
                let req: Json = serde_json::from_str(&line).unwrap();
                let call = req["call"].clone();
                let answer = match (call["target"].as_str(), call["function"].as_str()) {
                    (Some("portal"), Some("ask")) => {
                        let q: Json = serde_json::from_str(call["args"][0].as_str().unwrap()).unwrap();
                        let next = {
                            let mut s = shell.lock().unwrap();
                            s.asked.push(q.clone());
                            s.answers.pop_front()
                        };
                        match next {
                            Some(f) => json!({"ok": f(&q).to_string()}),
                            None => {
                                let _ = lines.next_line().await;
                                return;
                            }
                        }
                    }
                    (Some("portal"), Some("close")) => {
                        let id = call["args"][0].as_str().unwrap_or_default().to_owned();
                        shell.lock().unwrap().closed.push(id);
                        json!({"ok": null})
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

// ---- the fake hecate ----

struct Registered {
    conn: u64,
    owner: String,
    /// id -> key
    keys: BTreeMap<String, String>,
}

#[derive(Default)]
struct Hecate {
    next: u64,
    registered: Vec<Registered>,
    writers: HashMap<u64, Arc<AsyncMutex<OwnedWriteHalf>>>,
    streams: Vec<Arc<AsyncMutex<OwnedWriteHalf>>>,
    windows: Json,
    /// Keys a "config bind" holds.
    binds: Vec<String>,
}

impl Hecate {
    fn register(&mut self, conn: u64, owner: &str, list: &[Json]) -> Json {
        self.registered.retain(|r| !(r.conn == conn && r.owner == owner));
        let mut results = Vec::new();
        let mut keys = BTreeMap::new();
        for s in list {
            let id = s["id"].as_str().unwrap().to_owned();
            let key = s["key"].as_str().unwrap().to_owned();
            let err = if self.binds.contains(&key) {
                Some(format!("{key} is a config bind"))
            } else if key == "XF86ScreenSaver" {
                Some("XF86ScreenSaver is kept for the session".into())
            } else {
                self.registered
                    .iter()
                    .find(|r| r.keys.values().any(|k| k == &key))
                    .map(|r| format!("{key} is already {}'s shortcut", r.owner))
            };
            match err {
                Some(e) => results.push(json!({"id": id, "key": null, "error": e})),
                None => {
                    results.push(json!({"id": id, "key": key, "error": null}));
                    keys.insert(id, key);
                }
            }
        }
        self.registered.push(Registered {
            conn,
            owner: owner.to_owned(),
            keys,
        });
        json!({ "ok": results })
    }

    fn keys_of(&self, owner: &str) -> BTreeMap<String, String> {
        self.registered
            .iter()
            .filter(|r| r.owner == owner)
            .flat_map(|r| r.keys.clone())
            .collect()
    }
}

async fn send(w: &Arc<AsyncMutex<OwnedWriteHalf>>, line: Json) {
    let mut text = line.to_string();
    text.push('\n');
    let _ = w.lock().await.write_all(text.as_bytes()).await;
}

fn fake_hecate(path: &Path, hecate: Arc<Mutex<Hecate>>) {
    let _ = std::fs::remove_file(path);
    let listener = tokio::net::UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let hecate = hecate.clone();
            tokio::spawn(async move {
                let (read, write) = stream.into_split();
                let write = Arc::new(AsyncMutex::new(write));
                let conn = {
                    let mut h = hecate.lock().unwrap();
                    h.next += 1;
                    let c = h.next;
                    h.writers.insert(c, write.clone());
                    c
                };
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let req: Json = serde_json::from_str(&line).unwrap();
                    let reply = if req == json!("windows") {
                        json!({"ok": hecate.lock().unwrap().windows.clone()})
                    } else if req == json!("event_stream") {
                        hecate.lock().unwrap().streams.push(write.clone());
                        json!({"ok": "handled"})
                    } else if let Some(r) = req.pointer("/shortcuts/register") {
                        let list = r["shortcuts"].as_array().cloned().unwrap_or_default();
                        hecate
                            .lock()
                            .unwrap()
                            .register(conn, r["owner"].as_str().unwrap(), &list)
                    } else if req.pointer("/shortcuts/unregister").is_some() {
                        hecate.lock().unwrap().registered.retain(|r| r.conn != conn);
                        json!({"ok": "handled"})
                    } else {
                        json!({"error": "not faked"})
                    };
                    send(&write, reply).await;
                }
                let mut h = hecate.lock().unwrap();
                h.registered.retain(|r| r.conn != conn);
                h.writers.remove(&conn);
            });
        }
    });
}

/// Press or release a registered shortcut, as hecate does on its owner's connection.
async fn press(hecate: &Arc<Mutex<Hecate>>, owner: &str, id: &str, pressed: bool, time: u64) {
    let w = {
        let h = hecate.lock().unwrap();
        let conn = h.registered.iter().find(|r| r.owner == owner).unwrap().conn;
        h.writers[&conn].clone()
    };
    send(
        &w,
        json!({"Shortcut": {"owner": owner, "id": id, "pressed": pressed, "time": time}}),
    )
    .await;
}

fn window(app: &str, focused: bool) -> Json {
    json!({
        "id": 1, "title": null, "app_id": app, "pid": null, "workspace_id": null,
        "is_focused": focused, "is_floating": false, "is_urgent": false,
        "layout": {"window_size": [1, 1], "tile_size": [1.0, 1.0], "pos_in_scrolling_layout": null,
            "tile_pos_in_workspace_view": null, "window_offset_in_tile": [0.0, 0.0]},
        "output": null, "geometry": {"x": 0, "y": 0, "width": 1, "height": 1},
        "stacking": 0, "is_maximized": false, "is_fullscreen": false, "is_minimized": false,
        "always_on_top": false, "always_on_bottom": false, "omnipresent": false, "is_x11": false
    })
}

// ---- D-Bus helpers ----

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

async fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

const GS: &str = "org.freedesktop.impl.portal.GlobalShortcuts";

type Shortcuts = Vec<(String, HashMap<String, OwnedValue>)>;

fn ask(id: &str, desc: &str, trigger: &str) -> (String, HashMap<String, Value<'static>>) {
    (
        id.into(),
        HashMap::from([
            ("description".to_owned(), Value::from(desc.to_owned())),
            ("preferred_trigger".to_owned(), Value::from(trigger.to_owned())),
        ]),
    )
}

fn triggers(results: &HashMap<String, OwnedValue>) -> BTreeMap<String, String> {
    let list: Shortcuts = results["shortcuts"].clone().try_into().unwrap();
    list.into_iter()
        .map(|(id, m)| (id, String::try_from(m["trigger_description"].clone()).unwrap()))
        .collect()
}

fn path(s: &str) -> ObjectPath<'static> {
    ObjectPath::try_from(s.to_owned()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shortcuts_background_wallpaper() {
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
    for d in ["config", "data/applications", "run", "state", "pics"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    std::fs::write(
        home.join("data/applications/dev.vesktop.desktop"),
        "[Desktop Entry]\nName=Vesktop\nIcon=vesktop\nComment=Discord\n",
    )
    .unwrap();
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
        std::env::remove_var("WAYLAND_DISPLAY");
    }
    let shell = Arc::new(Mutex::new(Shell::default()));
    fake_shell(&shell_socket, shell.clone());
    let hecate = Arc::new(Mutex::new(Hecate {
        binds: vec!["Ctrl+Shift+d".into()],
        windows: json!([window("dev.vesktop", false), window("app.zen", true)]),
        ..Hecate::default()
    }));
    fake_hecate(&hecate_socket, hecate.clone());

    let server = connect(zbus::connection::Builder::address(bus.address.as_str()).unwrap())
        .await
        .unwrap();
    let _services = serve(&server).await.unwrap();
    let frontend = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .build()
        .await
        .unwrap();

    // ---- GlobalShortcuts: the first bind asks ----
    let session = "/org/freedesktop/portal/desktop/session/1_1/vesktop";
    let r: (u32, HashMap<String, OwnedValue>) = frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(GS),
            "CreateSession",
            &(
                path("/org/freedesktop/portal/desktop/request/1_1/c1"),
                path(session),
                "dev.vesktop",
                HashMap::<String, Value>::new(),
            ),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(r.0, 0);

    {
        let mut s = shell.lock().unwrap();
        // the person keeps ptt, tries the taken Ctrl+Shift+d for deafen, leaves call unbound
        s.answers.push_back(Box::new(|q: &Json| {
            json!({"response": 0, "shortcuts": [
                {"id": "ptt", "key": q["shortcuts"][0]["key"]},
                {"id": "deafen", "key": "Ctrl+Shift+d"},
                {"id": "call", "key": ""},
            ]})
        }));
        // asked again with why: picks another
        s.answers.push_back(Box::new(|_: &Json| {
            json!({"response": 0, "shortcuts": [
                {"id": "ptt", "key": "Ctrl+grave"},
                {"id": "deafen", "key": "Super+F10"},
                {"id": "call", "key": ""},
            ]})
        }));
    }
    let list = vec![
        ask("ptt", "push to talk", "CTRL+grave"),
        ask("deafen", "toggle deafen", "CTRL+SHIFT+d"),
        ask("call", "answer a call", "CTRL+SHIFT+a"),
    ];
    let r: (u32, HashMap<String, OwnedValue>) = frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(GS),
            "BindShortcuts",
            &(
                path("/org/freedesktop/portal/desktop/request/1_1/b1"),
                path(session),
                list.clone(),
                "",
                HashMap::<String, Value>::new(),
            ),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(r.0, 0);
    let got = triggers(&r.1);
    assert_eq!(got["ptt"], "CTRL+grave");
    assert_eq!(got["deafen"], "LOGO+F10");
    assert_eq!(got["call"], "");
    {
        let s = shell.lock().unwrap();
        assert_eq!(s.asked.len(), 2);
        let q = &s.asked[0];
        assert_eq!(q["kind"], "shortcuts");
        assert_eq!(q["app_name"], "Vesktop");
        assert_eq!(q["configure"], false);
        assert_eq!(q["shortcuts"][0]["asked"], "Ctrl+grave");
        assert_eq!(q["shortcuts"][1]["key"], "Ctrl+Shift+d");
        assert!(
            q["shortcuts"][1]["error"]
                .as_str()
                .unwrap()
                .contains("config bind"),
            "{q}"
        );
        assert_eq!(q["shortcuts"][0]["error"], "");
        let again = &s.asked[1];
        assert!(
            again["shortcuts"][1]["error"]
                .as_str()
                .unwrap()
                .contains("config bind")
        );
    }
    assert_eq!(
        hecate.lock().unwrap().keys_of(session),
        BTreeMap::from([
            ("deafen".to_owned(), "Super+F10".to_owned()),
            ("ptt".to_owned(), "Ctrl+grave".to_owned())
        ])
    );
    // no trial registration is left behind
    assert!(
        hecate
            .lock()
            .unwrap()
            .registered
            .iter()
            .all(|r| r.owner == session)
    );

    // ---- presses ----
    let mut activated = signals(&frontend, GS, "Activated").await;
    let mut deactivated = signals(&frontend, GS, "Deactivated").await;
    press(&hecate, session, "ptt", true, 1234).await;
    let m = next(&mut activated).await;
    let (s, id, t, _): (OwnedObjectPath, String, u64, HashMap<String, OwnedValue>) =
        m.body().deserialize().unwrap();
    assert_eq!((s.as_str(), id.as_str(), t), (session, "ptt", 1234));
    press(&hecate, session, "ptt", false, 1300).await;
    let m = next(&mut deactivated).await;
    let (_, id, t, _): (OwnedObjectPath, String, u64, HashMap<String, OwnedValue>) =
        m.body().deserialize().unwrap();
    assert_eq!((id.as_str(), t), ("ptt", 1300));

    // ---- ListShortcuts ----
    let r: (u32, HashMap<String, OwnedValue>) = frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(GS),
            "ListShortcuts",
            &(
                path("/org/freedesktop/portal/desktop/request/1_1/l1"),
                path(session),
            ),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(triggers(&r.1), got);

    // ---- Settings › shortcuts ----
    let control = "/moe/haiiro/hecate/Crossroads";
    let listing: String = frontend
        .call_method(
            Some(BUS_NAME),
            control,
            Some("moe.haiiro.hecate.Shortcuts1"),
            "List",
            &(),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    let listing: Json = serde_json::from_str(&listing).unwrap();
    let app = listing
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["app_id"] == "dev.vesktop")
        .unwrap();
    assert_eq!(app["running"], true);
    assert_eq!(app["shortcuts"].as_array().unwrap().len(), 3);

    let mut changed = signals(&frontend, GS, "ShortcutsChanged").await;
    let set = async |id: &str, key: &str| -> String {
        frontend
            .call_method(
                Some(BUS_NAME),
                control,
                Some("moe.haiiro.hecate.Shortcuts1"),
                "Set",
                &("dev.vesktop", id, key),
            )
            .await
            .unwrap()
            .body()
            .deserialize()
            .unwrap()
    };
    assert!(set("ptt", "Ctrl+Shift+d").await.contains("config bind"));
    assert_eq!(set("ptt", "Ctrl+F9").await, "");
    let m = next(&mut changed).await;
    let (s, list): (OwnedObjectPath, Shortcuts) = m.body().deserialize().unwrap();
    assert_eq!(s.as_str(), session);
    assert_eq!(list.len(), 3);
    assert_eq!(hecate.lock().unwrap().keys_of(session)["ptt"], "Ctrl+F9");
    // re-setting its own key isn't "taken by itself"
    assert_eq!(set("deafen", "Super+F10").await, "");
    assert!(set("nope", "F1").await.contains("no shortcut"));
    let kept: Json = serde_json::from_str(
        &std::fs::read_to_string(home.join("state/hecate-crossroads/shortcuts.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(kept["dev.vesktop"]["ptt"]["key"], "Ctrl+F9");
    assert_eq!(kept["dev.vesktop"]["call"]["key"], Json::Null);

    // ---- the session ends: its keys go ----
    frontend
        .call_method(
            Some(BUS_NAME),
            session,
            Some("org.freedesktop.impl.portal.Session"),
            "Close",
            &(),
        )
        .await
        .unwrap();
    eventually("the session's keys to go", || {
        hecate.lock().unwrap().keys_of(session).is_empty()
    })
    .await;

    // ---- a new session binds what was answered, without asking ----
    let session2 = "/org/freedesktop/portal/desktop/session/1_1/vesktop2";
    frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(GS),
            "CreateSession",
            &(
                path("/org/freedesktop/portal/desktop/request/1_1/c2"),
                path(session2),
                "dev.vesktop",
                HashMap::<String, Value>::new(),
            ),
        )
        .await
        .unwrap();
    let r: (u32, HashMap<String, OwnedValue>) = frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(GS),
            "BindShortcuts",
            &(
                path("/org/freedesktop/portal/desktop/request/1_1/b2"),
                path(session2),
                list.clone(),
                "",
                HashMap::<String, Value>::new(),
            ),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(r.0, 0);
    assert_eq!(triggers(&r.1)["ptt"], "CTRL+F9");
    assert_eq!(shell.lock().unwrap().asked.len(), 2, "remembered: no dialog");
    assert_eq!(hecate.lock().unwrap().keys_of(session2)["ptt"], "Ctrl+F9");

    // ---- ConfigureShortcuts ----
    shell.lock().unwrap().answers.push_back(Box::new(|q: &Json| {
        assert_eq!(q["configure"], true);
        json!({"response": 0, "shortcuts": [
            {"id": "ptt", "key": "Ctrl+F8"},
            {"id": "deafen", "key": ""},
            {"id": "call", "key": "Ctrl+Alt+a"},
        ]})
    }));
    frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(GS),
            "ConfigureShortcuts",
            &(path(session2), "", HashMap::<String, Value>::new()),
        )
        .await
        .unwrap();
    let m = next(&mut changed).await;
    let (s, _): (OwnedObjectPath, Shortcuts) = m.body().deserialize().unwrap();
    assert_eq!(s.as_str(), session2);
    assert_eq!(
        hecate.lock().unwrap().keys_of(session2),
        BTreeMap::from([
            ("call".to_owned(), "Ctrl+Alt+a".to_owned()),
            ("ptt".to_owned(), "Ctrl+F8".to_owned())
        ])
    );

    // ---- a bind the person cancels holds nothing ----
    let session3 = "/org/freedesktop/portal/desktop/session/1_1/other";
    frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(GS),
            "CreateSession",
            &(
                path("/org/freedesktop/portal/desktop/request/1_1/c3"),
                path(session3),
                "",
                HashMap::<String, Value>::new(),
            ),
        )
        .await
        .unwrap();
    shell
        .lock()
        .unwrap()
        .answers
        .push_back(Box::new(|_: &Json| json!({"response": 1})));
    let r: (u32, HashMap<String, OwnedValue>) = frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(GS),
            "BindShortcuts",
            &(
                path("/org/freedesktop/portal/desktop/request/1_1/b3"),
                path(session3),
                vec![ask("x", "x", "CTRL+ALT+x")],
                "",
                HashMap::<String, Value>::new(),
            ),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(r.0, 1);
    assert!(hecate.lock().unwrap().keys_of(session3).is_empty());

    // ---- Background ----
    let bg = "org.freedesktop.impl.portal.Background";
    let states: HashMap<String, OwnedValue> = frontend
        .call_method(Some(BUS_NAME), PORTAL_PATH, Some(bg), "GetAppState", &())
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(u32::try_from(states["dev.vesktop"].clone()).unwrap(), 1);
    assert_eq!(u32::try_from(states["app.zen"].clone()).unwrap(), 2);

    let mut running = signals(&frontend, bg, "RunningApplicationsChanged").await;
    eventually("an event stream", || !hecate.lock().unwrap().streams.is_empty()).await;
    hecate.lock().unwrap().windows = json!([window("app.zen", true)]);
    let stream = hecate.lock().unwrap().streams[0].clone();
    send(
        &stream,
        json!({"WindowsChanged": {"windows": [window("app.zen", true)]}}),
    )
    .await;
    next(&mut running).await;

    shell.lock().unwrap().answers.push_back(Box::new(|q: &Json| {
        assert_eq!(q["kind"], "background");
        assert_eq!(q["app_name"], "Vesktop");
        json!({"response": 0, "allow": true, "remember": true})
    }));
    let r: (u32, HashMap<String, OwnedValue>) = frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(bg),
            "NotifyBackground",
            &(
                path("/org/freedesktop/portal/desktop/request/1_1/n1"),
                "dev.vesktop",
                "",
            ),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(r.0, 0);
    assert_eq!(u32::try_from(r.1["result"].clone()).unwrap(), 1);
    shell.lock().unwrap().answers.push_back(Box::new(
        |_: &Json| json!({"response": 0, "allow": false, "remember": false}),
    ));
    let r: (u32, HashMap<String, OwnedValue>) = frontend
        .call_method(
            Some(BUS_NAME),
            PORTAL_PATH,
            Some(bg),
            "NotifyBackground",
            &(
                path("/org/freedesktop/portal/desktop/request/1_1/n2"),
                "dev.vesktop",
                "Vesktop",
            ),
        )
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert_eq!(u32::try_from(r.1["result"].clone()).unwrap(), 0);

    // ---- Wallpaper ----
    let wp = "org.freedesktop.impl.portal.Wallpaper";
    let pic = home.join("pics/aurora borealis.png");
    std::fs::write(&pic, b"\x89PNG").unwrap();
    let uri = format!("file://{}", pic.to_string_lossy().replace(' ', "%20"));
    let asked_before = shell.lock().unwrap().asked.len();
    for (n, (target, set_on, expect, asks)) in [
        (uri.as_str(), "both", 0u32, true),
        (uri.as_str(), "lockscreen", 2, false),
        ("https://example.com/a.png", "background", 2, false),
        ("file:///nowhere/a.png", "background", 2, false),
    ]
    .into_iter()
    .enumerate()
    {
        if asks {
            shell.lock().unwrap().answers.push_back(Box::new(|q: &Json| {
                assert_eq!(q["kind"], "wallpaper");
                assert_eq!(q["name"], "aurora borealis.png");
                assert_eq!(q["set_on"], "both");
                json!({"response": 0, "where": "all", "dither": true})
            }));
        }
        let r: u32 = frontend
            .call_method(
                Some(BUS_NAME),
                PORTAL_PATH,
                Some(wp),
                "SetWallpaperURI",
                &(
                    path(&format!("/org/freedesktop/portal/desktop/request/1_1/w{n}")),
                    "app.zen",
                    "",
                    target,
                    HashMap::from([("set-on", Value::from(set_on))]),
                ),
            )
            .await
            .unwrap()
            .body()
            .deserialize()
            .unwrap();
        assert_eq!(r, expect, "{target} {set_on}");
    }
    let s = shell.lock().unwrap();
    assert_eq!(s.asked.len(), asked_before + 1, "only the good picture asks");
    assert_eq!(s.asked.last().unwrap()["path"], pic.to_string_lossy().as_ref());
}
