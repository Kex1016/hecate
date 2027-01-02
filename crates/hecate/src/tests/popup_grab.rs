//! Grabs (xdg_popup, focus, input method) never take the keyboard from the lock screen or the polkit dialog (R4 #1).

use smithay::backend::input::{InputTime, KeyState};
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2;
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_manager_v2::ZwpInputMethodManagerV2;
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_v2::ZwpInputMethodV2;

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
    exclusive_overlay(f, "hecate-shell:polkit")
}

fn exclusive_overlay(f: &mut Fixture, namespace: &str) -> (ClientId, WlSurface) {
    let id = f.add_client();
    let layer = f.client(id).create_layer(None, Layer::Overlay, namespace);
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

/// A focus grab (hyprland_focus_grab_v1) under the lock, its keys typed before the end of the same
/// pass of the event loop, when nothing has put the keyboard back yet.
#[test]
fn a_focus_grab_while_locked_does_not_take_the_keyboard_from_the_lock() {
    let (mut f, app, window) = app();
    let locker = lock(&mut f);
    let lock_surface = lock_surfaces(&mut f, locker).remove(0);
    assert!(has_keyboard(&mut f, locker, &lock_surface));

    let grab = f.client(app).state.focus_grab(&[&window]);
    f.client(app).send_sync();
    f.dispatch_mid_pass();
    type_keys(&mut f, 3);
    f.double_roundtrip(app);
    f.double_roundtrip(locker);

    assert!(
        f.client(app).state.focus_grabs_cleared.contains(&grab),
        "the app hears that it has no grab"
    );
    assert!(!f.hecate().hecate.focus_grab_state.is_active());
    assert_eq!(key_events(&mut f, app, &window), 0, "no key reaches the app");
    assert_eq!(
        key_events(&mut f, locker, &lock_surface),
        6,
        "every key reaches the lock"
    );
}

/// The lock screen's program is gone and the session stays locked: nobody gets the keys.
#[test]
fn a_focus_grab_gets_no_keys_while_locked_without_a_lock_screen() {
    let (mut f, app, window) = app();
    let locker = lock(&mut f);
    f.kill_client(locker);
    f.double_roundtrip(app);
    assert!(f.hecate().hecate.wm.is_locked());

    f.client(app).state.focus_grab(&[&window]);
    f.double_roundtrip(app);
    type_keys(&mut f, 3);
    f.double_roundtrip(app);
    assert_eq!(key_events(&mut f, app, &window), 0);
}

#[test]
fn a_focus_grab_active_when_the_session_locks_ends() {
    let (mut f, app, window) = app();
    let grab = f.client(app).state.focus_grab(&[&window]);
    f.double_roundtrip(app);
    assert!(f.hecate().hecate.focus_grab_state.is_active());

    let locker = lock(&mut f);
    f.double_roundtrip(app);
    let lock_surface = lock_surfaces(&mut f, locker).remove(0);
    assert_eq!(f.client(app).state.focus_grabs_cleared, vec![grab]);
    assert!(!f.hecate().hecate.focus_grab_state.is_active());
    assert!(has_keyboard(&mut f, locker, &lock_surface));
}

/// Whatever asks for it: while locked, only a lock surface gets the keyboard.
#[test]
fn a_window_cannot_be_given_the_keyboard_while_locked() {
    let (mut f, _app, _window) = app();
    let locker = lock(&mut f);
    let lock_surface = lock_surfaces(&mut f, locker).remove(0);
    let window = crate::wm::WindowExt::toplevel_surface(&f.windows()[0])
        .wl_surface()
        .clone();
    let serial = smithay::utils::SERIAL_COUNTER.next_serial();
    f.hecate().set_keyboard_focus(Some(window.clone()), serial);
    assert_ne!(
        f.hecate().hecate.seat.get_keyboard().unwrap().current_focus(),
        Some(window)
    );
    assert!(has_keyboard(&mut f, locker, &lock_surface));
}

#[test]
fn a_focus_grab_does_not_take_the_keyboard_from_the_polkit_dialog() {
    let (mut f, app, window) = app();
    let (polkit, dialog) = polkit(&mut f);
    assert!(has_keyboard(&mut f, polkit, &dialog));

    let grab = f.client(app).state.focus_grab(&[&window]);
    f.double_roundtrip(app);
    f.double_roundtrip(polkit);
    assert!(f.client(app).state.focus_grabs_cleared.contains(&grab));
    assert!(
        has_keyboard(&mut f, polkit, &dialog),
        "the dialog keeps the keyboard"
    );
    type_keys(&mut f, 2);
    f.double_roundtrip(app);
    f.double_roundtrip(polkit);
    assert_eq!(key_events(&mut f, app, &window), 0);
    assert_eq!(key_events(&mut f, polkit, &dialog), 4);
}

/// A grab from before the dialog ends when the dialog opens: committing it again is refused too.
#[test]
fn a_focus_grab_active_when_the_polkit_dialog_maps_ends() {
    let (mut f, app, window) = app();
    let grab = f.client(app).state.focus_grab(&[&window]);
    f.double_roundtrip(app);

    let (polkit, dialog) = polkit(&mut f);
    f.double_roundtrip(app);
    assert_eq!(f.client(app).state.focus_grabs_cleared, vec![grab.clone()]);
    assert!(has_keyboard(&mut f, polkit, &dialog));

    grab.commit();
    f.double_roundtrip(app);
    f.double_roundtrip(polkit);
    assert!(!f.hecate().hecate.focus_grab_state.is_active());
    assert!(has_keyboard(&mut f, polkit, &dialog));
}

/// The client that has the keyboard to itself may still grab, for a menu of its own.
#[test]
fn an_exclusive_layers_own_focus_grab_works() {
    let (mut f, _app, _window) = app();
    let (polkit, dialog) = polkit(&mut f);
    f.client(polkit).state.focus_grab(&[&dialog]);
    f.double_roundtrip(polkit);
    assert!(f.client(polkit).state.focus_grabs_cleared.is_empty());
    assert!(f.hecate().hecate.focus_grab_state.is_active());
    assert!(has_keyboard(&mut f, polkit, &dialog));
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

/// A strip along the top of the screen, like the bar. `interactivity` is what it wants of the
/// keyboard.
fn bar(f: &mut Fixture, interactivity: KeyboardInteractivity) -> (ClientId, WlSurface) {
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor;
    let id = f.add_client();
    let layer = f.client(id).create_layer(None, Layer::Top, "bar");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((1920, 40)),
        anchor: Some(Anchor::Top),
        kb_interactivity: Some(interactivity),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color(BLUE);
    layer.set_size(1920, 40);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    (id, surface)
}

/// `id` opens a grabbing popup on `parent` with `serial` and maps it, 100×100, unless it was
/// refused.
fn popup_with_serial(f: &mut Fixture, id: ClientId, parent: &WlSurface, serial: u32) -> WlSurface {
    let popup = f.client(id).state.create_popup(parent, Some(serial));
    f.double_roundtrip(id);
    let p = f.client(id).state.popup(&popup);
    if !p.done {
        p.xdg_surface
            .ack_configure(*p.configures_received.last().unwrap());
        f.client(id).state.fill_surface(&popup, (100, 100), BLUE);
    }
    f.double_roundtrip(id);
    popup
}

fn tap(f: &mut Fixture, id: ClientId, at: (f64, f64)) {
    use smithay::backend::input::TouchSlot;
    let slot: TouchSlot = Some(0).into();
    f.hecate().touch_down(slot, at.into(), InputTime::now());
    f.hecate().touch_frame();
    f.hecate().touch_up(slot, InputTime::now());
    f.hecate().touch_frame();
    f.double_roundtrip(id);
}

fn click(f: &mut Fixture, id: ClientId, at: (f64, f64)) {
    use smithay::backend::input::ButtonState;
    f.hecate().warp_pointer(at.into());
    for state in [ButtonState::Pressed, ButtonState::Released] {
        f.hecate()
            .pointer_button(crate::config::keys::BTN_LEFT, state, InputTime::now());
    }
    f.double_roundtrip(id);
}

/// R4 #20: a tap gives a bar that wants no keyboard neither the keyboard nor the pointer, so
/// its menu was refused the grab and nothing closed it.
#[test]
fn a_menu_opened_by_a_tap_gets_its_grab_and_closes_on_a_click_outside() {
    let (mut f, _app, _window) = app();
    let (bar, surface) = bar(&mut f, KeyboardInteractivity::None);
    tap(&mut f, bar, (100., 10.));
    let serial = f.client(bar).state.touch_serial.expect("the bar got the tap");
    let popup = popup_with_serial(&mut f, bar, &surface, serial);
    assert!(!f.client(bar).state.popup(&popup).done, "granted");

    click(&mut f, bar, (1800., 1000.));
    assert!(
        f.client(bar).state.popup(&popup).done,
        "a click outside closes it"
    );
}

#[test]
fn a_tap_outside_closes_a_menu_and_a_tap_inside_does_not() {
    let (mut f, _app, _window) = app();
    let (bar, surface) = bar(&mut f, KeyboardInteractivity::None);
    tap(&mut f, bar, (100., 10.));
    let serial = f.client(bar).state.touch_serial.unwrap();
    let popup = popup_with_serial(&mut f, bar, &surface, serial);

    // the popup is centred on the strip's top left corner, 50 px each way
    tap(&mut f, bar, (30., 50.));
    assert!(!f.client(bar).state.popup(&popup).done, "a tap in the menu");
    tap(&mut f, bar, (1800., 1000.));
    assert!(f.client(bar).state.popup(&popup).done, "a tap outside");
}

/// A layer surface's popup has no parent until after `get_popup`, and a refused one was never
/// told: it stayed up with nothing to close it.
#[test]
fn a_refused_layer_popup_is_dismissed() {
    let (mut f, _app, _window) = app();
    let (bar, surface) = bar(&mut f, KeyboardInteractivity::None);
    // Neither the pointer, the keyboard nor a finger was ever on the bar.
    let popup = popup_with_serial(&mut f, bar, &surface, 1);
    assert!(f.client(bar).state.popup(&popup).done);

    lock(&mut f);
    let popup = popup_with_serial(&mut f, bar, &surface, 1);
    assert!(f.client(bar).state.popup(&popup).done, "locked");
}

/// Two windows; the pointer rests on the first client's, the second has the keyboard and was
/// typed into. Returns the first client's old press serial with them.
fn pointer_here_typing_there() -> (Fixture, ClientId, WlSurface, ClientId, WlSurface, u32) {
    let (mut f, here, window) = app();
    let w = f.windows()[0].clone();
    let r = f.hecate().hecate.wm.window_rect(&w);
    let mid = (
        f64::from(r.loc.x + r.size.w / 2),
        f64::from(r.loc.y + r.size.h / 2),
    );
    click(&mut f, here, mid);
    let old = f.client(here).state.press_serial();
    let there = f.add_client();
    let typed = f.map_window(there, (100, 100), RED, Some("typed"));
    // keep the pointer on the first window, wherever the second one went
    let second = f.windows()[1].clone();
    f.hecate().hecate.wm.raise(&w);
    f.hecate().focus_window(&second);
    f.hecate().hecate.wm.raise(&w);
    f.hecate().warp_pointer(mid.into());
    f.double_roundtrip(here);
    type_keys(&mut f, 1);
    f.double_roundtrip(there);
    assert!(has_keyboard(&mut f, there, &typed));
    (f, here, window, there, typed, old)
}

/// R4 #19: having the pointer over a window was enough to take the keyboard from the one being
/// typed in, with any serial.
#[test]
fn a_stale_serial_does_not_take_the_keyboard_from_the_window_being_typed_in() {
    for guessed in [false, true] {
        let (mut f, here, window, there, typed, old) = pointer_here_typing_there();
        let serial = if guessed {
            // the other window's own last key
            f.client(there).state.key_serial.unwrap()
        } else {
            old
        };
        let popup = popup_with_serial(&mut f, here, &window, serial);
        f.double_roundtrip(there);
        assert!(
            has_keyboard(&mut f, there, &typed),
            "the typed-in window keeps it (guessed: {guessed})"
        );
        // hecate-shell's hover popups reuse the bar's last click: they stay, without the grab
        assert!(!f.client(here).state.popup(&popup).done, "the popup itself stays");
        let _ = f.client(there).state.recent_keyboard_events(&typed).count();
        type_keys(&mut f, 2);
        f.double_roundtrip(there);
        assert_eq!(key_events(&mut f, there, &typed), 4);
    }
}

/// A key a bind takes goes to no app, so it isn't a press of its own: the app switched away from
/// still had the last one, and could take the keyboard back with it.
#[test]
fn an_app_switched_away_from_cannot_take_the_keyboard_with_its_last_key() {
    use crate::config::action::Action;
    for minimized in [false, true] {
        let mut f = Fixture::new();
        f.add_output("headless-1", (1920, 1080));
        let there = f.add_client();
        let terminal = f.map_window(there, (400, 300), RED, Some("terminal"));
        let here = f.add_client();
        let window = f.map_window(here, (400, 300), BLUE, Some("app"));
        type_keys(&mut f, 1);
        f.double_roundtrip(here);
        let serial = f.client(here).state.key_serial.expect("the app got the key");

        if minimized {
            f.hecate().do_action(Action::Minimize, None);
        } else {
            f.hecate().do_action(Action::AltTabNext, None);
            f.hecate().do_action(Action::AltTabCommit, None);
        }
        f.double_roundtrip(there);
        assert!(has_keyboard(&mut f, there, &terminal), "switched");

        popup_with_serial(&mut f, here, &window, serial);
        f.double_roundtrip(there);
        assert!(
            has_keyboard(&mut f, there, &terminal),
            "the terminal keeps it (minimized: {minimized})"
        );
        let _ = f.client(there).state.recent_keyboard_events(&terminal).count();
        type_keys(&mut f, 2);
        f.double_roundtrip(there);
        assert_eq!(key_events(&mut f, there, &terminal), 4);
    }
}

/// The bar was tapped, then the focus moved between two windows of one app: the menu the
/// tap asked for still comes.
#[test]
fn a_tapped_bar_keeps_its_press_while_the_focus_stays_with_the_same_app() {
    let (mut f, app, _window) = app();
    f.map_window(app, (400, 300), RED, Some("app"));
    let first = f.windows()[0].clone();
    let (bar, surface) = bar(&mut f, KeyboardInteractivity::None);
    tap(&mut f, bar, (100., 10.));
    let serial = f.client(bar).state.touch_serial.unwrap();
    f.hecate().focus_window(&first);
    let popup = popup_with_serial(&mut f, bar, &surface, serial);
    assert!(!f.client(bar).state.popup(&popup).done, "granted");
    click(&mut f, bar, (1800., 1000.));
    assert!(f.client(bar).state.popup(&popup).done, "with the grab");
}

/// A grab that is turned down changes nothing for anybody else: it used to end the grab of the
/// menu that was open first.
#[test]
fn a_refused_grab_leaves_another_apps_menu_open() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let other = f.add_client();
    let other_window = f.map_window(other, (400, 300), RED, Some("other"));
    let app = f.add_client();
    let window = f.map_window(app, (400, 300), BLUE, Some("app"));
    let menu = grabbing_popup(&mut f, app, &window);
    assert!(has_keyboard(&mut f, app, &menu));

    let refused = popup_with_serial(&mut f, other, &other_window, 1);
    f.double_roundtrip(app);
    assert!(f.client(other).state.popup(&refused).done, "refused");
    assert!(!f.client(app).state.popup(&menu).done, "the menu stays");
    assert!(has_keyboard(&mut f, app, &menu), "with the keyboard");
}

pub(super) mod pen {
    use smithay::backend::input::*;

    /// A pen's tip, down or up, at the pointer.
    #[derive(Debug)]
    pub struct Tip(pub TabletToolTipState);

    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    pub struct Tablet;

    pub fn tool() -> TabletToolDescriptor {
        TabletToolDescriptor {
            tool_type: TabletToolType::Pen,
            hardware_serial: 1,
            hardware_id_wacom: 1,
            capabilities: TabletToolCapabilities::empty(),
        }
    }

    impl Device for Tablet {
        fn id(&self) -> String {
            "tablet".into()
        }
        fn name(&self) -> String {
            "tablet".into()
        }
        fn has_capability(&self, capability: DeviceCapability) -> bool {
            capability == DeviceCapability::TabletTool
        }
        fn usb_id(&self) -> Option<(u32, u32)> {
            None
        }
        fn syspath(&self) -> Option<std::path::PathBuf> {
            None
        }
    }

    impl Event<Pen> for Tip {
        fn time(&self) -> InputTime {
            InputTime::now()
        }
        fn device(&self) -> Tablet {
            Tablet
        }
    }

    impl AbsolutePositionEvent<Pen> for Tip {
        fn x(&self) -> f64 {
            0.
        }
        fn y(&self) -> f64 {
            0.
        }
        fn x_transformed(&self, _width: i32) -> f64 {
            0.
        }
        fn y_transformed(&self, _height: i32) -> f64 {
            0.
        }
    }

    impl TabletToolEvent<Pen> for Tip {
        fn tool(&self) -> TabletToolDescriptor {
            tool()
        }
        fn delta_x(&self) -> f64 {
            0.
        }
        fn delta_y(&self) -> f64 {
            0.
        }
        fn distance(&self) -> f64 {
            0.
        }
        fn distance_has_changed(&self) -> bool {
            false
        }
        fn pressure(&self) -> f64 {
            1.
        }
        fn pressure_has_changed(&self) -> bool {
            false
        }
        fn slider_position(&self) -> f64 {
            0.
        }
        fn slider_has_changed(&self) -> bool {
            false
        }
        fn tilt_x(&self) -> f64 {
            0.
        }
        fn tilt_x_has_changed(&self) -> bool {
            false
        }
        fn tilt_y(&self) -> f64 {
            0.
        }
        fn tilt_y_has_changed(&self) -> bool {
            false
        }
        fn rotation(&self) -> f64 {
            0.
        }
        fn rotation_has_changed(&self) -> bool {
            false
        }
        fn wheel_delta(&self) -> f64 {
            0.
        }
        fn wheel_delta_discrete(&self) -> i32 {
            0
        }
        fn wheel_has_changed(&self) -> bool {
            false
        }
    }

    impl TabletToolTipEvent<Pen> for Tip {
        fn tip_state(&self) -> TabletToolTipState {
            self.0
        }
    }

    #[derive(Debug)]
    pub struct Pen;

    impl InputBackend for Pen {
        type Device = Tablet;
        type KeyboardKeyEvent = UnusedEvent;
        type PointerAxisEvent = UnusedEvent;
        type PointerButtonEvent = UnusedEvent;
        type PointerMotionEvent = UnusedEvent;
        type PointerMotionAbsoluteEvent = UnusedEvent;
        type GestureSwipeBeginEvent = UnusedEvent;
        type GestureSwipeUpdateEvent = UnusedEvent;
        type GestureSwipeEndEvent = UnusedEvent;
        type GesturePinchBeginEvent = UnusedEvent;
        type GesturePinchUpdateEvent = UnusedEvent;
        type GesturePinchEndEvent = UnusedEvent;
        type GestureHoldBeginEvent = UnusedEvent;
        type GestureHoldEndEvent = UnusedEvent;
        type TouchDownEvent = UnusedEvent;
        type TouchUpEvent = UnusedEvent;
        type TouchMotionEvent = UnusedEvent;
        type TouchCancelEvent = UnusedEvent;
        type TouchFrameEvent = UnusedEvent;
        type TabletToolAxisEvent = UnusedEvent;
        type TabletToolProximityEvent = UnusedEvent;
        type TabletToolTipEvent = Tip;
        type TabletToolButtonEvent = UnusedEvent;
        type SwitchToggleEvent = UnusedEvent;
        type SpecialEvent = ();
    }
}

#[test]
fn a_pen_outside_closes_a_menu_and_a_pen_inside_does_not() {
    use smithay::backend::input::{InputEvent, TabletToolTipState};
    use smithay::input::tablet::TabletSeatTrait;
    let (mut f, _app, _window) = app();
    let (bar, surface) = bar(&mut f, KeyboardInteractivity::None);
    tap(&mut f, bar, (100., 10.));
    let serial = f.client(bar).state.touch_serial.unwrap();
    let popup = popup_with_serial(&mut f, bar, &surface, serial);
    f.hecate().hecate.seat.tablet_seat().add_tool(&pen::tool());
    for (at, closed) in [((30., 50.), false), ((1800., 1000.), true)] {
        f.hecate().hecate.pointer_location = at.into();
        for tip in [TabletToolTipState::Down, TabletToolTipState::Up] {
            f.hecate()
                .process_input_event(InputEvent::<pen::Pen>::TabletToolTip { event: pen::Tip(tip) });
        }
        f.double_roundtrip(bar);
        assert_eq!(f.client(bar).state.popup(&popup).done, closed, "a pen at {at:?}");
    }
}

/// A pen ends a focus grab the way a click does.
#[test]
fn a_pen_outside_ends_a_focus_grab_and_a_pen_inside_does_not() {
    use smithay::backend::input::{InputEvent, TabletToolTipState};
    use smithay::input::tablet::TabletSeatTrait;
    let (mut f, app, window) = app();
    let (_bar, _surface) = bar(&mut f, KeyboardInteractivity::None);
    let grab = f.client(app).state.focus_grab(&[&window]);
    f.double_roundtrip(app);
    f.hecate().hecate.seat.tablet_seat().add_tool(&pen::tool());
    for (at, cleared) in [((960., 540.), vec![]), ((100., 10.), vec![grab])] {
        f.hecate().hecate.pointer_location = at.into();
        for tip in [TabletToolTipState::Down, TabletToolTipState::Up] {
            f.hecate()
                .process_input_event(InputEvent::<pen::Pen>::TabletToolTip { event: pen::Tip(tip) });
        }
        f.double_roundtrip(app);
        assert_eq!(
            f.client(app).state.focus_grabs_cleared,
            cleared,
            "a pen at {at:?}"
        );
    }
}

/// A client registers as the input method.
fn input_method(f: &mut Fixture) -> (ClientId, ZwpInputMethodV2) {
    let id = f.add_client();
    f.double_roundtrip(id);
    let state = &f.client(id).state;
    let manager: ZwpInputMethodManagerV2 = state.bind();
    let seat = state.seats.keys().next().unwrap().clone();
    let method = manager.get_input_method(&seat, &state.qh, ());
    f.double_roundtrip(id);
    (id, method)
}

fn input_method_grab(
    f: &mut Fixture,
    id: ClientId,
    method: &ZwpInputMethodV2,
) -> ZwpInputMethodKeyboardGrabV2 {
    let grab = method.grab_keyboard(&f.client(id).state.qh, ());
    f.double_roundtrip(id);
    grab
}

/// The keys `id` got as the input method since the last call.
fn input_method_keys(f: &mut Fixture, id: ClientId) -> usize {
    f.double_roundtrip(id);
    std::mem::take(&mut f.client(id).state.input_method_keys)
}

fn unlock(f: &mut Fixture, locker: ClientId) {
    f.client(locker).unlock_session();
    f.double_roundtrip(locker);
    assert!(!f.hecate().hecate.wm.is_locked());
}

#[test]
fn an_input_method_grab_while_locked_gets_no_keys_until_the_unlock() {
    let (mut f, app, window) = app();
    let locker = lock(&mut f);
    let lock_surface = lock_surfaces(&mut f, locker).remove(0);
    let (im, method) = input_method(&mut f);
    let _grab = input_method_grab(&mut f, im, &method);
    type_keys(&mut f, 3);
    f.double_roundtrip(locker);
    assert_eq!(
        input_method_keys(&mut f, im),
        0,
        "no key reaches the input method"
    );
    assert_eq!(
        key_events(&mut f, locker, &lock_surface),
        6,
        "every key reaches the lock"
    );

    // Asked for again: no better.
    let _again = input_method_grab(&mut f, im, &method);
    type_keys(&mut f, 1);
    f.double_roundtrip(locker);
    assert_eq!(input_method_keys(&mut f, im), 0);
    assert_eq!(key_events(&mut f, locker, &lock_surface), 2);

    unlock(&mut f, locker);
    type_keys(&mut f, 2);
    f.double_roundtrip(app);
    assert_eq!(input_method_keys(&mut f, im), 4, "it works again");
    assert_eq!(key_events(&mut f, app, &window), 0);
}

/// An input method that keeps one grab for as long as it runs.
#[test]
fn an_input_method_grab_from_before_the_lock_works_again_after_it() {
    let (mut f, app, window) = app();
    let (im, method) = input_method(&mut f);
    let _grab = input_method_grab(&mut f, im, &method);
    type_keys(&mut f, 1);
    assert_eq!(input_method_keys(&mut f, im), 2);

    let locker = lock(&mut f);
    let lock_surface = lock_surfaces(&mut f, locker).remove(0);
    type_keys(&mut f, 3);
    f.double_roundtrip(locker);
    assert_eq!(input_method_keys(&mut f, im), 0);
    assert_eq!(key_events(&mut f, locker, &lock_surface), 6);

    unlock(&mut f, locker);
    type_keys(&mut f, 2);
    f.double_roundtrip(app);
    assert_eq!(input_method_keys(&mut f, im), 4);
    assert_eq!(key_events(&mut f, app, &window), 0);
}

/// fcitx5 lets go of its grab when the text field loses the keyboard, and takes a new one later.
#[test]
fn an_input_method_that_let_go_under_the_lock_is_not_given_the_keys_after_it() {
    let (mut f, app, window) = app();
    let (im, method) = input_method(&mut f);
    let grab = input_method_grab(&mut f, im, &method);
    let locker = lock(&mut f);
    grab.release();
    f.double_roundtrip(im);
    unlock(&mut f, locker);
    type_keys(&mut f, 1);
    f.double_roundtrip(app);
    assert_eq!(input_method_keys(&mut f, im), 0);
    assert_eq!(key_events(&mut f, app, &window), 2, "the window has them");

    let _grab = input_method_grab(&mut f, im, &method);
    type_keys(&mut f, 1);
    assert_eq!(input_method_keys(&mut f, im), 2);
}

/// An app under the rule the shell has for its password dialog.
fn app_with_the_dialog_rule() -> (Fixture, ClientId, WlSurface) {
    let mut f = Fixture::with_toml(
        "[[layer_rules]]\nmatch = { namespace = \"^hecate-shell:polkit$\" }\nno_input_method = true\n",
    );
    f.add_output("headless-1", (1920, 1080));
    let app = f.add_client();
    let window = f.map_window(app, (400, 300), RED, Some("app"));
    (f, app, window)
}

#[test]
fn an_input_method_gets_no_keys_of_a_no_input_method_layer() {
    let (mut f, app, window) = app_with_the_dialog_rule();
    let (polkit, dialog) = polkit(&mut f);
    let (im, method) = input_method(&mut f);
    // Asked for again before each key: no better.
    for _ in 0..2 {
        let _grab = input_method_grab(&mut f, im, &method);
        type_keys(&mut f, 2);
        f.double_roundtrip(polkit);
        assert_eq!(input_method_keys(&mut f, im), 0);
        assert_eq!(key_events(&mut f, polkit, &dialog), 4, "the dialog has them all");
    }

    f.kill_client(polkit);
    f.double_roundtrip(app);
    assert!(has_keyboard(&mut f, app, &window));
    type_keys(&mut f, 2);
    f.double_roundtrip(app);
    assert_eq!(
        input_method_keys(&mut f, im),
        4,
        "it works again in the next field"
    );
    assert_eq!(key_events(&mut f, app, &window), 0);
}

/// A lock that comes and goes over the dialog doesn't hand its keys to the input method.
#[test]
fn a_no_input_method_layer_keeps_its_keys_after_an_unlock() {
    let (mut f, _app, _window) = app_with_the_dialog_rule();
    let (im, method) = input_method(&mut f);
    let _grab = input_method_grab(&mut f, im, &method);
    let (polkit, dialog) = polkit(&mut f);
    let locker = lock(&mut f);
    type_keys(&mut f, 1);
    unlock(&mut f, locker);
    f.double_roundtrip(polkit);
    assert!(has_keyboard(&mut f, polkit, &dialog));
    type_keys(&mut f, 2);
    f.double_roundtrip(polkit);
    assert_eq!(input_method_keys(&mut f, im), 0);
    assert_eq!(key_events(&mut f, polkit, &dialog), 4);
}

/// The launcher is an exclusive layer too: an input method with one lasting grab types there,
/// and still in the window after it.
#[test]
fn an_input_method_keeps_its_grab_in_other_exclusive_layers() {
    let (mut f, app, window) = app_with_the_dialog_rule();
    let (im, method) = input_method(&mut f);
    let _grab = input_method_grab(&mut f, im, &method);
    let (launcher, field) = exclusive_overlay(&mut f, "hecate-shell:launcher");
    assert!(has_keyboard(&mut f, launcher, &field));
    type_keys(&mut f, 2);
    assert_eq!(input_method_keys(&mut f, im), 4);
    f.double_roundtrip(launcher);
    assert_eq!(key_events(&mut f, launcher, &field), 0);

    f.kill_client(launcher);
    f.double_roundtrip(app);
    assert!(has_keyboard(&mut f, app, &window));
    type_keys(&mut f, 1);
    assert_eq!(input_method_keys(&mut f, im), 2);
}
