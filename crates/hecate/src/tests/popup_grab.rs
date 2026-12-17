//! xdg_popup grabs never take the keyboard from the lock screen or the polkit dialog (R4 #1).

use smithay::backend::input::{InputTime, KeyState};
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::{ClientId, KeyboardEvent, LayerConfigureProps};
use super::fixture::Fixture;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
/// xkb keycode of `a` (evdev 30 + 8).
const KEY_A: u32 = 30 + 8;

/// One output and an app with a focused window.
fn app() -> (Fixture, ClientId, WlSurface) {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let app = f.add_client();
    let window = f.map_window(app, (400, 300), RED, Some("app"));
    (f, app, window)
}

/// A second client takes the session lock with a surface on every output.
fn lock(f: &mut Fixture) -> ClientId {
    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    f.double_roundtrip(locker);
    assert!(f.client(locker).state.session_locked);
    locker
}

/// A second client maps an exclusive-keyboard overlay, the way the polkit dialog does.
fn polkit(f: &mut Fixture) -> (ClientId, WlSurface) {
    let id = f.add_client();
    let layer = f
        .client(id)
        .create_layer(None, Layer::Overlay, "hecate-shell:polkit");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((600, 400)),
        kb_interactivity: Some(KeyboardInteractivity::Exclusive),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color(BLUE);
    layer.set_size(600, 400);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    (id, surface)
}

/// `app` opens a popup on `window` and asks for a grab, then maps it.
fn grabbing_popup(f: &mut Fixture, app: ClientId, window: &WlSurface) -> WlSurface {
    let popup = f.client(app).state.create_popup(window, Some(1));
    f.double_roundtrip(app);
    let state = &f.client(app).state;
    let (spbm, qh) = (state.spbm.clone().unwrap(), state.qh.clone());
    let p = state.popups.iter().find(|p| p.surface == popup).unwrap();
    if !p.done {
        p.map(&spbm, &qh);
    }
    f.double_roundtrip(app);
    popup
}

fn type_keys(f: &mut Fixture, n: usize) {
    for _ in 0..n {
        f.hecate()
            .handle_key(KEY_A.into(), KeyState::Pressed, InputTime::now());
        f.hecate()
            .handle_key(KEY_A.into(), KeyState::Released, InputTime::now());
    }
}

fn key_events(f: &mut Fixture, id: ClientId, surface: &WlSurface) -> usize {
    f.client(id)
        .state
        .recent_keyboard_events(surface)
        .filter(|e| matches!(e, KeyboardEvent::Key { .. }))
        .count()
}

fn has_keyboard(f: &mut Fixture, id: ClientId, surface: &WlSurface) -> bool {
    let seat = f.client(id).state.seats.values().next().unwrap();
    seat.keyboard
        .as_ref()
        .and_then(|k| k.surface.as_ref())
        .is_some_and(|s| s == surface)
}

/// Every lock surface of `locker`, client side.
fn lock_surfaces(f: &mut Fixture, locker: ClientId) -> Vec<WlSurface> {
    f.client(locker)
        .state
        .lock_surfaces
        .iter()
        .map(|(_, s, _)| s.clone())
        .collect()
}

#[test]
fn a_popup_grab_while_locked_does_not_take_the_keyboard_from_the_lock() {
    let (mut f, app, window) = app();
    let locker = lock(&mut f);
    let lock_surface = lock_surfaces(&mut f, locker).remove(0);
    assert!(has_keyboard(&mut f, locker, &lock_surface));

    let popup = grabbing_popup(&mut f, app, &window);
    f.double_roundtrip(locker);

    assert!(
        f.client(app).state.popup(&popup).done,
        "the grabbing popup is dismissed"
    );
    assert!(
        has_keyboard(&mut f, locker, &lock_surface),
        "the lock surface keeps the keyboard"
    );
    type_keys(&mut f, 3);
    f.double_roundtrip(app);
    f.double_roundtrip(locker);
    assert_eq!(key_events(&mut f, app, &popup), 0, "no key reaches the popup");
    assert_eq!(key_events(&mut f, app, &window), 0, "no key reaches the window");
    assert_eq!(
        key_events(&mut f, locker, &lock_surface),
        6,
        "every key reaches the lock"
    );
}

#[test]
fn a_menu_open_when_the_session_locks_loses_the_keyboard_to_the_lock() {
    let (mut f, app, window) = app();
    let popup = grabbing_popup(&mut f, app, &window);
    assert!(!f.client(app).state.popup(&popup).done, "granted while unlocked");
    assert!(has_keyboard(&mut f, app, &popup), "the menu has the keyboard");
    assert!(f.hecate().hecate.seat.get_keyboard().unwrap().is_grabbed());

    let locker = lock(&mut f);
    f.double_roundtrip(app);
    let lock_surface = lock_surfaces(&mut f, locker).remove(0);

    assert!(f.client(app).state.popup(&popup).done, "the menu is dismissed");
    assert!(!f.hecate().hecate.seat.get_keyboard().unwrap().is_grabbed());
    assert!(
        has_keyboard(&mut f, locker, &lock_surface),
        "the lock surface has the keyboard"
    );
    let _ = f.client(app).state.recent_keyboard_events(&popup).count();
    type_keys(&mut f, 3);
    f.double_roundtrip(app);
    f.double_roundtrip(locker);
    assert_eq!(key_events(&mut f, app, &popup), 0);
    assert_eq!(key_events(&mut f, locker, &lock_surface), 6);
}

#[test]
fn a_popup_grab_does_not_take_the_keyboard_from_the_polkit_dialog() {
    let (mut f, app, window) = app();
    let (polkit, dialog) = polkit(&mut f);
    assert!(has_keyboard(&mut f, polkit, &dialog));

    let popup = grabbing_popup(&mut f, app, &window);
    f.double_roundtrip(polkit);

    assert!(
        f.client(app).state.popup(&popup).done,
        "the grabbing popup is dismissed"
    );
    assert!(
        has_keyboard(&mut f, polkit, &dialog),
        "the dialog keeps the keyboard"
    );
    type_keys(&mut f, 2);
    f.double_roundtrip(app);
    f.double_roundtrip(polkit);
    assert_eq!(key_events(&mut f, app, &popup), 0);
    assert_eq!(key_events(&mut f, polkit, &dialog), 4);
}

#[test]
fn a_menu_open_when_the_polkit_dialog_maps_loses_the_keyboard_to_it() {
    let (mut f, app, window) = app();
    let popup = grabbing_popup(&mut f, app, &window);
    assert!(has_keyboard(&mut f, app, &popup));

    let (polkit, dialog) = polkit(&mut f);
    f.double_roundtrip(app);

    assert!(f.client(app).state.popup(&popup).done, "the menu is dismissed");
    assert!(
        has_keyboard(&mut f, polkit, &dialog),
        "the dialog has the keyboard"
    );
}

#[test]
fn a_client_with_no_focus_cannot_grab() {
    let (mut f, app, window) = app();
    // Another app's window takes the keyboard; the pointer is over neither.
    let other = f.add_client();
    let other_window = f.map_window(other, (400, 300), RED, Some("other"));
    assert!(has_keyboard(&mut f, other, &other_window));

    let popup = grabbing_popup(&mut f, app, &window);
    f.double_roundtrip(other);

    assert!(f.client(app).state.popup(&popup).done, "refused");
    assert!(
        has_keyboard(&mut f, other, &other_window),
        "the focused app keeps the keyboard"
    );
}

/// hecate-shell's bar swaps its hover window by asking for the new grabbing popup before the
/// old one is destroyed (iced_exwlshell destroys surfaces at the end of its loop turn). Smithay
/// calls that `not_the_topmost_popup` and kills the client; hecate ends the old grab instead.
#[test]
fn a_sibling_grabbing_popup_replaces_the_grab_instead_of_killing_the_client() {
    let (mut f, app, window) = app();
    let first = grabbing_popup(&mut f, app, &window);
    assert!(!f.client(app).state.popup(&first).done, "granted");

    // a second grabbing popup on the window, while the first still has the grab
    let second = grabbing_popup(&mut f, app, &window);

    assert!(
        f.client(app).state.popup(&first).done,
        "the old grab's popup is dismissed"
    );
    assert!(
        !f.client(app).state.popup(&second).done,
        "the new popup has the grab"
    );
    assert!(has_keyboard(&mut f, app, &second), "and the keyboard");
}
