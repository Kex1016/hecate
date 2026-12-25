use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use hecate_ipc::{Payload, Reply, Request, Selector};
use serde_json::{Value, json};

use super::fixture::Fixture;

const RED: [u8; 4] = [255, 0, 0, 255];

fn ok(reply: Option<Reply>) -> Value {
    match reply.expect("no reply") {
        Reply::Ok(p) => serde_json::to_value(p).unwrap(),
        Reply::Error(e) => panic!("IPC error: {e}"),
    }
}

fn setup() -> (Fixture, super::client::ClientId) {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, Some("org.example.app"));
    (f, id)
}

#[test]
fn windows_payload_has_niri_fields() {
    let (mut f, _) = setup();
    let v = ok(f.hecate().ipc_request(Request::Windows));
    let w = &v[0];
    // What end4-pC's NiriBackend reads.
    for key in ["id", "title", "app_id", "workspace_id", "is_focused", "layout"] {
        assert!(w.get(key).is_some(), "missing {key}: {w}");
    }
    assert_eq!(w["app_id"], "org.example.app");
    assert_eq!(w["is_focused"], true);
    assert_eq!(w["layout"]["window_size"], json!([400, 300]));
}

#[test]
fn workspaces_and_outputs_payloads() {
    let (mut f, _) = setup();
    let ws = ok(f.hecate().ipc_request(Request::Workspaces));
    assert_eq!(ws.as_array().unwrap().len(), 9);
    let first = &ws[0];
    for key in ["id", "idx", "name", "output", "is_active", "is_focused"] {
        assert!(first.get(key).is_some(), "missing {key}");
    }
    assert_eq!(first["idx"], 1);
    assert_eq!(first["is_active"], true);
    assert_eq!(first["output"], "headless-1");
    assert_eq!(first["window_ids"].as_array().unwrap().len(), 1);

    let outs = ok(f.hecate().ipc_request(Request::Outputs));
    let o = &outs["headless-1"];
    assert_eq!(o["logical"]["width"], 1920);
    assert_eq!(o["logical"]["scale"], 1.0);
    assert_eq!(o["is_focused"], true);
}

#[test]
fn actions_over_ipc() {
    let (mut f, _) = setup();
    let reply = f.hecate().ipc_request(Request::Action {
        action: json!({"workspace": 3}),
        target: None,
    });
    ok(reply);
    let ws = ok(f.hecate().ipc_request(Request::Workspaces));
    assert_eq!(ws[2]["is_active"], true);

    // Move the window by selector, from another workspace.
    ok(f.hecate().ipc_request(Request::Action {
        action: json!({"move_to_workspace": 3}),
        target: Some(Selector::AppId("org.example.*".into())),
    }));
    let ws = ok(f.hecate().ipc_request(Request::Workspaces));
    assert_eq!(ws[2]["window_ids"].as_array().unwrap().len(), 1);

    let bad = f.hecate().ipc_request(Request::Action {
        action: json!("not_an_action"),
        target: None,
    });
    assert!(matches!(bad, Some(Reply::Error(_))));
}

#[test]
fn window_details_and_rule_suggestion() {
    let (mut f, _) = setup();
    let v = ok(f.hecate().ipc_request(Request::Window(Selector::Focused)));
    assert_eq!(v["window"]["app_id"], "org.example.app");
    assert_eq!(v["decoration"], "server");
    let toml = v["suggested_rule_toml"].as_str().unwrap();
    assert!(toml.contains("app_id = \"org.example.app\""));
    let none = f
        .hecate()
        .ipc_request(Request::Window(Selector::AppId("nope*".into())));
    assert!(matches!(none, Some(Reply::Error(_))));
}

#[test]
fn runtime_overrides() {
    let (mut f, _) = setup();
    ok(f.hecate().ipc_request(Request::Set {
        path: "animations.enable".into(),
        value: json!(false),
    }));
    ok(f.hecate().ipc_request(Request::Set {
        path: "border.width".into(),
        value: json!(1),
    }));
    assert!(!f.hecate().hecate.config.animations.enable);
    assert_eq!(f.hecate().hecate.config.border.width, 1.0);
    let v = ok(f.hecate().ipc_request(Request::Get {
        path: "animations.enable".into(),
    }));
    assert_eq!(v, json!(false));

    // Invalid overrides are rejected and change nothing.
    let bad = f.hecate().ipc_request(Request::Set {
        path: "workspaces.count".into(),
        value: json!(99),
    });
    assert!(matches!(bad, Some(Reply::Error(_))));
    assert_eq!(f.hecate().hecate.config.workspaces.count, 9);

    // Overrides survive a reload.
    f.hecate().reload_config();
    assert!(!f.hecate().hecate.config.animations.enable);

    ok(f.hecate().ipc_request(Request::Unset(hecate_ipc::Unset::All)));
    assert!(f.hecate().hecate.config.animations.enable);
    assert_eq!(f.hecate().hecate.config.border.width, 2.0);
}

/// Game Mode is an override: whoever follows a setting hears of it on the event stream, as after a
/// reload of the file, and needs no poll.
#[test]
fn the_event_stream_says_when_an_override_changes_the_config() {
    let (mut f, _) = setup();
    let mut events = KeyStream::open_request(&mut f, "override-events", "event_stream");
    while events.next(&mut f).is_some() {}
    let reloaded = Some(json!({"ConfigReloaded": {"failed": false}}));

    f.hecate()
        .set_override("animations.enable", json!(false))
        .unwrap();
    assert_eq!(events.next(&mut f), reloaded);
    // Refused, so nothing changed.
    assert!(
        f.hecate()
            .set_override("animations.enable", json!("maybe"))
            .is_err()
    );
    assert_eq!(events.next(&mut f), None);
    f.hecate()
        .unset_override(hecate_ipc::Unset::Path("animations.enable".into()))
        .unwrap();
    assert_eq!(events.next(&mut f), reloaded);
    assert_eq!(events.next(&mut f), None);
}

/// What the shell asks at its start, and `error_command`, which runs then as on a reload.
#[test]
fn a_config_that_was_not_all_used_is_told() {
    let (mut f, _) = setup();
    let error = |f: &mut Fixture| ok(f.hecate().ipc_request(Request::ConfigError));
    assert_eq!(error(&mut f), json!({ "config_error": null }));

    let out = std::env::temp_dir().join(format!("hecate-config-error-{}", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let part = out.with_extension("part");
    let script = "printf %s \"$1\" > \"$2\" && mv \"$2\" \"$3\"";
    f.hecate().hecate.config.general.error_command = Some(
        [
            "sh",
            "-c",
            script,
            "sh",
            "config: {error}",
            part.to_str().unwrap(),
            out.to_str().unwrap(),
        ]
        .map(String::from)
        .to_vec(),
    );
    // nothing is wrong
    f.hecate().hecate.run_error_command();
    f.hecate().hecate.last_config_error = Some("left out \"keybinds.toml\"".into());
    f.hecate().hecate.run_error_command();
    let start = std::time::Instant::now();
    while !out.exists() {
        assert!(start.elapsed().as_secs() < 20, "error_command never ran");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "config: left out \"keybinds.toml\""
    );
    let _ = std::fs::remove_file(&out);
    assert_eq!(
        error(&mut f),
        json!({ "config_error": "left out \"keybinds.toml\"" })
    );
    // a read that goes well settles it
    f.hecate().reload_config();
    assert_eq!(error(&mut f), json!({ "config_error": null }));
}

#[test]
fn binds_and_layers() {
    let (mut f, _) = setup();
    let binds = ok(f.hecate().ipc_request(Request::Binds));
    let close = binds
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["key"] == "Mod+q")
        .expect("Mod+q bind");
    assert_eq!(close["action"], "close");
    assert_eq!(close["source"], "base");
    let layers = ok(f.hecate().ipc_request(Request::Layers));
    assert!(layers.as_array().unwrap().is_empty());
}

#[test]
fn version_and_tree() {
    let (mut f, _) = setup();
    let v = ok(f.hecate().ipc_request(Request::Version));
    assert_eq!(v["ipc"], hecate_ipc::VERSION);
    let t = ok(f.hecate().ipc_request(Request::Tree));
    assert_eq!(t[0]["name"], "headless-1");
    assert_eq!(t[0]["workspaces"][0]["windows"][0]["app_id"], "org.example.app");
}

#[test]
fn real_socket_roundtrip_and_event_stream() {
    let dir = std::env::temp_dir().join(format!("hecate-ipc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: tests touching the environment don't run concurrently with readers of this var.
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", &dir) };
    let (mut f, id) = setup();
    crate::ipc::IpcServer::start(f.hecate()).unwrap();
    let path = f.hecate().hecate.ipc.as_ref().unwrap().path.clone();

    let mut sock = UnixStream::connect(&path).unwrap();
    sock.set_nonblocking(true).unwrap();
    let mut buf = Vec::new();
    let mut read_line = |f: &mut Fixture, sock: &mut UnixStream| -> Value {
        for _ in 0..5000 {
            f.dispatch();
            let mut chunk = [0u8; 65536];
            match sock.read(&mut chunk) {
                Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                _ => {}
            }
            if let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                return serde_json::from_slice(&line).unwrap();
            }
        }
        panic!(
            "no reply on the socket (buffered: {:?})",
            String::from_utf8_lossy(&buf)
        );
    };

    sock.write_all(b"\"focused_window\"\n").unwrap();
    let v = read_line(&mut f, &mut sock);
    assert_eq!(v["ok"]["app_id"], "org.example.app");

    sock.write_all(b"\"event_stream\"\n").unwrap();
    assert_eq!(read_line(&mut f, &mut sock), json!({"ok": {}}));
    // Initial full state.
    assert!(read_line(&mut f, &mut sock).get("OutputsChanged").is_some());
    assert!(read_line(&mut f, &mut sock).get("WorkspacesChanged").is_some());
    assert!(read_line(&mut f, &mut sock).get("WindowsChanged").is_some());
    assert!(
        read_line(&mut f, &mut sock)
            .get("KeyboardLayoutsChanged")
            .is_some()
    );

    // A new window produces change events.
    f.map_window(id, (200, 200), RED, Some("second"));
    let mut saw_windows = false;
    for _ in 0..8 {
        let e = read_line(&mut f, &mut sock);
        if e.get("WindowsChanged").is_some() {
            saw_windows = true;
            break;
        }
    }
    assert!(saw_windows, "WindowsChanged after mapping a window");

    // The signal action reaches event-stream listeners (the shell's Alt+Tab switcher).
    f.hecate()
        .do_action(crate::config::action::Action::Signal("alt-tab-next".into()), None);
    let mut saw_signal = false;
    // After whatever mapping the window still has queued.
    for _ in 0..30 {
        if read_line(&mut f, &mut sock) == json!({"Signal": {"name": "alt-tab-next"}}) {
            saw_signal = true;
            break;
        }
    }
    assert!(saw_signal, "Signal event");

    // Opening and closing the overview are announced.
    f.hecate()
        .do_action(crate::config::action::Action::ToggleOverview, None);
    f.hecate()
        .do_action(crate::config::action::Action::ToggleOverview, None);
    let mut seen = Vec::new();
    for _ in 0..30 {
        let e = read_line(&mut f, &mut sock);
        if let Some(o) = e.get("OverviewChanged") {
            seen.push(o["open"].as_bool().unwrap());
            if seen.len() == 2 {
                break;
            }
        }
    }
    assert_eq!(seen, vec![true, false], "OverviewChanged events");

    // Input activity goes only to connections that asked, and says only what kind of device.
    let mut act = UnixStream::connect(&path).unwrap();
    act.set_nonblocking(true).unwrap();
    act.write_all(b"\"input_activity_stream\"\n").unwrap();
    let mut abuf = Vec::new();
    let mut read_act = |f: &mut Fixture, sock: &mut UnixStream| -> Option<Value> {
        for _ in 0..500 {
            f.dispatch();
            let mut chunk = [0u8; 4096];
            if let Ok(n) = sock.read(&mut chunk) {
                abuf.extend_from_slice(&chunk[..n]);
            }
            if let Some(pos) = abuf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = abuf.drain(..=pos).collect();
                return Some(serde_json::from_slice(&line).unwrap());
            }
        }
        None
    };
    assert_eq!(read_act(&mut f, &mut act), Some(json!({"ok": {}})));
    use crate::ipc::activity::Seen;
    let here = f.hecate().hecate.pointer_location;
    f.hecate().note_input_activity(Seen::KeyPress, here);
    assert_eq!(
        read_act(&mut f, &mut act),
        Some(json!({"InputActivity": {"source": "keyboard"}}))
    );
    // Throttled: a second press right away sends nothing.
    f.hecate().note_input_activity(Seen::KeyPress, here);
    assert_eq!(read_act(&mut f, &mut act), None);
    // hide_pointer hides it until the pointer is used, and restarts the throttle.
    act.write_all(b"\"hide_pointer\"\n").unwrap();
    assert_eq!(read_act(&mut f, &mut act), Some(json!({"ok": {}})));
    let hidden = |f: &mut Fixture| f.hecate().hecate.ipc.as_ref().unwrap().activity.pointer_hidden();
    assert!(hidden(&mut f));
    f.hecate().note_input_activity(Seen::KeyPress, here);
    assert_eq!(
        read_act(&mut f, &mut act),
        Some(json!({"InputActivity": {"source": "keyboard"}}))
    );
    assert!(hidden(&mut f), "keys leave the pointer hidden");
    f.hecate().note_input_activity(Seen::Motion(3.0), here);
    assert!(hidden(&mut f), "a 3 px bump leaves it hidden");
    f.hecate().note_input_activity(Seen::Motion(6.0), here);
    assert!(!hidden(&mut f));
    assert_eq!(
        read_act(&mut f, &mut act),
        Some(json!({"InputActivity": {"source": "pointer"}}))
    );
    // The plain event stream never saw any of it.
    for _ in 0..50 {
        f.dispatch();
        let mut chunk = [0u8; 65536];
        if let Ok(n) = sock.read(&mut chunk) {
            assert!(
                !String::from_utf8_lossy(&chunk[..n]).contains("InputActivity"),
                "activity leaked to event_stream"
            );
        }
    }
    let _ = Payload::Unit(hecate_ipc::Ack {});
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn frame_stats() {
    let (mut f, id) = setup();
    for _ in 0..5 {
        f.hecate().hecate.queue_redraw_all();
        f.double_roundtrip(id);
    }
    let v = ok(f.hecate().ipc_request(Request::Frames { output: None }));
    let o = &v.as_array().unwrap()[0];
    assert_eq!(o["output"], "headless-1");
    assert!(o["frames"].as_u64().unwrap() >= 5, "{o}");
    assert!(o["refresh_hz"].as_f64().unwrap() > 59.0);
    let bad = f.hecate().ipc_request(Request::Frames {
        output: Some("nope".into()),
    });
    assert!(matches!(bad, Some(Reply::Error(_))), "{bad:?}");
}

#[test]
fn border_tint_reads_back_by_name_or_hex() {
    let (mut f, _) = setup();
    let tint = |f: &mut Fixture, value: Value| {
        ok(f.hecate().ipc_request(Request::Action {
            action: json!({ "border_tint": value }),
            target: None,
        }))
    };
    let windows = |f: &mut Fixture| ok(f.hecate().ipc_request(Request::Windows));
    assert_eq!(windows(&mut f)[0]["border_tint"], Value::Null);
    tint(&mut f, json!("gold"));
    assert_eq!(windows(&mut f)[0]["border_tint"], "gold");
    tint(&mut f, json!({ "color": "#eb6f92", "ms": 60000 }));
    assert_eq!(
        windows(&mut f)[0]["border_tint"],
        "love",
        "love's colour reads back as love"
    );
    tint(&mut f, json!("#010203"));
    assert_eq!(windows(&mut f)[0]["border_tint"], "#010203");
    tint(&mut f, json!("none"));
    assert_eq!(windows(&mut f)[0]["border_tint"], Value::Null);
}

/// A `key_stream` connection on its own socket, with the fixture's dispatch in between reads.
struct KeyStream {
    sock: UnixStream,
    buf: Vec<u8>,
    dir: std::path::PathBuf,
}

impl KeyStream {
    fn open(f: &mut Fixture, name: &str) -> Self {
        Self::open_request(f, name, "key_stream")
    }

    /// A socket of its own, switched to `request`'s stream.
    fn open_request(f: &mut Fixture, name: &str, request: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("hecate-keys-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ipc.sock");
        crate::ipc::IpcServer::listen(f.hecate(), path.clone()).unwrap();
        let mut sock = UnixStream::connect(&path).unwrap();
        sock.set_nonblocking(true).unwrap();
        sock.write_all(format!("\"{request}\"\n").as_bytes()).unwrap();
        let mut stream = KeyStream {
            sock,
            buf: Vec::new(),
            dir,
        };
        assert_eq!(stream.next(f), Some(json!({"ok": {}})));
        stream
    }

    /// The next line, or None once `f` has dispatched a while with nothing arriving.
    fn next(&mut self, f: &mut Fixture) -> Option<Value> {
        for _ in 0..200 {
            f.dispatch();
            let mut chunk = [0u8; 65536];
            if let Ok(n) = self.sock.read(&mut chunk) {
                self.buf.extend_from_slice(&chunk[..n]);
            }
            if let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=pos).collect();
                return Some(serde_json::from_slice(&line).unwrap());
            }
        }
        None
    }
}

impl Drop for KeyStream {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.dir).ok();
    }
}

fn type_a(f: &mut Fixture) {
    use smithay::backend::input::{InputTime, KeyState};
    // xkb keycode: evdev 30 + 8.
    let a: u32 = 30 + 8;
    f.hecate()
        .handle_key(a.into(), KeyState::Pressed, InputTime::now());
    f.hecate()
        .handle_key(a.into(), KeyState::Released, InputTime::now());
}

/// R4 #2: `hecate msg keys` must not log the unlock password.
#[test]
fn key_stream_reports_nothing_while_locked() {
    let (mut f, _) = setup();
    let mut keys = KeyStream::open(&mut f, "locked");
    type_a(&mut f);
    let press = keys.next(&mut f).expect("a key report while unlocked");
    assert_eq!(press["keysym"], "a");
    assert_eq!(keys.next(&mut f).unwrap()["pressed"], false);

    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    for _ in 0..3 {
        type_a(&mut f);
    }
    assert_eq!(keys.next(&mut f), None, "no key report while locked");
}

/// R4 #18: a key held across the unlock (the password's last key, Enter) is not reported
/// when it is released after it; a key pressed after the unlock is.
#[test]
fn key_stream_does_not_report_the_release_of_a_key_pressed_while_locked() {
    use smithay::backend::input::{InputTime, KeyState};
    let (mut f, _) = setup();
    let mut keys = KeyStream::open(&mut f, "held");
    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());

    // Enter goes down on the lock and the lock lets go before it comes up.
    let enter: u32 = 28 + 8;
    f.hecate()
        .handle_key(enter.into(), KeyState::Pressed, InputTime::now());
    let lock = f.client(locker).state.session_lock.take().unwrap();
    lock.unlock_and_destroy();
    f.double_roundtrip(locker);
    assert!(!f.hecate().hecate.wm.is_locked());
    f.hecate()
        .handle_key(enter.into(), KeyState::Released, InputTime::now());
    assert_eq!(keys.next(&mut f), None, "no report of Enter's release");

    type_a(&mut f);
    assert_eq!(
        keys.next(&mut f).unwrap()["keysym"],
        "a",
        "unlocked keys are reported"
    );
    assert_eq!(keys.next(&mut f).unwrap()["pressed"], false);
}

/// The next `LockChanged` on an event stream, if one comes.
fn next_lock_changed(f: &mut Fixture, events: &mut KeyStream) -> Option<bool> {
    while let Some(e) = events.next(f) {
        if let Some(l) = e.get("LockChanged") {
            return l["locked"].as_bool();
        }
    }
    None
}

/// The session lock is announced on the event stream, whoever holds it, and is part of the full
/// state a stream starts with, so shells hide what must not show through the lock (R4 #4, #16).
#[test]
fn the_event_stream_says_when_the_session_locks_and_unlocks() {
    let (mut f, _) = setup();
    let mut events = KeyStream::open_request(&mut f, "lock-events", "event_stream");
    assert_eq!(
        next_lock_changed(&mut f, &mut events),
        Some(false),
        "the full state says unlocked"
    );

    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    assert_eq!(next_lock_changed(&mut f, &mut events), Some(true), "locked");

    // (A new listener replaces the server, and with it the first stream.)
    drop(events);
    let mut late = KeyStream::open_request(&mut f, "lock-events-late", "event_stream");
    assert_eq!(
        next_lock_changed(&mut f, &mut late),
        Some(true),
        "a stream opened while locked starts locked"
    );

    let lock = f.client(locker).state.session_lock.take().unwrap();
    lock.unlock_and_destroy();
    f.double_roundtrip(locker);
    // A stream that starts between two changes may hear `true` again first.
    let mut after = next_lock_changed(&mut f, &mut late);
    while after == Some(true) {
        after = next_lock_changed(&mut f, &mut late);
    }
    assert_eq!(after, Some(false), "unlocked");
}

/// The shell sleeps the computer on `LockChanged`, so it means what `locked` means to the lock
/// client: the desktop is off every screen.
#[test]
fn the_event_stream_says_locked_only_once_the_desktop_is_hidden() {
    let mut f = Fixture::new();
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    f.hecate()
        .virtual_output_add("screen", 1280, 720, 60_000)
        .unwrap();
    let app = f.add_client();
    f.map_window(app, (400, 300), RED, Some("app"));
    let mut events = KeyStream::open_request(&mut f, "lock-shown", "event_stream");
    assert_eq!(next_lock_changed(&mut f, &mut events), Some(false));

    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    assert!(!f.client(locker).state.session_locked);
    assert_eq!(
        next_lock_changed(&mut f, &mut events),
        None,
        "the desktop is still on the screen"
    );

    for _ in 0..2 {
        f.hecate().virtual_output_tick("screen", 1);
        f.double_roundtrip(locker);
    }
    assert!(f.client(locker).state.session_locked);
    assert_eq!(next_lock_changed(&mut f, &mut events), Some(true));
}

/// The next `CaptureSessionsChanged` on an event stream: how many sessions it lists.
fn next_captures(f: &mut Fixture, events: &mut KeyStream) -> Option<usize> {
    while let Some(e) = events.next(f) {
        if let Some(c) = e.get("CaptureSessionsChanged") {
            return c["sessions"].as_array().map(|a| a.len());
        }
    }
    None
}

/// P1a: the bar's capture dot follows `CaptureSessionsChanged`, which is in the full state.
#[test]
fn the_event_stream_says_who_is_capturing() {
    let mut f = Fixture::new();
    if !f.enable_rendering() {
        return;
    }
    f.add_output("headless-1", (400, 300));
    let id = f.add_client();
    f.double_roundtrip(id);
    let mut events = KeyStream::open_request(&mut f, "capture-events", "event_stream");
    assert_eq!(
        next_captures(&mut f, &mut events),
        Some(0),
        "the full state: none"
    );

    let o = f.client(id).output("headless-1");
    let session = f.client(id).state.capture_session_output(&o);
    f.double_roundtrip(id);
    // A stream that starts before the first diff may hear the empty list twice.
    let mut now = next_captures(&mut f, &mut events);
    while now == Some(0) {
        now = next_captures(&mut f, &mut events);
    }
    assert_eq!(now, Some(1), "one started");

    session.destroy();
    f.double_roundtrip(id);
    assert_eq!(next_captures(&mut f, &mut events), Some(0), "it ended");
}

/// R4 #2: nor the admin password typed into the polkit dialog.
#[test]
fn key_stream_reports_nothing_while_an_exclusive_layer_has_the_keyboard() {
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;

    let (mut f, id) = setup();
    let mut keys = KeyStream::open(&mut f, "polkit");
    let layer = f
        .client(id)
        .create_layer(None, Layer::Overlay, "hecate-shell:polkit");
    let surface = layer.surface.clone();
    layer.set_configure_props(super::client::LayerConfigureProps {
        size: Some((600, 400)),
        kb_interactivity: Some(KeyboardInteractivity::Exclusive),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color([0, 0, 255, 255]);
    layer.set_size(600, 400);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    assert!(f.hecate().keyboard_on_exclusive_layer());

    type_a(&mut f);
    assert_eq!(
        keys.next(&mut f),
        None,
        "no key report while the dialog has the keyboard"
    );

    // The dialog closes: keys are reported again.
    let layer = f.client(id).layer(&surface);
    layer.attach_null();
    layer.commit();
    f.double_roundtrip(id);
    assert!(!f.hecate().keyboard_on_exclusive_layer());
    type_a(&mut f);
    assert_eq!(keys.next(&mut f).expect("reported again")["keysym"], "a");
}

/// RG1 #2: the input activity stream says nothing of keys typed on the lock screen or into an
/// exclusive-keyboard layer surface (the polkit dialog), like `key_stream`; pointer use still
/// counts there, and keys count again once both are gone.
#[test]
fn input_activity_skips_keys_while_locked_or_an_exclusive_layer_has_the_keyboard() {
    use crate::ipc::activity::{Seen, THROTTLE};
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;

    let (mut f, id) = setup();
    let mut act = KeyStream::open_request(&mut f, "activity-private", "input_activity_stream");
    let here = f.hecate().hecate.pointer_location;
    let wait = || std::thread::sleep(THROTTLE + std::time::Duration::from_millis(20));

    // Locked: no keyboard, but the pointer still counts.
    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    f.hecate().note_input_activity(Seen::KeyPress, here);
    assert_eq!(act.next(&mut f), None, "no keyboard activity while locked");
    f.hecate().note_input_activity(Seen::PointerAction, here);
    assert_eq!(
        act.next(&mut f),
        Some(json!({"InputActivity": {"source": "pointer"}}))
    );
    let lock = f.client(locker).state.session_lock.take().unwrap();
    lock.unlock_and_destroy();
    f.double_roundtrip(locker);
    assert!(!f.hecate().hecate.wm.is_locked());

    // An exclusive-keyboard layer surface has the keyboard.
    let layer = f
        .client(id)
        .create_layer(None, Layer::Overlay, "hecate-shell:polkit");
    let surface = layer.surface.clone();
    layer.set_configure_props(super::client::LayerConfigureProps {
        size: Some((600, 400)),
        kb_interactivity: Some(KeyboardInteractivity::Exclusive),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color([0, 0, 255, 255]);
    layer.set_size(600, 400);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    assert!(f.hecate().keyboard_on_exclusive_layer());
    f.hecate().note_input_activity(Seen::KeyPress, here);
    assert_eq!(
        act.next(&mut f),
        None,
        "no keyboard activity while the dialog has the keyboard"
    );

    // Both gone: keys count again.
    let layer = f.client(id).layer(&surface);
    layer.attach_null();
    layer.commit();
    f.double_roundtrip(id);
    assert!(!f.hecate().keyboard_on_exclusive_layer());
    wait();
    f.hecate().note_input_activity(Seen::KeyPress, here);
    assert_eq!(
        act.next(&mut f),
        Some(json!({"InputActivity": {"source": "keyboard"}}))
    );
}

/// The next `CapsLockChanged` on an event stream, if one comes.
fn next_caps_lock(f: &mut Fixture, events: &mut KeyStream) -> Option<bool> {
    while let Some(e) = events.next(f) {
        if let Some(c) = e.get("CapsLockChanged") {
            return c["on"].as_bool();
        }
    }
    None
}

/// The login and the lock screen warn while Caps Lock is on, before the first key: the state is
/// in the full state, and it is told under the lock too. The key itself never is.
#[test]
fn the_event_stream_says_whether_caps_lock_is_on() {
    use smithay::backend::input::{InputTime, KeyState};
    let (mut f, _) = setup();
    let mut events = KeyStream::open_request(&mut f, "caps-events", "event_stream");
    assert_eq!(next_caps_lock(&mut f, &mut events), Some(false), "the full state");

    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    let caps: u32 = 58 + 8;
    let tap = |f: &mut Fixture| {
        for state in [KeyState::Pressed, KeyState::Released] {
            f.hecate().handle_key(caps.into(), state, InputTime::now());
        }
    };
    tap(&mut f);
    // A stream that starts before the first diff may hear `false` twice.
    let mut now = next_caps_lock(&mut f, &mut events);
    while now == Some(false) {
        now = next_caps_lock(&mut f, &mut events);
    }
    assert_eq!(now, Some(true), "on, under the lock");
    tap(&mut f);
    assert_eq!(next_caps_lock(&mut f, &mut events), Some(false), "off again");
}
