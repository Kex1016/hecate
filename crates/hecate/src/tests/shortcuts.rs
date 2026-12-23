//! Client shortcuts (`shortcuts register`), as the GlobalShortcuts portal uses them: the
//! registering connection gets its shortcuts' presses and releases and nothing else.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

use serde_json::{Value, json};
use smithay::backend::input::{InputTime, KeyState};

use super::client::KeyboardEvent;
use super::fixture::Fixture;

const RED: [u8; 4] = [255, 0, 0, 255];
// xkb keycodes: evdev + 8.
const CTRL: u32 = 29 + 8;
const ALT: u32 = 56 + 8;
const P: u32 = 25 + 8;
const A: u32 = 30 + 8;
// Pause: F13's keycode reads as XF86Tools in xkb's evdev keymap.
const PAUSE: u32 = 119 + 8;

/// A connection on a socket of its own, read between the fixture's dispatches.
pub(super) struct Conn {
    sock: UnixStream,
    buf: Vec<u8>,
}

pub(super) fn listen(f: &mut Fixture, name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("hecate-shortcuts-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ipc.sock");
    crate::ipc::IpcServer::listen(f.hecate(), path.clone()).unwrap();
    path
}

impl Conn {
    pub(super) fn open(f: &mut Fixture, path: &std::path::Path) -> Self {
        let sock = UnixStream::connect(path).unwrap();
        sock.set_nonblocking(true).unwrap();
        f.dispatch();
        Conn {
            sock,
            buf: Vec::new(),
        }
    }

    pub(super) fn send(&mut self, v: Value) {
        self.sock.write_all(format!("{v}\n").as_bytes()).unwrap();
    }

    /// The next line, or None once `f` has dispatched a while with nothing arriving.
    pub(super) fn next(&mut self, f: &mut Fixture) -> Option<Value> {
        for _ in 0..100 {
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

    pub(super) fn request(&mut self, f: &mut Fixture, v: Value) -> Value {
        self.send(v);
        self.next(f).expect("a reply")
    }

    fn register(&mut self, f: &mut Fixture, owner: &str, shortcuts: Value) -> Value {
        self.request(
            f,
            json!({"shortcuts": {"register": {"owner": owner, "shortcuts": shortcuts}}}),
        )
    }
}

pub(super) fn key(f: &mut Fixture, code: u32, state: KeyState) {
    f.hecate().handle_key(code.into(), state, InputTime::now());
}

pub(super) fn chord(f: &mut Fixture, codes: &[u32]) {
    for c in codes {
        key(f, *c, KeyState::Pressed);
    }
    for c in codes.iter().rev() {
        key(f, *c, KeyState::Released);
    }
}

fn shortcut(v: &Value) -> (&str, bool) {
    let e = &v["Shortcut"];
    (e["id"].as_str().unwrap(), e["pressed"].as_bool().unwrap())
}

pub(super) fn keys_seen(
    f: &mut Fixture,
    id: super::client::ClientId,
    s: &wayland_client::protocol::wl_surface::WlSurface,
) -> Vec<u32> {
    f.double_roundtrip(id);
    f.client(id)
        .state
        .recent_keyboard_events(s)
        .filter_map(|e| match e {
            KeyboardEvent::Key { key, .. } => Some(*key),
            _ => None,
        })
        .collect()
}

#[test]
fn the_owner_gets_press_and_release_and_the_app_gets_nothing() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let surface = f.map_window(id, (400, 300), RED, Some("app"));
    let path = listen(&mut f, "owner");
    let mut portal = Conn::open(&mut f, &path);
    let mut other = Conn::open(&mut f, &path);
    assert_eq!(other.request(&mut f, json!("event_stream")), json!({"ok": {}}));
    while other.next(&mut f).is_some() {}

    let reply = portal.register(
        &mut f,
        "/org/freedesktop/portal/desktop/session/1_42/obs",
        json!([
            {"id": "record", "key": "Ctrl+Alt+P", "description": "Start recording"},
            {"id": "typing", "key": "a"},
        ]),
    );
    let results = &reply["ok"];
    assert_eq!(
        results[0],
        json!({"id": "record", "key": "Ctrl+Alt+p", "error": null})
    );
    assert!(results[1]["error"].as_str().unwrap().contains("typing key"));
    let _ = keys_seen(&mut f, id, &surface);

    key(&mut f, CTRL, KeyState::Pressed);
    key(&mut f, ALT, KeyState::Pressed);
    key(&mut f, P, KeyState::Pressed);
    let down = portal.next(&mut f).expect("the press");
    assert_eq!(shortcut(&down), ("record", true));
    assert!(down["Shortcut"]["time"].as_u64().unwrap() > 0);
    // Modifiers up first: the release still belongs to the shortcut.
    key(&mut f, ALT, KeyState::Released);
    key(&mut f, CTRL, KeyState::Released);
    key(&mut f, P, KeyState::Released);
    assert_eq!(
        shortcut(&portal.next(&mut f).expect("the release")),
        ("record", false)
    );
    let seen = keys_seen(&mut f, id, &surface);
    assert!(!seen.contains(&(P - 8)), "the app never saw P: {seen:?}");

    // Other keys reach the app and nobody else.
    chord(&mut f, &[A]);
    chord(&mut f, &[CTRL, P]);
    assert_eq!(portal.next(&mut f), None, "nothing but the shortcut");
    assert!(keys_seen(&mut f, id, &surface).contains(&(A - 8)));
    // The event stream of another connection never carries shortcuts.
    while let Some(e) = other.next(&mut f) {
        assert!(e.get("Shortcut").is_none(), "{e}");
    }

    // Listed for every connection, with the registering process.
    let list = other.request(&mut f, json!({"shortcuts": "list"}));
    let list = list["ok"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["description"], "Start recording");
    assert_eq!(list[0]["pid"], json!(std::process::id()));
    // `binds` shows it too, so cheat sheets do.
    let binds = other.request(&mut f, json!("binds"));
    assert!(
        binds["ok"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["source"] == "client" && b["key"] == "Ctrl+Alt+p"),
        "{binds}"
    );
}

#[test]
fn config_binds_keep_their_keys_and_win_later() {
    let mut f = Fixture::with_toml("[binds]\n\"Ctrl+Alt+K\" = \"toggle_show_desktop\"\n");
    f.add_output("headless-1", (1920, 1080));
    let path = listen(&mut f, "binds");
    let mut portal = Conn::open(&mut f, &path);
    let r = portal.register(&mut f, "s", json!([{"id": "k", "key": "Ctrl+Alt+k"}]));
    assert_eq!(r["ok"][0]["error"], "Ctrl+Alt+k is a config bind");
    let r = portal.register(&mut f, "s", json!([{"id": "p", "key": "Ctrl+Alt+p"}]));
    assert!(r["ok"][0]["error"].is_null());

    // A bind for the same keys arrives later: it wins, and the shortcut is shown shadowed.
    f.hecate()
        .set_override("binds", json!({"Ctrl+Alt+P": "toggle_show_desktop"}))
        .unwrap();
    chord(&mut f, &[CTRL, ALT, P]);
    assert!(f.hecate().hecate.wm.show_desktop, "the bind fired");
    assert_eq!(portal.next(&mut f), None);
    let list = portal.request(&mut f, json!({"shortcuts": "list"}));
    assert_eq!(list["ok"][0]["shadowed"], true);
}

#[test]
fn nothing_while_locked_and_a_held_shortcut_lets_go_at_the_lock() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let path = listen(&mut f, "lock");
    let mut portal = Conn::open(&mut f, &path);
    portal.register(&mut f, "s", json!([{"id": "ptt", "key": "Pause"}]));

    // Push-to-talk held when the session locks: released at once, not when the key comes up.
    key(&mut f, PAUSE, KeyState::Pressed);
    assert_eq!(shortcut(&portal.next(&mut f).unwrap()), ("ptt", true));
    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    assert_eq!(
        shortcut(&portal.next(&mut f).expect("released by the lock")),
        ("ptt", false)
    );
    key(&mut f, PAUSE, KeyState::Released);
    assert_eq!(portal.next(&mut f), None, "the key's own release is swallowed");

    // Pressed on the lock screen: nothing.
    chord(&mut f, &[PAUSE]);
    assert_eq!(portal.next(&mut f), None);

    let lock = f.client(locker).state.session_lock.take().unwrap();
    lock.unlock_and_destroy();
    f.double_roundtrip(locker);
    chord(&mut f, &[PAUSE]);
    assert_eq!(shortcut(&portal.next(&mut f).unwrap()), ("ptt", true));
    assert_eq!(shortcut(&portal.next(&mut f).unwrap()), ("ptt", false));
}

#[test]
fn nothing_while_a_dialog_has_the_keyboard_or_shortcuts_are_inhibited() {
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;

    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, Some("app"));
    let path = listen(&mut f, "dialog");
    let mut portal = Conn::open(&mut f, &path);
    portal.register(&mut f, "s", json!([{"id": "ptt", "key": "Pause"}]));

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
    chord(&mut f, &[PAUSE]);
    assert_eq!(portal.next(&mut f), None, "the dialog has the keyboard");

    let layer = f.client(id).layer(&surface);
    layer.attach_null();
    layer.commit();
    f.double_roundtrip(id);
    // `toggle_keybinds` off: shortcuts are off too.
    f.hecate().hecate.keybinds_enabled = false;
    chord(&mut f, &[PAUSE]);
    assert_eq!(portal.next(&mut f), None);
    f.hecate().hecate.keybinds_enabled = true;
    chord(&mut f, &[PAUSE]);
    assert_eq!(shortcut(&portal.next(&mut f).unwrap()), ("ptt", true));
}

#[test]
fn shortcuts_go_with_their_connection() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let surface = f.map_window(id, (400, 300), RED, Some("app"));
    let path = listen(&mut f, "close");
    let mut portal = Conn::open(&mut f, &path);
    portal.register(&mut f, "s", json!([{"id": "ptt", "key": "Pause"}]));
    let mut second = Conn::open(&mut f, &path);
    let r = second.register(&mut f, "t", json!([{"id": "x", "key": "Pause"}]));
    assert_eq!(r["ok"][0]["error"], "Pause is already s's shortcut");

    drop(portal);
    for _ in 0..5 {
        f.dispatch();
    }
    let list = second.request(&mut f, json!({"shortcuts": "list"}));
    assert_eq!(list["ok"], json!([]));
    let _ = keys_seen(&mut f, id, &surface);
    chord(&mut f, &[PAUSE]);
    assert!(
        keys_seen(&mut f, id, &surface).contains(&(PAUSE - 8)),
        "Pause is the app's again"
    );
    // And free for another client.
    let r = second.register(&mut f, "t", json!([{"id": "x", "key": "Pause"}]));
    assert!(r["ok"][0]["error"].is_null());
    assert_eq!(
        second.request(&mut f, json!({"shortcuts": {"unregister": {}}})),
        json!({"ok": {}})
    );
    assert_eq!(
        second.request(&mut f, json!({"shortcuts": "list"}))["ok"],
        json!([])
    );
}
