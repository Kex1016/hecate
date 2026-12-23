//! The `pointer_lock` window rule and the release of an active lock until the next click
//! (`gaming.release_pointer_lock`, default Mod+Escape).

use smithay::backend::input::{ButtonState, InputTime, KeyState};
use smithay::reexports::wayland_protocols::wp::pointer_constraints::zv1::client::zwp_locked_pointer_v1::ZwpLockedPointerV1;
use smithay::reexports::wayland_protocols::wp::pointer_warp::v1::client::wp_pointer_warp_v1::WpPointerWarpV1;
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::{ClientId, KeyboardEvent};
use super::fixture::Fixture;
use crate::config::action::Action;

const RED: [u8; 4] = [255, 0, 0, 255];
// xkb keycodes: evdev + 8.
const SUPER_L: u32 = 125 + 8;
const ESCAPE: u32 = 1 + 8;
const BTN_LEFT: u32 = 0x110;

/// A "game" window with the pointer over it.
fn game(toml: &str) -> (Fixture, ClientId, WlSurface) {
    let mut f = Fixture::with_toml(toml);
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let s = f.map_window(id, (400, 300), RED, Some("game"));
    let w = f.windows()[0].clone();
    let r = f.hecate().hecate.wm.window_rect(&w);
    let mid = (
        f64::from(r.loc.x + r.size.w / 2),
        f64::from(r.loc.y + r.size.h / 2),
    );
    f.hecate().warp_pointer(mid.into());
    f.double_roundtrip(id);
    (f, id, s)
}

fn lock(f: &mut Fixture, id: ClientId, s: &WlSurface) -> ZwpLockedPointerV1 {
    let l = f.client(id).state.lock_pointer(s);
    f.double_roundtrip(id);
    l
}

fn events(f: &mut Fixture, id: ClientId, l: &ZwpLockedPointerV1) -> Vec<bool> {
    f.double_roundtrip(id);
    f.client(id).state.lock_events(l)
}

fn key(f: &mut Fixture, id: ClientId, code: u32, state: KeyState) {
    f.hecate().handle_key(code.into(), state, InputTime::now());
    f.double_roundtrip(id);
}

fn mod_escape(f: &mut Fixture, id: ClientId) {
    key(f, id, SUPER_L, KeyState::Pressed);
    key(f, id, ESCAPE, KeyState::Pressed);
    key(f, id, ESCAPE, KeyState::Released);
    key(f, id, SUPER_L, KeyState::Released);
}

fn click(f: &mut Fixture, id: ClientId) {
    f.hecate()
        .pointer_button(BTN_LEFT, ButtonState::Pressed, InputTime::now());
    f.hecate()
        .pointer_button(BTN_LEFT, ButtonState::Released, InputTime::now());
    f.double_roundtrip(id);
}

fn details(f: &mut Fixture) -> hecate_ipc::WindowDetails {
    let w = f.windows().remove(0);
    f.hecate().ipc_window_details(&w)
}

fn gaming_window(f: &mut Fixture) -> hecate_ipc::GamingWindow {
    f.hecate().ipc_gaming().windows.remove(0)
}

#[test]
fn a_lock_activates_under_the_pointer_by_default() {
    let (mut f, id, s) = game("");
    let l = lock(&mut f, id, &s);
    assert_eq!(events(&mut f, id, &l), vec![true], "locked");
    let w = gaming_window(&mut f);
    assert!(w.pointer_locked);
    assert_eq!(w.pointer_lock, "allow");
    assert!(!w.pointer_lock_released);
    assert_eq!(
        f.hecate().ipc_gaming().release_pointer_lock.as_deref(),
        Some("Mod+Escape")
    );
}

#[test]
fn mod_escape_releases_until_the_next_click_and_the_game_never_sees_it() {
    let (mut f, id, s) = game("");
    let l = lock(&mut f, id, &s);
    assert_eq!(events(&mut f, id, &l), vec![true]);
    let _ = f.client(id).state.recent_keyboard_events(&s).count();

    mod_escape(&mut f, id);
    assert_eq!(events(&mut f, id, &l), vec![false], "unlocked");
    let w = gaming_window(&mut f);
    assert!(!w.pointer_locked);
    assert!(w.pointer_lock_released);
    assert!(details(&mut f).pointer_lock_released);
    let escape_reached = f
        .client(id)
        .state
        .recent_keyboard_events(&s)
        .any(|e| matches!(e, KeyboardEvent::Key { key: 1, .. }));
    assert!(!escape_reached, "the release keys are the compositor's");

    // Moving over the window again doesn't bring it back; a click does.
    f.hecate()
        .pointer_motion((5., 5.).into(), (5., 5.).into(), InputTime::now());
    assert_eq!(events(&mut f, id, &l), Vec::<bool>::new(), "still released");
    click(&mut f, id);
    assert_eq!(events(&mut f, id, &l), vec![true], "locked again");
    let w = gaming_window(&mut f);
    assert!(w.pointer_locked && !w.pointer_lock_released);
}

#[test]
fn the_release_keys_keep_their_bind_while_nothing_is_locked() {
    let (mut f, id, s) = game("[binds]\n\"Mod+Escape\" = \"toggle_keybinds\"\n");
    mod_escape(&mut f, id);
    assert!(!f.hecate().hecate.keybinds_enabled, "no lock: the bind fires");
    f.hecate().hecate.keybinds_enabled = true;

    let l = lock(&mut f, id, &s);
    assert_eq!(events(&mut f, id, &l), vec![true]);
    mod_escape(&mut f, id);
    assert!(
        f.hecate().hecate.keybinds_enabled,
        "locked: the release wins over the bind"
    );
    assert_eq!(events(&mut f, id, &l), vec![false]);
}

#[test]
fn the_release_works_while_the_game_inhibits_shortcuts() {
    let (mut f, id, s) = game("");
    let _inhibitor = f.client(id).state.inhibit_shortcuts(&s);
    f.double_roundtrip(id);
    let l = lock(&mut f, id, &s);
    assert_eq!(events(&mut f, id, &l), vec![true]);
    mod_escape(&mut f, id);
    assert_eq!(events(&mut f, id, &l), vec![false]);
}

#[test]
fn other_keys_and_an_empty_setting_do_not_release() {
    let (mut f, id, s) = game("[gaming]\nrelease_pointer_lock = \"\"\n");
    let l = lock(&mut f, id, &s);
    assert_eq!(events(&mut f, id, &l), vec![true]);
    key(&mut f, id, ESCAPE, KeyState::Pressed);
    key(&mut f, id, ESCAPE, KeyState::Released);
    mod_escape(&mut f, id);
    assert_eq!(events(&mut f, id, &l), Vec::<bool>::new(), "still locked");
    assert_eq!(f.hecate().ipc_gaming().release_pointer_lock, None);

    // The action still works.
    f.hecate().do_action(Action::ReleasePointerLock, None);
    assert_eq!(events(&mut f, id, &l), vec![false]);
}

#[test]
fn deny_keeps_the_pointer_free() {
    let (mut f, id, s) = game("[[window_rules]]\nmatch = { app_id = \"game\" }\npointer_lock = \"deny\"\n");
    let l = lock(&mut f, id, &s);
    f.hecate()
        .pointer_motion((5., 5.).into(), (5., 5.).into(), InputTime::now());
    click(&mut f, id);
    assert_eq!(events(&mut f, id, &l), Vec::<bool>::new(), "never locked");
    let w = gaming_window(&mut f);
    assert!(!w.pointer_locked);
    assert_eq!(w.pointer_lock, "deny");
    assert_eq!(details(&mut f).pointer_lock, "deny");
}

#[test]
fn a_deny_rule_added_later_drops_an_active_lock() {
    let (mut f, id, s) = game("");
    let l = lock(&mut f, id, &s);
    assert_eq!(events(&mut f, id, &l), vec![true]);
    f.hecate()
        .set_override(
            "window_rules",
            serde_json::json!([{ "match": { "app_id": "game" }, "pointer_lock": "deny" }]),
        )
        .unwrap();
    assert_eq!(events(&mut f, id, &l), vec![false]);
    assert!(!gaming_window(&mut f).pointer_locked);
}

/// An app that puts the pointer back on every motion (pointer-warp) has no lock to release.
#[test]
fn mod_escape_stops_a_window_that_holds_the_pointer_by_warping_it() {
    let (mut f, id, s) = game("");
    let warp = |f: &mut Fixture, x: f64| {
        let state = &f.client(id).state;
        let manager: WpPointerWarpV1 = state.bind();
        manager.warp_pointer(&s, &state.pointer(), x, 150., state.enter_serial());
        f.double_roundtrip(id);
        f.hecate().hecate.pointer_location
    };
    let _ = f.client(id).state.recent_keyboard_events(&s).count();
    let held = warp(&mut f, 200.);
    let there = warp(&mut f, 100.);
    assert_ne!(there, held);

    mod_escape(&mut f, id);
    let escape_reached = f
        .client(id)
        .state
        .recent_keyboard_events(&s)
        .any(|e| matches!(e, KeyboardEvent::Key { key: 1, .. }));
    assert!(!escape_reached, "the release keys are the compositor's");
    assert_eq!(warp(&mut f, 200.), there, "no more warps");
    click(&mut f, id);
    assert_eq!(warp(&mut f, 200.), held, "until a click in the window");
}

#[test]
fn a_bad_release_key_is_a_config_error() {
    let err = crate::config::load::from_toml_str("[gaming]\nrelease_pointer_lock = \"Mod+Nope+X\"\n");
    assert!(err.is_err());
}

/// RG2 #10: the click that takes the lock back is the user's way back into the game, not a shot.
#[test]
fn the_click_that_takes_the_lock_back_does_not_reach_the_game() {
    use wayland_client::protocol::wl_pointer::Event;
    let (mut f, id, s) = game("");
    let l = lock(&mut f, id, &s);
    mod_escape(&mut f, id);
    let _ = events(&mut f, id, &l);
    let buttons = |f: &mut Fixture| {
        std::mem::take(&mut f.client(id).state.pointer_events)
            .iter()
            .filter(|e| matches!(e, Event::Button { .. }))
            .count()
    };
    buttons(&mut f);

    click(&mut f, id);
    assert_eq!(events(&mut f, id, &l), vec![true], "locked again");
    assert_eq!(buttons(&mut f), 0, "neither its press nor its release");
    click(&mut f, id);
    assert_eq!(buttons(&mut f), 2, "the next click is the game's");
}

/// A game that let go of the lock itself while it was released (it opened a menu) gets the
/// click: there is no lock to take back.
#[test]
fn a_click_reaches_a_game_that_has_no_lock_left_to_take_back() {
    use wayland_client::protocol::wl_pointer::Event;
    let (mut f, id, s) = game("");
    let l = lock(&mut f, id, &s);
    mod_escape(&mut f, id);
    l.destroy();
    f.double_roundtrip(id);
    f.client(id).state.pointer_events.clear();
    click(&mut f, id);
    let n = f
        .client(id)
        .state
        .pointer_events
        .iter()
        .filter(|e| matches!(e, Event::Button { .. }))
        .count();
    assert_eq!(n, 2);
}
