//! Hot corners.

use smithay::backend::input::{ButtonState, InputTime};

use super::client::ClientId;
use super::fixture::Fixture;
use super::virtual_output::move_abs;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::KeyboardInteractivity,
};

use crate::config::keys::BTN_LEFT;
use crate::wm::WindowExt;

const RED: [u8; 4] = [255, 0, 0, 255];

/// Every corner opens the overview, so one flag tells whether a corner did something.
const ALL: &str = "[hot_corners]\ntop_left = \"toggle_overview\"\ntop_right = \"toggle_overview\"\n\
                   bottom_left = \"toggle_overview\"\nbottom_right = \"toggle_overview\"\n";

fn setup(toml: &str) -> (Fixture, ClientId) {
    let mut f = Fixture::with_toml(toml);
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, Some("app"));
    f.hecate().warp_pointer((960., 540.).into());
    (f, id)
}

fn motion(f: &mut Fixture, dx: f64, dy: f64) {
    f.hecate()
        .pointer_motion((dx, dy).into(), (dx, dy).into(), InputTime::now());
}

fn button(f: &mut Fixture, state: ButtonState) {
    f.hecate().pointer_button(BTN_LEFT, state, InputTime::now());
}

fn open(f: &mut Fixture) -> bool {
    f.hecate().hecate.overview.open
}

#[test]
fn a_visit_to_a_corner_counts_once() {
    for (dx, dy) in [(-3000., -3000.), (3000., -3000.), (-3000., 3000.), (3000., 3000.)] {
        let (mut f, _) = setup(ALL);
        motion(&mut f, dx, dy);
        assert!(open(&mut f), "({dx}, {dy})");
        motion(&mut f, dx, dy);
        motion(&mut f, -dx / 1000., -dy / 1000.);
        motion(&mut f, dx, dy);
        assert!(open(&mut f), "a hand that trembles stays one visit");
        // Away and back: closed again, over the open overview.
        motion(&mut f, -dx / 10., -dy / 10.);
        motion(&mut f, dx, dy);
        assert!(!open(&mut f), "({dx}, {dy}) again");
    }
}

#[test]
fn corners_do_nothing_by_default_and_edges_never_do() {
    let (mut f, _) = setup("");
    motion(&mut f, -3000., -3000.);
    assert!(!open(&mut f));
    let (mut f, _) = setup(ALL);
    motion(&mut f, -3000., 0.);
    motion(&mut f, 1000., -3000.);
    assert!(!open(&mut f));
    let (mut f, _) = setup("[hot_corners]\ntop_left = \"none\"\nbottom_right = \"toggle_overview\"");
    motion(&mut f, -3000., -3000.);
    assert!(!open(&mut f));
    motion(&mut f, 3000., 3000.);
    assert!(open(&mut f));
}

#[test]
fn a_corner_between_two_screens_is_no_corner() {
    let (mut f, _) = setup(ALL);
    f.add_output("headless-2", (1920, 1080));
    f.hecate().warp_pointer((1900., 40.).into());
    motion(&mut f, 19., -40.);
    assert!(!open(&mut f), "the pointer goes on to the next screen");
    motion(&mut f, 1., 0.);
    assert!(!open(&mut f));
    motion(&mut f, 3000., -3000.);
    assert!(open(&mut f), "the far corner is one");
}

/// A window dropped into a corner snaps there. Letting go of it, and the next small movement,
/// open nothing.
#[test]
fn a_drag_into_a_corner_is_not_a_visit() {
    let (mut f, _) = setup(ALL);
    let w = f.windows()[0].clone();
    button(&mut f, ButtonState::Pressed);
    f.hecate().start_interactive_move(&w, None);
    motion(&mut f, -3000., -3000.);
    assert!(!open(&mut f));
    button(&mut f, ButtonState::Released);
    motion(&mut f, 2., 2.);
    motion(&mut f, -9., -9.);
    assert!(!open(&mut f));
    motion(&mut f, 300., 300.);
    motion(&mut f, -900., -900.);
    assert!(open(&mut f), "a visit of its own is");
}

#[test]
fn corners_are_quiet_while_the_overview_drags() {
    let (mut f, _) = setup(ALL);
    f.hecate().open_overview();
    let slot = f.hecate().hecate.overview.per_output["headless-1"][0].slot.frame;
    f.hecate()
        .warp_pointer(crate::wm::geometry::center(slot).to_f64());
    button(&mut f, ButtonState::Pressed);
    motion(&mut f, 40., 0.);
    motion(&mut f, -3000., -3000.);
    assert!(open(&mut f), "a window is dragged");
}

#[test]
fn corners_are_quiet_while_a_game_holds_the_pointer_or_fills_the_screen() {
    let (mut f, id) = setup(ALL);
    // As large as the screen, so that the pointer stays over it in the corner.
    let game = f.map_window(id, (1920, 1080), RED, Some("game"));
    f.windows()[1].data().loc = (0, 0).into();
    move_abs(&mut f, false, 0.5, 0.5);
    f.double_roundtrip(id);
    let lock = f.client(id).state.lock_pointer(&game);
    f.double_roundtrip(id);
    assert!(f.hecate().pointer_constraint_active());
    move_abs(&mut f, false, 0., 0.);
    assert!(!open(&mut f));
    lock.destroy();
    f.double_roundtrip(id);

    let w = f.windows()[1].clone();
    f.hecate().set_fullscreen(&w, true, None);
    f.hecate().warp_pointer((960., 540.).into());
    motion(&mut f, 3000., 3000.);
    assert!(!open(&mut f), "a game fills the screen");
    f.hecate().set_fullscreen(&w, false, None);
    motion(&mut f, -900., -500.);
    motion(&mut f, 3000., 3000.);
    assert!(open(&mut f));
}

#[test]
fn corners_do_nothing_under_the_lock() {
    let (mut f, _) = setup("[hot_corners]\ntop_left = { workspace = 2 }");
    let locker = f.add_client();
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    let workspace = |f: &mut Fixture| {
        let wm = &f.hecate().hecate.wm;
        let o = wm.outputs().next().unwrap().clone();
        wm.workspace_index(wm.active_workspace_id(&o)).unwrap()
    };
    motion(&mut f, -3000., -3000.);
    assert_eq!(workspace(&mut f), 1);
    f.client(locker).unlock_session();
    f.double_roundtrip(locker);
    motion(&mut f, 1., 1.);
    motion(&mut f, -5., -5.);
    assert_eq!(workspace(&mut f), 1, "it went in there under the lock");
    motion(&mut f, 300., 300.);
    motion(&mut f, -900., -900.);
    assert_eq!(workspace(&mut f), 2);
}

/// Keybinds are off for a program that gets everything, and a prompt has the input to itself.
#[test]
fn corners_wait_for_keybinds_and_prompts() {
    let (mut f, id) = setup("[hot_corners]\ntop_left = \"toggle_show_desktop\"");
    let shown = |f: &mut Fixture| f.hecate().hecate.wm.show_desktop;
    f.hecate().hecate.keybinds_enabled = false;
    motion(&mut f, -3000., -3000.);
    assert!(!shown(&mut f), "keybinds are off");
    f.hecate().hecate.keybinds_enabled = true;
    motion(&mut f, 300., 300.);
    let prompt = super::client_death::map_layer(&mut f, id, Layer::Overlay, KeyboardInteractivity::Exclusive);
    motion(&mut f, -3000., -3000.);
    assert!(!shown(&mut f), "a prompt is up");
    motion(&mut f, 300., 300.);
    prompt.destroy();
    f.double_roundtrip(id);
    motion(&mut f, -3000., -3000.);
    assert!(shown(&mut f));
}
