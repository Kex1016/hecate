//! When the compositor's empty slots are called, as their comments promise. A task that fills one
//! in tests what it does and drops its part here.

use smithay::backend::input::{ButtonState, InputTime};

use super::client::ClientId;
use super::fixture::Fixture;
use super::virtual_output::move_abs;
use crate::config::keys::BTN_LEFT;
use crate::wm::WindowExt;
use crate::wm::window::ResizeEdge;

const RED: [u8; 4] = [255, 0, 0, 255];

fn setup() -> (Fixture, ClientId) {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    (f, id)
}

/// The calls since the last time.
fn calls(f: &mut Fixture) -> Vec<String> {
    f.hecate().hecate.slot_calls.take()
}

fn motion(f: &mut Fixture, dx: f64, dy: f64) {
    f.hecate()
        .pointer_motion((dx, dy).into(), (dx, dy).into(), InputTime::now());
}

fn button(f: &mut Fixture, state: ButtonState) {
    f.hecate().pointer_button(BTN_LEFT, state, InputTime::now());
}

#[test]
fn corners_follow_the_pointer_unless_the_overview_drags() {
    let (mut f, id) = setup();
    f.map_window(id, (400, 300), RED, Some("app"));
    calls(&mut f);
    motion(&mut f, 5., 5.);
    assert_eq!(calls(&mut f), ["corner"]);

    f.hecate().open_overview();
    motion(&mut f, 5., 5.);
    assert_eq!(calls(&mut f), ["corner"], "the overview has corners too");
    let slot = f.hecate().hecate.overview.per_output["headless-1"][0].slot.frame;
    let at = smithay::utils::Point::from((slot.loc.x + slot.size.w / 2, slot.loc.y + slot.size.h / 2));
    f.hecate().warp_pointer(at.to_f64());
    button(&mut f, ButtonState::Pressed);
    assert!(f.hecate().hecate.overview.drag.is_some());
    calls(&mut f);
    motion(&mut f, 40., 0.);
    assert!(calls(&mut f).is_empty(), "a window is dragged");
}

#[test]
fn corners_are_quiet_while_a_game_holds_the_pointer() {
    let (mut f, id) = setup();
    let game = f.map_window(id, (400, 300), RED, Some("game"));
    move_abs(&mut f, false, 0.5, 0.5);
    f.double_roundtrip(id);
    assert!(calls(&mut f).contains(&"corner".to_string()));
    let _lock = f.client(id).state.lock_pointer(&game);
    f.double_roundtrip(id);
    assert!(f.hecate().pointer_constraint_active());
    move_abs(&mut f, false, 0.51, 0.51);
    assert!(calls(&mut f).is_empty());
}

#[test]
fn a_dialog_is_never_asked_for_its_last_place() {
    let (mut f, id) = setup();
    let parent = f.map_window(id, (800, 600), RED, Some("app"));
    assert_eq!(calls(&mut f), ["place", "place"], "its size, then its position");

    let top = f.client(id).window(&parent).xdg_toplevel.clone();
    let dialog = f.client(id).create_window();
    let surface = dialog.surface.clone();
    dialog.set_parent(Some(&top));
    dialog.commit();
    f.double_roundtrip(id);
    f.ack_and_resize(id, &surface, RED);
    assert_eq!(f.windows().len(), 2);
    assert!(calls(&mut f).is_empty());
}

#[test]
fn a_resized_window_is_remembered_at_the_size_it_ends_up_with() {
    let (mut f, id) = setup();
    let surface = f.map_window(id, (400, 300), RED, Some("app"));
    let w = f.windows()[0].clone();
    let r = f.hecate().hecate.wm.window_rect(&w);
    f.hecate()
        .warp_pointer((r.loc + r.size.to_point() - smithay::utils::Point::from((10, 10))).to_f64());
    button(&mut f, ButtonState::Pressed);
    f.hecate()
        .start_interactive_resize(&w, ResizeEdge::BottomRight, None);
    motion(&mut f, 60., 40.);
    f.double_roundtrip(id);
    calls(&mut f);
    button(&mut f, ButtonState::Released);
    f.double_roundtrip(id);
    assert!(!w.data().resizing, "the resize is over");
    assert!(calls(&mut f).is_empty(), "the client still has its old size");

    f.ack_and_resize(id, &surface, RED);
    assert_eq!(calls(&mut f), ["remember 460x340"]);
    f.ack_and_resize(id, &surface, RED);
    assert!(calls(&mut f).is_empty(), "once");
}
