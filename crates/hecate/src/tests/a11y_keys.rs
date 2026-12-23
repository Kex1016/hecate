//! Sticky, slow, bounce and mouse keys, and hiding the pointer.

use std::time::{Duration, Instant};

use smithay::backend::input::{InputEvent, InputTime, KeyState};
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;
use wayland_client::WEnum;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::protocol::{wl_keyboard, wl_pointer};

use super::client::{ClientId, KeyboardEvent, LayerConfigureProps};
use super::fixture::Fixture;
use super::remote::{Fake, Finger, physical_key, physical_motion};

const RED: [u8; 4] = [255, 0, 0, 255];
const A: u32 = 30;
const ENTER: u32 = 28;
const C: u32 = 46;
const CTRL: u32 = 29;
const SHIFT: u32 = 42;
const SUPER: u32 = 125;
const NUM_LOCK: u32 = 69;
const KP_6: u32 = 77;
const KP_5: u32 = 76;
const KP_0: u32 = 82;
const KP_DOT: u32 = 83;
const KP_MINUS: u32 = 74;

const STICKY: &str = "[accessibility.sticky_keys]\nenable = true\n";
const SLOW: &str = "[accessibility.slow_keys]\nenable = true\ndelay_ms = 80\n";
const MOUSE: &str = "[accessibility.mouse_keys]\nenable = true\n";

/// One focused window.
fn setup(toml: &str) -> (Fixture, ClientId, WlSurface) {
    let mut f = Fixture::with_toml(toml);
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let s = f.map_window(id, (400, 300), RED, Some("app"));
    f.double_roundtrip(id);
    f.client(id).state.recent_keyboard_events(&s).count();
    (f, id, s)
}

fn tap(f: &mut Fixture, key: u32) {
    physical_key(f, key, true);
    physical_key(f, key, false);
}

/// Let time go by in the event loop.
fn wait(f: &mut Fixture, ms: u64) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(ms) {
        f.dispatch();
        std::thread::sleep(Duration::from_millis(2));
    }
    f.dispatch();
}

/// What the app was sent since the last look: "+30" and "-30" for keys, with "c" or "s" before the
/// presses made with Ctrl or Shift down.
fn typed(f: &mut Fixture, id: ClientId, surface: &WlSurface) -> Vec<String> {
    f.double_roundtrip(id);
    let state = &mut f.client(id).state;
    let mut mods = 0;
    let mut out = Vec::new();
    for e in state.recent_keyboard_events(surface) {
        match e {
            KeyboardEvent::Modifiers { depressed, .. } => mods = *depressed,
            KeyboardEvent::Key { key, state } => out.push(match state {
                wl_keyboard::KeyState::Pressed => {
                    let shift = if mods & 1 != 0 { "s" } else { "" };
                    let ctrl = if mods & 4 != 0 { "c" } else { "" };
                    format!("{ctrl}{shift}+{key}")
                }
                _ => format!("-{key}"),
            }),
            _ => {}
        }
    }
    out
}

fn stuck(f: &mut Fixture) -> (String, String) {
    f.dispatch();
    let m = f.hecate().hecate.a11y_keys.stuck_modifiers();
    (m.latched.join("+"), m.locked.join("+"))
}

fn exclusive_layer(f: &mut Fixture) -> ClientId {
    exclusive_layer_surface(f).0
}

fn exclusive_layer_surface(f: &mut Fixture) -> (ClientId, WlSurface) {
    let id = f.add_client();
    let layer = f.client(id).create_layer(None, Layer::Overlay, "polkit");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((200, 100)),
        kb_interactivity: Some(KeyboardInteractivity::Exclusive),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color(RED);
    layer.set_size(200, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    (id, surface)
}

#[test]
fn nothing_changes_while_everything_is_off() {
    let (mut f, id, s) = setup("");
    tap(&mut f, SHIFT);
    tap(&mut f, A);
    assert_eq!(typed(&mut f, id, &s), ["+42", "-42", "+30", "-30"]);
}

#[test]
fn a_modifier_pressed_alone_is_down_for_the_next_key() {
    let (mut f, id, s) = setup(STICKY);
    tap(&mut f, CTRL);
    assert_eq!(stuck(&mut f), ("ctrl".into(), "".into()));
    tap(&mut f, C);
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
    tap(&mut f, A);
    assert_eq!(typed(&mut f, id, &s), ["+29", "c+46", "-46", "-29", "+30", "-30"]);
}

#[test]
fn two_modifiers_add_up() {
    let (mut f, id, s) = setup(STICKY);
    tap(&mut f, CTRL);
    tap(&mut f, SHIFT);
    tap(&mut f, C);
    let keys = typed(&mut f, id, &s);
    assert!(keys.contains(&"cs+46".to_string()), "{keys:?}");
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
}

#[test]
fn a_modifier_pressed_twice_is_locked_until_the_next_press() {
    let (mut f, id, s) = setup(STICKY);
    tap(&mut f, SHIFT);
    tap(&mut f, SHIFT);
    assert_eq!(stuck(&mut f), ("".into(), "shift".into()));
    tap(&mut f, A);
    tap(&mut f, C);
    tap(&mut f, SHIFT);
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
    tap(&mut f, A);
    assert_eq!(
        typed(&mut f, id, &s),
        ["+42", "s+30", "-30", "s+46", "-46", "-42", "+30", "-30"]
    );
}

#[test]
fn two_keys_pressed_together_work_as_always() {
    let (mut f, id, s) = setup(STICKY);
    physical_key(&mut f, CTRL, true);
    tap(&mut f, C);
    physical_key(&mut f, CTRL, false);
    tap(&mut f, A);
    assert_eq!(typed(&mut f, id, &s), ["+29", "c+46", "-46", "-29", "+30", "-30"]);
}

#[test]
fn a_second_key_before_the_first_is_up_is_without_the_modifier() {
    let (mut f, id, s) = setup(STICKY);
    tap(&mut f, SHIFT);
    physical_key(&mut f, A, true);
    physical_key(&mut f, C, true);
    physical_key(&mut f, A, false);
    physical_key(&mut f, C, false);
    assert_eq!(typed(&mut f, id, &s), ["+42", "s+30", "-42", "+46", "-30", "-46"]);
}

#[test]
fn a_sticky_mod_runs_a_bind_and_isnt_a_tap() {
    let toml = format!("{STICKY}[binds]\n\"Mod\" = {{ tap = {{ workspace = 4 }} }}\n");
    let (mut f, ..) = setup(&toml);
    let active = |f: &mut Fixture| {
        f.dispatch();
        let hecate_ipc::Reply::Ok(hecate_ipc::Payload::Workspaces(ws)) =
            f.hecate().ipc_request(hecate_ipc::Request::Workspaces).unwrap()
        else {
            panic!("no workspaces");
        };
        ws.iter().find(|w| w.is_active).unwrap().idx
    };
    tap(&mut f, SUPER);
    assert_eq!(active(&mut f), 1);
    tap(&mut f, 4);
    assert_eq!(active(&mut f), 3, "Mod+3");
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
}

#[test]
fn a_click_uses_the_modifier_up() {
    let (mut f, id, s) = setup(&format!("{STICKY}{MOUSE}"));
    tap(&mut f, CTRL);
    tap(&mut f, KP_5);
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
    tap(&mut f, A);
    assert_eq!(typed(&mut f, id, &s), ["+29", "-29", "+30", "-30"]);
}

#[test]
fn the_lock_lets_go_of_modifiers() {
    let (mut f, id, s) = setup(STICKY);
    tap(&mut f, CTRL);
    tap(&mut f, SHIFT);
    tap(&mut f, SHIFT);
    assert_eq!(stuck(&mut f), ("ctrl".into(), "shift".into()));
    assert_eq!(f.hecate().ipc_accessibility().modifiers.locked, ["shift"]);
    typed(&mut f, id, &s);
    f.client(id).lock_session();
    f.double_roundtrip(id);
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
    let mods = f.hecate().modifiers_now();
    assert!(mods.is_empty(), "{mods:?}");

    // They stick there as well, and not back on the desktop.
    tap(&mut f, SHIFT);
    assert_eq!(stuck(&mut f).0, "shift");
    let told = f.hecate().ipc_accessibility().modifiers;
    assert_eq!(
        told,
        Default::default(),
        "a password's modifiers are nobody's business"
    );
    f.client(id).unlock_session();
    f.double_roundtrip(id);
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
}

#[test]
fn a_password_prompt_lets_go_of_modifiers() {
    let (mut f, id, s) = setup(STICKY);
    tap(&mut f, CTRL);
    tap(&mut f, SHIFT);
    tap(&mut f, SHIFT);
    assert_eq!(stuck(&mut f), ("ctrl".into(), "shift".into()));
    let (prompt, surface) = exclusive_layer_surface(&mut f);
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
    assert!(f.hecate().modifiers_now().is_empty());
    typed(&mut f, prompt, &surface);
    tap(&mut f, A);
    assert_eq!(typed(&mut f, prompt, &surface), ["+30", "-30"], "not a capital");

    // Nor do the prompt's go on to the desktop.
    tap(&mut f, SHIFT);
    assert_eq!(stuck(&mut f).0, "shift");
    f.kill_client(prompt);
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
    typed(&mut f, id, &s);
    tap(&mut f, A);
    assert_eq!(typed(&mut f, id, &s), ["+30", "-30"]);
}

#[test]
fn a_modifier_held_for_a_finger_doesnt_stick() {
    let (mut f, ..) = setup(STICKY);
    let finger = |f: &mut Fixture, down: bool| {
        let event = if down {
            InputEvent::TouchDown { event: Finger }
        } else {
            InputEvent::TouchUp { event: Finger }
        };
        f.hecate().process_input_event::<Fake>(event);
    };
    physical_key(&mut f, SHIFT, true);
    finger(&mut f, true);
    finger(&mut f, false);
    physical_key(&mut f, SHIFT, false);
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
    // One that waits for the next key was for the tap, as for a click.
    tap(&mut f, SHIFT);
    finger(&mut f, true);
    finger(&mut f, false);
    assert_eq!(stuck(&mut f), ("".into(), "".into()));
}

#[test]
fn turning_sticky_keys_off_lets_go() {
    let (mut f, id, s) = setup(STICKY);
    tap(&mut f, CTRL);
    f.hecate().apply_config(Default::default());
    assert_eq!(typed(&mut f, id, &s), ["+29", "-29"]);
}

#[test]
fn a_slow_key_counts_once_held() {
    let (mut f, id, s) = setup(SLOW);
    tap(&mut f, A);
    wait(&mut f, 120);
    assert!(typed(&mut f, id, &s).is_empty(), "too short");
    assert!(f.hecate().hecate.a11y_keys.slow_key().is_none());

    physical_key(&mut f, A, true);
    wait(&mut f, 20);
    let slow = f.hecate().hecate.a11y_keys.slow_key().unwrap();
    assert_eq!(slow.cap, None, "it may be a letter of a password");
    assert!(typed(&mut f, id, &s).is_empty(), "not yet");
    wait(&mut f, 90);
    assert_eq!(typed(&mut f, id, &s), ["+30"], "while it is still down");
    physical_key(&mut f, A, false);
    assert_eq!(typed(&mut f, id, &s), ["-30"]);
}

#[test]
fn a_slow_key_pressed_before_a_password_prompt_is_not_typed_into_it() {
    let (mut f, id, s) = setup(SLOW);
    physical_key(&mut f, A, true);
    let prompt = exclusive_layer(&mut f);
    wait(&mut f, 120);
    physical_key(&mut f, A, false);
    assert!(!typed(&mut f, id, &s).contains(&"+30".to_string()));
    let _ = prompt;
    let pressed = f.hecate().hecate.seat.get_keyboard().unwrap().pressed_keys();
    assert!(pressed.is_empty(), "{pressed:?}");

    // In the prompt itself the bar doesn't say which key it is.
    physical_key(&mut f, SHIFT, true);
    assert_eq!(f.hecate().hecate.a11y_keys.slow_key().unwrap().cap, None);
}

#[test]
fn the_bar_names_only_keys_that_type_nothing() {
    let (mut f, ..) = setup(SLOW);
    let mut cap = |key: u32| {
        physical_key(&mut f, key, true);
        let cap = f.hecate().hecate.a11y_keys.slow_key().unwrap().cap;
        physical_key(&mut f, key, false);
        cap
    };
    assert_eq!(cap(SHIFT).as_deref(), Some("shift"));
    assert_eq!(cap(ENTER).as_deref(), Some("return"));
    assert_eq!(cap(103).as_deref(), Some("up"));
    for (key, what) in [
        (A, "a letter"),
        (4, "a digit"),
        (57, "space"),
        (KP_6, "the keypad"),
    ] {
        assert_eq!(cap(key), None, "{what}");
    }
}

/// A prompt can go and another come up while a key is on its way.
#[test]
fn a_slow_key_counts_only_in_the_prompt_it_was_pressed_in() {
    let (mut f, ..) = setup(SLOW);
    let first = exclusive_layer(&mut f);
    physical_key(&mut f, ENTER, true);
    wait(&mut f, 20);
    f.kill_client(first);
    let (second, surface) = exclusive_layer_surface(&mut f);
    assert!(f.hecate().keyboard_on_exclusive_layer());
    typed(&mut f, second, &surface);
    wait(&mut f, 120);
    physical_key(&mut f, ENTER, false);
    assert!(typed(&mut f, second, &surface).is_empty());
    physical_key(&mut f, ENTER, true);
    wait(&mut f, 120);
    assert_eq!(
        typed(&mut f, second, &surface),
        ["+28"],
        "pressed again, it counts"
    );
}

#[test]
fn how_long_a_slow_key_was_held_is_the_keyboards_word() {
    let (mut f, id, s) = setup(SLOW);
    let key = |f: &mut Fixture, at: u32, state| {
        f.hecate()
            .on_key((A + 8).into(), state, InputTime::from_millis(1_000_000 + at));
    };
    key(&mut f, 0, KeyState::Pressed);
    // hecate is busy, and reads the release late.
    std::thread::sleep(Duration::from_millis(120));
    key(&mut f, 20, KeyState::Released);
    assert!(typed(&mut f, id, &s).is_empty(), "held for 20 ms");
    key(&mut f, 500, KeyState::Pressed);
    key(&mut f, 600, KeyState::Released);
    assert_eq!(typed(&mut f, id, &s), ["+30", "-30"], "held for 100 ms");
}

/// The release of a key held then goes to the app that captures the input.
#[test]
fn a_key_whose_release_went_elsewhere_works_the_next_time() {
    let toml = format!("{SLOW}{STICKY}{MOUSE}");
    let (mut f, id, s) = setup(&toml);
    for key in [A, KP_6] {
        physical_key(&mut f, key, true);
        if key == KP_6 {
            wait(&mut f, 120);
        }
        f.hecate().a11y_let_go();
    }
    typed(&mut f, id, &s);
    physical_key(&mut f, A, true);
    wait(&mut f, 120);
    physical_key(&mut f, A, false);
    assert_eq!(typed(&mut f, id, &s), ["+30", "-30"]);

    physical_key(&mut f, KP_6, true);
    wait(&mut f, 120);
    physical_key(&mut f, KP_6, false);
    f.dispatch();
    let at = f.hecate().hecate.pointer_location;
    wait(&mut f, 80);
    assert_eq!(f.hecate().hecate.pointer_location, at, "the pointer stops");
}

#[test]
fn the_same_key_again_right_away_is_dropped() {
    let (mut f, id, s) = setup("[accessibility.bounce_keys]\nenable = true\ndelay_ms = 100\n");
    let at = |f: &mut Fixture, key: u32, ms: u32, pressed: bool| {
        let state = if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        };
        let time = InputTime::from_millis(1_000_000 + ms);
        f.hecate().on_key((key + 8).into(), state, time);
    };
    at(&mut f, A, 0, true);
    at(&mut f, A, 10, false);
    at(&mut f, A, 60, true);
    at(&mut f, A, 70, false);
    assert_eq!(typed(&mut f, id, &s), ["+30", "-30"]);
    at(&mut f, C, 75, true);
    at(&mut f, C, 80, false);
    assert_eq!(typed(&mut f, id, &s), ["+46", "-46"], "another key isn't held up");
    at(&mut f, A, 111, true);
    at(&mut f, A, 120, false);
    assert_eq!(
        typed(&mut f, id, &s),
        ["+30", "-30"],
        "late enough after the one that counted"
    );
}

#[test]
fn a_modifier_can_be_locked_with_bounce_keys_on() {
    let toml = format!("{STICKY}[accessibility.bounce_keys]\nenable = true\n");
    let (mut f, ..) = setup(&toml);
    tap(&mut f, SHIFT);
    tap(&mut f, SHIFT);
    assert_eq!(stuck(&mut f), ("".into(), "shift".into()));
}

#[test]
fn the_keypad_moves_the_pointer_while_num_lock_is_off() {
    let (mut f, id, s) = setup(MOUSE);
    let x = |f: &mut Fixture| f.hecate().hecate.pointer_location.x;
    f.hecate().warp_pointer((900., 500.).into());
    let start = x(&mut f);
    physical_key(&mut f, KP_6, true);
    let first = x(&mut f);
    assert!(
        first > start && first < start + 5.,
        "a small step at once: {start} {first}"
    );
    wait(&mut f, 100);
    let later = x(&mut f);
    assert!(later > first);
    physical_key(&mut f, KP_6, false);
    wait(&mut f, 60);
    assert!(x(&mut f) - later < 5., "it stops");
    assert!(typed(&mut f, id, &s).is_empty(), "and types nothing");

    tap(&mut f, NUM_LOCK);
    let here = x(&mut f);
    typed(&mut f, id, &s);
    tap(&mut f, KP_6);
    assert_eq!(x(&mut f), here);
    assert_eq!(typed(&mut f, id, &s), ["+77", "-77"]);
}

#[test]
fn the_keypad_clicks_and_drags() {
    use crate::config::keys::{BTN_LEFT, BTN_RIGHT};
    let (mut f, id, s) = setup(MOUSE);
    let w = f.windows()[0].clone();
    let r = f.hecate().hecate.wm.window_rect(&w);
    f.hecate()
        .warp_pointer((r.loc.x as f64 + 50., r.loc.y as f64 + 50.).into());
    let buttons = |f: &mut Fixture| {
        f.double_roundtrip(id);
        let events = std::mem::take(&mut f.client(id).state.pointer_events);
        let button = |e| match e {
            wl_pointer::Event::Button { button, state, .. } => {
                let down = matches!(state, WEnum::Value(wl_pointer::ButtonState::Pressed));
                Some((button, down))
            }
            _ => None,
        };
        events.into_iter().filter_map(button).collect::<Vec<_>>()
    };
    buttons(&mut f);
    tap(&mut f, KP_5);
    assert_eq!(buttons(&mut f), [(BTN_LEFT, true), (BTN_LEFT, false)], "a click");
    tap(&mut f, KP_0);
    assert_eq!(buttons(&mut f), [(BTN_LEFT, true)], "a drag");
    tap(&mut f, KP_DOT);
    assert_eq!(buttons(&mut f), [(BTN_LEFT, false)]);
    tap(&mut f, KP_MINUS);
    tap(&mut f, KP_0);
    assert_eq!(buttons(&mut f), [(BTN_RIGHT, true)]);
    assert!(f.hecate().hecate.seat.get_pointer().unwrap().is_grabbed());
    // The lock ends a drag.
    f.client(id).lock_session();
    f.double_roundtrip(id);
    assert!(!f.hecate().hecate.seat.get_pointer().unwrap().is_grabbed());
    assert!(typed(&mut f, id, &s).is_empty());
}

#[test]
fn the_pointer_hides_when_unused_and_shows_when_used() {
    let (mut f, ..) = setup("[cursor]\nhide_after_ms = 60\n");
    let hidden = |f: &mut Fixture| f.hecate().hecate.pointer_hidden();
    physical_motion(&mut f, 5., 5.);
    assert!(!hidden(&mut f));
    wait(&mut f, 30);
    physical_motion(&mut f, 5., 5.);
    wait(&mut f, 40);
    assert!(!hidden(&mut f), "used 40 ms ago");
    wait(&mut f, 60);
    assert!(hidden(&mut f));
    physical_motion(&mut f, 1., 0.);
    assert!(!hidden(&mut f));
    wait(&mut f, 100);
    assert!(hidden(&mut f), "and again");
    f.hecate().apply_config(Default::default());
    assert!(!hidden(&mut f), "turned off");
}

#[test]
fn the_pointer_hides_while_typing() {
    let (mut f, ..) = setup("[cursor]\nhide_while_typing = true\n");
    let hidden = |f: &mut Fixture| f.hecate().hecate.pointer_hidden();
    tap(&mut f, SHIFT);
    physical_key(&mut f, SUPER, true);
    tap(&mut f, 4);
    physical_key(&mut f, SUPER, false);
    assert!(!hidden(&mut f), "modifiers and binds aren't typing");
    tap(&mut f, A);
    assert!(hidden(&mut f));
    physical_motion(&mut f, 1., 0.);
    assert!(!hidden(&mut f));
}
