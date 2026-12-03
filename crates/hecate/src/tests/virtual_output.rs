//! Virtual outputs (`hecate msg output-virtual`): registry, IPC, frame clock, power and
//! output-management. Ticks are driven by calling `virtual_output_tick` directly, except in
//! `real_clock_runs_near_rate`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use hecate_ipc::{OutputVirtual, Payload, Reply, Request};
use serde_json::Value;
use smithay::reexports::wayland_protocols_wlr::output_power_management::v1::client::zwlr_output_power_v1::Mode as PowerMode;

use super::client::{ConfResult, SyncData};
use super::fixture::Fixture;
use crate::config::action::Action;

const BLUE: [u8; 4] = [0, 0, 255, 255];

fn add(name: &str, width: u32, height: u32, refresh_mhz: u32) -> Request {
    Request::OutputVirtual(OutputVirtual::Add {
        name: name.into(),
        width,
        height,
        refresh_mhz,
    })
}

fn remove(name: &str, if_exists: bool) -> Request {
    Request::OutputVirtual(OutputVirtual::Remove {
        name: name.into(),
        if_exists,
    })
}

fn ok(reply: Option<Reply>) -> Value {
    match reply.expect("no reply") {
        Reply::Ok(p) => serde_json::to_value(p).unwrap(),
        Reply::Error(e) => panic!("IPC error: {e}"),
    }
}

fn err(reply: Option<Reply>) -> String {
    match reply.expect("no reply") {
        Reply::Ok(p) => panic!("expected an error, got {p:?}"),
        Reply::Error(e) => e,
    }
}

/// A fixture whose virtual outputs only tick when a test says so.
fn manual() -> Fixture {
    let mut f = Fixture::new();
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    f
}

#[test]
fn add_list_remove_over_ipc() {
    let mut f = manual();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();

    let out = ok(f.hecate().ipc_request(add("stream", 1280, 720, 120_000)));
    assert_eq!(out["name"], "stream");
    assert_eq!(out["model"], "virtual");
    assert_eq!(out["virtual"]["refresh_mhz"], 120_000);
    assert_eq!(out["virtual"]["took_over"], false);
    assert_eq!(out["logical"]["x"], 1920, "placed right of the monitor");

    let o = f
        .hecate()
        .hecate
        .wm
        .output_by_name("stream")
        .expect("in wm")
        .clone();
    let mode = o.current_mode().unwrap();
    assert_eq!((mode.size.w, mode.size.h, mode.refresh), (1280, 720, 120_000));
    assert_eq!(o.modes().len(), 1);
    f.double_roundtrip(id);
    f.client(id).output("stream");

    let outs = ok(f.hecate().ipc_request(Request::Outputs));
    assert!(outs["stream"].get("virtual").is_some(), "{outs}");
    assert!(outs["headless-1"].get("virtual").is_none(), "{outs}");
    let list = ok(f
        .hecate()
        .ipc_request(Request::OutputVirtual(OutputVirtual::List)));
    let names: Vec<&String> = list.as_object().unwrap().keys().collect();
    assert_eq!(names, ["stream"]);

    // Adding again changes the mode, and only that.
    let out = ok(f.hecate().ipc_request(add("stream", 1920, 1080, 60_000)));
    assert_eq!(out["virtual"]["refresh_mhz"], 60_000);
    let mode = o.current_mode().unwrap();
    assert_eq!((mode.size.w, mode.size.h, mode.refresh), (1920, 1080, 60_000));
    assert_eq!(o.modes(), vec![mode], "the old mode is gone");
    assert_eq!(f.hecate().hecate.virtual_outputs.iter().count(), 1);

    for (w, h, r) in [
        (100, 100, 60_000),
        (8000, 4320, 60_000),
        (1280, 720, 0),
        (1280, 720, 481_000),
    ] {
        let e = err(f.hecate().ipc_request(add("other", w, h, r)));
        assert!(e.contains("outside"), "{w}x{h}@{r}: {e}");
    }
    let e = err(f.hecate().ipc_request(add("headless-1", 1280, 720, 60_000)));
    assert!(e.contains("connected output"), "{e}");
    let e = err(f.hecate().ipc_request(add("a.b", 1280, 720, 60_000)));
    assert!(e.contains("not a valid output name"), "{e}");

    let e = err(f.hecate().ipc_request(remove("missing", false)));
    assert_eq!(e, "no virtual output missing");
    ok(f.hecate().ipc_request(remove("missing", true)));

    ok(f.hecate().ipc_request(remove("stream", false)));
    assert!(f.hecate().hecate.wm.output_by_name("stream").is_none());
    let list = ok(f
        .hecate()
        .ipc_request(Request::OutputVirtual(OutputVirtual::List)));
    assert!(list.as_object().unwrap().is_empty());
    let e = err(f.hecate().ipc_request(remove("stream", false)));
    assert!(e.contains("no virtual output"), "{e}");
}

#[test]
fn add_is_refused_when_disabled_in_config() {
    let mut f = Fixture::with_toml("[outputs.stream]\nenable = false\n");
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    f.add_output("headless-1", (1920, 1080));
    let e = err(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    assert!(e.contains("enable is false"), "{e}");
}

#[test]
fn reply_is_an_output() {
    let mut f = manual();
    f.add_output("headless-1", (1920, 1080));
    match f.hecate().ipc_request(add("stream", 1280, 720, 60_000)) {
        Some(Reply::Ok(Payload::Output(Some(o)))) => {
            assert_eq!(o.name, "stream");
            assert!(o.virtual_info.is_some());
        }
        other => panic!("{other:?}"),
    }
}

fn frame_callback(
    f: &mut Fixture,
    id: super::client::ClientId,
    surface: &wayland_client::protocol::wl_surface::WlSurface,
) -> Arc<SyncData> {
    let data = Arc::new(SyncData::default());
    let qh = f.client(id).qh.clone();
    surface.frame(&qh, data.clone());
    surface.commit();
    f.double_roundtrip(id);
    data
}

fn waiting(f: &mut Fixture, name: &str) -> bool {
    let h = &f.hecate().hecate;
    let o = h.wm.output_by_name(name).unwrap();
    h.output_state[o].waiting_for_vblank
}

fn frames_drawn(f: &mut Fixture, name: &str) -> u32 {
    let h = &f.hecate().hecate;
    let o = h.wm.output_by_name(name).unwrap();
    h.output_state[o].frame_callback_sequence
}

#[test]
fn ticks_pace_frame_callbacks() {
    let mut f = manual();
    f.hecate()
        .virtual_output_add("stream", 1280, 720, 60_000)
        .unwrap();
    let id = f.add_client();
    let surface = f.map_window(id, (200, 100), BLUE, None);
    for _ in 0..5 {
        f.dispatch();
    }
    assert!(waiting(&mut f, "stream"), "the first frame waits for a tick");

    let mut cb = frame_callback(&mut f, id, &surface);
    for _ in 0..5 {
        f.dispatch();
    }
    f.double_roundtrip(id);
    assert!(
        !cb.done.load(Ordering::Relaxed),
        "no frame callback without a tick"
    );
    assert!(waiting(&mut f, "stream"), "only a tick ends the wait");

    for n in 1..=3 {
        let drawn = frames_drawn(&mut f, "stream");
        f.hecate().virtual_output_tick("stream", 1);
        assert!(!waiting(&mut f, "stream"), "a tick ends the wait");
        for _ in 0..5 {
            f.dispatch();
        }
        f.double_roundtrip(id);
        assert!(cb.done.load(Ordering::Relaxed), "tick {n}: frame callback sent");
        assert_eq!(
            frames_drawn(&mut f, "stream"),
            drawn + 1,
            "tick {n}: exactly one frame"
        );
        assert!(waiting(&mut f, "stream"), "tick {n}: waits for the next one");

        // The next callback waits for the next tick, even with a commit in between.
        cb = frame_callback(&mut f, id, &surface);
        for _ in 0..5 {
            f.dispatch();
        }
        f.double_roundtrip(id);
        assert!(
            !cb.done.load(Ordering::Relaxed),
            "tick {n}: none before the next tick"
        );
    }

    // Missed ticks count in the presentation sequence.
    let seq_before = f
        .hecate()
        .hecate
        .virtual_outputs
        .by_name("stream")
        .unwrap()
        .sequence;
    f.hecate().virtual_output_tick("stream", 3);
    let seq_after = f
        .hecate()
        .hecate
        .virtual_outputs
        .by_name("stream")
        .unwrap()
        .sequence;
    assert_eq!(seq_after, seq_before + 3);
}

#[test]
fn render_tracks_damage() {
    let mut f = manual();
    if !f.enable_rendering() {
        return;
    }
    f.hecate()
        .virtual_output_add("stream", 1280, 720, 60_000)
        .unwrap();
    let id = f.add_client();
    let surface = f.map_window(id, (200, 100), BLUE, None);
    let has_feedback = |f: &mut Fixture| {
        f.hecate()
            .hecate
            .virtual_outputs
            .by_name("stream")
            .unwrap()
            .feedback
            .is_some()
    };
    for _ in 0..3 {
        f.hecate().virtual_output_tick("stream", 1);
        f.dispatch();
    }
    assert!(!has_feedback(&mut f), "nothing changed, nothing to present");
    // A new buffer is damage: presented at the next tick.
    f.client(id).window(&surface).attach_color([255, 0, 0, 255]);
    surface.damage_buffer(0, 0, 1, 1);
    f.client(id).window(&surface).commit();
    f.double_roundtrip(id);
    f.hecate().virtual_output_tick("stream", 1);
    f.dispatch();
    assert!(has_feedback(&mut f), "the damaged frame waits for its tick");
    f.hecate().virtual_output_tick("stream", 1);
    assert!(!has_feedback(&mut f), "presented on the tick");
    // No GPU draw of its own: nothing lands in the headless frame store.
    assert!(!f.hecate().backend.headless().frames.contains_key("stream"));
}

#[test]
fn real_clock_runs_near_rate() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    f.hecate()
        .virtual_output_add("stream", 640, 480, 100_000)
        .unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(300) {
        f.dispatch();
        std::thread::sleep(Duration::from_millis(2));
    }
    let ticks = f
        .hecate()
        .hecate
        .virtual_outputs
        .by_name("stream")
        .unwrap()
        .sequence;
    assert!((15..=45).contains(&ticks), "{ticks} ticks in 300 ms at 100 Hz");
    // Removing it stops the clock.
    assert!(f.hecate().virtual_output_remove("stream"));
    for _ in 0..3 {
        f.dispatch();
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn power_off_skips_virtual() {
    let mut f = manual();
    let monitor = f.add_output("headless-1", (1920, 1080));
    let stream = f
        .hecate()
        .virtual_output_add("stream", 1280, 720, 60_000)
        .unwrap();
    let id = f.add_client();
    f.double_roundtrip(id);
    let o = f.client(id).output("stream");
    let c = f.client(id).state.get_output_power(&o);
    f.double_roundtrip(id);

    f.hecate().do_action(Action::PowerOffOutputs, None);
    f.double_roundtrip(id);
    assert!(f.hecate().hecate.output_state[&monitor].powered_off);
    assert!(!f.hecate().hecate.output_state[&stream].powered_off);
    assert_eq!(f.client(id).state.power_status(&c), (vec![PowerMode::On], false));

    c.set_mode(PowerMode::Off);
    f.double_roundtrip(id);
    assert!(!f.hecate().hecate.output_state[&stream].powered_off);
    assert_eq!(f.client(id).state.power_status(&c), (vec![PowerMode::On], false));

    // It keeps drawing on its clock.
    f.hecate().virtual_output_tick("stream", 1);
    let drawn = frames_drawn(&mut f, "stream");
    f.dispatch();
    assert_eq!(frames_drawn(&mut f, "stream"), drawn + 1);
}

#[test]
fn output_management_head() {
    let mut f = manual();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.double_roundtrip(id);
    f.hecate()
        .virtual_output_add("stream", 1280, 720, 120_000)
        .unwrap();
    f.double_roundtrip(id);

    let st = &f.client(id).state;
    let (_, h) = st.head("stream");
    assert!(h.enabled);
    assert_eq!(h.modes.len(), 1);
    let mode = st.head_mode(h.current_mode.as_ref().unwrap());
    assert_eq!((mode.size, mode.refresh), ((1280, 720), 120_000));
    assert_eq!(h.position, (1920, 0));

    // A mode change is a new head with the new mode.
    f.hecate()
        .virtual_output_add("stream", 1920, 1080, 60_000)
        .unwrap();
    f.double_roundtrip(id);
    let st = &f.client(id).state;
    let (head, h) = st.head("stream");
    assert_eq!(h.modes.len(), 1);
    assert_eq!(st.head_mode(&h.modes[0]).size, (1920, 1080));

    // Position is an override, like on a monitor.
    let st = &mut f.client(id).state;
    let conf = st.create_output_configuration();
    let ch = conf.enable_head(&head, &st.qh, ());
    ch.set_position(0, 1080);
    conf.apply();
    f.double_roundtrip(id);
    assert_eq!(f.client(id).state.output_confs[&conf], ConfResult::Succeeded);
    let o = f.hecate().hecate.wm.output_by_name("stream").unwrap().clone();
    assert_eq!(o.current_location(), (0, 1080).into());

    // Disabling it removes it.
    f.double_roundtrip(id);
    let st = &mut f.client(id).state;
    let (head, _) = st.head("stream");
    let conf = st.create_output_configuration();
    conf.disable_head(&head);
    conf.apply();
    f.double_roundtrip(id);
    assert_eq!(f.client(id).state.output_confs[&conf], ConfResult::Succeeded);
    assert!(f.hecate().hecate.wm.output_by_name("stream").is_none());
    assert!(f.hecate().hecate.virtual_outputs.by_name("stream").is_none());
    f.double_roundtrip(id);
    assert!(
        !f.client(id)
            .state
            .heads
            .iter()
            .any(|(_, h)| !h.finished && h.name == "stream"),
        "head gone"
    );
    let overrides: Vec<String> = f
        .hecate()
        .hecate
        .overrides
        .iter()
        .map(|(p, _)| p.clone())
        .collect();
    assert!(
        !overrides.contains(&"outputs.stream.enable".to_string()),
        "{overrides:?}"
    );
    assert!(
        f.hecate().virtual_output_add("stream", 1280, 720, 60_000).is_ok(),
        "can be added again"
    );
}

#[test]
fn mode_parsing() {
    let m = crate::ipc::client::parse_virtual_mode("2560x1440@119.88").unwrap();
    assert_eq!((m.width, m.height, m.refresh_mhz), (2560, 1440, 119_880));
    assert!(crate::virtual_output::validate_mode(m.width, m.height, m.refresh_mhz).is_ok());
    let m = crate::ipc::client::parse_virtual_mode("1280x720").unwrap();
    assert_eq!(m.refresh_mhz, 60_000, "60 Hz by default");
    let m = crate::ipc::client::parse_virtual_mode("1280x720@0.5").unwrap();
    assert!(
        crate::virtual_output::validate_mode(m.width, m.height, m.refresh_mhz).is_err(),
        "under 1 Hz is refused by the server"
    );
}

// ---- screencopy on a virtual output (plan 8a.5) ----

const RED: [u8; 4] = [255, 0, 0, 255];
const BG: [u8; 3] = [0x10, 0x20, 0x30];

/// The screencopy tests' scene (400×300, background #102030, a 100×100 red window in the middle),
/// with a manual-clock virtual output as the only output.
fn capture_fixture() -> Option<(
    Fixture,
    super::client::ClientId,
    wayland_client::protocol::wl_surface::WlSurface,
)> {
    let mut f = Fixture::with_toml("[general]\nbackground_color = \"#102030\"\n[border]\nwidth = 0");
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    if !f.enable_rendering() {
        return None;
    }
    f.hecate().virtual_output_add("stream", 400, 300, 60_000).unwrap();
    let id = f.add_client();
    let surface = f.map_shm_window(id, (100, 100), RED);
    // Let the window settle: a few ticks, so later ticks have nothing new to draw.
    for _ in 0..3 {
        tick(&mut f);
    }
    Some((f, id, surface))
}

fn tick(f: &mut Fixture) {
    f.hecate().virtual_output_tick("stream", 1);
    f.dispatch();
}

#[test]
fn screencopy_reads_virtual_output() {
    let Some((mut f, id, _)) = capture_fixture() else {
        return;
    };
    let o = f.client(id).output("stream");

    // wlr-screencopy: a plain copy is answered by the next tick.
    let frame = f.client(id).state.capture_output(&o, false);
    f.double_roundtrip(id);
    let (format, w, h, stride) = f.client(id).state.copy_frame(&frame).shm.expect("buffer event");
    assert_eq!(format, wayland_client::protocol::wl_shm::Format::Xrgb8888 as u32);
    assert_eq!((w, h, stride), (400, 300, 1600));
    let buf = f.client(id).state.capture_buffer(&frame);
    frame.copy(&buf.buffer);
    f.double_roundtrip(id);
    tick(&mut f);
    f.double_roundtrip(id);
    let info = f.client(id).state.copy_frame(&frame);
    assert!(info.ready && !info.failed, "{info:?}");
    assert_eq!(buf.rgb(5, 5), BG, "background");
    assert_eq!(buf.rgb(200, 150), [255, 0, 0], "window");
    assert_eq!(buf.rgb(260, 150), BG, "right of the window");

    // ext-image-copy-capture: session on the output, one frame, whole buffer damaged.
    let session = f.client(id).state.capture_session_output(&o);
    f.double_roundtrip(id);
    let s = f.client(id).state.capture_session_state(&session);
    assert_eq!(s.buffer_size, Some((400, 300)), "{s:?}");
    assert!(s.done >= 1 && !s.stopped, "{s:?}");
    let buf = f.client(id).state.new_capture_buffer(400, 300);
    let frame = f
        .client(id)
        .state
        .capture_frame_with_damage(&session, &buf, (0, 0, i32::MAX, i32::MAX));
    f.double_roundtrip(id);
    tick(&mut f);
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    let state = f.client(id).state.capture_frame_state(&frame);
    assert!(state.ready && !state.failed, "{state:?}");
    assert_eq!(buf.rgb(5, 5), BG, "background");
    assert_eq!(buf.rgb(200, 150), [255, 0, 0], "window");
    assert_eq!(buf.rgb(260, 150), BG, "right of the window");

    // Both kinds of request were recorded for `captured_ms_ago`.
    let requested = f
        .hecate()
        .hecate
        .virtual_outputs
        .by_name("stream")
        .unwrap()
        .last_capture_request;
    assert!(requested.is_some());
}

#[test]
fn copy_is_served_on_tick() {
    let Some((mut f, id, surface)) = capture_fixture() else {
        return;
    };
    let o = f.client(id).output("stream");
    assert!(
        f.hecate()
            .hecate
            .virtual_outputs
            .by_name("stream")
            .unwrap()
            .last_capture_request
            .is_none(),
        "nothing captured yet"
    );

    // Plain copy: not ready until a tick, even though the scene is idle (no damage).
    for round in 0..2 {
        let frame = f.client(id).state.capture_output(&o, false);
        f.double_roundtrip(id);
        let buf = f.client(id).state.capture_buffer(&frame);
        frame.copy(&buf.buffer);
        f.double_roundtrip(id);
        f.dispatch();
        f.double_roundtrip(id);
        let info = f.client(id).state.copy_frame(&frame);
        assert!(
            !info.ready && !info.failed,
            "round {round}, before the tick: {info:?}"
        );
        tick(&mut f);
        f.double_roundtrip(id);
        let info = f.client(id).state.copy_frame(&frame);
        assert!(
            info.ready && !info.failed,
            "round {round}, after the tick: {info:?}"
        );
        assert_eq!(buf.rgb(200, 150), [255, 0, 0], "round {round}");
        assert!(info.damage.is_empty(), "a plain copy carries no damage events");
    }
    assert!(
        f.hecate()
            .hecate
            .virtual_outputs
            .by_name("stream")
            .unwrap()
            .last_capture_request
            .is_some()
    );

    // copy_with_damage keeps its meaning, driven by ticks: the plain copies above already
    // showed this scene, so it waits through idle ticks until something changes.
    let frame = f.client(id).state.capture_output(&o, false);
    f.double_roundtrip(id);
    let buf = f.client(id).state.capture_buffer(&frame);
    frame.copy_with_damage(&buf.buffer);
    f.double_roundtrip(id);
    for _ in 0..3 {
        tick(&mut f);
        f.double_roundtrip(id);
    }
    assert!(
        !f.client(id).state.copy_frame(&frame).ready,
        "no damage, no frame"
    );

    // Repaint the window: the next tick delivers it.
    let w = f.client(id).window(&surface);
    w.attach_shm(100, 100, BLUE);
    w.commit();
    f.double_roundtrip(id);
    tick(&mut f);
    f.double_roundtrip(id);
    let info = f.client(id).state.copy_frame(&frame);
    assert!(info.ready, "frame after damage: {info:?}");
    assert!(!info.damage.is_empty());
    assert_eq!(buf.rgb(200, 150), [0, 0, 255], "new content");
}

#[test]
fn virtual_input_does_not_wake() {
    use crate::input::InputOrigin;

    let mut f = manual();
    let monitor = f.add_output("headless-1", (1920, 1080));
    f.hecate().do_action(Action::PowerOffOutputs, None);
    f.hecate()
        .virtual_output_add("stream", 1280, 720, 60_000)
        .unwrap();
    assert!(f.hecate().hecate.output_state[&monitor].powered_off);
    assert!(f.hecate().hecate.wake_outputs_on_input);

    f.hecate().on_user_input(InputOrigin::Virtual);
    assert!(f.hecate().hecate.output_state[&monitor].powered_off, "still off");
    assert!(f.hecate().hecate.wake_outputs_on_input, "still armed");
    assert!(f.hecate().hecate.virtual_outputs.by_name("stream").is_some());

    f.hecate().on_user_input(InputOrigin::Physical);
    assert!(!f.hecate().hecate.output_state[&monitor].powered_off);
    assert!(!f.hecate().hecate.wake_outputs_on_input);
    assert!(
        f.hecate().hecate.virtual_outputs.by_name("stream").is_none(),
        "a physical wake removes the virtual output"
    );

    // Not armed (monitors were on): a virtual output added at the desk is left alone.
    f.hecate().virtual_output_add("desk", 1280, 720, 60_000).unwrap();
    f.hecate().on_user_input(InputOrigin::Physical);
    assert!(f.hecate().hecate.virtual_outputs.by_name("desk").is_some());
}

#[test]
fn uinput_syspath() {
    use crate::input::is_uinput_syspath;
    use std::path::Path;

    assert!(is_uinput_syspath(Path::new(
        "/sys/devices/virtual/input/input23/event7"
    )));
    assert!(!is_uinput_syspath(Path::new(
        "/sys/devices/virtual/misc/uhid/0005:046D:B023.0003/input/input24/event8"
    )));
    assert!(!is_uinput_syspath(Path::new(
        "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-3/1-3:1.0/input/input5/event4"
    )));
}

#[test]
fn motion_threshold() {
    use crate::input::MotionWindow;

    let t0 = Instant::now();
    let ms = |n| t0 + Duration::from_millis(n);
    let mut w = MotionWindow::default();
    assert!(!w.add(4.0, ms(0)));
    assert!(!w.add(5.0, ms(500)), "9 units in a second is not enough");
    assert!(w.add(1.0, ms(900)), "10 units within a second is");

    // Jitter spread over time never adds up: old travel leaves the window.
    let mut w = MotionWindow::default();
    for i in 0..20 {
        assert!(!w.add(3.0, ms(i * 600)), "step {i}");
    }
    // One big move is enough on its own.
    assert!(w.add(10.0, ms(20 * 600)));
}
