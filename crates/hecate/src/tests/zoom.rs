//! Screen zoom and colour filters (`accessibility.zoom`, `accessibility.color_filter`).
//!
//! The screen is 400×300, #102030, with a 100×100 red window at (150, 100)..(250, 200).

use std::time::{Duration, Instant};

use smithay::backend::input::InputEvent;
use smithay::reexports::wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;

use super::client::ClientId;
use super::fixture::{Fixture, Frame};
use super::remote::{Fake, Wheel, physical_key, physical_motion};
use crate::config::action::Action;
use crate::wm::WindowExt as _;

const RED: [u8; 4] = [255, 0, 0, 255];
const BG: [u8; 3] = [0x10, 0x20, 0x30];
const SUPER: u32 = 125;
const ALT: u32 = 56;
const KEY_8: u32 = 9;
const KEY_MINUS: u32 = 12;
const KEY_EQUAL: u32 = 13;

fn fixture(extra: &str) -> Option<(Fixture, ClientId)> {
    let mut f = Fixture::with_toml(&format!(
        "[general]\nbackground_color = \"#102030\"\n[border]\nwidth = 0\n[animations]\nenable = false\n{extra}"
    ));
    if !f.enable_rendering() {
        return None;
    }
    f.add_output("headless-1", (400, 300));
    let id = f.add_client();
    f.map_shm_window(id, (100, 100), RED);
    pointer(&mut f, 200., 150.);
    Some((f, id))
}

fn pointer(f: &mut Fixture, x: f64, y: f64) {
    f.hecate().warp_pointer((x, y).into());
    f.dispatch();
}

fn zoom_to(f: &mut Fixture, level: f64) {
    f.hecate().do_action(Action::ZoomTo(level), None);
    f.dispatch();
}

/// The top left corner and the size of what is in view.
fn view(f: &mut Fixture) -> Option<(f64, f64, f64, f64)> {
    f.dispatch();
    let hecate = &f.hecate().hecate;
    let output = hecate.wm.outputs().next().unwrap();
    let v = hecate.zoom.view(output)?;
    Some((v.loc.x, v.loc.y, v.size.w, v.size.h))
}

/// Without the map, which is in the way of small screens' corners.
fn shown(f: &mut Fixture) -> Frame {
    f.hecate().hecate.zoom.hide_map();
    f.render("headless-1")
}

fn chord(f: &mut Fixture, key: u32) {
    for (key, down) in [
        (SUPER, true),
        (ALT, true),
        (key, true),
        (key, false),
        (ALT, false),
        (SUPER, false),
    ] {
        physical_key(f, key, down);
    }
    f.dispatch();
}

#[test]
fn the_picture_of_an_unplugged_screen_goes() {
    let Some((mut f, _)) = fixture("[accessibility.color_filter]\nkind = \"grey\"\n") else {
        return;
    };
    f.add_output("headless-2", (640, 480));
    f.render("headless-1");
    f.render("headless-2");
    assert_eq!(f.hecate().hecate.zoom.pictures(), 2);
    let second = f.hecate().hecate.wm.outputs().last().unwrap().clone();
    f.hecate().hecate.remove_output(&second);
    f.dispatch();
    assert_eq!(f.hecate().hecate.zoom.pictures(), 1);
}

#[test]
fn the_part_in_view_fills_the_screen_with_square_pixels() {
    let Some((mut f, _)) = fixture("") else { return };
    zoom_to(&mut f, 2.);
    assert_eq!(view(&mut f), Some((100., 75., 200., 150.)), "around the pointer");
    let frame = shown(&mut f);
    // The window is at (150, 100)..(250, 200) of the desktop: (100, 50)..(300, 250) here.
    for (x, y, color) in [
        (99, 150, BG),
        (100, 150, [255, 0, 0]),
        (299, 150, [255, 0, 0]),
        (300, 150, BG),
        (200, 49, BG),
        (200, 50, [255, 0, 0]),
        (200, 249, [255, 0, 0]),
        (200, 250, BG),
    ] {
        frame.assert_rgb(x, y, color, "nothing smoothed at the edge");
    }
    zoom_to(&mut f, 1.);
    assert_eq!(view(&mut f), None);
    f.render("headless-1")
        .assert_rgb(149, 150, BG, "the whole screen again");
}

#[test]
fn only_what_changed_is_drawn_and_it_lands_in_the_right_place() {
    let Some((mut f, id)) = fixture("") else { return };
    zoom_to(&mut f, 2.);
    shown(&mut f);
    // A window that comes while zoomed, twice so the second frame has only its damage.
    f.map_shm_window(id, (20, 20), [0, 255, 0, 255]);
    let w = f.windows().pop().unwrap();
    w.data().loc = (110, 80).into();
    shown(&mut f);
    w.data().loc = (260, 180).into();
    let frame = shown(&mut f);
    frame.assert_rgb(330, 220, [0, 255, 0], "where it is now");
    frame.assert_rgb(30, 20, BG, "where it was");
}

#[test]
fn a_filter_changes_the_screen_and_not_a_screenshot() {
    let filter = "[accessibility.color_filter]\nkind = \"inverted\"\n[accessibility.zoom]\nenable = true\n";
    let Some((mut f, id)) = fixture(filter) else {
        return;
    };
    let frame = shown(&mut f);
    frame.assert_rgb(200, 150, [0, 255, 255], "the window, inverted");
    frame.assert_rgb(10, 150, [0xef, 0xdf, 0xcf], "the background, inverted");

    let output = f.client(id).output("headless-1");
    let copy = f.client(id).state.capture_output(&output, false);
    f.double_roundtrip(id);
    let buf = f.client(id).state.capture_buffer(&copy);
    copy.copy(&buf.buffer);
    f.double_roundtrip(id);
    assert_eq!(buf.rgb(200, 150), [255, 0, 0], "true colours");
    assert_eq!(buf.rgb(145, 150), BG, "and the whole screen");
}

#[test]
fn a_filter_alone_shows_all_of_the_screen() {
    let Some((mut f, _)) = fixture("[accessibility.color_filter]\nkind = \"grey\"\n") else {
        return;
    };
    assert_eq!(view(&mut f), None);
    let frame = f.render("headless-1");
    frame.assert_rgb(150, 150, [76, 76, 76], "the window's edge");
    let bg = (0.299 * 16. + 0.587 * 32. + 0.114 * 48.) as u8;
    frame.assert_rgb(149, 150, [bg, bg, bg], "the background beside it");

    // And off again, in a reload.
    let config =
        crate::config::load::from_toml_str("[general]\nbackground_color = \"#102030\"\n[border]\nwidth = 0")
            .unwrap();
    f.hecate().apply_config(config);
    f.render("headless-1")
        .assert_rgb(200, 150, [255, 0, 0], "true colours");
}

#[test]
fn the_view_follows_the_pointer() {
    let Some((mut f, _)) = fixture("") else { return };
    zoom_to(&mut f, 2.);
    physical_motion(&mut f, 60., 0.);
    assert_eq!(
        view(&mut f),
        Some((100., 75., 200., 150.)),
        "not near an edge yet"
    );
    physical_motion(&mut f, 60., 0.);
    assert_eq!(view(&mut f), Some((145., 75., 200., 150.)), "25 from its edge");
    physical_motion(&mut f, 500., 500.);
    assert_eq!(view(&mut f), Some((200., 150., 200., 150.)), "the corner");
}

#[test]
fn the_keys_work_on_the_lock_screen_too() {
    let Some((mut f, id)) = fixture("") else { return };
    chord(&mut f, KEY_8);
    assert_eq!(view(&mut f).unwrap().2, 200., "2x");
    chord(&mut f, KEY_8);
    assert_eq!(view(&mut f), None);

    f.client(id).lock_session();
    f.double_roundtrip(id);
    f.client(id).draw_lock_surfaces(400, 300, [0, 0, 255, 255]);
    f.double_roundtrip(id);
    chord(&mut f, KEY_EQUAL);
    assert!(f.hecate().hecate.wm.is_locked());
    assert!(
        (view(&mut f).unwrap().2 - 400. / 1.5).abs() < 1e-6,
        "the first step"
    );
    chord(&mut f, KEY_EQUAL);
    assert_eq!(view(&mut f).unwrap().2, 200.);
    shown(&mut f).assert_rgb(100, 100, [0, 0, 255], "the lock screen, not what is behind it");
    chord(&mut f, KEY_MINUS);
    chord(&mut f, KEY_MINUS);
    assert_eq!(view(&mut f), None, "out past the first step");
}

#[test]
fn the_wheel_zooms_on_the_lock_screen_and_other_wheel_binds_dont_work_there() {
    let Some((mut f, id)) = fixture("[binds]\n\"Mod+Shift+WheelScrollDown\" = \"exit\"\n") else {
        return;
    };
    f.client(id).lock_session();
    f.double_roundtrip(id);
    let wheel = |f: &mut Fixture, by: f64| {
        f.hecate()
            .process_input_event::<Fake>(InputEvent::PointerAxis { event: Wheel(by) });
        f.dispatch();
    };
    let workspace = |f: &mut Fixture| f.hecate().ipc_request(hecate_ipc::Request::Workspaces);
    let before = workspace(&mut f);
    physical_key(&mut f, SUPER, true);
    wheel(&mut f, 120.);
    assert_eq!(
        format!("{:?}", workspace(&mut f)),
        format!("{before:?}"),
        "Mod and the wheel"
    );
    physical_key(&mut f, ALT, true);
    wheel(&mut f, -120.);
    assert!(view(&mut f).is_some());
    wheel(&mut f, 120.);
    assert_eq!(view(&mut f), None);
}

#[test]
fn the_config_wins_when_it_changes_and_the_keys_until_then() {
    let Some((mut f, _)) = fixture("") else { return };
    zoom_to(&mut f, 3.);
    let load = |f: &mut Fixture, toml: &str| {
        let config = crate::config::load::from_toml_str(toml).unwrap();
        f.hecate().apply_config(config);
    };
    load(&mut f, "[cursor]\nsize = 32");
    assert!(
        view(&mut f).is_some(),
        "a reload for something else leaves it alone"
    );
    load(&mut f, "[accessibility.zoom]\nlevel = 4.0");
    assert_eq!(view(&mut f).unwrap().2, 100.);
    load(&mut f, "[accessibility.zoom]\nlevel = 4.0\nenable = true");
    load(&mut f, "[accessibility.zoom]\nlevel = 4.0");
    assert_eq!(view(&mut f), None);
    load(&mut f, "[accessibility.zoom]\nlevel = 100.0\nenable = true");
    assert_eq!(view(&mut f).unwrap().2, 50., "8x at most");
}

#[test]
fn the_view_goes_to_what_is_typed() {
    let Some((mut f, id)) = fixture("") else { return };
    let ti = {
        let state = &f.client(id).state;
        let manager: ZwpTextInputManagerV3 = state.bind();
        let seat = state.seats.keys().next().unwrap().clone();
        manager.get_text_input(&seat, &state.qh, ())
    };
    f.double_roundtrip(id);
    pointer(&mut f, 0., 0.);
    zoom_to(&mut f, 4.);
    assert_eq!(view(&mut f), Some((0., 0., 100., 75.)));
    // The window is at (150, 100), so this text cursor is at (190, 160).
    ti.enable();
    ti.set_cursor_rectangle(40, 60, 2, 16);
    ti.commit();
    f.double_roundtrip(id);
    let (x, y, w, h) = view(&mut f).unwrap();
    assert!(x < 190. && x + w > 192. && y < 160. && y + h > 176., "{x} {y}");

    // The pointer takes it back, and with "pointer" the text doesn't.
    physical_motion(&mut f, 1., 1.);
    assert_eq!(view(&mut f).unwrap().0, 0.);
    let config =
        crate::config::load::from_toml_str("[accessibility.zoom]\nfollow = \"pointer\"\nlevel = 4.0")
            .unwrap();
    f.hecate().apply_config(config);
    f.dispatch();
    zoom_to(&mut f, 4.);
    ti.set_cursor_rectangle(60, 60, 2, 16);
    ti.commit();
    f.double_roundtrip(id);
    assert_eq!(view(&mut f).unwrap().0, 0.);
}

#[test]
fn the_view_goes_to_a_window_that_gets_the_focus_out_of_view() {
    let Some((mut f, id)) = fixture("") else { return };
    pointer(&mut f, 0., 0.);
    zoom_to(&mut f, 4.);
    f.map_shm_window(id, (60, 40), [0, 255, 0, 255]);
    let w = f.windows().pop().unwrap();
    w.data().loc = (300, 200).into();
    let first = f.windows()[0].clone();
    f.hecate().focus_window(&first);
    f.dispatch();
    f.hecate().focus_window(&w);
    let (x, y, ..) = view(&mut f).unwrap();
    assert_eq!((x, y), (280., 182.5), "its middle in the middle");
}

#[test]
fn a_finger_lands_on_what_it_touches() {
    let Some((mut f, _)) = fixture("") else { return };
    zoom_to(&mut f, 2.);
    let h = f.hecate();
    let output = h.hecate.wm.outputs().next().unwrap().clone();
    let at = h.seen_to_desktop(&output, (100., 50.).into());
    assert_eq!((at.x, at.y), (150., 100.), "the window's corner");
}

#[test]
fn a_mirror_shows_the_same_part() {
    let mirror = "[outputs.\"headless-2\"]\nmirror = \"headless-1\"\n";
    let Some((mut f, _)) = fixture(mirror) else { return };
    // Wider than the source, so with bars: the picture is 200×150 at (50, 0).
    f.add_output("headless-2", (300, 150));
    f.dispatch();
    zoom_to(&mut f, 2.);
    let frame = f.render("headless-2");
    frame.assert_rgb(20, 75, [0, 0, 0], "a bar");
    frame.assert_rgb(95, 75, BG, "left of the window");
    frame.assert_rgb(105, 75, [255, 0, 0], "the window, twice its size");
    frame.assert_rgb(195, 75, [255, 0, 0], "the window, twice its size");
    frame.assert_rgb(205, 75, BG, "right of it");
}

#[test]
fn the_map_goes_a_second_after_the_view_stopped() {
    let Some((mut f, _)) = fixture("") else { return };
    zoom_to(&mut f, 2.);
    // The map is in the bottom right corner, 32 from the edges.
    let with = f.render("headless-1");
    let zoomed_bg = |frame: &Frame| {
        let p = frame.pixel(350, 250);
        [p[0], p[1], p[2]]
    };
    assert_ne!(zoomed_bg(&with), BG);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1100) {
        f.dispatch();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(zoomed_bg(&f.render("headless-1")), BG);
}

/// Zoomed at its middle, a screen shows the middle of what it showed, turned or not.
#[test]
fn a_turned_or_scaled_screen_zooms_the_same_way() {
    for output in ["transform = \"90\"", "transform = \"flipped-270\"", "scale = 2.0"] {
        let Some((mut f, _)) = fixture(&format!("[outputs.\"headless-1\"]\n{output}\n")) else {
            return;
        };
        let w = f.windows()[0].clone();
        w.data().loc = (60, 40).into();
        let geometry = {
            let hecate = &f.hecate().hecate;
            crate::wm::Wm::output_geometry(hecate.wm.outputs().next().unwrap()).to_f64()
        };
        pointer(&mut f, geometry.size.w / 2., geometry.size.h / 2.);
        let plain = f.render("headless-1");
        assert!(
            (0..plain.h).any(|y| (0..plain.w).any(|x| plain.pixel(x, y) == RED)),
            "{output}: the window is there"
        );
        zoom_to(&mut f, 2.);
        let zoomed = shown(&mut f);
        for y in (0..zoomed.h).step_by(7) {
            for x in (0..zoomed.w).step_by(7) {
                let from = plain.pixel(plain.w / 4 + x / 2, plain.h / 4 + y / 2);
                assert_eq!(zoomed.pixel(x, y), from, "{output}: at {x}, {y}");
            }
        }
    }
}
