//! Snap layouts: the picker of a drag and of its key, where windows land, and snapped
//! neighbours that resize together.

use smithay::backend::input::{ButtonState, InputTime, KeyState};
use smithay::desktop::Window;
use smithay::utils::{Logical, Point, Rectangle};
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::{ClientId, KeyboardEvent};
use super::fixture::Fixture;
use crate::config::action::{Action, Edge};
use crate::config::keys::BTN_LEFT;
use crate::input::touch::TouchSlot;
use crate::render::look::{Look, SET};
use crate::wm::window::{Maximized, ResizeEdge};
use crate::wm::{WindowExt, Wm};

const RED: [u8; 4] = [255, 0, 0, 255];

const ESC: u32 = 1;
const KEY_1: u32 = 2;
const KEY_3: u32 = 4;
const TAB: u32 = 15;
const ENTER: u32 = 28;
const S: u32 = 31;
const LEFT: u32 = 105;
const RIGHT: u32 = 106;
const SUPER: u32 = 125;

const NO_FRAME: &str = "[general]\ngaps = 8\n[border]\nwidth = 0\n[animations]\nenable = false\n";

fn setup(toml: &str) -> (Fixture, ClientId) {
    let mut f = Fixture::with_toml(&format!("{NO_FRAME}{toml}"));
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    (f, id)
}

fn key(f: &mut Fixture, code: u32, state: KeyState) {
    f.hecate().handle_key((code + 8).into(), state, InputTime::now());
}

fn tap(f: &mut Fixture, code: u32) {
    key(f, code, KeyState::Pressed);
    key(f, code, KeyState::Released);
    f.dispatch();
}

/// The keys the client was told of since the last time.
fn keys_told(f: &mut Fixture, id: ClientId, surface: &WlSurface) -> Vec<u32> {
    f.double_roundtrip(id);
    f.client(id)
        .state
        .recent_keyboard_events(surface)
        .filter_map(|e| match e {
            KeyboardEvent::Key { key, .. } => Some(*key),
            _ => None,
        })
        .collect()
}

fn mod_s(f: &mut Fixture) {
    key(f, SUPER, KeyState::Pressed);
    tap(f, S);
    key(f, SUPER, KeyState::Released);
    f.dispatch();
}

fn button(f: &mut Fixture, state: ButtonState) {
    f.hecate().pointer_button(BTN_LEFT, state, InputTime::now());
    f.dispatch();
}

fn go(f: &mut Fixture, x: f64, y: f64) {
    let at = f.hecate().hecate.seat.get_pointer().unwrap().current_location();
    let by = Point::from((x - at.x, y - at.y));
    f.hecate().pointer_motion(by, by, InputTime::now());
    f.dispatch();
}

fn go_to(f: &mut Fixture, at: Point<f64, Logical>) {
    go(f, at.x, at.y);
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
    Rectangle::new((x, y).into(), (w, h).into())
}

/// The rect a window was asked to take.
fn asked(w: &Window) -> Rectangle<i32, Logical> {
    let size = w.toplevel_surface().with_pending_state(|s| s.size);
    Rectangle::new(w.data().loc, size.unwrap_or_default())
}

fn window(f: &mut Fixture, id: ClientId, app: &str) -> (WlSurface, Window) {
    let surface = f.map_window(id, (400, 300), RED, Some(app));
    (surface, f.windows().pop().unwrap())
}

/// Take hold of the middle of `w` and move.
fn hold(f: &mut Fixture, w: &Window) {
    let r = f.hecate().hecate.wm.window_rect(w);
    f.hecate().warp_pointer(crate::wm::geometry::center(r).to_f64());
    button(f, ButtonState::Pressed);
    f.hecate().start_interactive_move(w, None);
}

fn landing(f: &mut Fixture) -> Option<Rectangle<i32, Logical>> {
    f.hecate().hecate.snap_layouts.landing().map(|l| l.rect)
}

fn picked(f: &mut Fixture) -> Option<(&'static str, usize)> {
    f.hecate().hecate.snap_layouts.picked()
}

fn picking(f: &mut Fixture) -> bool {
    f.hecate().hecate.snap_layouts.picking
}

fn idle(f: &mut Fixture) -> bool {
    f.hecate().hecate.snap_layouts.idle()
}

#[test]
fn dragging_to_the_top_brings_the_picker_out_and_a_zone_places_the_window() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    let before = f.hecate().hecate.wm.window_rect(&w);
    hold(&mut f, &w);
    go(&mut f, 900., 500.);
    assert!(!picking(&mut f), "not in the middle of the screen");
    go(&mut f, 900., 0.);
    assert!(picking(&mut f));
    // On the edge itself it is what it always was.
    assert_eq!(landing(&mut f), Some(rect(8, 8, 1904, 1064)));

    // Wide and narrow: the narrow zone.
    let zone = f.hecate().hecate.snap_layouts.tile_zone(2, 1);
    go_to(&mut f, zone);
    assert_eq!(picked(&mut f), Some(("wide and narrow", 2)));
    let narrow = rect(1283, 8, 629, 1064);
    assert_eq!(landing(&mut f), Some(narrow));
    assert!(f.hecate().hecate.snap_layouts.holds(&w), "seen through");
    button(&mut f, ButtonState::Released);
    assert_eq!(asked(&w), narrow);
    assert!(idle(&mut f));

    // Dragging it off gives it back the size it had.
    hold(&mut f, &w);
    go(&mut f, 900., 700.);
    assert_eq!(asked(&w).size, before.size);
    assert_eq!(w.data().snapped, None);
    button(&mut f, ButtonState::Released);
}

#[test]
fn leaving_or_escape_puts_a_drags_picker_back() {
    let (mut f, id) = setup("");
    let (surface, w) = window(&mut f, id, "app");
    hold(&mut f, &w);
    go(&mut f, 960., 0.);
    let zone = f.hecate().hecate.snap_layouts.tile_zone(0, 0);
    go_to(&mut f, zone);
    go(&mut f, 960., 600.);
    assert!(!picking(&mut f), "far away");
    assert_eq!(landing(&mut f), None);
    assert!(!f.hecate().hecate.snap_layouts.holds(&w));

    go(&mut f, 960., 0.);
    assert!(picking(&mut f));
    keys_told(&mut f, id, &surface);
    tap(&mut f, ESC);
    assert!(!picking(&mut f));
    assert!(w.data().moving, "the drag goes on");
    let told = keys_told(&mut f, id, &surface);
    assert!(told.is_empty(), "escape was the picker's: {told:?}");
    go(&mut f, 970., 0.);
    assert!(!picking(&mut f), "not while the pointer stays at the edge");
    assert_eq!(landing(&mut f), None, "nor does the edge itself maximize");
    go(&mut f, 970., 300.);
    go(&mut f, 970., 0.);
    assert!(picking(&mut f));
    // Between the tiles there is nothing to land on.
    go(&mut f, 970., 14.);
    assert_eq!(landing(&mut f), None);
    let r = w.data().loc;
    button(&mut f, ButtonState::Released);
    assert_eq!(w.data().loc, r);
    assert_eq!(w.data().maximized, Maximized::No);
    assert!(idle(&mut f));
}

#[test]
fn edges_show_where_the_window_lands_and_can_be_off() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    for (at, to) in [
        ((0., 540.), rect(8, 8, 948, 1064)),
        ((1919., 540.), rect(964, 8, 948, 1064)),
        ((0., 0.), rect(8, 8, 948, 528)),
        ((1919., 1079.), rect(964, 544, 948, 528)),
    ] {
        hold(&mut f, &w);
        go(&mut f, 960., 540.);
        go(&mut f, at.0, at.1);
        assert!(!picking(&mut f), "{at:?}");
        assert_eq!(landing(&mut f), Some(to), "{at:?}");
        button(&mut f, ButtonState::Released);
        assert_eq!(asked(&w), to, "{at:?}");
        assert!(idle(&mut f));
    }

    let (mut f, id) = setup("[snapping]\nedges = false\nlayouts = false");
    let (_, w) = window(&mut f, id, "app");
    for at in [(0., 540.), (960., 0.)] {
        hold(&mut f, &w);
        go(&mut f, 960., 540.);
        go(&mut f, at.0, at.1);
        assert!(!picking(&mut f));
        assert_eq!(landing(&mut f), None);
        button(&mut f, ButtonState::Released);
        assert_eq!(w.data().snapped, None, "{at:?}");
        assert_eq!(w.data().maximized, Maximized::No, "{at:?}");
    }
    // Neither does the key work.
    mod_s(&mut f);
    assert!(!picking(&mut f));
}

/// The frame is on the screen the pointer is on, and so the window goes there, however much of
/// it hangs over another screen.
#[test]
fn a_window_lands_on_the_pointers_screen() {
    let (mut f, id) = setup("");
    f.add_output("headless-2", (2560, 1080));
    f.double_roundtrip(id);
    let (_, w) = window(&mut f, id, "app");
    let r = f.hecate().hecate.wm.window_rect(&w);
    // By its right end: most of the window stays on the first screen.
    f.hecate()
        .warp_pointer((r.loc.to_f64()) + Point::from((390., 150.)));
    button(&mut f, ButtonState::Pressed);
    f.hecate().start_interactive_move(&w, None);
    go(&mut f, 1925., 540.);
    assert_eq!(landing(&mut f), Some(rect(1928, 8, 1268, 1064)));
    button(&mut f, ButtonState::Released);
    assert_eq!(asked(&w), rect(1928, 8, 1268, 1064));
    let s = f.hecate();
    let second = s.hecate.wm.output_by_name("headless-2").unwrap().clone();
    let there = s.hecate.wm.active_workspace_id(&second);
    if s.hecate.wm.scope == crate::config::WorkspaceScope::PerOutput {
        assert_eq!(w.data().workspace, there);
    }

    // A wide screen's picker has the wide layouts.
    hold(&mut f, &w);
    go(&mut f, 3000., 500.);
    go(&mut f, 3000., 0.);
    let zone = f.hecate().hecate.snap_layouts.tile_zone(1, 1);
    go_to(&mut f, zone);
    assert_eq!(picked(&mut f), Some(("middle and sides", 2)));
    button(&mut f, ButtonState::Released);
}

#[test]
fn the_picker_by_key() {
    let (mut f, id) = setup("");
    let (surface, w) = window(&mut f, id, "app");
    let r = f.hecate().hecate.wm.window_rect(&w);
    keys_told(&mut f, id, &surface);
    mod_s(&mut f);
    assert_eq!(picked(&mut f), Some(("halves", 1)));
    tap(&mut f, RIGHT);
    tap(&mut f, RIGHT);
    tap(&mut f, RIGHT);
    assert_eq!(picked(&mut f), Some(("main and stack", 1)));
    tap(&mut f, TAB);
    assert_eq!(picked(&mut f), Some(("main and stack", 2)));
    tap(&mut f, LEFT);
    tap(&mut f, KEY_3);
    assert_eq!(
        picked(&mut f),
        Some(("wide and narrow", 1)),
        "it has no third zone"
    );
    tap(&mut f, ESC);
    assert!(idle(&mut f));
    assert_eq!(f.hecate().hecate.wm.window_rect(&w), r, "nothing happened");

    // A number places at once, enter the marked zone.
    mod_s(&mut f);
    tap(&mut f, RIGHT);
    tap(&mut f, KEY_3);
    assert_eq!(asked(&w), rect(1283, 8, 629, 1064));
    assert!(idle(&mut f));
    // It opens on the zone the window is in.
    mod_s(&mut f);
    assert_eq!(picked(&mut f), Some(("thirds", 3)));
    tap(&mut f, TAB);
    tap(&mut f, ENTER);
    assert_eq!(asked(&w), rect(8, 8, 629, 1064));
    // The whole screen is maximized; the size from before all that comes back.
    mod_s(&mut f);
    for _ in 0..4 {
        tap(&mut f, RIGHT);
    }
    assert_eq!(picked(&mut f), Some(("whole screen", 1)));
    tap(&mut f, KEY_1);
    assert_eq!(w.data().maximized, Maximized::Both);
    f.hecate().unsnap(&w);
    assert_eq!(asked(&w).size, r.size);
    // Its own bind closes it.
    mod_s(&mut f);
    assert!(picking(&mut f));
    mod_s(&mut f);
    assert!(idle(&mut f));
    let told = keys_told(&mut f, id, &surface);
    assert!(
        told.iter().all(|k| *k == SUPER),
        "the picker's keys are its own: {told:?}"
    );
}

#[test]
fn clicks_pick_a_zone_or_put_the_picker_away() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    let r = f.hecate().hecate.wm.window_rect(&w);
    f.hecate().warp_pointer(crate::wm::geometry::center(r).to_f64());
    f.double_roundtrip(id);
    let buttons = |f: &mut Fixture| {
        f.double_roundtrip(id);
        f.client(id)
            .state
            .pointer_events
            .iter()
            .filter(|e| format!("{e:?}").contains("Button"))
            .count()
    };
    let before = buttons(&mut f);
    f.hecate().do_action(Action::SnapPicker, None);
    f.dispatch();
    let zone = f.hecate().hecate.snap_layouts.tile_zone(4, 3);
    go_to(&mut f, zone);
    assert_eq!(picked(&mut f), Some(("quarters", 4)));
    button(&mut f, ButtonState::Pressed);
    button(&mut f, ButtonState::Released);
    assert_eq!(asked(&w), rect(964, 544, 948, 528));
    assert!(idle(&mut f));

    f.hecate().do_action(Action::SnapPicker, None);
    f.dispatch();
    go(&mut f, 1000., 1000.);
    button(&mut f, ButtonState::Pressed);
    button(&mut f, ButtonState::Released);
    assert!(idle(&mut f));
    assert_eq!(asked(&w), rect(964, 544, 948, 528));
    assert_eq!(buttons(&mut f), before, "no click reached the window");
}

fn finger(i: u32) -> TouchSlot {
    Some(i).into()
}

fn touch_down(f: &mut Fixture, i: u32, at: Point<f64, Logical>) {
    f.hecate().touch_down(finger(i), at, InputTime::now());
    f.hecate().touch_frame();
    f.dispatch();
}

fn touch_up(f: &mut Fixture, i: u32) {
    f.hecate().touch_up(finger(i), InputTime::now());
    f.hecate().touch_frame();
    f.dispatch();
}

/// The picker by its key, over a window that would see any touch that got through.
fn picker_over(f: &mut Fixture, id: ClientId) -> Window {
    let (_, w) = window(f, id, "app");
    f.hecate().do_action(Action::SnapPicker, Some(w.clone()));
    f.dispatch();
    w
}

fn tile_zone(f: &mut Fixture, layout: usize, zone: usize) -> Point<f64, Logical> {
    f.hecate().hecate.snap_layouts.tile_zone(layout, zone)
}

#[test]
fn a_finger_picks_the_zone_it_lifts_from() {
    let (mut f, id) = setup("");
    let w = picker_over(&mut f, id);
    let (first, second) = (tile_zone(&mut f, 0, 0), tile_zone(&mut f, 0, 1));
    touch_down(&mut f, 0, first);
    assert_eq!(picked(&mut f), Some(("halves", 1)), "shown while it is down");
    // A second finger neither picks nor closes.
    touch_down(&mut f, 1, (5., 5.).into());
    f.hecate().touch_motion(finger(0), second, InputTime::now());
    touch_up(&mut f, 1);
    assert_eq!(picked(&mut f), Some(("halves", 2)));
    touch_up(&mut f, 0);
    assert_eq!(asked(&w), rect(964, 8, 948, 1064));
    assert!(idle(&mut f));
    // The next one is the window's again.
    f.double_roundtrip(id);
    assert!(f.client(id).state.touch_serial.is_none(), "no touch got through");
    touch_down(&mut f, 0, (1000., 100.).into());
    f.double_roundtrip(id);
    assert!(f.client(id).state.touch_serial.is_some());
}

#[test]
fn a_tap_beside_the_picker_closes_it() {
    let (mut f, id) = setup("");
    let w = picker_over(&mut f, id);
    let before = asked(&w);
    // Off a zone and back beside the panel: nothing.
    let zone = tile_zone(&mut f, 0, 0);
    touch_down(&mut f, 0, zone);
    f.hecate()
        .touch_motion(finger(0), (960., 1000.).into(), InputTime::now());
    touch_up(&mut f, 0);
    assert!(picked(&mut f).is_some(), "still out");
    touch_down(&mut f, 0, (960., 1000.).into());
    touch_up(&mut f, 0);
    assert!(idle(&mut f));
    assert_eq!(asked(&w), before);
    f.double_roundtrip(id);
    assert!(f.client(id).state.touch_serial.is_none(), "no touch got through");
}

/// The picker goes while a finger is on it: lifting it places nothing, there or in the next one.
#[test]
fn a_finger_picks_only_in_the_picker_it_came_down_on() {
    let (mut f, id) = setup("");
    let w = picker_over(&mut f, id);
    let before = asked(&w);
    let zone = tile_zone(&mut f, 0, 0);
    touch_down(&mut f, 0, zone);
    tap(&mut f, ESC);
    f.hecate().do_action(Action::SnapPicker, Some(w.clone()));
    f.dispatch();
    touch_up(&mut f, 0);
    assert!(picked(&mut f).is_some(), "the new one stays");
    touch_down(&mut f, 0, zone);
    let locker = f.add_client();
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    touch_up(&mut f, 0);
    assert_eq!(asked(&w), before);
    assert!(idle(&mut f));
}

#[test]
fn the_pen_picks_a_zone() {
    use super::popup_grab::pen;
    use smithay::backend::input::{InputEvent, TabletToolTipState::*};
    use smithay::input::tablet::TabletSeatTrait;
    let (mut f, id) = setup("");
    let w = picker_over(&mut f, id);
    f.hecate().hecate.seat.tablet_seat().add_tool(&pen::tool());
    let tip = |f: &mut Fixture, at: Point<f64, Logical>| {
        for state in [Down, Up] {
            f.hecate().hecate.pointer_location = at;
            let event = pen::Tip(state);
            f.hecate()
                .process_input_event(InputEvent::<pen::Pen>::TabletToolTip { event });
            f.dispatch();
        }
    };
    let zone = tile_zone(&mut f, 0, 0);
    tip(&mut f, zone);
    assert_eq!(asked(&w), rect(8, 8, 948, 1064));
    assert!(idle(&mut f), "and its lifting was taken too");
    f.hecate().do_action(Action::SnapPicker, Some(w.clone()));
    f.dispatch();
    tip(&mut f, (960., 1000.).into());
    assert!(idle(&mut f));
    assert_eq!(asked(&w), rect(8, 8, 948, 1064));
}

/// Hovering, scrolling and focus that follows the mouse: none of it reaches the app below.
#[test]
fn the_app_below_the_picker_has_no_pointer() {
    let (mut f, id) = setup("[focus]\nfollow_mouse = true\n");
    let (_, below) = window(&mut f, id, "below");
    let (_, w) = window(&mut f, id, "app");
    f.hecate().snap_to_edge(&below, Edge::Left);
    f.hecate().snap_to_edge(&w, Edge::Right);
    f.double_roundtrip(id);
    f.hecate().focus_window(&w);
    f.hecate().warp_pointer((1000., 40.).into());
    let focus = |f: &mut Fixture| f.hecate().hecate.seat.get_pointer().unwrap().current_focus();
    assert!(focus(&mut f).is_some());
    f.hecate().do_action(Action::SnapPicker, None);
    f.dispatch();
    assert!(focus(&mut f).is_none(), "gone before the pointer moves");
    go(&mut f, 40., 40.);
    assert!(focus(&mut f).is_none());
    assert_eq!(f.hecate().focused_window(), Some(w));
    tap(&mut f, ESC);
    f.dispatch();
    assert!(focus(&mut f).is_some(), "and back before it moves");
}

#[test]
fn the_picker_goes_with_its_window_and_stays_out_of_the_way() {
    let (mut f, id) = setup("");
    f.hecate().do_action(Action::SnapPicker, None);
    assert!(idle(&mut f), "no window, no picker");
    let (_, w) = window(&mut f, id, "app");
    f.hecate().open_overview();
    f.hecate().do_action(Action::SnapPicker, Some(w.clone()));
    assert!(idle(&mut f), "the overview is open");
    f.hecate().close_overview(None);
    f.hecate().do_action(Action::SnapPicker, None);
    assert!(picking(&mut f));
    f.hecate().open_overview();
    f.dispatch();
    assert!(!picking(&mut f), "the overview closes it");
    f.hecate().close_overview(None);

    f.hecate().set_fullscreen(&w, true, None);
    f.hecate().do_action(Action::SnapPicker, None);
    assert!(idle(&mut f), "a fullscreen window has no zone");
    f.hecate().set_fullscreen(&w, false, None);
    f.hecate().do_action(Action::SnapPicker, None);
    assert!(picking(&mut f));
    f.kill_client(id);
    f.dispatch();
    f.dispatch();
    assert!(idle(&mut f), "its window is gone");
}

/// Every way in is shut under the lock, and one that was open is gone after it.
#[test]
fn nothing_snaps_under_the_lock() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    // A drag with a zone under the pointer.
    hold(&mut f, &w);
    go(&mut f, 960., 0.);
    let zone = f.hecate().hecate.snap_layouts.tile_zone(0, 0);
    go_to(&mut f, zone);
    assert!(landing(&mut f).is_some());
    let locker = f.add_client();
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    assert!(idle(&mut f));
    assert_eq!(w.data().snapped, None, "the lock drops nothing into a zone");

    mod_s(&mut f);
    f.hecate().do_action(Action::SnapPicker, Some(w.clone()));
    assert!(idle(&mut f));
    f.client(locker).unlock_session();
    f.double_roundtrip(locker);
    f.dispatch();
    assert!(!f.hecate().hecate.wm.is_locked());
    assert!(idle(&mut f));
    f.hecate().do_action(Action::SnapPicker, Some(w));
    assert!(picking(&mut f), "the same way works again");
}

// ------------------------------------------------------------ neighbours

/// Two or more windows of one app, snapped and settled there.
fn snapped(f: &mut Fixture, id: ClientId, edges: &[Edge]) -> Vec<(WlSurface, Window)> {
    let windows: Vec<_> = edges.iter().map(|_| window(f, id, "app")).collect();
    for ((surface, w), edge) in windows.iter().zip(edges) {
        f.hecate().snap_to_edge(w, *edge);
        f.double_roundtrip(id);
        f.ack_and_resize(id, surface, RED);
    }
    windows
}

/// Drag `w` by `edge` as far as `by` and let go; every client keeps up.
fn resize(
    f: &mut Fixture,
    id: ClientId,
    all: &[(WlSurface, Window)],
    w: usize,
    edge: ResizeEdge,
    by: (f64, f64),
) {
    f.hecate().warp_pointer((960., 540.).into());
    button(f, ButtonState::Pressed);
    f.hecate().start_interactive_resize(&all[w].1, edge, None);
    for step in 1..=4 {
        let part = f64::from(step) / 4.;
        go(f, 960. + by.0 * part, 540. + by.1 * part);
        f.double_roundtrip(id);
        for (surface, _) in all {
            f.ack_and_resize(id, surface, RED);
        }
    }
    button(f, ButtonState::Released);
    f.double_roundtrip(id);
    for (surface, _) in all {
        f.ack_and_resize(id, surface, RED);
    }
}

fn rects(f: &mut Fixture, all: &[(WlSurface, Window)]) -> Vec<Rectangle<i32, Logical>> {
    all.iter()
        .map(|(_, w)| f.hecate().hecate.wm.window_rect(w))
        .collect()
}

#[test]
fn snapped_neighbours_resize_together() {
    let (mut f, id) = setup("");
    let all = snapped(&mut f, id, &[Edge::Left, Edge::Right]);
    assert_eq!(
        rects(&mut f, &all),
        [rect(8, 8, 948, 1064), rect(964, 8, 948, 1064)]
    );
    resize(&mut f, id, &all, 0, ResizeEdge::Right, (200., 50.));
    assert_eq!(
        rects(&mut f, &all),
        [rect(8, 8, 1148, 1064), rect(1164, 8, 748, 1064)]
    );
    // And by the other window's side of the same edge.
    resize(&mut f, id, &all, 1, ResizeEdge::Left, (-300., 0.));
    assert_eq!(
        rects(&mut f, &all),
        [rect(8, 8, 848, 1064), rect(864, 8, 1048, 1064)]
    );
    assert!(idle(&mut f));
    for (_, w) in &all {
        let d = w.data();
        assert!(d.snapped.is_some() && !d.resizing && d.resize_edge.is_none());
        assert_eq!(d.resize_limits, None);
    }
    // They fit themselves to a screen that changes, at the split they have.
    f.hecate()
        .hecate
        .config
        .margins
        .push(toml::from_str("top = 40").expect("a margin"));
    let output = f.hecate().hecate.wm.outputs().next().unwrap().clone();
    f.hecate().on_usable_area_changed(&output);
    assert_eq!(asked(&all[0].1), rect(8, 48, 848, 1024));
    assert_eq!(asked(&all[1].1), rect(864, 48, 1048, 1024));

    // One moves away: the other keeps its size.
    let other = asked(&all[1].1);
    f.hecate().unsnap(&all[0].1);
    assert_eq!(asked(&all[1].1), other);
}

#[test]
fn a_shared_edge_stops_where_a_window_must() {
    let (mut f, id) = setup("");
    let all = snapped(&mut f, id, &[Edge::Left, Edge::Right]);
    let right = f.client(id).window(&all[1].0);
    right.xdg_toplevel.set_min_size(700, 100);
    right.commit();
    f.double_roundtrip(id);
    resize(&mut f, id, &all, 0, ResizeEdge::Right, (600., 0.));
    assert_eq!(
        rects(&mut f, &all),
        [rect(8, 8, 1196, 1064), rect(1212, 8, 700, 1064)]
    );
}

#[test]
fn only_what_shares_the_edge_moves() {
    let (mut f, id) = setup("");
    let quarters = [Edge::TopLeft, Edge::TopRight, Edge::BottomLeft, Edge::BottomRight];
    let all = snapped(&mut f, id, &quarters);
    let before = rects(&mut f, &all);
    resize(&mut f, id, &all, 0, ResizeEdge::Right, (100., 0.));
    let after = rects(&mut f, &all);
    assert_eq!(after[0], rect(8, 8, 1048, 528));
    assert_eq!(after[1], rect(1064, 8, 848, 528));
    assert_eq!(after[2..], before[2..], "the lower row stays");

    // By the corner of four, all four.
    f.hecate().snap_to_edge(&all[0].1, Edge::TopLeft);
    f.hecate().snap_to_edge(&all[1].1, Edge::TopRight);
    f.double_roundtrip(id);
    f.ack_and_resize(id, &all[0].0, RED);
    f.ack_and_resize(id, &all[1].0, RED);
    resize(&mut f, id, &all, 0, ResizeEdge::BottomRight, (100., -60.));
    assert_eq!(
        rects(&mut f, &all),
        [
            rect(8, 8, 1048, 468),
            rect(1064, 8, 848, 468),
            rect(8, 484, 1048, 588),
            rect(1064, 484, 848, 588),
        ]
    );
}

#[test]
fn neighbours_stay_when_the_setting_is_off_or_they_are_not_snapped() {
    let (mut f, id) = setup("[snapping]\nresize_together = false");
    let all = snapped(&mut f, id, &[Edge::Left, Edge::Right]);
    resize(&mut f, id, &all, 0, ResizeEdge::Right, (100., 0.));
    assert_eq!(
        rects(&mut f, &all),
        [rect(8, 8, 1048, 1064), rect(964, 8, 948, 1064)]
    );

    let (mut f, id) = setup("");
    let all = snapped(&mut f, id, &[Edge::Left, Edge::Right]);
    f.hecate().unsnap(&all[1].1);
    f.double_roundtrip(id);
    f.ack_and_resize(id, &all[1].0, RED);
    let before = rects(&mut f, &all)[1];
    resize(&mut f, id, &all, 0, ResizeEdge::Right, (100., 0.));
    assert_eq!(rects(&mut f, &all)[1], before);
}

/// A neighbour that closes, or is put elsewhere, while the edge is dragged.
#[test]
fn a_neighbour_can_leave_during_the_resize() {
    let (mut f, id) = setup("");
    let other = f.add_client();
    let (left_surface, left) = window(&mut f, id, "app");
    let (_, right) = window(&mut f, other, "gone");
    f.hecate().snap_to_edge(&left, Edge::Left);
    f.hecate().snap_to_edge(&right, Edge::Right);
    f.double_roundtrip(id);
    f.ack_and_resize(id, &left_surface, RED);
    f.hecate().warp_pointer((960., 540.).into());
    button(&mut f, ButtonState::Pressed);
    f.hecate()
        .start_interactive_resize(&left, ResizeEdge::Right, None);
    go(&mut f, 1000., 540.);
    f.kill_client(other);
    f.dispatch();
    go(&mut f, 1060., 540.);
    button(&mut f, ButtonState::Released);
    f.double_roundtrip(id);
    f.ack_and_resize(id, &left_surface, RED);
    assert_eq!(f.hecate().hecate.wm.window_rect(&left), rect(8, 8, 1048, 1064));
    assert!(idle(&mut f));
}

// --------------------------------------------------------------- drawing

#[test]
fn the_picker_and_the_frame_are_drawn_and_then_nothing_is() {
    let mut f = Fixture::with_toml(NO_FRAME);
    f.add_output("headless-1", (1920, 1080));
    if !f.enable_rendering() {
        return;
    }
    let id = f.add_client();
    let (_, w) = window(&mut f, id, "app");
    let blank = f.render("headless-1").bytes;
    f.hecate().do_action(Action::SnapPicker, Some(w.clone()));
    f.dispatch();
    let zone = f.hecate().hecate.snap_layouts.tile_zone(0, 1);
    go_to(&mut f, zone);
    let shot = f.render("headless-1");
    // The picked zone is filled with the frame's colour, beside its number.
    let pine = f.hecate().hecate.config.border.color.active;
    let rgb = [pine.r, pine.g, pine.b].map(|c| (c * 255.).round() as u8);
    shot.assert_rgb(zone.x as i32 + 30, zone.y as i32, rgb, "the picked zone");
    // The landing frame starts with a dash.
    let gold = f.hecate().hecate.config.border.tint.gold;
    let gold = [gold.r, gold.g, gold.b].map(|c| (c * 255.).round() as u8);
    shot.assert_rgb(966, 8, gold, "the landing frame");
    f.hecate().close_snap_picker();
    f.dispatch();
    assert!(f.render("headless-1").bytes == blank, "gone without a trace");

    // A drag's picker, and an edge that two windows share.
    hold(&mut f, &w);
    go(&mut f, 960., 0.);
    let zone = f.hecate().hecate.snap_layouts.tile_zone(0, 1);
    go_to(&mut f, zone);
    let shot = f.render("headless-1");
    shot.assert_rgb(966, 8, gold, "the landing frame");
    button(&mut f, ButtonState::Released);
    let all = snapped(&mut f, id, &[Edge::Left, Edge::Right]);
    f.hecate().warp_pointer((960., 540.).into());
    button(&mut f, ButtonState::Pressed);
    f.hecate()
        .start_interactive_resize(&all[0].1, ResizeEdge::Right, None);
    go(&mut f, 1060., 540.);
    let shot = f.render("headless-1");
    shot.assert_rgb(1060, 900, gold, "the shared edge");
    button(&mut f, ButtonState::Released);
}

/// Nothing changes, nothing is drawn: the picker waits without redrawing.
#[test]
fn an_open_picker_is_idle() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    f.hecate().do_action(Action::SnapPicker, Some(w));
    let now = f.hecate().hecate.wm.clock.now();
    assert!(!f.hecate().hecate.snap_layouts.animating(now));
    let (mut f, id) = {
        let mut f = Fixture::new();
        f.add_output("headless-1", (1920, 1080));
        let id = f.add_client();
        (f, id)
    };
    f.manual_clock();
    f.hecate().hecate.config.animations.layer_open.style = crate::config::AnimStyle::Pixelate;
    f.hecate().hecate.config.animations.layer_open.ms = 200;
    let (_, w) = window(&mut f, id, "app");
    f.hecate().do_action(Action::SnapPicker, Some(w));
    let now = f.hecate().hecate.wm.clock.now();
    assert!(f.hecate().hecate.snap_layouts.animating(now));
    f.advance_clock(5000);
    f.dispatch();
    let now = f.hecate().hecate.wm.clock.now();
    assert!(!f.hecate().hecate.snap_layouts.animating(now));
    assert!(picking(&mut f), "the transition ends, the picker stays");
}

/// Drag to an edge of the second screen, unplug it, let go without another motion: the window is on
/// the screen that is left.
#[test]
fn a_dragged_window_outlives_the_screen_it_would_land_on() {
    for scope in ["per_output", "global"] {
        for (edges, lands) in [("true", rect(964, 8, 948, 1064)), ("false", rect(0, 0, 0, 0))] {
            let (mut f, id) = setup(&format!(
                "[workspaces]\nscope = \"{scope}\"\n[snapping]\nedges = {edges}\nlayouts = true\n"
            ));
            f.add_output("headless-2", (1920, 1080));
            let (_, w) = window(&mut f, id, "app");
            hold(&mut f, &w);
            go(&mut f, 3000., 0.);
            let zone = tile_zone(&mut f, 0, 1);
            go_to(&mut f, zone);
            assert_eq!(landing(&mut f), Some(rect(2884, 8, 948, 1064)));
            let second = f.hecate().hecate.wm.output_by_name("headless-2").unwrap().clone();
            f.hecate().hecate.remove_output(&second);
            button(&mut f, ButtonState::Released);
            f.dispatch();
            let what = format!("{scope}, edges {edges}");
            assert!(f.windows().contains(&w), "{what}: in no workspace");
            let at = f.hecate().hecate.wm.window_rect(&w);
            assert!(rect(0, 0, 1920, 1080).contains(at.loc), "{what}: {at:?}");
            if edges == "true" {
                assert_eq!(asked(&w), lands, "{what}");
            } else {
                assert!(rect(0, 0, 1920, 1080).contains_rect(at), "{what}: {at:?}");
            }
            assert!(idle(&mut f));
        }
    }
}

/// The screen goes away while the edge between two windows is dragged.
#[test]
fn neighbours_outlive_the_screen_they_are_resized_on() {
    let (mut f, id) = setup("");
    f.add_output("headless-2", (1000, 800));
    let all = snapped(&mut f, id, &[Edge::Left, Edge::Right]);
    f.hecate().warp_pointer((960., 540.).into());
    button(&mut f, ButtonState::Pressed);
    f.hecate()
        .start_interactive_resize(&all[0].1, ResizeEdge::Right, None);
    go(&mut f, 1060., 540.);
    let first = f.hecate().hecate.wm.output_by_name("headless-1").unwrap().clone();
    f.hecate().hecate.remove_output(&first);
    f.dispatch();
    assert!(idle(&mut f));
    button(&mut f, ButtonState::Released);
    let left = f.hecate().hecate.wm.outputs().next().unwrap().clone();
    let screen = crate::wm::Wm::output_geometry(&left);
    assert!(screen.contains_rect(asked(&all[1].1)), "{:?}", asked(&all[1].1));
    assert!(!all[1].1.data().resizing);
}

/// Locking and the volume keys work from everywhere; other binds wait.
#[test]
fn keys_for_the_lock_screen_work_under_the_picker() {
    const F9: u32 = 67;
    const F10: u32 = 68;
    let binds = "[binds]\n\"F9\" = { action = \"toggle_keybinds\", allow_when_locked = true }\n\
                 \"F10\" = \"toggle_overview\"\n";
    for drag in [false, true] {
        let (mut f, id) = setup(binds);
        let (_, w) = window(&mut f, id, "app");
        if drag {
            hold(&mut f, &w);
            go(&mut f, 960., 0.);
        } else {
            mod_s(&mut f);
        }
        assert!(picking(&mut f));
        tap(&mut f, F10);
        assert!(!f.hecate().hecate.overview.open);
        tap(&mut f, F9);
        assert!(!f.hecate().hecate.keybinds_enabled, "drag: {drag}");
        assert!(picking(&mut f), "and the picker stays");
    }
}

/// The key that opened it closes it, whatever Caps Lock and Shift make of its letter.
#[test]
fn the_pickers_own_key_closes_it() {
    const CAPS: u32 = 58;
    const SHIFT: u32 = 42;
    let (mut f, id) = setup("");
    window(&mut f, id, "app");
    tap(&mut f, CAPS);
    mod_s(&mut f);
    assert!(picking(&mut f));
    mod_s(&mut f);
    assert!(!picking(&mut f), "with caps lock");

    let (mut f, id) = setup("[binds]\n\"Mod+Shift+S\" = \"snap_picker\"\n");
    window(&mut f, id, "app");
    for out in [true, false] {
        key(&mut f, SHIFT, KeyState::Pressed);
        mod_s(&mut f);
        key(&mut f, SHIFT, KeyState::Released);
        assert_eq!(picking(&mut f), out, "with shift");
    }
}

/// A French number row has the digits behind Shift.
#[test]
fn the_number_row_picks_by_its_place() {
    let (mut f, id) = setup("[keyboard]\nlayout = \"fr\"\n");
    let (_, w) = window(&mut f, id, "app");
    f.hecate().do_action(Action::SnapPicker, Some(w.clone()));
    f.dispatch();
    tap(&mut f, KEY_1);
    assert_eq!(asked(&w), rect(8, 8, 948, 1064));
}

/// An app that doesn't take the exact size it is given, a terminal say, stays where it is put next.
#[test]
fn a_resized_neighbour_is_not_pulled_back() {
    let smaller = |f: &mut Fixture, id: ClientId, s: &WlSurface| {
        let window = f.client(id).window(s);
        let (w, h) = window.configures_received.last().unwrap().1.size;
        window.set_size(w as u16 - 10, h as u16 - 10);
        window.attach_color(RED);
        window.ack_last_and_commit();
        f.double_roundtrip(id);
    };
    let (mut f, id) = setup("");
    let all = snapped(&mut f, id, &[Edge::Left, Edge::Right]);
    let (surface, w) = &all[1];
    f.hecate().warp_pointer((960., 540.).into());
    button(&mut f, ButtonState::Pressed);
    f.hecate()
        .start_interactive_resize(&all[0].1, ResizeEdge::Right, None);
    go(&mut f, 1060., 540.);
    f.double_roundtrip(id);
    smaller(&mut f, id, surface);
    assert_eq!(w.data().loc.x, 1912 - 838, "its far edge stays during the resize");
    button(&mut f, ButtonState::Released);
    f.double_roundtrip(id);
    smaller(&mut f, id, surface);
    f.hecate().snap_to_edge(w, Edge::Left);
    f.double_roundtrip(id);
    smaller(&mut f, id, surface);
    assert_eq!(w.data().loc, (8, 8).into(), "snapped elsewhere");

    // Fullscreen in the middle of it.
    f.hecate().snap_to_edge(w, Edge::Right);
    f.hecate().snap_to_edge(&all[0].1, Edge::Left);
    f.double_roundtrip(id);
    f.ack_and_resize(id, surface, RED);
    f.ack_and_resize(id, &all[0].0, RED);
    f.hecate().warp_pointer((960., 540.).into());
    button(&mut f, ButtonState::Pressed);
    f.hecate()
        .start_interactive_resize(&all[0].1, ResizeEdge::Right, None);
    go(&mut f, 1060., 540.);
    f.hecate().set_fullscreen(w, true, None);
    go(&mut f, 1080., 540.);
    f.double_roundtrip(id);
    f.ack_and_resize(id, surface, RED);
    button(&mut f, ButtonState::Released);
    f.double_roundtrip(id);
    smaller(&mut f, id, surface);
    assert_eq!(w.data().loc, (0, 0).into(), "fullscreen");
}

/// Let go of after a drag to another screen, a window goes to where it was, seen from there.
#[test]
fn a_dropped_window_goes_back_on_the_screen_it_was_dropped_on() {
    let (mut f, id) = setup("");
    f.add_output("headless-2", (1920, 1080));
    let (_, w) = window(&mut f, id, "app");
    let before = f.hecate().hecate.wm.window_rect(&w);
    for (x, y) in [(3000., 0.), (3839., 540.)] {
        hold(&mut f, &w);
        go(&mut f, x, y);
        button(&mut f, ButtonState::Released);
        assert!(w.data().restore.is_some());
        f.hecate().unsnap(&w);
        let at = asked(&w);
        assert_eq!(at.size, before.size);
        assert_eq!(at.loc, before.loc + Point::from((1920, 0)), "from {x}, {y}");
        f.dispatch();
    }
    // On its own screen it goes back to where the drag began.
    hold(&mut f, &w);
    go(&mut f, 1925., 540.);
    button(&mut f, ButtonState::Released);
    f.hecate().unsnap(&w);
    assert_eq!(asked(&w).loc, before.loc + Point::from((1920, 0)));
}

/// A workspace that has gone in the meantime takes no window with it.
#[test]
fn a_window_stays_when_its_new_workspace_is_gone() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    let before = w.data().workspace;
    f.hecate().hecate.wm.move_window_to_workspace(&w, u64::MAX);
    assert!(f.windows().contains(&w));
    assert_eq!(w.data().workspace, before);
}

/// Larger text makes the picker larger, by its key and in a drag. It stays on every screen, and
/// the pointer finds the zones where they are drawn.
#[test]
fn the_picker_follows_the_text_size() {
    for (name, size) in [
        ("wide", (1920, 1080)),
        ("small", (1366, 768)),
        ("tall", (1080, 1920)),
        ("tiny", (800, 600)),
        ("ultrawide", (3440, 1440)),
    ] {
        let mut f = Fixture::with_toml(NO_FRAME);
        let output = f.add_output("headless-1", size);
        let id = f.add_client();
        let (_, w) = window(&mut f, id, "app");
        let area = Wm::usable_area(&output, &f.hecate().hecate.config);
        for drag in [false, true] {
            let mut line = |scale: f64| {
                SET.set(Look { scale, strong: false });
                if drag {
                    hold(&mut f, &w);
                    go(&mut f, size.0 as f64 / 2., 0.);
                } else {
                    f.hecate().do_action(Action::SnapPicker, Some(w.clone()));
                    f.dispatch();
                }
                SET.set(Look::default());
                let g = f.hecate().hecate.snap_layouts.picker_geometry();
                assert!(area.contains_rect(g.panel), "{name}: {:?} in {area:?}", g.panel);
                assert!(g.tiles.iter().all(|t| g.panel.contains_rect(*t)), "{name}");
                for (layout, zone) in [(0, 1), (4, 2)] {
                    let at = f.hecate().hecate.snap_layouts.tile_zone(layout, zone);
                    go_to(&mut f, at);
                    assert_eq!(picked(&mut f).unwrap().1, zone + 1, "{name}");
                }
                tap(&mut f, ESC);
                if drag {
                    button(&mut f, ButtonState::Released);
                }
                assert!(!picking(&mut f));
                g.footer.size.h
            };
            let (usual, larger) = (line(1.), line(2.));
            assert_eq!(larger, 2 * usual, "{name}, drag: {drag}");
        }
    }
}

/// Every pixel of the text becomes four at twice the size.
#[test]
fn the_pickers_text_is_drawn_larger() {
    let marks = |scale: f64| {
        let mut f = Fixture::with_toml(&format!("{NO_FRAME}[border.tint]\nlove = \"#ff00ee\"\n"));
        f.add_output("headless-1", (1920, 1080));
        if !f.enable_rendering() {
            return None;
        }
        let id = f.add_client();
        let (_, w) = window(&mut f, id, "app");
        SET.set(Look { scale, strong: false });
        f.hecate().do_action(Action::SnapPicker, Some(w));
        SET.set(Look::default());
        f.dispatch();
        let shot = f.render("headless-1");
        // The prompt's "@".
        let love = |x| {
            let here = |y: &i32| shot.pixel(x, *y)[..3] == [0xff, 0, 0xee];
            (0..1080).filter(here).count()
        };
        Some((0..1920).map(love).sum::<usize>())
    };
    let (Some(usual), Some(larger)) = (marks(1.), marks(2.)) else {
        return;
    };
    assert!(usual > 0);
    assert_eq!(larger, 4 * usual);
}
