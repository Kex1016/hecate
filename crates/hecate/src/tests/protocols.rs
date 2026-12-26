//! The globals hecate offers, against docs/protocols.md, and the small protocols that have no
//! test file of their own.

use std::collections::BTreeMap;

use smithay::backend::input::{ButtonState, InputTime};
use smithay::reexports::wayland_protocols::wp::alpha_modifier::v1::client::wp_alpha_modifier_v1::WpAlphaModifierV1;
use smithay::reexports::wayland_protocols::wp::pointer_warp::v1::client::wp_pointer_warp_v1::WpPointerWarpV1;
use smithay::reexports::wayland_protocols::xdg::dialog::v1::client::xdg_wm_dialog_v1::XdgWmDialogV1;
use smithay::reexports::wayland_protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1;
use smithay::reexports::wayland_protocols::xdg::toplevel_icon::v1::client::xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1;
use smithay::utils::{Logical, Point};
use wayland_client::protocol::wl_fixes::WlFixes;
use wayland_client::protocol::wl_shm;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::{CaptureBuffer, ClientId};
use super::fixture::Fixture;
use crate::wm::WindowExt as _;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 3] = [0, 255, 0];

fn setup() -> (Fixture, ClientId) {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    (f, id)
}

// ---- the globals ----

/// The tables of docs/protocols.md: every global and whether a sandboxed client sees it, for
/// the ones always there and the ones that need hardware.
fn documented() -> [BTreeMap<String, bool>; 2] {
    let doc = include_str!("../../../../docs/protocols.md");
    let mut tables = [BTreeMap::new(), BTreeMap::new()];
    let mut hardware = false;
    for line in doc.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            hardware = heading == "With hardware behind it";
        }
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let [_, _, globals, sandbox, _, _, _] = cells[..] else {
            continue;
        };
        for name in globals.split('`').skip(1).step_by(2) {
            let sandbox = match sandbox {
                "yes" => true,
                "no" => false,
                other => panic!("{name}: sandbox is {other:?}"),
            };
            let twice = tables[usize::from(hardware)].insert(name.to_string(), sandbox);
            assert_eq!(twice, None, "{name} is in the tables twice");
        }
    }
    tables
}

fn globals(f: &mut Fixture, id: ClientId) -> Vec<String> {
    let mut names: Vec<String> = f
        .client(id)
        .state
        .globals
        .iter()
        .map(|g| g.interface.clone())
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn the_documented_globals_are_the_ones_clients_see() {
    let (mut f, id) = setup();
    let sandboxed = f.add_sandboxed_client();
    let [always, hardware] = documented();

    let all: Vec<String> = always.keys().cloned().collect();
    assert_eq!(
        globals(&mut f, id),
        all,
        "left: the registry, right: docs/protocols.md"
    );
    let open: Vec<String> = always
        .iter()
        .filter(|(_, s)| **s)
        .map(|(n, _)| n.clone())
        .collect();
    assert_eq!(
        globals(&mut f, sandboxed),
        open,
        "left: a sandboxed client's registry, right: docs/protocols.md"
    );
    let mut listed = crate::state::advertised_globals();
    listed.sort_unstable();
    assert_eq!(
        listed, all,
        "left: advertised_globals(), right: docs/protocols.md"
    );
    assert_eq!(hardware.len(), 3, "{hardware:?}");
}

// ---- virtual-pointer ----

const BTN_LEFT: u32 = 0x110;

mod virtual_pointer {
    use smithay::reexports::wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;
    use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState, Event};

    use super::*;

    fn create(f: &mut Fixture, id: ClientId) -> ZwlrVirtualPointerV1 {
        let state = &f.client(id).state;
        let manager = state.virtual_pointer_manager.as_ref().unwrap();
        manager.create_virtual_pointer(None, &state.qh, ())
    }

    fn location(f: &mut Fixture) -> (f64, f64) {
        let p = f.hecate().hecate.pointer_location;
        (p.x, p.y)
    }

    /// Whether a button is down: the first press takes the pointer's implicit grab.
    fn pressed(f: &mut Fixture) -> bool {
        f.hecate().hecate.seat.get_pointer().unwrap().is_grabbed()
    }

    #[test]
    fn it_moves_clicks_and_scrolls() {
        let (mut f, id) = setup();
        f.map_window(id, (400, 300), RED, Some("app"));
        let p = create(&mut f, id);

        p.motion_absolute(0, 1, 1, 2, 2);
        p.motion(0, 10., -5.);
        p.frame();
        f.double_roundtrip(id);
        assert_eq!(location(&mut f), (970., 535.));

        f.client(id).state.pointer_events.clear();
        p.button(0, BTN_LEFT, ButtonState::Pressed);
        p.frame();
        f.double_roundtrip(id);
        assert!(pressed(&mut f));
        p.button(0, BTN_LEFT, ButtonState::Released);
        // Scrolling waits for its frame.
        p.axis_source(AxisSource::Wheel);
        p.axis_discrete(0, Axis::VerticalScroll, 15., 1);
        f.double_roundtrip(id);
        assert!(!pressed(&mut f));
        let scrolled = |f: &mut Fixture| {
            let events = &f.client(id).state.pointer_events;
            events
                .iter()
                .filter_map(|e| match e {
                    Event::Axis { value, .. } => Some(*value),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(scrolled(&mut f).is_empty());
        p.frame();
        f.double_roundtrip(id);
        assert_eq!(scrolled(&mut f), [15.]);
        let events = &f.client(id).state.pointer_events;
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::AxisValue120 { value120: 120, .. } | Event::AxisDiscrete { discrete: 1, .. }
            )),
            "{events:?}"
        );
    }

    #[test]
    fn absolute_motion_covers_all_outputs_or_the_one_it_was_given() {
        let (mut f, id) = setup();
        f.add_output("headless-2", (1920, 1080));
        f.double_roundtrip(id);
        let all = create(&mut f, id);
        all.motion_absolute(0, 3, 1, 4, 2);
        f.double_roundtrip(id);
        assert_eq!(location(&mut f), (2880., 540.));
        // An extent of nothing means nothing.
        all.motion_absolute(0, 1, 1, 0, 0);
        f.double_roundtrip(id);
        assert_eq!(location(&mut f), (2880., 540.));

        let output = f.client(id).output("headless-1");
        let state = &f.client(id).state;
        let one = state
            .virtual_pointer_manager
            .as_ref()
            .unwrap()
            .create_virtual_pointer_with_output(None, Some(&output), &state.qh, ());
        one.motion_absolute(0, 1, 1, 2, 2);
        f.double_roundtrip(id);
        assert_eq!(location(&mut f), (960., 540.));
        // The far edge is still on that output.
        one.motion_absolute(0, 2, 2, 2, 2);
        f.double_roundtrip(id);
        assert_eq!(location(&mut f), (1919., 1079.));
    }

    #[test]
    fn the_lock_takes_its_buttons_and_drops_what_it_sends() {
        let (mut f, id) = setup();
        f.map_window(id, (400, 300), RED, Some("app"));
        let p = create(&mut f, id);
        p.motion_absolute(0, 1, 1, 2, 2);
        p.button(0, BTN_LEFT, ButtonState::Pressed);
        // No frame yet: must not scroll the lock screen, nor the desktop afterwards.
        p.axis(0, Axis::VerticalScroll, 15.);
        f.double_roundtrip(id);
        assert!(pressed(&mut f));

        let locker = f.add_client();
        f.double_roundtrip(locker);
        f.client(locker).lock_session();
        f.double_roundtrip(locker);
        f.client(locker).draw_lock_surfaces(1920, 1080, BLUE);
        f.double_roundtrip(locker);
        assert!(f.client(locker).state.session_locked);
        assert!(!pressed(&mut f), "let go of when the lock came on");

        let events = |f: &mut Fixture, id| {
            f.double_roundtrip(id);
            f.roundtrip(locker);
            let events = &f.client(locker).state.pointer_events;
            events
                .iter()
                .filter(|e| {
                    matches!(
                        e,
                        Event::Button { .. } | Event::Axis { .. } | Event::Motion { .. }
                    )
                })
                .count()
        };
        let before = events(&mut f, id);
        p.motion(0, 50., 50.);
        p.motion_absolute(0, 0, 0, 2, 2);
        p.button(0, BTN_LEFT, ButtonState::Pressed);
        p.axis(0, Axis::VerticalScroll, 15.);
        p.frame();
        assert_eq!(events(&mut f, id), before);
        assert_eq!(location(&mut f), (960., 540.));
        assert!(!pressed(&mut f));

        f.client(id).state.pointer_events.clear();
        f.client(locker).unlock_session();
        f.double_roundtrip(locker);
        p.button(0, BTN_LEFT, ButtonState::Released);
        p.frame();
        f.double_roundtrip(id);
        let events = &f.client(id).state.pointer_events;
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::Axis { .. } | Event::Button { .. })),
            "nothing left over from before the lock: {events:?}"
        );
    }

    #[test]
    fn it_cannot_click_on_a_consent_dialog() {
        let (mut f, id) = setup();
        let chooser = f.add_client();
        f.map_window(chooser, (600, 400), RED, Some("hecate-satchel-chooser"));
        assert!(f.hecate().consent_under((960., 540.).into()));
        let p = create(&mut f, id);
        p.motion_absolute(0, 1, 1, 2, 2);
        p.button(0, BTN_LEFT, ButtonState::Pressed);
        f.double_roundtrip(id);
        assert_eq!(location(&mut f), (960., 540.), "it may move there");
        assert!(!pressed(&mut f));
    }

    #[test]
    fn a_dead_client_lets_go() {
        let (mut f, id) = setup();
        let other = f.add_client();
        let p = create(&mut f, other);
        p.button(0, BTN_LEFT, ButtonState::Pressed);
        // Twice is still one press, which one release ends.
        p.button(0, BTN_LEFT, ButtonState::Pressed);
        f.double_roundtrip(other);
        assert!(pressed(&mut f));
        f.kill_client(other);
        f.roundtrip(id);
        assert!(!pressed(&mut f));
    }

    /// Letting go ends the pointer's implicit grab, which sends an enter to what is under it
    /// by then: here another window of the client that is just being torn down.
    #[test]
    fn a_client_may_die_dragging_from_one_of_its_windows_to_another() {
        let (mut f, id) = setup();
        let other = f.add_client();
        // First, so its id is lower and it is destroyed before the windows and the wl_pointer
        // (see client_death.rs). A failure aborts the test binary.
        let p = create(&mut f, other);
        f.double_roundtrip(other);
        f.map_window(other, (400, 300), RED, Some("from"));
        let to = f.map_window(other, (400, 300), BLUE, Some("to"));
        f.client(other).state.renew_pointer_after(&to);
        f.double_roundtrip(other);
        let windows = f.windows();
        windows[0].data().loc = (0, 0).into();
        windows[1].data().loc = (1000, 0).into();
        p.motion_absolute(0, 100, 100, 1920, 1080);
        p.button(0, BTN_LEFT, ButtonState::Pressed);
        p.motion_absolute(0, 1100, 100, 1920, 1080);
        f.double_roundtrip(other);
        assert!(pressed(&mut f));
        f.kill_client(other);
        f.roundtrip(id);
        assert!(!pressed(&mut f));
        assert!(f.windows().is_empty());
    }
}

// ---- pointer-warp ----

mod pointer_warp {
    use super::*;

    fn at(x: f64, y: f64) -> Point<f64, Logical> {
        (x, y).into()
    }

    fn location(f: &mut Fixture) -> Point<f64, Logical> {
        f.hecate().hecate.pointer_location
    }

    /// A 400x300 window with the pointer at (10, 10) in it. Returns its corner too.
    fn window() -> (Fixture, ClientId, WlSurface, Point<f64, Logical>) {
        let (mut f, id) = setup();
        let surface = f.map_window(id, (400, 300), RED, Some("app"));
        let corner = f.windows()[0].data().loc.to_f64();
        point_at(&mut f, id, corner);
        (f, id, surface, corner)
    }

    fn point_at(f: &mut Fixture, id: ClientId, corner: Point<f64, Logical>) {
        f.hecate().warp_pointer(corner + at(10., 10.));
        f.double_roundtrip(id);
    }

    fn warp(f: &mut Fixture, id: ClientId, surface: &WlSurface, x: f64, y: f64, serial: u32) {
        let state = &f.client(id).state;
        let manager: WpPointerWarpV1 = state.bind();
        manager.warp_pointer(surface, &state.pointer(), x, y, serial);
        f.double_roundtrip(id);
    }

    #[test]
    fn it_moves_the_pointer_within_the_window() {
        let (mut f, id, surface, corner) = window();
        let serial = f.client(id).state.enter_serial();
        warp(&mut f, id, &surface, 200., 150., serial);
        assert_eq!(location(&mut f), corner + at(200., 150.));

        // Not with another serial, and not out of the window.
        warp(&mut f, id, &surface, 20., 20., serial.wrapping_sub(1));
        warp(&mut f, id, &surface, 401., 20., serial);
        warp(&mut f, id, &surface, -1., 20., serial);
        assert_eq!(location(&mut f), corner + at(200., 150.));
    }

    #[test]
    fn only_with_the_pointer_and_only_where_the_window_shows() {
        let (mut f, id, surface, corner) = window();
        let serial = f.client(id).state.enter_serial();
        let other = f.add_client();
        f.map_window(other, (100, 100), BLUE, Some("above"));
        let above = f.windows()[1].clone();
        above.data().loc = (corner + at(100., 100.)).to_i32_round();
        warp(&mut f, id, &surface, 150., 150., serial);
        assert_eq!(location(&mut f), corner + at(10., 10.), "covered there");

        let on_other = corner + at(150., 150.);
        f.hecate().warp_pointer(on_other);
        f.double_roundtrip(id);
        warp(&mut f, id, &surface, 20., 20., serial);
        assert_eq!(
            location(&mut f),
            on_other,
            "the pointer is in another client's window"
        );
    }

    #[test]
    fn a_locked_pointer_stays() {
        let (mut f, id, surface, corner) = window();
        let serial = f.client(id).state.enter_serial();
        let lock = f.client(id).state.lock_pointer(&surface);
        f.double_roundtrip(id);
        assert_eq!(f.client(id).state.lock_events(&lock), [true]);
        warp(&mut f, id, &surface, 200., 150., serial);
        assert_eq!(location(&mut f), corner + at(10., 10.));
        lock.destroy();
        warp(&mut f, id, &surface, 200., 150., serial);
        assert_eq!(location(&mut f), corner + at(200., 150.));
    }

    /// Warping back on every motion holds the pointer as a lock does, so the same rule and the
    /// same release end it.
    #[test]
    fn a_denied_or_released_window_cannot_hold_the_pointer() {
        let (mut f, id, surface, corner) = window();
        let serial = f.client(id).state.enter_serial();
        let lock = f.client(id).state.lock_pointer(&surface);
        f.double_roundtrip(id);
        assert!(f.hecate().release_pointer_lock());
        lock.destroy();
        warp(&mut f, id, &surface, 200., 150., serial);
        assert_eq!(location(&mut f), corner + at(10., 10.), "released");
        for state in [ButtonState::Pressed, ButtonState::Released] {
            f.hecate().pointer_button(BTN_LEFT, state, InputTime::now());
        }
        assert_eq!(f.hecate().pointer_held_by_warps(), None);
        warp(&mut f, id, &surface, 20., 20., serial);
        assert_eq!(location(&mut f), corner + at(20., 20.), "until a click");
        assert!(f.hecate().pointer_held_by_warps().is_some());

        let deny = serde_json::json!([{ "match": { "app_id": "app" }, "pointer_lock": "deny" }]);
        f.hecate().set_override("window_rules", deny).unwrap();
        warp(&mut f, id, &surface, 200., 150., serial);
        assert_eq!(location(&mut f), corner + at(20., 20.), "denied");
        // A popup of the window is held to the window's rule.
        let popup = popup(&mut f, id, &surface);
        let serial = f.client(id).state.enter_serial();
        warp(&mut f, id, &popup, 99., 99., serial);
        assert_eq!(
            location(&mut f),
            corner + at(20., 20.),
            "denied through its popup"
        );
    }

    /// A 100x100 popup of the window, mapped.
    fn popup(f: &mut Fixture, id: ClientId, parent: &WlSurface) -> WlSurface {
        let popup = f.client(id).state.create_popup(parent, None);
        f.double_roundtrip(id);
        let state = &f.client(id).state;
        let (spbm, qh) = (state.spbm.clone().unwrap(), state.qh.clone());
        f.client(id).state.popup(&popup).map(&spbm, &qh);
        let buffer = f.client(id).state.new_capture_buffer(100, 100);
        popup.attach(Some(&buffer.buffer), 0, 0);
        popup.commit();
        f.double_roundtrip(id);
        popup
    }

    #[test]
    fn subsurfaces_and_popups_count_from_their_own_corner() {
        let (mut f, id, surface, corner) = window();
        let state = &mut f.client(id).state;
        let child = state.create_surface();
        let sub: WlSubcompositor = state.bind();
        let role = sub.get_subsurface(&child, &surface, &state.qh, ());
        role.set_position(100, 50);
        let buffer = state.new_capture_buffer(80, 80);
        child.attach(Some(&buffer.buffer), 0, 0);
        child.commit();
        surface.commit();
        f.double_roundtrip(id);
        let serial = f.client(id).state.enter_serial();
        warp(&mut f, id, &child, 5., 6., serial);
        assert_eq!(location(&mut f), corner + at(105., 56.));

        point_at(&mut f, id, corner);
        let popup = popup(&mut f, id, &surface);
        let popup_at = smithay::desktop::PopupManager::popups_for_surface(
            f.windows()[0].toplevel_surface().wl_surface(),
        )
        .next()
        .expect("the popup is mapped")
        .1;
        let serial = f.client(id).state.enter_serial();
        // Its last pixels, which the window under it may not reach.
        warp(&mut f, id, &popup, 99., 99., serial);
        assert_eq!(location(&mut f), corner + popup_at.to_f64() + at(99., 99.));
    }
}

// ---- system-bell ----

#[test]
fn a_bell_marks_its_window_urgent_unless_it_has_the_focus() {
    let (mut f, id) = setup();
    let back = f.map_window(id, (300, 200), RED, Some("back"));
    let front = f.map_window(id, (300, 200), BLUE, Some("front"));
    let urgent = |f: &mut Fixture| -> Vec<bool> { f.windows().iter().map(|w| w.data().urgent).collect() };
    let bell: XdgSystemBellV1 = f.client(id).state.bind();
    bell.ring(Some(&front));
    bell.ring(None);
    f.double_roundtrip(id);
    assert_eq!(urgent(&mut f), [false, false]);

    bell.ring(Some(&back));
    f.double_roundtrip(id);
    assert_eq!(urgent(&mut f), [true, false]);

    // Going there answers it.
    let w = f.windows()[0].clone();
    f.hecate().focus_window(&w);
    assert_eq!(urgent(&mut f), [false, false]);
}

// ---- xdg-dialog, wl_fixes ----

#[test]
fn a_dialog_keeps_its_hint_and_may_outlive_its_window() {
    use smithay::wayland::compositor::with_states;
    use smithay::wayland::shell::xdg::XdgToplevelSurfaceData;
    use smithay::wayland::shell::xdg::dialog::ToplevelDialogHint;

    let (mut f, id) = setup();
    let surface = f.map_window(id, (300, 200), RED, Some("dialog"));
    let manager: XdgWmDialogV1 = f.client(id).state.bind();
    let qh = f.client(id).qh.clone();
    let toplevel = f.client(id).window(&surface).xdg_toplevel.clone();
    let dialog = manager.get_xdg_dialog(&toplevel, &qh, ());
    dialog.set_modal();
    f.double_roundtrip(id);
    let hint = with_states(f.windows()[0].toplevel_surface().wl_surface(), |s| {
        s.data_map
            .get::<XdgToplevelSurfaceData>()
            .unwrap()
            .lock()
            .unwrap()
            .dialog_hint
    });
    assert_eq!(hint, ToplevelDialogHint::Modal);

    toplevel.destroy();
    f.client(id).window(&surface).xdg_surface.destroy();
    surface.destroy();
    dialog.unset_modal();
    dialog.destroy();
    f.double_roundtrip(id);
    assert!(f.windows().is_empty());
}

#[test]
fn a_registry_can_be_destroyed() {
    let (mut f, id) = setup();
    let state = &f.client(id).state;
    let fixes: WlFixes = state.bind();
    fixes.destroy_registry(state.registry.as_ref().unwrap());
    f.double_roundtrip(id);
    f.map_window(id, (300, 200), RED, Some("app"));
}

// ---- toplevel-icon ----

/// Give the window a green icon of `edge` pixels, applied with a commit.
fn set_icon(f: &mut Fixture, id: ClientId, surface: &WlSurface, edges: &[i32]) {
    let state = &f.client(id).state;
    let manager: XdgToplevelIconManagerV1 = state.bind();
    let icon = manager.create_icon(&state.qh, ());
    let buffers: Vec<CaptureBuffer> = edges
        .iter()
        .map(|edge| {
            let shm = state.shm.as_ref().unwrap();
            let b = CaptureBuffer::with_format(shm, &state.qh, *edge, *edge, wl_shm::Format::Argb8888);
            b.fill(0, 0, *edge, *edge, GREEN);
            icon.add_buffer(&b.buffer, 1);
            b
        })
        .collect();
    let window = f.client(id).window(surface);
    manager.set_icon(&window.xdg_toplevel, Some(&icon));
    // Copied by then: the client may take everything back at once.
    icon.destroy();
    buffers.iter().for_each(|b| b.buffer.destroy());
    f.double_roundtrip(id);
}

#[test]
fn an_icon_applies_with_the_commit_and_can_be_taken_back() {
    use crate::handlers::toplevel_icon::icon_of;

    let (mut f, id) = setup();
    let surface = f.map_window(id, (300, 200), RED, Some("app"));
    let icon = |f: &mut Fixture| icon_of(f.windows()[0].toplevel_surface().wl_surface());
    set_icon(&mut f, id, &surface, &[16, 64, 2000]);
    let mut sizes = f.client(id).state.icon_sizes.clone();
    sizes.sort_unstable();
    assert_eq!(sizes, [16, 32, 48]);
    assert!(icon(&mut f).is_none(), "waits for the commit");
    surface.commit();
    f.double_roundtrip(id);
    let px = icon(&mut f).unwrap().scaled(1);
    assert_eq!(px, [0, 255, 0, 255]);

    let state = &f.client(id).state;
    let manager: XdgToplevelIconManagerV1 = state.bind();
    let toplevel = f.client(id).window(&surface).xdg_toplevel.clone();
    manager.set_icon(&toplevel, None);
    surface.commit();
    f.double_roundtrip(id);
    assert!(icon(&mut f).is_none());
}

/// gamescope frees things in the opposite order of the protocol's rule, the buffer before the icon.
/// It was disconnected for that as soon as Steam's window came up.
#[test]
fn an_icon_whose_buffer_goes_first_keeps_the_client() {
    use crate::handlers::toplevel_icon::icon_of;

    let (mut f, id) = setup();
    let surface = f.map_window(id, (300, 200), RED, Some("gamescope"));
    let state = &f.client(id).state;
    let manager: XdgToplevelIconManagerV1 = state.bind();
    let icon = manager.create_icon(&state.qh, ());
    let shm = state.shm.as_ref().unwrap();
    let b = CaptureBuffer::with_format(shm, &state.qh, 32, 32, wl_shm::Format::Argb8888);
    b.fill(0, 0, 32, 32, GREEN);
    icon.add_buffer(&b.buffer, 1);
    let toplevel = f.client(id).window(&surface).xdg_toplevel.clone();
    manager.set_icon(&toplevel, Some(&icon));
    b.buffer.destroy();
    icon.destroy();
    surface.commit();
    f.double_roundtrip(id);
    let icon = icon_of(f.windows()[0].toplevel_surface().wl_surface()).unwrap();
    assert_eq!(icon.scaled(1), [0, 255, 0, 255]);
}

/// gamescope hands on whatever picture an X11 window set. One that isn't square isn't drawn.
#[test]
fn an_icon_that_is_not_square_is_left_out() {
    use crate::handlers::toplevel_icon::icon_of;

    let (mut f, id) = setup();
    let surface = f.map_window(id, (300, 200), RED, Some("gamescope"));
    let state = &f.client(id).state;
    let manager: XdgToplevelIconManagerV1 = state.bind();
    let icon = manager.create_icon(&state.qh, ());
    let shm = state.shm.as_ref().unwrap();
    let b = CaptureBuffer::with_format(shm, &state.qh, 32, 16, wl_shm::Format::Argb8888);
    icon.add_buffer(&b.buffer, 1);
    let toplevel = f.client(id).window(&surface).xdg_toplevel.clone();
    manager.set_icon(&toplevel, Some(&icon));
    surface.commit();
    f.double_roundtrip(id);
    assert!(icon_of(f.windows()[0].toplevel_surface().wl_surface()).is_none());
}

#[test]
fn a_huge_icon_is_read_in_steps() {
    use crate::handlers::toplevel_icon::icon_of;

    let (mut f, id) = setup();
    let surface = f.map_window(id, (300, 200), RED, Some("app"));
    // Not a multiple of anything the icon is scaled to.
    set_icon(&mut f, id, &surface, &[1999]);
    surface.commit();
    f.double_roundtrip(id);
    let icon = icon_of(f.windows()[0].toplevel_surface().wl_surface()).unwrap();
    assert_eq!(icon.scaled(16), [0, 255, 0, 255].repeat(16 * 16));
}

#[test]
fn alt_tab_draws_the_icon_in_the_caption() {
    let mut f = Fixture::new();
    if !f.enable_rendering() {
        return;
    }
    f.add_output("headless-1", (1920, 1080));
    f.manual_clock();
    let id = f.add_client();
    f.map_window(id, (300, 200), BLUE, Some("plain"));
    let surface = f.map_window(id, (300, 200), RED, Some("app"));
    set_icon(&mut f, id, &surface, &[48]);
    surface.commit();
    f.double_roundtrip(id);

    f.hecate()
        .do_action(crate::config::action::Action::AltTabNext, None);
    // The delay before it shows, then the opening animation.
    for _ in 0..2 {
        f.advance_clock(1000);
        f.dispatch();
    }
    let frame = f.render("headless-1");
    let cards = f.hecate().hecate.alt_tab.geometry.clone().unwrap().cards;
    // Per card, how many of the caption's pixels are the icon's.
    let green: Vec<usize> = cards
        .iter()
        .map(|c| {
            let c = c.caption;
            (c.loc.y..c.loc.y + c.size.h)
                .flat_map(|y| (c.loc.x..c.loc.x + c.size.w).map(move |x| (x, y)))
                .filter(|(x, y)| frame.pixel(*x, *y)[..3] == GREEN)
                .count()
        })
        .collect();
    assert_eq!(green, [16 * 16, 0], "the focused window comes first");
}

// ---- alpha-modifier ----

#[test]
fn a_surface_can_be_faded() {
    let mut f = Fixture::with_toml("[general]\nbackground_color = \"#000000\"");
    if !f.enable_rendering() {
        return;
    }
    f.add_output("headless-1", (400, 300));
    let id = f.add_client();
    let surface = f.map_shm_window(id, (100, 100), RED);
    f.render("headless-1").assert_rgb(200, 150, [255, 0, 0], "opaque");
    let state = &f.client(id).state;
    let manager: WpAlphaModifierV1 = state.bind();
    let alpha = manager.get_surface(&surface, &state.qh, ());
    alpha.set_multiplier(u32::MAX / 2);
    surface.commit();
    f.double_roundtrip(id);
    let faded = f.render("headless-1").pixel(200, 150);
    assert!(
        (110..=145).contains(&faded[0]),
        "half red over the frame: {faded:?}"
    );
}
