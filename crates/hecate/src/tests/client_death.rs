//! Focus changes while a killed client's objects are being destroyed.
//!
//! When a client goes away, libwayland destroys its objects one by one, in id order, and tells
//! the compositor about each. The client itself is already gone by then, but the objects still
//! to come look alive. A `wl_keyboard.enter` or `leave` that names one of those surfaces
//! panicked in wayland-backend, inside a C callback: the whole session aborted.
//!
//! So every test here arranges the ids: the object whose destruction moves the focus comes
//! first, the surface and the wl_keyboard after it. A failure aborts the test binary.
//!
//! The same goes for a protocol error posted from a `destroyed` handler or a destruction hook.

use smithay::backend::input::InputTime;
use smithay::reexports::wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;
use wayland_client::Proxy as _;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::protocol::{wl_pointer, wl_shm};

use super::client::{CaptureBuffer, Client, ClientId, KeyboardEvent, LayerConfigureProps};
use super::fixture::Fixture;
use crate::wm::WindowExt;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// One output and a bystander with a window: who gets the keyboard once the other app is dead.
fn setup() -> (Fixture, ClientId, WlSurface) {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let other = f.add_client();
    let window = f.map_window(other, (400, 300), BLUE, Some("other"));
    (f, other, window)
}

fn has_keyboard(f: &mut Fixture, id: ClientId, surface: &WlSurface) -> bool {
    let seat = f.client(id).state.seats.values().next().unwrap();
    seat.keyboard
        .as_ref()
        .and_then(|k| k.surface.as_ref())
        .is_some_and(|s| s == surface)
}

pub fn map_layer(f: &mut Fixture, id: ClientId, layer: Layer, keyboard: KeyboardInteractivity) -> WlSurface {
    let l = f.client(id).create_layer(None, layer, "test");
    let surface = l.surface.clone();
    l.set_configure_props(LayerConfigureProps {
        size: Some((600, 400)),
        kb_interactivity: Some(keyboard),
        ..Default::default()
    });
    l.commit();
    f.double_roundtrip(id);
    let l = f.client(id).layer(&surface);
    l.attach_color(RED);
    l.set_size(600, 400);
    l.ack_last_and_commit();
    f.double_roundtrip(id);
    surface
}

/// A window whose xdg_toplevel has a lower id than its wl_surface, as happens to any client
/// that has freed objects before (ids are reused).
fn map_window_with_reused_ids(f: &mut Fixture, id: ClientId) -> WlSurface {
    let state = &mut f.client(id).state;
    let spares: Vec<WlSurface> = (0..8).map(|_| state.create_surface()).collect();
    let surface = state.create_surface();
    for s in spares {
        s.destroy();
    }
    f.double_roundtrip(id);
    let window = f.client(id).state.create_window_on(surface.clone());
    assert!(
        window.xdg_toplevel.id().protocol_id() < surface.id().protocol_id(),
        "the toplevel is destroyed before its surface"
    );
    window.commit();
    f.double_roundtrip(id);
    let window = f.client(id).window(&surface);
    window.attach_color(RED);
    window.set_size(300, 200);
    window.ack_last_and_commit();
    f.double_roundtrip(id);
    surface
}

fn renew_keyboard(f: &mut Fixture, id: ClientId, focused: &WlSurface) {
    f.client(id).state.renew_keyboard_after(focused);
    f.double_roundtrip(id);
    assert!(has_keyboard(f, id, focused), "the app has the keyboard");
}

/// The bystander has the keyboard, on the client's side and on ours.
fn assert_focus_moved_to(f: &mut Fixture, other: ClientId, window: &WlSurface) {
    f.double_roundtrip(other);
    assert_eq!(f.windows().len(), 1, "the dead app's windows are gone");
    let left = f.windows()[0].clone();
    assert_eq!(f.focused(), Some(left.clone()));
    assert!(left.toplevel_surface().with_pending_state(|s| {
        s.states.contains(
            smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State::Activated,
        )
    }));
    assert!(has_keyboard(f, other, window));
}

#[test]
fn killing_the_focused_app_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let focused = map_window_with_reused_ids(&mut f, app);
    renew_keyboard(&mut f, app, &focused);

    f.kill_client(app);

    assert_focus_moved_to(&mut f, other, &window);
}

#[test]
fn killing_the_only_app_clears_the_focus() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let app = f.add_client();
    let focused = map_window_with_reused_ids(&mut f, app);
    renew_keyboard(&mut f, app, &focused);

    f.kill_client(app);

    assert!(f.windows().is_empty());
    assert_eq!(
        f.hecate().hecate.seat.get_keyboard().unwrap().current_focus(),
        None
    );
    // The next app gets the keyboard as usual.
    let next = f.add_client();
    let window = f.map_window(next, (300, 200), RED, Some("next"));
    assert!(has_keyboard(&mut f, next, &window));
}

/// The way a client was seen to die first: a protocol error.
#[test]
fn a_protocol_error_in_the_focused_app_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let focused = map_window_with_reused_ids(&mut f, app);
    renew_keyboard(&mut f, app, &focused);

    // A serial that was never sent is `xdg_surface.invalid_serial`.
    f.client(app).window(&focused).xdg_surface.ack_configure(u32::MAX);
    let dead = f.detach_client(app);
    dead.connection.flush().unwrap();
    for _ in 0..5 {
        f.dispatch();
    }

    assert_focus_moved_to(&mut f, other, &window);
    drop(dead);
}

/// The shell: its window goes first and its focused layer surface is still to come.
#[test]
fn killing_an_app_with_a_focused_layer_surface_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    f.map_window(app, (300, 200), RED, Some("app"));
    let layer = map_layer(&mut f, app, Layer::Top, KeyboardInteractivity::OnDemand);
    renew_keyboard(&mut f, app, &layer);

    f.kill_client(app);

    assert_focus_moved_to(&mut f, other, &window);
}

/// Destroying the first layer surface must not hand the keyboard to the second one of the same
/// dying client: `enter` names a dying surface as `leave` does.
#[test]
fn killing_an_app_with_exclusive_layer_surfaces_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let first = map_layer(&mut f, app, Layer::Overlay, KeyboardInteractivity::Exclusive);
    let server_first = f.hecate().hecate.seat.get_keyboard().unwrap().current_focus();
    let second = map_layer(&mut f, app, Layer::Overlay, KeyboardInteractivity::Exclusive);
    // A click on the first gives it the keyboard back.
    f.hecate().focus_layer_if_wanted(&server_first.unwrap());
    f.double_roundtrip(app);
    assert!(has_keyboard(&mut f, app, &first));
    f.client(app).state.renew_keyboard_after(&second);
    f.double_roundtrip(app);

    f.kill_client(app);

    assert_focus_moved_to(&mut f, other, &window);
}

/// The next window to focus after the first one's end is the dying app's other one.
#[test]
fn killing_an_app_with_two_windows_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let first = f.map_window(app, (300, 200), RED, Some("app"));
    let second = f.map_window(app, (300, 200), RED, Some("app"));
    let server_first = f.windows()[1].clone();
    f.hecate().focus_window(&server_first);
    f.double_roundtrip(app);
    assert!(has_keyboard(&mut f, app, &first));
    f.client(app).state.renew_keyboard_after(&second);
    f.double_roundtrip(app);

    f.kill_client(app);

    assert_focus_moved_to(&mut f, other, &window);
}

/// The dying app is not focused, but its second window is the most recently used one when its
/// first goes.
#[test]
fn killing_an_unfocused_app_leaves_the_keyboard_alone() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    f.map_window(app, (300, 200), RED, Some("app"));
    let second = f.map_window(app, (300, 200), RED, Some("app"));
    renew_keyboard(&mut f, app, &second);
    let launcher = map_layer(&mut f, other, Layer::Top, KeyboardInteractivity::OnDemand);
    assert!(has_keyboard(&mut f, other, &launcher));
    let _ = f.client(app).state.recent_keyboard_events(&second).count();

    f.kill_client(app);

    assert_focus_moved_to(&mut f, other, &window);
}

/// A menu's grab keeps the keyboard on a popup of the dying app.
#[test]
fn killing_an_app_with_an_open_menu_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let root = f.map_window(app, (300, 200), RED, Some("app"));
    f.client(app).state.use_ids_below(&root);
    let popup = f.client(app).state.create_popup(&root, Some(1));
    f.double_roundtrip(app);
    let state = &f.client(app).state;
    let (spbm, qh) = (state.spbm.clone().unwrap(), state.qh.clone());
    state
        .popups
        .iter()
        .find(|p| p.surface == popup)
        .unwrap()
        .map(&spbm, &qh);
    f.double_roundtrip(app);
    renew_keyboard(&mut f, app, &popup);

    f.kill_client(app);

    assert_focus_moved_to(&mut f, other, &window);
}

/// The focus grab object is destroyed before the surfaces it holds the keyboard on.
#[test]
fn killing_an_app_with_a_focus_grab_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let grab = f.client(app).state.focus_grab(&[]);
    let popup = f.map_window(app, (300, 200), RED, Some("popup"));
    f.map_window(app, (300, 200), RED, Some("app"));
    grab.add_surface(&popup);
    grab.commit();
    f.double_roundtrip(app);
    renew_keyboard(&mut f, app, &popup);

    f.kill_client(app);

    assert_focus_moved_to(&mut f, other, &window);
}

/// Nothing is lost for a client that lives on: closing its focused window still sends `leave`.
#[test]
fn a_living_client_still_gets_its_leave() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let focused = f.map_window(app, (300, 200), RED, Some("app"));
    assert!(has_keyboard(&mut f, app, &focused));
    let shown = f.windows()[0].clone();

    f.hecate().focus_window(&shown);
    f.double_roundtrip(app);
    f.double_roundtrip(other);

    assert!(
        f.client(app)
            .state
            .recent_keyboard_events(&focused)
            .any(|e| matches!(e, KeyboardEvent::Leave))
    );
    assert!(has_keyboard(&mut f, other, &window));
}

/// Hytale and its launcher: the window's icon is still there with its picture when the process
/// dies. The picture goes first, and Smithay's icon handler answered that with a protocol error to
/// the dying client.
#[test]
fn killing_an_app_that_kept_its_icon_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let focused = map_window_with_reused_ids(&mut f, app);
    let state = &mut f.client(app).state;
    state.use_ids_below(&focused);
    let shm = state.shm.as_ref().unwrap();
    let picture = CaptureBuffer::with_format(shm, &state.qh, 32, 32, wl_shm::Format::Argb8888);
    let manager: XdgToplevelIconManagerV1 = state.bind();
    let icon = manager.create_icon(&state.qh, ());
    assert!(
        picture.buffer.id().protocol_id() < icon.id().protocol_id(),
        "the picture is destroyed before the icon"
    );
    icon.add_buffer(&picture.buffer, 1);
    let toplevel = f.client(app).window(&focused).xdg_toplevel.clone();
    manager.set_icon(&toplevel, Some(&icon));
    focused.commit();
    f.double_roundtrip(app);

    f.kill_client(app);

    assert_focus_moved_to(&mut f, other, &window);
}

/// Put the pointer on the window in front, and give its app a new wl_pointer with a higher id
/// than the window's surface.
fn point_at_front(f: &mut Fixture, app: ClientId, surface: &WlSurface) {
    let front = f.focused().unwrap();
    let r = f.hecate().hecate.wm.window_rect(&front);
    let middle = (
        f64::from(r.loc.x + r.size.w / 2),
        f64::from(r.loc.y + r.size.h / 2),
    );
    f.hecate().warp_pointer(middle.into());
    f.client(app).state.renew_pointer_after(surface);
    f.double_roundtrip(app);
    assert!(
        f.hecate()
            .hecate
            .seat
            .get_pointer()
            .unwrap()
            .current_focus()
            .is_some()
    );
}

/// A game that holds the pointer.
#[test]
fn killing_an_app_with_a_locked_pointer_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let focused = map_window_with_reused_ids(&mut f, app);
    renew_keyboard(&mut f, app, &focused);
    point_at_front(&mut f, app, &focused);
    let lock = f.client(app).state.lock_pointer(&focused);
    f.double_roundtrip(app);
    assert_eq!(f.client(app).state.lock_events(&lock), [true]);

    f.kill_client(app);
    // The pointer is free again.
    f.hecate()
        .pointer_motion((5., 5.).into(), (5., 5.).into(), InputTime::now());

    assert_focus_moved_to(&mut f, other, &window);
}

/// Move the mouse `n` times: 28 bytes for the client under it each time.
fn wiggle(f: &mut Fixture, n: usize) {
    for i in 0..n {
        let by = if i % 2 == 0 { 1. } else { -1. };
        f.hecate()
            .pointer_motion((by, 0.).into(), (by, 0.).into(), InputTime::now());
        if i % 64 == 0 {
            f.dispatch();
        }
    }
    f.dispatch();
}

/// Let a detached client read all it was sent. Returns the mouse moves among it.
fn catch_up(f: &mut Fixture, client: &mut Client) -> usize {
    client.state.pointer_events.clear();
    for _ in 0..200 {
        client.dispatch();
        f.dispatch();
    }
    let moves = client.state.pointer_events.iter();
    moves
        .filter(|e| matches!(e, wl_pointer::Event::Motion { .. }))
        .count()
}

/// A game that is busy for 20 s with a mouse that reports 1000 times a second (libwayland
/// allows it a third of a second by itself).
#[test]
fn an_app_that_reads_the_mouse_late_gets_every_move() {
    let (mut f, _, _) = setup();
    let app = f.add_client();
    let focused = map_window_with_reused_ids(&mut f, app);
    point_at_front(&mut f, app, &focused);

    let mut busy = f.detach_client(app);
    wiggle(&mut f, 20_000);

    assert_eq!(catch_up(&mut f, &mut busy), 20_000);
    assert_eq!(f.windows().len(), 2, "the app is still there");
}

/// What it leaves unread is limited, so a client that never reads can't fill the memory: it is
/// dropped, and the others stay.
#[test]
fn killing_an_app_that_stopped_reading_the_mouse_moves_the_focus() {
    let (mut f, other, window) = setup();
    let app = f.add_client();
    let focused = map_window_with_reused_ids(&mut f, app);
    renew_keyboard(&mut f, app, &focused);
    point_at_front(&mut f, app, &focused);

    let stuck = f.detach_client(app);
    let unread = crate::state::MAX_UNREAD_EVENTS;
    wiggle(&mut f, unread / 28 + 20_000);
    assert!(
        f.windows().len() == 2,
        "libwayland drops it once its socket moves again"
    );
    drop(stuck);
    for _ in 0..5 {
        f.dispatch();
    }

    assert_focus_moved_to(&mut f, other, &window);
}
