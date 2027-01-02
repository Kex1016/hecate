//! Touch, touchpad gestures and per-device input settings.

use smithay::backend::input::{InputTime, TouchSlot};

use super::client::{ClientId, TouchEvent};
use super::fixture::Fixture;
use crate::config::DeviceKind;
use crate::wm::WindowExt;

const RED: [u8; 4] = [255, 0, 0, 255];

fn time() -> InputTime {
    InputTime::from_millis(1)
}

fn slot(i: u32) -> TouchSlot {
    Some(i).into()
}

fn setup(toml: &str) -> (Fixture, ClientId) {
    let mut f = Fixture::with_toml(toml);
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    (f, id)
}

fn touch_events(f: &mut Fixture, id: ClientId) -> Vec<TouchEvent> {
    let seat = f.client(id).state.seats.values_mut().next().unwrap();
    std::mem::take(&mut seat.touch_events)
}

#[test]
fn device_settings_precedence() {
    let config = crate::config::load::from_toml_str(
        r#"
        [input."*"]
        natural_scroll = false
        pointer_speed = 0.1
        [input."type:touchpad"]
        natural_scroll = true
        [input."type:touch"]
        map_to_output = "DP-1"
        [input."Wacom Pen"]
        map_to_output = "HDMI-A-1"
        "#,
    )
    .unwrap();
    let touchpad = DeviceKind {
        touchpad: true,
        pointer: true,
        ..Default::default()
    };
    let c = config.input_for("Some Touchpad", touchpad);
    assert_eq!(c.natural_scroll, Some(true), "type beats \"*\"");
    assert_eq!(c.pointer_speed, Some(0.1), "unset in the type: from \"*\"");

    let mouse = DeviceKind {
        pointer: true,
        ..Default::default()
    };
    assert_eq!(config.input_for("Mouse", mouse).natural_scroll, Some(false));

    let touch = DeviceKind {
        touch: true,
        ..Default::default()
    };
    assert_eq!(
        config.input_for("Screen", touch).map_to_output.as_deref(),
        Some("DP-1")
    );
    let tablet = DeviceKind {
        tablet: true,
        ..Default::default()
    };
    assert_eq!(
        config.input_for("Wacom Pen", tablet).map_to_output.as_deref(),
        Some("HDMI-A-1"),
        "the device's own section beats everything"
    );
    assert_eq!(config.input_for("Nothing", DeviceKind::default()).tap, None);
}

#[test]
fn touch_goes_to_the_surface_under_it_and_focuses_its_window() {
    let (mut f, id) = setup("");
    let a = f.map_window(id, (400, 300), RED, Some("a"));
    let _b = f.map_window(id, (400, 300), RED, Some("b"));
    // Move a out from under b.
    let wa = f.windows()[0].clone();
    wa.data().loc = (100, 100).into();
    assert_ne!(f.focused(), Some(wa.clone()));

    {
        let s = f.hecate();
        s.touch_down(slot(0), (150., 120.).into(), time());
        s.touch_frame();
    }
    f.double_roundtrip(id);
    assert_eq!(f.focused(), Some(wa.clone()), "touch focuses the window");
    let events = touch_events(&mut f, id);
    match &events[..] {
        [TouchEvent::Down { surface, id: 0, x, y }, TouchEvent::Frame] => {
            assert_eq!(surface, &a);
            assert_eq!((*x, *y), (50., 20.), "surface-local position");
        }
        other => panic!("unexpected touch events: {other:?}"),
    }

    {
        let s = f.hecate();
        s.touch_motion(slot(0), (160., 130.).into(), time());
        s.touch_up(slot(0), time());
        s.touch_frame();
    }
    f.double_roundtrip(id);
    assert_eq!(
        touch_events(&mut f, id),
        vec![
            TouchEvent::Motion {
                id: 0,
                x: 60.,
                y: 30.
            },
            TouchEvent::Up { id: 0 },
            TouchEvent::Frame
        ]
    );
}

#[test]
fn touch_on_the_desktop_sends_nothing() {
    let (mut f, id) = setup("");
    f.map_window(id, (400, 300), RED, Some("a"));
    {
        let s = f.hecate();
        s.touch_down(slot(0), (5., 5.).into(), time());
        s.touch_up(slot(0), time());
        s.touch_frame();
    }
    f.double_roundtrip(id);
    let events = touch_events(&mut f, id);
    assert!(
        !events.iter().any(|e| matches!(e, TouchEvent::Down { .. })),
        "{events:?}"
    );
}

fn active_index(f: &mut Fixture) -> usize {
    let o = f.hecate().hecate.wm.outputs().next().unwrap().clone();
    let wm = &f.hecate().hecate.wm;
    let id = wm.active_workspace_id(&o);
    // 1-based.
    wm.workspace_index(id).unwrap() - 1
}

fn swipe(f: &mut Fixture, fingers: u32, dx: f64, dy: f64) {
    let s = f.hecate();
    s.swipe_begin(fingers, time());
    for _ in 0..10 {
        s.swipe_update((dx / 10., dy / 10.).into(), time());
    }
    s.swipe_end(false, time());
}

#[test]
fn three_finger_swipe_switches_workspaces() {
    let (mut f, _) = setup("");
    assert_eq!(active_index(&mut f), 0);
    swipe(&mut f, 3, -250., 10.);
    assert_eq!(active_index(&mut f), 1, "fingers left: next workspace");
    swipe(&mut f, 3, 250., 0.);
    assert_eq!(active_index(&mut f), 0, "fingers right: previous");
    swipe(&mut f, 3, -100., 0.);
    assert_eq!(active_index(&mut f), 0, "too short");
    swipe(&mut f, 3, -250., -400.);
    assert_eq!(active_index(&mut f), 0, "mostly vertical");
    swipe(&mut f, 4, -250., 0.);
    assert_eq!(active_index(&mut f), 0, "other finger counts go to clients");
    assert!(f.hecate().hecate.gestures_idle());

    let (mut f, _) = setup("[gestures]\nworkspace_swipe_invert = true\nworkspace_swipe_fingers = 4");
    swipe(&mut f, 4, 250., 0.);
    assert_eq!(active_index(&mut f), 1, "inverted, with four fingers");
    swipe(&mut f, 3, 250., 0.);
    assert_eq!(active_index(&mut f), 1, "three fingers no longer ours");
}

/// Whether the overview is open; closes it.
fn overview(f: &mut Fixture) -> bool {
    let open = f.hecate().hecate.overview.open;
    f.hecate().close_overview(None);
    open
}

fn pinch(f: &mut Fixture, fingers: u32, scale: f64) {
    let s = f.hecate();
    s.pinch_begin(fingers, time());
    for i in 1..=10 {
        let scale = 1. + (scale - 1.) * f64::from(i) / 10.;
        s.pinch_update((0., 0.).into(), scale, 0., time());
    }
    s.pinch_end(false, time());
}

#[test]
fn four_fingers_up_open_the_overview() {
    let (mut f, id) = setup("");
    f.map_window(id, (400, 300), RED, Some("a"));
    swipe(&mut f, 4, 10., -60.);
    assert!(!overview(&mut f), "too short");
    swipe(&mut f, 4, 0., 300.);
    assert!(!overview(&mut f), "down");
    swipe(&mut f, 4, -400., -300.);
    assert!(!overview(&mut f), "mostly sideways");
    swipe(&mut f, 3, 0., -300.);
    assert!(!overview(&mut f), "three fingers");
    swipe(&mut f, 4, 30., -1000.);
    assert!(f.hecate().hecate.overview.open, "once, however far it goes");
    swipe(&mut f, 4, 0., -300.);
    assert!(!overview(&mut f), "and closed again");
    assert!(f.hecate().hecate.gestures_idle());

    for off in [
        "[gesture_binds]\n\"swipe:4:up\" = \"none\"",
        "default_binds = false",
    ] {
        let (mut f, id) = setup(off);
        f.map_window(id, (400, 300), RED, Some("a"));
        f.hecate().swipe_begin(4, time());
        assert!(f.hecate().hecate.gestures_idle(), "{off}: the app's");
        f.hecate().swipe_end(false, time());
    }
}

#[test]
fn swipes_and_pinches_run_their_binds() {
    let (mut f, id) = setup(
        "[gesture_binds]\n\"swipe:3:up\" = \"toggle_overview\"\n\"swipe:3:left\" = { workspace = 5 }\n\
         \"pinch:4:in\" = { workspace = 3 }\n\"pinch:4:out\" = { workspace = 4 }",
    );
    f.map_window(id, (400, 300), RED, Some("a"));
    swipe(&mut f, 3, 0., -300.);
    assert!(overview(&mut f));
    swipe(&mut f, 3, -300., 0.);
    assert_eq!(active_index(&mut f), 4, "instead of the next workspace");
    swipe(&mut f, 3, 300., 0.);
    assert_eq!(active_index(&mut f), 3, "the other way still switches");
    pinch(&mut f, 4, 0.5);
    assert_eq!(active_index(&mut f), 2);
    pinch(&mut f, 4, 0.9);
    pinch(&mut f, 4, 1.2);
    pinch(&mut f, 3, 2.);
    assert_eq!(active_index(&mut f), 2, "too little, or other fingers");
    pinch(&mut f, 4, 2.);
    assert_eq!(active_index(&mut f), 3);
    assert!(f.hecate().hecate.gestures_idle());
}

/// Also one that began before the lock.
#[test]
fn gestures_do_nothing_under_the_lock() {
    let (mut f, _) =
        setup("[gesture_binds]\n\"swipe:4:up\" = { workspace = 5 }\n\"pinch:4:in\" = { workspace = 6 }");
    f.hecate().swipe_begin(4, time());
    let locker = f.add_client();
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    f.hecate().swipe_update((0., -500.).into(), time());
    f.hecate().swipe_end(false, time());
    swipe(&mut f, 4, 0., -500.);
    swipe(&mut f, 3, -500., 0.);
    pinch(&mut f, 4, 0.3);
    assert_eq!(active_index(&mut f), 0);
    f.client(locker).unlock_session();
    f.double_roundtrip(locker);
    swipe(&mut f, 4, 0., -500.);
    assert_eq!(active_index(&mut f), 4);
}

#[test]
fn absolute_devices_map_to_their_output() {
    let mut f = Fixture::with_toml(
        "[input.\"type:tablet\"]\nmap_to_output = \"headless-2\"\n[input.\"Odd Screen\"]\nmap_to_output = \"nope\"",
    );
    f.add_output("headless-1", (1920, 1080));
    f.add_output("headless-2", (1280, 720));
    let tablet = DeviceKind {
        tablet: true,
        ..Default::default()
    };
    let touch = DeviceKind {
        touch: true,
        ..Default::default()
    };
    let s = f.hecate();
    let name = |o: Option<smithay::output::Output>| o.map(|o| o.name());
    assert_eq!(
        name(s.absolute_output("Pen", tablet)).as_deref(),
        Some("headless-2")
    );
    let focused = s.hecate.wm.focused_output.clone().map(|o| o.name());
    assert_eq!(
        name(s.absolute_output("Screen", touch)),
        focused,
        "unmapped: focused output"
    );
    assert_eq!(
        name(s.absolute_output("Odd Screen", touch)),
        focused,
        "unknown output name: focused output"
    );
}

/// A transparent hold-style bind (end-4's Super hold, the Alt+Tab switcher's Alt release)
/// runs its release action even though the key also went to the client.
#[test]
fn transparent_hold_bind_fires_on_release_after_another_bind() {
    use smithay::backend::input::KeyState;
    let (mut f, _id) = setup(
        "[binds]\n\"Alt_L\" = { on_release = \"toggle_keybinds\", transparent = true }\n\"Alt+Tab\" = \"toggle_show_desktop\"\n",
    );
    // xkb keycodes: evdev + 8.
    let (alt, tab) = (56 + 8, 15 + 8);
    let key = |f: &mut Fixture, code: u32, state| f.hecate().handle_key(code.into(), state, InputTime::now());

    key(&mut f, alt, KeyState::Pressed);
    assert!(f.hecate().hecate.keybinds_enabled, "nothing on press");
    key(&mut f, tab, KeyState::Pressed);
    key(&mut f, tab, KeyState::Released);
    assert!(f.hecate().hecate.wm.show_desktop, "Alt+Tab fired");
    key(&mut f, alt, KeyState::Released);
    assert!(!f.hecate().hecate.keybinds_enabled, "the Alt release fired");
    assert!(f.hecate().hecate.bind_holds.is_empty());
}

/// A key's release runs the release action of the bind its press fired, not that of another bind
/// on the same key (CA3).
#[test]
fn a_release_belongs_to_the_bind_that_fired() {
    use smithay::backend::input::KeyState;
    let (mut f, _id) = setup(
        "[binds]\n\"Alt+space\" = { on_release = \"toggle_keybinds\" }\n\"Mod+space\" = \"toggle_show_desktop\"\n",
    );
    let (alt, logo, space) = (56 + 8, 125 + 8, 57 + 8);
    let key = |f: &mut Fixture, code: u32, state| f.hecate().handle_key(code.into(), state, InputTime::now());

    key(&mut f, logo, KeyState::Pressed);
    key(&mut f, space, KeyState::Pressed);
    assert!(f.hecate().hecate.wm.show_desktop, "Mod+space fired");
    key(&mut f, space, KeyState::Released);
    key(&mut f, logo, KeyState::Released);
    assert!(f.hecate().hecate.keybinds_enabled, "Alt+space never was pressed");

    // its own release still runs, with the modifier let go first too
    key(&mut f, alt, KeyState::Pressed);
    key(&mut f, space, KeyState::Pressed);
    key(&mut f, alt, KeyState::Released);
    assert!(f.hecate().hecate.keybinds_enabled, "not before the key is up");
    key(&mut f, space, KeyState::Released);
    assert!(!f.hecate().hecate.keybinds_enabled, "the release fired");
}

/// The client is told the modifiers a bound modifier key set, with the next key it does get:
/// Alt_L is the Alt+Tab switcher's transparent hold bind, and Alt+Left must still go back a
/// page in the browser.
#[test]
fn modifiers_of_a_bound_modifier_key_reach_the_client() {
    use super::client::KeyboardEvent;
    use smithay::backend::input::KeyState;
    const MOD1: u32 = 1 << 3;
    let (mut f, id) = setup(
        "[binds]\n\"Alt_L\" = { on_release = \"toggle_keybinds\", transparent = true }\n\"Alt+Tab\" = \"toggle_show_desktop\"\n",
    );
    let surface = f.map_window(id, (400, 300), RED, None);
    f.double_roundtrip(id);
    let _ = f.client(id).state.recent_keyboard_events(&surface).count();
    let (alt, left) = (56 + 8, 105 + 8);
    let key = |f: &mut Fixture, code: u32, state| {
        f.hecate().handle_key(code.into(), state, InputTime::now());
        f.double_roundtrip(id);
    };

    key(&mut f, alt, KeyState::Pressed);
    key(&mut f, left, KeyState::Pressed);
    let events: Vec<KeyboardEvent> = f
        .client(id)
        .state
        .recent_keyboard_events(&surface)
        .cloned()
        .collect();
    let left_at = events
        .iter()
        .position(|e| matches!(e, KeyboardEvent::Key { key, .. } if *key == 105))
        .expect("Left reached the client: {events:?}");
    assert!(
        events[..left_at]
            .iter()
            .any(|e| matches!(e, KeyboardEvent::Modifiers { depressed, .. } if depressed & MOD1 != 0)),
        "Alt was depressed before Left: {events:?}"
    );

    key(&mut f, left, KeyState::Released);
    key(&mut f, alt, KeyState::Released);
    let events: Vec<KeyboardEvent> = f
        .client(id)
        .state
        .recent_keyboard_events(&surface)
        .cloned()
        .collect();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, KeyboardEvent::Modifiers { depressed, .. } if depressed & MOD1 == 0)),
        "Alt released: {events:?}"
    );
}

/// A non-transparent bind on a modifier key: the modifiers still reach the client with the
/// next key that does.
#[test]
fn modifiers_of_a_swallowed_modifier_key_reach_the_client() {
    use super::client::KeyboardEvent;
    use smithay::backend::input::KeyState;
    const MOD1: u32 = 1 << 3;
    let (mut f, id) = setup("[binds]\n\"Alt_L\" = { on_press = \"toggle_keybinds\" }\n");
    let surface = f.map_window(id, (400, 300), RED, None);
    f.double_roundtrip(id);
    let _ = f.client(id).state.recent_keyboard_events(&surface).count();
    let (alt, left): (u32, u32) = (56 + 8, 105 + 8);
    f.hecate()
        .handle_key(alt.into(), KeyState::Pressed, InputTime::now());
    f.double_roundtrip(id);
    let swallowed: Vec<KeyboardEvent> = f
        .client(id)
        .state
        .recent_keyboard_events(&surface)
        .cloned()
        .collect();
    assert!(
        swallowed.is_empty(),
        "the bound Alt press is not forwarded: {swallowed:?}"
    );
    f.hecate()
        .handle_key(left.into(), KeyState::Pressed, InputTime::now());
    f.double_roundtrip(id);
    let events: Vec<KeyboardEvent> = f
        .client(id)
        .state
        .recent_keyboard_events(&surface)
        .cloned()
        .collect();
    let left_at = events
        .iter()
        .position(|e| matches!(e, KeyboardEvent::Key { key, .. } if *key == 105))
        .expect("Left reached the client");
    assert!(
        events[..left_at]
            .iter()
            .any(|e| matches!(e, KeyboardEvent::Modifiers { depressed, .. } if depressed & MOD1 != 0)),
        "Alt was depressed before Left: {events:?}"
    );
}

#[test]
fn touch_in_the_overview_picks_a_window_and_never_reaches_a_client() {
    let (mut f, id) = setup("");
    f.map_window(id, (400, 300), RED, Some("a"));
    f.map_window(id, (400, 300), RED, Some("b"));
    f.hecate().open_overview();
    let (w, cell) = {
        let e = &f.hecate().hecate.overview.per_output["headless-1"][0];
        (e.window.clone(), e.slot)
    };
    let pos = (
        f64::from(cell.content.loc.x + cell.content.size.w / 2),
        f64::from(cell.content.loc.y + cell.content.size.h / 2),
    );
    {
        let s = f.hecate();
        s.touch_down(slot(0), pos.into(), time());
        s.touch_frame();
        s.touch_up(slot(0), time());
        s.touch_frame();
    }
    f.double_roundtrip(id);
    let events = touch_events(&mut f, id);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TouchEvent::Down { .. } | TouchEvent::Up { .. })),
        "no touch reached a client: {events:?}"
    );
    assert!(!f.hecate().hecate.overview.open, "the tap picked a window");
    assert_eq!(f.focused(), Some(w));
}

#[test]
fn a_finger_down_before_the_overview_opens_still_gets_its_up() {
    let (mut f, id) = setup("");
    f.map_window(id, (400, 300), RED, Some("a"));
    let w = f.windows()[0].clone();
    w.data().loc = (100, 100).into();
    {
        let s = f.hecate();
        s.touch_down(slot(0), (150., 120.).into(), time());
        s.touch_frame();
    }
    f.double_roundtrip(id);
    assert!(
        touch_events(&mut f, id)
            .iter()
            .any(|e| matches!(e, TouchEvent::Down { id: 0, .. })),
        "the window has the finger"
    );
    f.hecate().open_overview();
    {
        let s = f.hecate();
        s.touch_up(slot(0), time());
        s.touch_frame();
    }
    f.double_roundtrip(id);
    let events = touch_events(&mut f, id);
    assert!(
        events.contains(&TouchEvent::Up { id: 0 }),
        "its client sees it lifted: {events:?}"
    );
    assert!(
        f.hecate().hecate.overview.open,
        "and that was no tap on the overview"
    );
}

#[test]
fn a_touch_that_moves_away_is_not_a_tap() {
    let (mut f, id) = setup("");
    f.map_window(id, (400, 300), RED, Some("a"));
    f.hecate().open_overview();
    let cell = f.hecate().hecate.overview.per_output["headless-1"][0].slot;
    let pos = (
        f64::from(cell.content.loc.x + cell.content.size.w / 2),
        f64::from(cell.content.loc.y + cell.content.size.h / 2),
    );
    {
        let s = f.hecate();
        s.touch_down(slot(0), pos.into(), time());
        s.touch_motion(slot(0), (pos.0 + 120., pos.1).into(), time());
        s.touch_frame();
        s.touch_up(slot(0), time());
        s.touch_frame();
    }
    f.double_roundtrip(id);
    assert!(f.hecate().hecate.overview.open, "a swipe picks nothing");
    assert!(touch_events(&mut f, id).is_empty(), "and no client hears of it");
    // A finger that stays put still does.
    {
        let s = f.hecate();
        s.touch_down(slot(0), pos.into(), time());
        s.touch_motion(slot(0), (pos.0 + 3., pos.1).into(), time());
        s.touch_up(slot(0), time());
        s.touch_frame();
    }
    assert!(!f.hecate().hecate.overview.open, "a tap picks the window");
}

#[test]
fn the_app_gets_every_gesture_while_keybinds_are_off() {
    let (mut f, id) = setup("");
    f.map_window(id, (400, 300), RED, Some("a"));
    f.hecate().hecate.keybinds_enabled = false;
    for fingers in [3, 4] {
        f.hecate().swipe_begin(fingers, time());
        assert!(f.hecate().hecate.gestures_idle(), "{fingers} fingers");
        f.hecate().swipe_end(false, time());
    }
}

/// The touchpad went away in the middle of a swipe: its end never came.
#[test]
fn a_swipe_without_an_end_is_forgotten_by_the_next() {
    let (mut f, id) = setup("");
    f.map_window(id, (400, 300), RED, Some("a"));
    f.hecate().swipe_begin(4, time());
    swipe(&mut f, 5, 0., -500.);
    assert!(!f.hecate().hecate.overview.open);
    assert!(f.hecate().hecate.gestures_idle());
}
