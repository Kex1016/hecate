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

const GREEN: [u8; 4] = [0, 255, 0, 255];

fn server_client_cursor(f: &mut Fixture) -> bool {
    matches!(
        f.hecate().hecate.cursor_status,
        smithay::input::pointer::CursorImageStatus::Surface(_)
    )
}

fn press(f: &mut Fixture, pressed: bool) {
    use smithay::backend::input::{ButtonState, InputTime};
    let state = if pressed {
        ButtonState::Pressed
    } else {
        ButtonState::Released
    };
    f.hecate()
        .pointer_button(crate::config::keys::BTN_LEFT, state, InputTime::now());
}

/// R4 #21: the icon of a drag in progress stayed over the lock screen, drawn by the app.
#[test]
fn a_drag_ends_when_the_session_locks_and_its_icon_is_never_drawn_over_the_lock() {
    let (mut f, app, _window, mid) = pointer_on_a_window();
    if !f.enable_rendering() {
        return;
    }
    let origin = f.client(app).state.windows[0].surface.clone();
    press(&mut f, true);
    f.double_roundtrip(app);
    let serial = f.client(app).state.press_serial();
    f.client(app).state.start_drag(&origin, serial, (200, 200), GREEN);
    f.double_roundtrip(app);
    let at = (mid.x as i32 + 20, mid.y as i32 + 20);
    f.render("headless-1")
        .assert_rgb(at.0, at.1, [0, 255, 0], "the drag icon follows the pointer");

    let locker = lock_with_new_client(&mut f);
    f.double_roundtrip(app);
    assert!(f.hecate().hecate.dnd_icon.is_none(), "the icon is dropped");
    assert_eq!(f.client(app).state.drags_cancelled, 1, "the app hears of it");
    let p = f.render("headless-1").pixel(at.0, at.1);
    assert!(p[1] < 10, "nothing of it over the lock: {p:?}");
    f.double_roundtrip(locker);
}

/// Any app could start a drag on the lock screen's own click: smithay checks the serial only
/// against the current grab, and serials are easy to guess.
#[test]
fn a_drag_started_while_locked_is_refused() {
    let (mut f, app, _window, _mid) = pointer_on_a_window();
    let origin = f.client(app).state.windows[0].surface.clone();
    let locker = lock_with_new_client(&mut f);
    f.client(locker).draw_lock_surfaces(1920, 1080, [0, 0, 0, 255]);
    f.double_roundtrip(locker);
    press(&mut f, true);
    f.double_roundtrip(locker);
    let guessed = f.client(locker).state.press_serial();

    f.client(app)
        .state
        .start_drag(&origin, guessed, (200, 200), GREEN);
    f.double_roundtrip(app);
    assert!(f.hecate().hecate.dnd_icon.is_none(), "no icon over the lock");
    assert_eq!(f.client(app).state.drags_cancelled, 1, "the drag is cancelled");
    press(&mut f, false);
    f.double_roundtrip(locker);
    let released = f.client(locker).state.pointer_events.iter().any(|e| {
        matches!(
            e,
            wayland_client::protocol::wl_pointer::Event::Button {
                state: wayland_client::WEnum::Value(
                    wayland_client::protocol::wl_pointer::ButtonState::Released
                ),
                ..
            }
        )
    });
    assert!(released, "the lock screen still gets its click");
}

/// The icon also goes when a drag is cancelled by anything but a drop.
#[test]
fn a_cancelled_drag_drops_its_icon() {
    let (mut f, app, _window, _mid) = pointer_on_a_window();
    let origin = f.client(app).state.windows[0].surface.clone();
    press(&mut f, true);
    f.double_roundtrip(app);
    let serial = f.client(app).state.press_serial();
    f.client(app).state.start_drag(&origin, serial, (200, 200), GREEN);
    f.double_roundtrip(app);
    assert!(f.hecate().hecate.dnd_icon.is_some());
    f.hecate().end_grabs(None);
    f.double_roundtrip(app);
    assert!(f.hecate().hecate.dnd_icon.is_none());
}

#[test]
fn an_apps_cursor_does_not_stay_over_the_lock() {
    let (mut f, app, _window, _mid) = pointer_on_a_window();
    f.double_roundtrip(app);
    let state = &mut f.client(app).state;
    let cursor = state.create_surface();
    let serial = state.enter_serial();
    state.pointer().set_cursor(serial, Some(&cursor), 0, 0);
    state.fill_surface(&cursor, (300, 300), GREEN);
    f.double_roundtrip(app);
    assert!(server_client_cursor(&mut f), "the app draws the cursor");

    lock_with_new_client(&mut f);
    assert!(!server_client_cursor(&mut f), "not over the lock");
    let state = &mut f.client(app).state;
    state.pointer().set_cursor(serial, Some(&cursor), 0, 0);
    f.double_roundtrip(app);
    assert!(!server_client_cursor(&mut f), "and it can't put it back");
}

/// One output whose frames take a tick to reach the screen, as a monitor's do: a virtual one
/// that ticks only when told to.
fn slow_screen() -> Fixture {
    let mut f = Fixture::new();
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    f.hecate()
        .virtual_output_add("screen", 1280, 720, 60_000)
        .unwrap();
    f
}

fn settle(f: &mut Fixture, id: ClientId) {
    f.double_roundtrip(id);
    f.double_roundtrip(id);
}

/// R4 #8: `locked` lets the computer suspend, so it must not come while the desktop is still
/// the last thing a screen was sent.
#[test]
fn locked_is_confirmed_once_a_frame_without_the_desktop_is_on_the_screen() {
    let mut f = slow_screen();
    let app = f.add_client();
    f.map_window(app, (400, 300), RED, Some("app"));
    settle(&mut f, app);

    // The desktop's last frame is still on its way when the lock comes.
    let id = f.add_client();
    f.double_roundtrip(id);
    f.client(id).lock_session();
    settle(&mut f, id);
    assert!(f.hecate().hecate.wm.is_locked(), "locked for input at once");
    assert!(
        !f.client(id).state.session_locked,
        "not confirmed with the desktop in flight"
    );

    f.hecate().virtual_output_tick("screen", 1);
    settle(&mut f, id);
    assert!(
        !f.client(id).state.session_locked,
        "that tick showed the desktop; the locked frame is only on its way"
    );

    f.hecate().virtual_output_tick("screen", 1);
    settle(&mut f, id);
    assert!(f.client(id).state.session_locked, "the locked frame is up");
}

/// The first of `ids` still gets `locked` when its last screen goes away.
#[test]
fn a_screen_that_goes_away_does_not_hold_up_the_confirmation() {
    let mut f = slow_screen();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.double_roundtrip(id);
    f.client(id).lock_session();
    settle(&mut f, id);
    assert!(!f.client(id).state.session_locked);
    let screen = f.hecate().hecate.wm.output_by_name("screen").cloned().unwrap();
    f.hecate().hecate.remove_output(&screen);
    settle(&mut f, id);
    assert!(f.client(id).state.session_locked);
}

/// A display that never answers must not leave the lock screen waiting for ever.
#[test]
fn a_stuck_screen_only_delays_the_confirmation() {
    let mut f = slow_screen();
    let id = f.add_client();
    f.double_roundtrip(id);
    f.client(id).lock_session();
    settle(&mut f, id);
    assert!(!f.client(id).state.session_locked);
    let start = std::time::Instant::now();
    while !f.client(id).state.session_locked {
        assert!(start.elapsed().as_secs() < 10, "never confirmed");
        std::thread::sleep(std::time::Duration::from_millis(10));
        f.dispatch();
    }
}

/// The lock client dying before the confirmation leaves the session locked, and the restarted
/// lock screen takes over.
#[test]
fn a_locker_that_dies_before_the_confirmation_leaves_the_session_locked() {
    let mut f = slow_screen();
    let first = f.add_client();
    f.double_roundtrip(first);
    f.client(first).lock_session();
    settle(&mut f, first);
    f.kill_client(first);
    assert!(f.hecate().hecate.wm.is_locked());

    let second = f.add_client();
    f.double_roundtrip(second);
    f.client(second).lock_session();
    settle(&mut f, second);
    for _ in 0..3 {
        f.hecate().virtual_output_tick("screen", 1);
        settle(&mut f, second);
    }
    assert!(f.client(second).state.session_locked);
    assert!(f.hecate().hecate.wm.is_locked());
}

/// A frame that could not be drawn leaves the desktop on the screen, unlike one that had
/// nothing new to draw.
#[test]
fn a_frame_that_failed_does_not_confirm_the_lock() {
    fn fail(f: &mut Fixture, on: bool) {
        match &mut f.hecate().backend {
            crate::backend::Backend::Headless(b) => b.fail_frames = on,
            _ => unreachable!(),
        }
    }
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.double_roundtrip(id);
    fail(&mut f, true);
    f.client(id).lock_session();
    settle(&mut f, id);
    assert!(f.hecate().hecate.wm.is_locked());
    assert!(!f.client(id).state.session_locked, "no locked frame was drawn");

    fail(&mut f, false);
    f.hecate().hecate.queue_redraw_all();
    settle(&mut f, id);
    assert!(f.client(id).state.session_locked);
}

/// The snap picker holds the keyboard while it is open; the lock closes it, or it would still
/// be open after the unlock.
#[test]
fn the_lock_closes_the_snap_picker() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    f.hecate().hecate.snap_layouts.picking = true;
    lock_with_new_client(&mut f);
    assert!(!f.hecate().hecate.snap_layouts.picking);
}

/// A bind that works on the lock screen can tell that it is one (the microphone key).
#[test]
fn a_command_knows_whether_the_session_is_locked() {
    let out = std::env::temp_dir().join(format!("hecate-locked-env-{}", std::process::id()));
    let told = |f: &mut Fixture| {
        let _ = std::fs::remove_file(&out);
        let (part, whole) = (out.with_extension("part"), out.display());
        let cmd = format!(
            "echo \"[$HECATE_LOCKED]\" > {0} && mv {0} {whole}",
            part.display()
        );
        f.hecate().hecate.spawn(&["sh".into(), "-c".into(), cmd]);
        let start = std::time::Instant::now();
        while !out.exists() {
            assert!(start.elapsed().as_secs() < 20, "the command never ran");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::fs::read_to_string(&out).unwrap()
    };
    let (mut f, id) = locked();
    assert_eq!(told(&mut f), "[1]\n");
    f.client(id).unlock_session();
    f.double_roundtrip(id);
    assert_eq!(told(&mut f), "[]\n");
    let _ = std::fs::remove_file(&out);
}
