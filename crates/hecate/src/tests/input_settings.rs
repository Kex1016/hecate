//! Keyboard and pointer settings that take effect while hecate runs.

use smithay::backend::input::{InputEvent, InputTime, KeyState};
use smithay::desktop::Window;
use wayland_client::protocol::wl_pointer;
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::{ClientId, KeyboardEvent};
use super::fixture::Fixture;
use super::remote::{Fake, Wheel};
use crate::config::action::LayoutRef;
use crate::wm::WindowExt;

const RED: [u8; 4] = [255, 0, 0, 255];
/// xkb keycode of `a` (evdev 30 + 8).
const KEY_A: u32 = 30 + 8;

const PER_WINDOW: &str = "[keyboard]\nlayout = \"us,de\"\nlayout_scope = \"window\"\n";

/// Two windows of one client; the second has the focus.
fn two_windows(toml: &str) -> (Fixture, ClientId, WlSurface, WlSurface) {
    let mut f = Fixture::with_toml(toml);
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let a = f.map_window(id, (400, 300), RED, Some("a"));
    let b = f.map_window(id, (400, 300), RED, Some("b"));
    (f, id, a, b)
}

fn window(f: &mut Fixture, app_id: &str) -> Window {
    let found = f.windows().into_iter().find(|w| w.app_id() == app_id);
    found.unwrap()
}

fn focus(f: &mut Fixture, app_id: &str) {
    let window = window(f, app_id);
    f.hecate().focus_window(&window);
}

fn next_layout(f: &mut Fixture) {
    f.hecate().switch_layout(LayoutRef::Named("next".into()));
}

fn layout(f: &mut Fixture) -> u8 {
    f.dispatch();
    f.hecate().ipc_keyboard_layouts().current_idx
}

fn num_lock(f: &mut Fixture) -> bool {
    f.hecate()
        .hecate
        .seat
        .get_keyboard()
        .unwrap()
        .modifier_state()
        .num_lock
}

fn reload(f: &mut Fixture, toml: &str) {
    let config = crate::config::load::from_toml_str(toml).unwrap();
    f.hecate().apply_config(config);
    f.dispatch();
}

/// The layout the client was last told about for `surface`.
fn told(f: &mut Fixture, id: ClientId, surface: &WlSurface) -> Option<u32> {
    f.roundtrip(id);
    let events = f.client(id).state.recent_keyboard_events(surface);
    events
        .filter_map(|e| match e {
            KeyboardEvent::Modifiers { group, .. } => Some(*group),
            _ => None,
        })
        .last()
}

#[test]
fn each_window_keeps_its_own_layout() {
    let (mut f, id, a, b) = two_windows(PER_WINDOW);
    next_layout(&mut f);
    assert_eq!(layout(&mut f), 1, "b is on the second layout");

    focus(&mut f, "a");
    assert_eq!(layout(&mut f), 0, "a never left the first one");
    assert_eq!(told(&mut f, id, &a), Some(0));

    focus(&mut f, "b");
    assert_eq!(layout(&mut f), 1);
    assert_eq!(told(&mut f, id, &b), Some(1));

    f.map_window(id, (400, 300), RED, Some("c"));
    assert_eq!(layout(&mut f), 0, "a new window starts on the first layout");
}

#[test]
fn a_global_layout_stays_when_the_focus_moves() {
    let (mut f, ..) = two_windows("[keyboard]\nlayout = \"us,de\"\n");
    next_layout(&mut f);
    focus(&mut f, "a");
    assert_eq!(layout(&mut f), 1);
}

#[test]
fn a_key_right_after_the_focus_moved_uses_the_new_windows_layout() {
    let (mut f, id, a, _) = two_windows(PER_WINDOW);
    next_layout(&mut f);
    f.dispatch();
    f.roundtrip(id);
    f.client(id).state.recent_keyboard_events(&a).count();

    // Both in one turn of the event loop.
    focus(&mut f, "a");
    f.hecate()
        .handle_key(KEY_A.into(), KeyState::Pressed, InputTime::now());
    f.hecate()
        .handle_key(KEY_A.into(), KeyState::Released, InputTime::now());
    f.roundtrip(id);
    let mut group = None;
    let mut at_key = None;
    for e in f.client(id).state.recent_keyboard_events(&a) {
        match e {
            KeyboardEvent::Modifiers { group: g, .. } => group = Some(*g),
            KeyboardEvent::Key { .. } if at_key.is_none() => at_key = group,
            _ => {}
        }
    }
    assert_eq!(at_key, Some(0));
}

#[test]
fn a_windows_menu_has_the_windows_layout() {
    let (mut f, id, _, b) = two_windows(PER_WINDOW);
    next_layout(&mut f);
    let popup = f.client(id).state.create_popup(&b, Some(1));
    f.double_roundtrip(id);
    let p = f.client(id).state.popup(&popup);
    p.xdg_surface
        .ack_configure(*p.configures_received.last().unwrap());
    f.client(id).state.fill_surface(&popup, (100, 100), RED);
    f.double_roundtrip(id);
    assert_eq!(layout(&mut f), 1, "with the menu open");
    focus(&mut f, "b");
    assert_eq!(layout(&mut f), 1);
}

/// A password typed on the lock screen doesn't depend on the window that happened to be focused.
#[test]
fn the_lock_screen_has_a_layout_of_its_own() {
    let (mut f, ..) = two_windows(PER_WINDOW);
    next_layout(&mut f);
    f.dispatch();
    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    f.double_roundtrip(locker);
    assert!(f.client(locker).state.session_locked);
    assert_eq!(layout(&mut f), 0);

    f.client(locker).unlock_session();
    f.double_roundtrip(locker);
    assert_eq!(layout(&mut f), 1, "back in b");
}

#[test]
fn a_reload_keeps_the_layout_the_locks_and_the_windows_layouts() {
    let (mut f, ..) = two_windows(&format!("{PER_WINDOW}numlock = true\n"));
    next_layout(&mut f);
    f.dispatch();

    reload(&mut f, &format!("{PER_WINDOW}numlock = true\nrepeat_rate = 40\n"));
    assert_eq!(layout(&mut f), 1, "a new repeat rate changes no layout");
    assert!(num_lock(&mut f));

    let swapped = PER_WINDOW.replace("us,de", "fr,de,us");
    reload(&mut f, &format!("{swapped}numlock = true\n"));
    assert_eq!(layout(&mut f), 1, "still German");
    assert!(num_lock(&mut f), "a new keymap keeps num lock");
    focus(&mut f, "a");
    assert_eq!(
        layout(&mut f),
        2,
        "a is on the English layout, wherever it is now"
    );
}

#[test]
fn a_reload_that_changes_numlock_sets_it() {
    let (mut f, ..) = two_windows("");
    assert!(!num_lock(&mut f));
    reload(&mut f, "[keyboard]\nnumlock = true\n");
    assert!(num_lock(&mut f));

    // Turned off by hand: only a change of the setting itself turns it on again.
    let keyboard = f.hecate().hecate.seat.get_keyboard().unwrap();
    let mut mods = keyboard.modifier_state();
    mods.num_lock = false;
    keyboard.set_modifier_state(mods);
    reload(&mut f, "[keyboard]\nnumlock = true\nrepeat_delay = 300\n");
    assert!(!num_lock(&mut f));

    reload(&mut f, "[keyboard]\nnumlock = false\n");
    reload(&mut f, "[keyboard]\nnumlock = true\n");
    assert!(num_lock(&mut f));
    reload(&mut f, "[keyboard]\nnumlock = false\n");
    assert!(!num_lock(&mut f));
}

#[test]
fn setting_num_lock_keeps_the_layout() {
    let (mut f, ..) = two_windows("[keyboard]\nlayout = \"us,de\"\n");
    next_layout(&mut f);
    reload(&mut f, "[keyboard]\nlayout = \"us,de\"\nnumlock = true\n");
    assert!(num_lock(&mut f));
    assert_eq!(layout(&mut f), 1);
}

#[test]
fn the_scroll_factor_scales_the_wheel() {
    let (mut f, id, ..) = two_windows("[input.fake]\nscroll_factor = 2.0\n");
    let window = window(&mut f, "b");
    let middle = f.hecate().hecate.wm.window_rect(&window).to_f64();
    f.hecate()
        .warp_pointer((middle.loc.x + 200., middle.loc.y + 150.).into());
    f.hecate()
        .process_input_event::<Fake>(InputEvent::PointerAxis { event: Wheel(120.) });
    f.roundtrip(id);
    let scrolled = f.client(id).state.pointer_events.iter().find_map(|e| match e {
        wl_pointer::Event::Axis { value, .. } => Some(*value),
        _ => None,
    });
    assert_eq!(scrolled, Some(30.), "one notch is 15");
}
