//! ext-image-copy-capture of outputs and toplevels (QuickShell ScreencopyView, grim).
//!
//! Scene: 400×300 output, background #102030, a 100×100 red window centred at
//! (150, 100)..(250, 200).

use super::client::CaptureBuffer;
use super::fixture::Fixture;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const BG: [u8; 3] = [0x10, 0x20, 0x30];

fn fixture() -> Option<(
    Fixture,
    super::client::ClientId,
    wayland_client::protocol::wl_surface::WlSurface,
)> {
    let mut f = Fixture::with_toml("[general]\nbackground_color = \"#102030\"\n[border]\nwidth = 0");
    if !f.enable_rendering() {
        return None;
    }
    f.add_output("headless-1", (400, 300));
    let id = f.add_client();
    let surface = f.map_shm_window(id, (100, 100), RED);
    f.double_roundtrip(id);
    Some((f, id, surface))
}

fn buffer(f: &mut Fixture, id: super::client::ClientId, w: i32, h: i32) -> CaptureBuffer {
    let st = &f.client(id).state;
    CaptureBuffer::new(st.shm.as_ref().unwrap(), &st.qh, w, h)
}

#[test]
fn output_capture_and_damage() {
    let Some((mut f, id, surface)) = fixture() else {
        return;
    };
    let o = f.client(id).output("headless-1");
    let session = f.client(id).state.capture_session_output(&o);
    f.double_roundtrip(id);
    let s = f.client(id).state.capture_session_state(&session);
    assert_eq!(s.buffer_size, Some((400, 300)));
    assert!(
        s.shm_formats
            .contains(&(wayland_client::protocol::wl_shm::Format::Xrgb8888 as u32))
    );
    assert!(s.done >= 1);

    let buf = buffer(&mut f, id, 400, 300);
    let frame = f.client(id).state.capture_frame(&session, &buf);
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    let fs = f.client(id).state.capture_frame_state(&frame);
    assert!(fs.ready && !fs.failed, "{fs:?}");
    assert_eq!(buf.rgb(5, 5), BG);
    assert_eq!(buf.rgb(200, 150), [255, 0, 0]);

    // Next frame waits for damage.
    frame.destroy();
    let frame = f.client(id).state.capture_frame(&session, &buf);
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    assert!(
        !f.client(id).state.capture_frame_state(&frame).ready,
        "no damage, no frame"
    );

    let w = f.client(id).window(&surface);
    w.attach_shm(100, 100, BLUE);
    w.commit();
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    let fs = f.client(id).state.capture_frame_state(&frame);
    assert!(fs.ready, "{fs:?}");
    assert_eq!(buf.rgb(200, 150), [0, 0, 255]);
}

#[test]
fn toplevel_capture_and_stop_on_close() {
    let Some((mut f, id, surface)) = fixture() else {
        return;
    };
    let bar = f.add_client();
    f.double_roundtrip(bar);
    let handle = f.client(bar).state.ext_toplevels[0].0.clone();
    let session = f.client(bar).state.capture_session_toplevel(&handle);
    f.double_roundtrip(bar);
    let s = f.client(bar).state.capture_session_state(&session);
    assert_eq!(s.buffer_size, Some((100, 100)), "window-sized buffer");

    let buf = buffer(&mut f, bar, 100, 100);
    let frame = f.client(bar).state.capture_frame(&session, &buf);
    f.double_roundtrip(bar);
    f.double_roundtrip(bar);
    assert!(f.client(bar).state.capture_frame_state(&frame).ready);
    assert_eq!(buf.rgb(0, 0), [255, 0, 0], "window content only");
    assert_eq!(buf.rgb(99, 99), [255, 0, 0]);

    let w = f.client(id).window(&surface);
    w.attach_null();
    w.commit();
    f.double_roundtrip(id);
    f.double_roundtrip(bar);
    assert!(
        f.client(bar).state.capture_session_state(&session).stopped,
        "stopped when the window goes"
    );
}

const GREEN: [u8; 4] = [0, 255, 0, 255];

/// A client that leaves damage to hecate (no damage_buffer).
const NO_DAMAGE: (i32, i32, i32, i32) = (0, 0, 0, 0);

fn ready(f: &mut Fixture, id: super::client::ClientId, frame: &ExtImageCopyCaptureFrameV1) -> bool {
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    let fs = f.client(id).state.capture_frame_state(frame);
    assert!(!fs.failed, "{fs:?}");
    fs.ready
}

use smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::client::ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1;

#[test]
fn rotating_buffers_get_what_they_missed() {
    let Some((mut f, id, surface)) = fixture() else {
        return;
    };
    // Off-centre, so rows copied upside down would show.
    let win = f.windows()[0].clone();
    use crate::wm::WindowExt;
    win.data().loc = (150, 20).into();
    f.hecate().hecate.queue_redraw_all();

    let o = f.client(id).output("headless-1");
    let session = f.client(id).state.capture_session_output(&o);
    f.double_roundtrip(id);
    let a = buffer(&mut f, id, 400, 300);
    let b = buffer(&mut f, id, 400, 300);

    let frame = f
        .client(id)
        .state
        .capture_frame_with_damage(&session, &a, NO_DAMAGE);
    assert!(ready(&mut f, id, &frame));
    assert_eq!(a.rgb(200, 70), [255, 0, 0]);
    frame.destroy();

    // Frame 2 into B (new to hecate: copied whole).
    f.client(id).window(&surface).attach_shm(100, 100, BLUE);
    f.client(id).window(&surface).commit();
    let frame = f
        .client(id)
        .state
        .capture_frame_with_damage(&session, &b, NO_DAMAGE);
    assert!(ready(&mut f, id, &frame));
    assert_eq!(b.rgb(200, 70), [0, 0, 255]);
    assert_eq!(b.rgb(5, 5), BG, "a new buffer is filled whole");
    assert_eq!(b.rgb(200, 200), BG);
    let damage = f.client(id).state.capture_frame_state(&frame).damage;
    assert_eq!(damage, vec![(150, 20, 100, 100)], "damage is the window");
    frame.destroy();

    // Frame 3 into A: it missed frame 2, then the window turns green.
    f.client(id).window(&surface).attach_shm(100, 100, GREEN);
    f.client(id).window(&surface).commit();
    let frame = f
        .client(id)
        .state
        .capture_frame_with_damage(&session, &a, NO_DAMAGE);
    assert!(ready(&mut f, id, &frame));
    assert_eq!(a.rgb(200, 70), [0, 255, 0]);
    assert_eq!(a.rgb(200, 25), [0, 255, 0], "top rows of the window");
    assert_eq!(a.rgb(200, 118), [0, 255, 0], "bottom rows of the window");
    assert_eq!(a.rgb(200, 230), BG, "below the window stays background");
    assert_eq!(a.rgb(5, 5), BG);
    frame.destroy();

    // The window moves: both its old and new place reach B, which missed frame 3 too.
    win.data().loc = (20, 150).into();
    f.hecate().hecate.queue_redraw_all();
    let frame = f
        .client(id)
        .state
        .capture_frame_with_damage(&session, &b, NO_DAMAGE);
    assert!(ready(&mut f, id, &frame));
    assert_eq!(b.rgb(70, 200), [0, 255, 0], "the window's new place");
    assert_eq!(b.rgb(200, 70), BG, "its old place is background again");
    assert_eq!(b.rgb(395, 295), BG);
}

#[test]
fn client_damage_is_copied_even_when_nothing_else_changed_there() {
    let Some((mut f, id, surface)) = fixture() else {
        return;
    };
    let o = f.client(id).output("headless-1");
    let session = f.client(id).state.capture_session_output(&o);
    f.double_roundtrip(id);
    let a = buffer(&mut f, id, 400, 300);
    let frame = f
        .client(id)
        .state
        .capture_frame_with_damage(&session, &a, NO_DAMAGE);
    assert!(ready(&mut f, id, &frame));
    frame.destroy();

    // The client scribbles over A (say it reused it), and says so with damage_buffer.
    a.fill(0, 0, 50, 50, [9, 9, 9]);
    f.client(id).window(&surface).attach_shm(100, 100, BLUE);
    f.client(id).window(&surface).commit();
    let frame = f
        .client(id)
        .state
        .capture_frame_with_damage(&session, &a, (0, 0, 50, 50));
    assert!(ready(&mut f, id, &frame));
    assert_eq!(a.rgb(200, 150), [0, 0, 255]);
    assert_eq!(a.rgb(10, 10), BG, "the damaged corner was copied again");
}

#[test]
fn hidden_captured_window_gets_frame_callbacks_at_the_output_rate() {
    use crate::config::action::{Action, WorkspaceRef};
    let Some((mut f, id, surface)) = fixture() else {
        return;
    };
    let bar = f.add_client();
    f.double_roundtrip(bar);
    let handle = f.client(bar).state.ext_toplevels[0].0.clone();
    let session = f.client(bar).state.capture_session_toplevel(&handle);
    f.double_roundtrip(bar);
    assert!(
        !f.hecate().hecate.capture.clock_running(),
        "visible: the output drives it"
    );

    let w = f.windows()[0].clone();
    f.hecate()
        .do_action(Action::MoveToWorkspace(WorkspaceRef::Index(2)), Some(w));
    f.double_roundtrip(id);
    assert!(f.hecate().hecate.capture.clock_running(), "hidden and captured");

    // Count callbacks over 300 ms; the 1 s fallback alone would give at most one.
    let start = std::time::Instant::now();
    let mut done = 0;
    let mut cb = f.client(id).state.frame_callback(&surface);
    while start.elapsed() < std::time::Duration::from_millis(300) {
        f.dispatch();
        f.client(id).dispatch();
        if cb.done.load(std::sync::atomic::Ordering::Relaxed) {
            done += 1;
            cb = f.client(id).state.frame_callback(&surface);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(done >= 8, "{done} frame callbacks in 300 ms");

    // A frame of the hidden window still arrives.
    let buf = buffer(&mut f, bar, 100, 100);
    let frame = f.client(bar).state.capture_frame(&session, &buf);
    assert!(ready(&mut f, bar, &frame));

    session.destroy();
    f.double_roundtrip(bar);
    f.double_roundtrip(bar);
    assert!(!f.hecate().hecate.capture.clock_running(), "no capture, no clock");
}

#[test]
fn nothing_behind_the_lock_is_captured() {
    let Some((mut f, id, surface)) = fixture() else {
        return;
    };
    let bar = f.add_client();
    f.double_roundtrip(bar);
    let handle = f.client(bar).state.ext_toplevels[0].0.clone();
    let window_session = f.client(bar).state.capture_session_toplevel(&handle);
    let o = f.client(bar).output("headless-1");
    let output_session = f.client(bar).state.capture_session_output(&o);
    f.double_roundtrip(bar);
    let wbuf = buffer(&mut f, bar, 100, 100);
    let frame = f.client(bar).state.capture_frame(&window_session, &wbuf);
    assert!(ready(&mut f, bar, &frame));
    frame.destroy();

    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    f.client(locker).draw_lock_surfaces(400, 300, GREEN);
    f.double_roundtrip(locker);
    f.double_roundtrip(locker);

    // The window changes while locked: its capture gets no frame.
    f.client(id).window(&surface).attach_shm(100, 100, BLUE);
    f.client(id).window(&surface).commit();
    f.double_roundtrip(id);
    let frame = f.client(bar).state.capture_frame(&window_session, &wbuf);
    assert!(!ready(&mut f, bar, &frame), "no window frame while locked");
    assert_eq!(
        wbuf.rgb(50, 50),
        [255, 0, 0],
        "still the last frame before the lock"
    );

    // The output capture shows the lock screen, not the window.
    let obuf = buffer(&mut f, bar, 400, 300);
    let oframe = f.client(bar).state.capture_frame(&output_session, &obuf);
    assert!(ready(&mut f, bar, &oframe));
    assert_eq!(obuf.rgb(200, 150), [0, 255, 0], "the lock surface");
    assert_eq!(obuf.rgb(5, 5), [0, 255, 0]);

    // Unlocked: the waiting frame completes with the window as it is now.
    f.client(locker).unlock_session();
    f.double_roundtrip(locker);
    f.client(id).window(&surface).commit();
    assert!(ready(&mut f, bar, &frame), "the frame comes after the unlock");
    assert_eq!(wbuf.rgb(50, 50), [0, 0, 255]);
}

#[test]
fn cursor_session_reports_position_hotspot_and_image() {
    let Some((mut f, id, _surface)) = fixture() else {
        return;
    };
    f.hecate().hecate.cursor_status = smithay::input::pointer::CursorImageStatus::default_named();
    f.hecate().hecate.pointer_location = (40.0, 60.0).into();
    let o = f.client(id).output("headless-1");
    let source = f.client(id).state.output_capture_source(&o);
    let (cursor, session) = f.client(id).state.capture_cursor(&source);
    f.double_roundtrip(id);
    f.double_roundtrip(id);

    let ev = f.client(id).state.cursor_events(&cursor);
    assert_eq!(ev.entered, 1, "{ev:?}");
    assert_eq!(ev.position, Some((40, 60)));
    let hotspot = ev.hotspot.expect("a hotspot");
    let s = f.client(id).state.capture_session_state(&session);
    let (w, h) = s.buffer_size.expect("cursor image size");
    assert!(
        w > 0 && h > 0 && hotspot.0 < w as i32 && hotspot.1 < h as i32,
        "{s:?} {hotspot:?}"
    );
    assert!(
        s.shm_formats
            .contains(&(wayland_client::protocol::wl_shm::Format::Argb8888 as u32)),
        "cursor images have alpha"
    );

    // The image as a frame.
    let buf = {
        let st = &f.client(id).state;
        CaptureBuffer::with_format(
            st.shm.as_ref().unwrap(),
            &st.qh,
            w as i32,
            h as i32,
            wayland_client::protocol::wl_shm::Format::Argb8888,
        )
    };
    let frame = f.client(id).state.capture_frame(&session, &buf);
    assert!(ready(&mut f, id, &frame));
    let opaque = (0..h as i32)
        .flat_map(|y| (0..w as i32).map(move |x| (x, y)))
        .filter(|&(x, y)| buf.rgba(x, y)[3] > 0)
        .count();
    assert!(opaque > 0, "the cursor image has pixels");

    // It moves; then hides.
    f.hecate().hecate.pointer_location = (300.0, 200.0).into();
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    assert_eq!(
        f.client(id).state.cursor_events(&cursor).position,
        Some((300, 200))
    );
    f.hecate().hecate.cursor_status = smithay::input::pointer::CursorImageStatus::Hidden;
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    let ev = f.client(id).state.cursor_events(&cursor);
    assert_eq!((ev.left, ev.position), (1, None), "a hidden cursor leaves");
}

#[test]
fn window_cursor_session_enters_over_the_window_only() {
    let Some((mut f, _id, _surface)) = fixture() else {
        return;
    };
    let bar = f.add_client();
    f.double_roundtrip(bar);
    f.hecate().hecate.cursor_status = smithay::input::pointer::CursorImageStatus::default_named();
    // The window is at (150, 100)..(250, 200); the pointer is far from it.
    f.hecate().hecate.pointer_location = (10.0, 10.0).into();
    let handle = f.client(bar).state.ext_toplevels[0].0.clone();
    let source = f.client(bar).state.toplevel_capture_source(&handle);
    let (cursor, _session) = f.client(bar).state.capture_cursor(&source);
    f.double_roundtrip(bar);
    f.double_roundtrip(bar);
    assert_eq!(f.client(bar).state.cursor_events(&cursor).entered, 0);

    f.hecate().hecate.pointer_location = (160.0, 130.0).into();
    f.double_roundtrip(bar);
    f.double_roundtrip(bar);
    let ev = f.client(bar).state.cursor_events(&cursor);
    assert_eq!((ev.entered, ev.position), (1, Some((10, 30))), "window-relative");
}

#[test]
fn capture_sessions_are_listed_and_can_be_stopped() {
    use hecate_ipc::{CaptureProtocol, CaptureTarget, Payload, Reply, Request};
    let Some((mut f, id, _surface)) = fixture() else {
        return;
    };
    let list = |f: &mut Fixture| match f.hecate().ipc_request(Request::CaptureSessions) {
        Some(Reply::Ok(Payload::CaptureSessions(s))) => s,
        other => panic!("{other:?}"),
    };
    assert!(list(&mut f).is_empty());

    let o = f.client(id).output("headless-1");
    let session = f.client(id).state.capture_session_output(&o);
    f.double_roundtrip(id);
    let sessions = list(&mut f);
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0].protocol, CaptureProtocol::ExtImageCopyCapture);
    assert_eq!(
        sessions[0].target,
        CaptureTarget::Output {
            name: "headless-1".into()
        }
    );
    assert_eq!(sessions[0].client.pid, Some(std::process::id() as i32));

    // wlr-screencopy shows while it copies frames.
    let frame = f.client(id).state.capture_output(&o, false);
    f.double_roundtrip(id);
    let buf = f.client(id).state.capture_buffer(&frame);
    frame.copy(&buf.buffer);
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    let sessions = list(&mut f);
    assert_eq!(sessions.len(), 2, "{sessions:?}");
    let wlr = sessions
        .iter()
        .find(|s| s.protocol == CaptureProtocol::WlrScreencopy)
        .unwrap()
        .clone();

    // Stop both.
    let ext_id = sessions
        .iter()
        .find(|s| s.protocol == CaptureProtocol::ExtImageCopyCapture)
        .unwrap()
        .id;
    assert!(matches!(
        f.hecate().ipc_request(Request::StopCapture { id: ext_id }),
        Some(Reply::Ok(_))
    ));
    f.double_roundtrip(id);
    assert!(f.client(id).state.capture_session_state(&session).stopped);
    assert!(matches!(
        f.hecate().ipc_request(Request::StopCapture { id: wlr.id }),
        Some(Reply::Ok(_))
    ));
    let frame = f.client(id).state.capture_output(&o, false);
    f.double_roundtrip(id);
    assert!(
        f.client(id).state.copy_frame(&frame).failed,
        "no more frames for it"
    );
    assert!(list(&mut f).is_empty());
    assert!(matches!(
        f.hecate().ipc_request(Request::StopCapture { id: 999 }),
        Some(Reply::Error(_))
    ));
}

/// Every global a client can capture the screen or a window through is one that
/// `capture_sessions` lists (ext-image-copy-capture and wlr-screencopy), so the bar's capture
/// mark, Lens and the idle capture hold see every capture. A new capture protocol has to
/// register there before it goes on this list.
#[test]
fn every_capture_global_is_listed_in_capture_sessions() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (400, 300));
    let id = f.add_client();
    f.double_roundtrip(id);
    let seen: Vec<String> = f
        .client(id)
        .state
        .globals
        .iter()
        .map(|g| g.interface.clone())
        .collect();

    // Not "export" alone: xdg-foreign's zxdg_exporter_v2 exports a handle, not pixels.
    let looks_like_capture = |name: &str| {
        [
            "capture",
            "screencopy",
            "screenshot",
            "screencast",
            "toplevel_export",
            "export_dmabuf",
        ]
        .iter()
        .any(|w| name.contains(w))
    };
    let mut capture: Vec<&str> = seen
        .iter()
        .map(String::as_str)
        .filter(|n| looks_like_capture(n))
        .collect();
    capture.sort_unstable();
    capture.dedup();
    assert_eq!(
        capture,
        [
            "ext_foreign_toplevel_image_capture_source_manager_v1",
            "ext_image_copy_capture_manager_v1",
            "ext_output_image_capture_source_manager_v1",
            "zwlr_screencopy_manager_v1",
        ],
        "a capture global that capture_sessions doesn't track"
    );

    // `hecate msg protocols` names the capture globals a client really sees.
    let advertised = crate::state::advertised_globals();
    let mut listed: Vec<&str> = advertised
        .iter()
        .map(String::as_str)
        .filter(|n| looks_like_capture(n))
        .collect();
    listed.sort_unstable();
    assert_eq!(
        listed, capture,
        "advertised_globals() out of step with the registry"
    );
}
