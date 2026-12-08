//! ext-session-lock: where the keyboard goes while locked.

use smithay::wayland::session_lock::LockSurface;

use super::client::ClientId;
use super::fixture::Fixture;

/// Two side-by-side outputs, locked, with a lock surface on each.
fn locked() -> (Fixture, ClientId) {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    f.add_output("headless-2", (1920, 1080));
    let id = f.add_client();
    f.double_roundtrip(id);
    f.client(id).lock_session();
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    assert!(f.client(id).state.session_locked);
    (f, id)
}

fn lock_surface_of(f: &mut Fixture, output: &str) -> LockSurface {
    let wm = &f.hecate().hecate.wm;
    let output = wm.output_by_name(output).cloned().unwrap();
    wm.lock_surface(&output).cloned().unwrap()
}

fn keyboard_focus(
    f: &mut Fixture,
) -> Option<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface> {
    f.hecate().hecate.seat.get_keyboard().unwrap().current_focus()
}

#[test]
fn locked_keyboard_moves_to_another_lock_surface_when_its_monitor_goes() {
    let (mut f, id) = locked();
    let focused = f.hecate().hecate.wm.focused_output.clone().unwrap();
    let other = if focused.name() == "headless-1" {
        "headless-2"
    } else {
        "headless-1"
    };
    assert_eq!(
        keyboard_focus(&mut f).as_ref(),
        Some(lock_surface_of(&mut f, &focused.name()).wl_surface()),
        "the focused monitor's lock surface has the keyboard"
    );

    // A monitor in deep sleep drops off the bus.
    f.hecate().hecate.remove_output(&focused);
    f.double_roundtrip(id);

    assert_eq!(
        keyboard_focus(&mut f).as_ref(),
        Some(lock_surface_of(&mut f, other).wl_surface()),
        "the remaining lock surface has the keyboard"
    );
}

#[test]
fn clicking_a_monitor_while_locked_gives_its_lock_surface_the_keyboard() {
    let (mut f, id) = locked();
    let focused = f.hecate().hecate.wm.focused_output.clone().unwrap();
    let other = if focused.name() == "headless-1" {
        "headless-2"
    } else {
        "headless-1"
    };
    let other_output = f.hecate().hecate.wm.output_by_name(other).cloned().unwrap();
    let geo = crate::wm::Wm::output_geometry(&other_output);
    let center = (geo.loc + geo.size.downscale(2).to_point()).to_f64();

    // What a button press does while locked.
    f.hecate().focus_lock_surface_at(center);
    f.double_roundtrip(id);

    assert_eq!(
        keyboard_focus(&mut f).as_ref(),
        Some(lock_surface_of(&mut f, other).wl_surface()),
        "the clicked monitor's lock surface has the keyboard"
    );
    assert_eq!(f.hecate().hecate.wm.focused_output.as_ref(), Some(&other_output));
}

#[test]
fn a_second_locker_is_refused_while_the_lock_screen_holds_the_session() {
    let (mut f, first) = locked();
    let owned = lock_surface_of(&mut f, "headless-1");

    let second = f.add_client();
    f.double_roundtrip(second);
    f.client(second).lock_session();
    f.double_roundtrip(second);
    f.double_roundtrip(second);

    assert!(
        !f.client(second).state.session_locked,
        "the second lock gets `finished`"
    );
    assert!(
        f.client(first).state.session_locked,
        "the first lock still holds the session"
    );
    assert!(f.hecate().hecate.wm.is_locked());
    assert_eq!(
        lock_surface_of(&mut f, "headless-1").wl_surface(),
        owned.wl_surface(),
        "the second client's surfaces never replace the lock screen's"
    );
}

const RED: [u8; 4] = [255, 0, 0, 255];

fn pointer_focus(
    f: &mut Fixture,
) -> Option<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface> {
    f.hecate().hecate.seat.get_pointer().unwrap().current_focus()
}

/// One output, an app window with the pointer resting on it. Returns the window's surface
/// (server side) and the pointer's position.
fn pointer_on_a_window() -> (
    Fixture,
    ClientId,
    smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    smithay::utils::Point<f64, smithay::utils::Logical>,
) {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let app = f.add_client();
    f.map_window(app, (400, 300), RED, Some("app"));
    let w = f.windows()[0].clone();
    let r = f.hecate().hecate.wm.window_rect(&w);
    let mid = smithay::utils::Point::from((
        f64::from(r.loc.x + r.size.w / 2),
        f64::from(r.loc.y + r.size.h / 2),
    ));
    f.hecate().warp_pointer(mid);
    let surface = w.toplevel().unwrap().wl_surface().clone();
    assert_eq!(
        pointer_focus(&mut f),
        Some(surface.clone()),
        "the window has the pointer"
    );
    (f, app, surface, mid)
}

fn lock_with_new_client(f: &mut Fixture) -> ClientId {
    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    f.double_roundtrip(locker);
    assert!(f.client(locker).state.session_locked);
    locker
}

/// R4 #15: a click, scroll or tap before the pointer moves went to the hidden window that was
/// under it when the lock came on.
#[test]
fn the_pointer_leaves_the_hidden_window_when_the_session_locks() {
    let (mut f, _app, window, mid) = pointer_on_a_window();
    let locker = lock_with_new_client(&mut f);
    assert_ne!(
        pointer_focus(&mut f),
        Some(window.clone()),
        "locked, the hidden window no longer has the pointer"
    );
    assert_eq!(pointer_focus(&mut f), None, "no lock surface has a buffer yet");

    // The lock screen draws: its surface under the resting pointer gets it.
    f.client(locker).draw_lock_surfaces(1920, 1080, [0, 0, 0, 255]);
    f.double_roundtrip(locker);
    assert_eq!(
        pointer_focus(&mut f).as_ref(),
        Some(lock_surface_of(&mut f, "headless-1").wl_surface()),
        "the lock surface under the pointer has it"
    );
    assert_eq!(
        f.hecate().hecate.seat.get_pointer().unwrap().current_location(),
        mid,
        "the pointer did not move"
    );

    // Unlocked, the window under the resting pointer has it again.
    let lock = f.client(locker).state.session_lock.take().unwrap();
    lock.unlock_and_destroy();
    f.double_roundtrip(locker);
    assert!(!f.hecate().hecate.wm.is_locked());
    assert_eq!(
        pointer_focus(&mut f),
        Some(window),
        "unlocked: the window has it back"
    );
}

/// R4 #15, touch: a finger down on a window when the lock comes on is cancelled, so its
/// later motion and lift never reach the hidden window.
#[test]
fn a_finger_down_when_the_session_locks_is_cancelled() {
    use super::client::TouchEvent;
    use smithay::backend::input::{InputTime, TouchSlot};
    let (mut f, app, _window, mid) = pointer_on_a_window();
    let slot: TouchSlot = Some(0).into();
    f.hecate().touch_down(slot, mid, InputTime::from_millis(1));
    f.hecate().touch_frame();
    f.double_roundtrip(app);
    let take = |f: &mut Fixture| {
        let seat = f.client(app).state.seats.values_mut().next().unwrap();
        std::mem::take(&mut seat.touch_events)
    };
    assert!(
        matches!(take(&mut f).first(), Some(TouchEvent::Down { .. })),
        "the window got the finger"
    );

    lock_with_new_client(&mut f);
    f.hecate().touch_motion(
        slot,
        mid + smithay::utils::Point::from((10., 10.)),
        InputTime::from_millis(2),
    );
    f.hecate().touch_up(slot, InputTime::from_millis(3));
    f.hecate().touch_frame();
    f.double_roundtrip(app);
    let events = take(&mut f);
    assert_eq!(
        events.last(),
        Some(&TouchEvent::Cancel),
        "the window hears the touch cancelled: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, TouchEvent::Up { .. } | TouchEvent::Motion { x: 210., .. })),
        "and neither the motion nor the lift that came after the lock: {events:?}"
    );
}
