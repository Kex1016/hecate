//! `chord`: a keybind editor reads one key combination, and only that.

use serde_json::{Value, json};
use smithay::backend::input::KeyState;

use super::client::ClientId;
use super::fixture::Fixture;
use super::shortcuts::{Conn, chord, key, keys_seen, listen};

const RED: [u8; 4] = [255, 0, 0, 255];
// xkb keycodes: evdev + 8.
const ESC: u32 = 1 + 8;
const TWO: u32 = 3 + 8;
const CTRL: u32 = 29 + 8;
const A: u32 = 30 + 8;
const P: u32 = 25 + 8;
const SUPER: u32 = 125 + 8;

type Surface = wayland_client::protocol::wl_surface::WlSurface;

fn setup(name: &str) -> (Fixture, ClientId, Surface, Conn, std::path::PathBuf) {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let surface = f.map_window(id, (400, 300), RED, Some("app"));
    let path = listen(&mut f, name);
    let editor = Conn::open(&mut f, &path);
    let _ = keys_seen(&mut f, id, &surface);
    (f, id, surface, editor, path)
}

/// Send `chord` and see that it waits.
fn wait(f: &mut Fixture, c: &mut Conn) {
    c.send(json!("chord"));
    assert_eq!(c.next(f), None, "it waits");
}

fn keys(combo: &str) -> Value {
    json!({"ok": {"chord": {"keys": combo}}})
}

fn ended(how: &str) -> Value {
    json!({"ok": {"chord": how}})
}

fn active_workspace(f: &mut Fixture) -> u64 {
    let wm = &f.hecate().hecate.wm;
    wm.active_workspace_id(wm.outputs().next().unwrap())
}

/// Give a surface of `id`'s the keyboard to itself, as a password dialog does.
fn dialog(f: &mut Fixture, id: ClientId) -> Surface {
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;

    let layer = f.client(id).create_layer(None, Layer::Overlay, "dialog");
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
    surface
}

#[test]
fn it_reads_a_bound_combination_without_firing_it() {
    let (mut f, id, surface, mut editor, _) = setup("chord-read");
    let before = active_workspace(&mut f);
    wait(&mut f, &mut editor);
    key(&mut f, SUPER, KeyState::Pressed);
    key(&mut f, TWO, KeyState::Pressed);
    key(&mut f, TWO, KeyState::Released);
    assert_eq!(editor.next(&mut f), None, "not before every key is up");
    key(&mut f, SUPER, KeyState::Released);
    assert_eq!(editor.next(&mut f), Some(keys("Mod+2")));
    assert_eq!(active_workspace(&mut f), before, "the bind did not fire");
    assert_eq!(keys_seen(&mut f, id, &surface), Vec::<u32>::new());

    // one combination only: the next is the bind's again, and typing is the window's
    chord(&mut f, &[SUPER, TWO]);
    assert_ne!(active_workspace(&mut f), before);
    assert_eq!(editor.next(&mut f), None);
}

#[test]
fn modifiers_alone_are_not_a_combination() {
    let (mut f, _, _, mut editor, _) = setup("chord-mods");
    wait(&mut f, &mut editor);
    chord(&mut f, &[SUPER]);
    chord(&mut f, &[CTRL, SUPER]);
    assert_eq!(editor.next(&mut f), None);
    chord(&mut f, &[CTRL, P]);
    assert_eq!(editor.next(&mut f), Some(keys("Ctrl+p")));
}

#[test]
fn keys_held_from_before_do_not_count() {
    let (mut f, id, surface, mut editor, _) = setup("chord-held");
    key(&mut f, A, KeyState::Pressed);
    key(&mut f, CTRL, KeyState::Pressed);
    let _ = keys_seen(&mut f, id, &surface);
    wait(&mut f, &mut editor);
    chord(&mut f, &[P]);
    assert_eq!(editor.next(&mut f), Some(keys("p")), "without the Ctrl");
    key(&mut f, A, KeyState::Released);
    key(&mut f, CTRL, KeyState::Released);
    assert_eq!(
        keys_seen(&mut f, id, &surface),
        [A - 8, CTRL - 8],
        "the window saw them go down, so it sees them come up"
    );

    // let go and pressed again, it counts
    key(&mut f, CTRL, KeyState::Pressed);
    wait(&mut f, &mut editor);
    key(&mut f, CTRL, KeyState::Released);
    chord(&mut f, &[CTRL, P]);
    assert_eq!(editor.next(&mut f), Some(keys("Ctrl+p")));
}

#[test]
fn escape_alone_cancels() {
    let (mut f, id, surface, mut editor, _) = setup("chord-esc");
    wait(&mut f, &mut editor);
    chord(&mut f, &[SUPER, ESC]);
    assert_eq!(editor.next(&mut f), Some(keys("Mod+Escape")));
    wait(&mut f, &mut editor);
    chord(&mut f, &[ESC]);
    assert_eq!(editor.next(&mut f), Some(ended("cancelled")));
    assert_eq!(keys_seen(&mut f, id, &surface), Vec::<u32>::new());
}

#[test]
fn never_under_the_lock() {
    let (mut f, _, _, mut editor, _) = setup("chord-lock");
    wait(&mut f, &mut editor);
    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    assert_eq!(editor.next(&mut f), Some(ended("interrupted")));
    let refused = editor.request(&mut f, json!("chord"));
    assert_eq!(refused, json!({"error": "the session is locked"}));
    chord(&mut f, &[P]);
    assert_eq!(editor.next(&mut f), None);
}

#[test]
fn a_dialog_that_takes_the_keyboard_ends_it() {
    let (mut f, id, _, mut editor, _) = setup("chord-dialog");
    wait(&mut f, &mut editor);
    key(&mut f, CTRL, KeyState::Pressed);
    let password = dialog(&mut f, id);
    key(&mut f, P, KeyState::Pressed);
    key(&mut f, P, KeyState::Released);
    key(&mut f, CTRL, KeyState::Released);
    assert_eq!(editor.next(&mut f), Some(ended("interrupted")));
    let seen = keys_seen(&mut f, id, &password);
    assert!(seen.contains(&(P - 8)), "typed into the dialog: {seen:?}");
    assert!(
        !seen.contains(&(CTRL - 8)),
        "its press was read, so nobody gets its release"
    );
}

#[test]
fn one_at_a_time_and_the_stream_says_so() {
    let (mut f, id, surface, mut editor, path) = setup("chord-one");
    let mut bar = Conn::open(&mut f, &path);
    assert_eq!(bar.request(&mut f, json!("event_stream")), json!({"ok": {}}));
    let mut told = Vec::new();
    let mut news = |f: &mut Fixture, bar: &mut Conn| {
        told.clear();
        while let Some(e) = bar.next(f) {
            if let Some(c) = e.get("ChordChanged") {
                told.push(c.clone());
            }
        }
        told.clone()
    };
    let me = std::process::id();
    let idle = json!({"waiting": false, "pid": null});
    assert_eq!(
        news(&mut f, &mut bar),
        std::slice::from_ref(&idle),
        "part of the full state"
    );

    wait(&mut f, &mut editor);
    assert_eq!(news(&mut f, &mut bar), [json!({"waiting": true, "pid": me})]);
    let mut second = Conn::open(&mut f, &path);
    let refused = second.request(&mut f, json!("chord"));
    assert_eq!(
        refused,
        json!({"error": "another program is already waiting for keys"})
    );

    // the editor closes: the keys are the window's again
    drop(editor);
    assert_eq!(news(&mut f, &mut bar), [idle]);
    chord(&mut f, &[P]);
    assert!(keys_seen(&mut f, id, &surface).contains(&(P - 8)));
}

#[test]
fn it_gives_up() {
    let (mut f, id, surface, mut editor, _) = setup("chord-time");
    wait(&mut f, &mut editor);
    let serial = f.hecate().hecate.ipc.as_ref().unwrap().chord_serial;
    f.hecate().chord_timeout(serial - 1);
    assert_eq!(editor.next(&mut f), None, "an older request's timer does nothing");
    key(&mut f, P, KeyState::Pressed);
    f.hecate().chord_timeout(serial);
    assert_eq!(editor.next(&mut f), Some(ended("timed_out")));
    key(&mut f, P, KeyState::Released);
    assert_eq!(
        keys_seen(&mut f, id, &surface),
        Vec::<u32>::new(),
        "no stray release"
    );
    chord(&mut f, &[A]);
    assert_eq!(keys_seen(&mut f, id, &surface), [A - 8, A - 8]);
}

#[test]
fn bind_layers_lists_the_losers() {
    let mut f = Fixture::with_toml("[shell_binds]\n\"Mod+Q\" = \"kill\"\n[binds]\n\"Mod+Q\" = \"none\"\n");
    let path = listen(&mut f, "chord-layers");
    let mut c = Conn::open(&mut f, &path);
    let all = c.request(&mut f, json!({"bind_layers": {}}))["ok"].clone();
    assert_eq!(all["mod_key"], "Super");
    let q: Vec<_> = all["layers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["key"] == "Mod+q")
        .map(|b| (b["source"].clone(), b["action"].clone(), b["active"].clone()))
        .collect();
    assert_eq!(
        q,
        [
            (json!("base"), json!("close"), json!(false)),
            (json!("shell"), json!("kill"), json!(false)),
            (json!("config"), json!("none"), json!(true)),
        ]
    );
    assert!(!all["mouse"].as_array().unwrap().is_empty());
    let resolved = c.request(&mut f, json!("binds"))["ok"].clone();
    assert!(resolved.as_array().unwrap().iter().all(|b| b["key"] != "Mod+q"));
}
