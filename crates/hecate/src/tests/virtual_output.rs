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

// ---------------------------------------------------------------- takeover and restore (§8a.8)

use smithay::backend::input::{
    Device, DeviceCapability, Event, InputBackend, InputEvent, InputTime, PointerMotionEvent, UnusedEvent,
};
use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle};

use crate::config::action::{OutputRef, WorkspaceRef};
use crate::wm::{Maximized, WindowExt, Wm};

/// Where a window is, to compare before a takeover and after the restore.
#[derive(Debug, PartialEq)]
struct Spot {
    loc: Point<i32, Logical>,
    restore: Option<Rectangle<i32, Logical>>,
    workspace_index: Option<usize>,
    group: Option<String>,
    minimized: bool,
}

fn spot(f: &mut Fixture, w: &Window) -> Spot {
    let wm = &f.hecate().hecate.wm;
    let d = w.data();
    Spot {
        loc: d.loc,
        restore: d.restore,
        workspace_index: wm.workspace_index(d.workspace),
        group: wm.workspace(d.workspace).and_then(|ws| ws.output.clone()),
        minimized: d.minimized,
    }
}

/// The window mapped last.
fn newest(f: &mut Fixture) -> Window {
    f.windows().last().unwrap().clone()
}

/// The size in the last configure the client got.
fn configured(
    f: &mut Fixture,
    id: super::client::ClientId,
    surface: &wayland_client::protocol::wl_surface::WlSurface,
) -> (i32, i32) {
    f.client(id)
        .window(surface)
        .configures_received
        .last()
        .unwrap()
        .1
        .size
}

fn maximized_rect(f: &mut Fixture, output: &Output) -> Rectangle<i32, Logical> {
    f.hecate().maximized_rect(output, Maximized::Both, None)
}

fn took_over(f: &mut Fixture, name: &str) -> bool {
    f.hecate()
        .hecate
        .virtual_outputs
        .by_name(name)
        .is_some_and(|v| v.takeover.is_some())
}

fn active_index(f: &mut Fixture, output: &Output) -> Option<usize> {
    let wm = &f.hecate().hecate.wm;
    wm.workspace_index(wm.active_workspace_id(output))
}

#[test]
fn takeover_and_restore_global() {
    let mut f = manual();
    let a = f.add_output("headless-1", (1920, 1080));
    let b = f.add_output("headless-2", (1280, 720));
    let id = f.add_client();

    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    f.map_window(id, (300, 200), RED, None);
    let w2 = newest(&mut f);
    let s3 = f.map_window(id, (500, 400), RED, None);
    let w3 = newest(&mut f);
    f.map_window(id, (350, 250), RED, None);
    let w4 = newest(&mut f);
    f.map_window(id, (320, 240), RED, None);
    let w5 = newest(&mut f);
    w1.data().loc = (100, 100).into();
    w2.data().loc = (1920 + 600, 300).into(); // on the second monitor
    w4.data().loc = (900, 500).into();
    w5.data().loc = (1920 + 50, 400).into();
    // w3 maximized on the first monitor, w4 on a hidden workspace, w5 minimized.
    f.hecate().do_action(Action::Maximize, Some(w3.clone()));
    f.double_roundtrip(id);
    f.ack_and_resize(id, &s3, RED);
    f.hecate()
        .do_action(Action::MoveToWorkspace(WorkspaceRef::Index(2)), Some(w4.clone()));
    f.hecate().do_action(Action::Minimize, Some(w5.clone()));
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    let home_max = maximized_rect(&mut f, &a);
    assert_eq!(f.hecate().hecate.wm.window_rect(&w3), home_max);
    let windows = [&w1, &w2, &w3, &w4, &w5];
    let before: Vec<Spot> = windows.iter().map(|w| spot(&mut f, w)).collect();
    assert_eq!(f.hecate().hecate.wm.output_for_window(&w2), Some(&b));

    f.hecate().do_action(Action::PowerOffOutputs, None);
    let out = ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    assert_eq!(out["virtual"]["took_over"], true, "{out}");
    let v = f.hecate().hecate.wm.output_by_name("stream").unwrap().clone();
    let vgeo = Wm::output_geometry(&v);
    f.double_roundtrip(id);
    let v_max = maximized_rect(&mut f, &v);
    assert_eq!(
        configured(&mut f, id, &s3),
        (v_max.size.w, v_max.size.h),
        "maximized fills it"
    );
    f.ack_and_resize(id, &s3, RED);

    for (i, w) in windows.iter().enumerate() {
        let rect = f.hecate().hecate.wm.window_rect(w);
        assert!(
            vgeo.contains_rect(rect),
            "window {i} at {rect:?} is outside {vgeo:?}"
        );
    }
    assert_eq!(f.hecate().hecate.wm.window_rect(&w3), v_max);
    assert_eq!(w4.data().workspace, before_ws(&mut f, 2), "hidden workspace kept");
    assert!(w5.data().minimized, "minimized kept");
    assert_eq!(f.hecate().hecate.wm.focused_output.as_ref(), Some(&v));
    assert!(
        vgeo.to_f64().contains(f.hecate().hecate.pointer_location),
        "pointer on it"
    );
    let focused = f.focused().expect("a window has focus");
    assert_eq!(f.hecate().hecate.wm.output_for_window(&focused), Some(&v));

    // Opened while streamed: ends up on the monitor that had focus.
    f.map_window(id, (200, 200), RED, None);
    let w6 = newest(&mut f);
    assert_eq!(f.hecate().hecate.wm.output_for_window(&w6), Some(&v));

    ok(f.hecate().ipc_request(remove("stream", false)));
    f.double_roundtrip(id);
    let after: Vec<Spot> = windows.iter().map(|w| spot(&mut f, w)).collect();
    assert_eq!(after, before, "every window back exactly");
    assert_eq!(
        configured(&mut f, id, &s3),
        (home_max.size.w, home_max.size.h),
        "maximized window re-fitted at home"
    );
    assert_eq!(f.hecate().hecate.wm.output_for_window(&w6), Some(&a));
    assert_eq!(f.hecate().hecate.wm.focused_output.as_ref(), Some(&a));
    assert!(f.hecate().hecate.wm.barred.is_empty());
}

/// The id of the global workspace at a 1-based index.
fn before_ws(f: &mut Fixture, index: usize) -> u64 {
    f.hecate().hecate.wm.workspaces[index - 1].id
}

fn per_output_case(kind: &str) {
    let mut f = Fixture::with_toml(&format!(
        "[workspaces]\nscope = \"per_output\"\nkind = \"{kind}\"\ncount = 4"
    ));
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    let a = f.add_output("headless-1", (1920, 1080));
    let b = f.add_output("headless-2", (1280, 720));
    let id = f.add_client();

    // a: w1 on 1, w3 on 3, active 2. b: w2 maximized on 1, w4 minimized on 2, active 1.
    // (In `auto` kind an empty workspace in the middle only stays while it is active.)
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    f.hecate()
        .do_action(Action::Workspace(WorkspaceRef::Index(2)), None);
    f.map_window(id, (500, 350), RED, None);
    let w3 = newest(&mut f);
    f.hecate()
        .do_action(Action::MoveToWorkspace(WorkspaceRef::Index(3)), Some(w3.clone()));
    f.hecate().hecate.wm.focused_output = Some(b.clone());
    let s2 = f.map_window(id, (300, 200), RED, None);
    let w2 = newest(&mut f);
    f.map_window(id, (320, 240), RED, None);
    let w4 = newest(&mut f);
    assert_eq!(f.hecate().hecate.wm.output_for_window(&w2), Some(&b));
    f.hecate()
        .do_action(Action::MoveToWorkspace(WorkspaceRef::Index(2)), Some(w4.clone()));
    f.hecate().do_action(Action::Minimize, Some(w4.clone()));
    f.hecate().do_action(Action::Maximize, Some(w2.clone()));
    f.double_roundtrip(id);
    f.ack_and_resize(id, &s2, RED);
    let home_max = maximized_rect(&mut f, &b);
    f.hecate().hecate.wm.focused_output = Some(a.clone());

    let windows = [&w1, &w2, &w3, &w4];
    let before: Vec<Spot> = windows.iter().map(|w| spot(&mut f, w)).collect();
    assert_eq!(
        before
            .iter()
            .map(|s| (s.group.as_deref().unwrap(), s.workspace_index.unwrap()))
            .collect::<Vec<_>>(),
        [
            ("headless-1", 1),
            ("headless-2", 1),
            ("headless-1", 3),
            ("headless-2", 2)
        ],
        "set-up"
    );
    assert_eq!(active_index(&mut f, &a), Some(2));
    assert_eq!(active_index(&mut f, &b), Some(1));

    f.hecate().do_action(Action::PowerOffOutputs, None);
    let out = ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    assert_eq!(out["virtual"]["took_over"], true, "{out}");
    let v = f.hecate().hecate.wm.output_by_name("stream").unwrap().clone();
    let vgeo = Wm::output_geometry(&v);
    f.double_roundtrip(id);
    let v_max = maximized_rect(&mut f, &v);
    assert_eq!(configured(&mut f, id, &s2), (v_max.size.w, v_max.size.h));
    f.ack_and_resize(id, &s2, RED);

    let during: Vec<(Option<String>, Option<usize>)> = windows
        .iter()
        .map(|w| {
            let s = spot(&mut f, w);
            (s.group, s.workspace_index)
        })
        .collect();
    let on_v = |i| (Some("stream".to_string()), Some(i));
    assert_eq!(
        during,
        [on_v(1), on_v(1), on_v(3), on_v(2)],
        "same indices on the virtual output"
    );
    for (i, w) in windows.iter().enumerate() {
        let rect = f.hecate().hecate.wm.window_rect(w);
        assert!(
            vgeo.contains_rect(rect),
            "window {i} at {rect:?} is outside {vgeo:?}"
        );
    }
    assert_eq!(
        active_index(&mut f, &v),
        Some(2),
        "the focused monitor's active index"
    );
    assert_eq!(f.hecate().hecate.wm.window_rect(&w2), v_max);
    assert!(w4.data().minimized);
    assert_eq!(f.hecate().hecate.wm.focused_output.as_ref(), Some(&v));

    // Switching workspaces on the virtual output while streamed is undone by the restore.
    f.hecate()
        .do_action(Action::Workspace(WorkspaceRef::Index(1)), None);

    ok(f.hecate().ipc_request(remove("stream", false)));
    f.double_roundtrip(id);
    let after: Vec<Spot> = windows.iter().map(|w| spot(&mut f, w)).collect();
    assert_eq!(after, before, "every window back exactly");
    assert_eq!(active_index(&mut f, &a), Some(2), "active indices kept");
    assert_eq!(active_index(&mut f, &b), Some(1));
    assert_eq!(configured(&mut f, id, &s2), (home_max.size.w, home_max.size.h));
    assert_eq!(f.hecate().hecate.wm.focused_output.as_ref(), Some(&a));
    assert!(
        f.hecate()
            .hecate
            .wm
            .workspaces
            .iter()
            .all(|ws| ws.output.as_deref() != Some("stream")),
        "the virtual output's workspaces are gone"
    );
}

#[test]
fn takeover_and_restore_per_output() {
    per_output_case("fixed");
}

#[test]
fn takeover_and_restore_per_output_auto() {
    per_output_case("auto");
}

#[test]
fn no_takeover_with_monitors_on() {
    let mut f = manual();
    let a = f.add_output("headless-1", (1920, 1080));
    let b = f.add_output("headless-2", (1280, 720));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    f.map_window(id, (300, 200), RED, None);
    let w2 = newest(&mut f);
    w2.data().loc = (1920 + 100, 100).into();
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    let before = [spot(&mut f, &w1), spot(&mut f, &w2)];
    let pointer = f.hecate().hecate.pointer_location;

    // One monitor off is not remote mode either.
    let st = f.hecate().hecate.output_state.get_mut(&b).unwrap();
    st.powered_off = true;
    let out = ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    assert_eq!(out["virtual"]["took_over"], false);
    assert_eq!(out["logical"]["x"], 1920 + 1280, "placed right of the monitors");
    assert_eq!(
        [spot(&mut f, &w1), spot(&mut f, &w2)],
        before,
        "windows untouched"
    );
    assert_eq!(f.hecate().hecate.wm.focused_output.as_ref(), Some(&a));
    assert_eq!(f.hecate().hecate.pointer_location, pointer);
    assert!(f.hecate().hecate.wm.barred.is_empty());

    ok(f.hecate().ipc_request(remove("stream", false)));
    assert_eq!([spot(&mut f, &w1), spot(&mut f, &w2)], before);
    assert_eq!(f.hecate().hecate.wm.focused_output.as_ref(), Some(&a));
}

#[test]
fn second_virtual_output_does_not_take_over_again() {
    let mut f = manual();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    let before = spot(&mut f, &w1);
    f.hecate().do_action(Action::PowerOffOutputs, None);
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    let out = ok(f.hecate().ipc_request(add("other", 1280, 720, 60_000)));
    assert_eq!(out["virtual"]["took_over"], false);
    assert!(took_over(&mut f, "stream"));
    // Removing the bystander changes nothing; removing the one that took over restores.
    ok(f.hecate().ipc_request(remove("other", false)));
    assert!(took_over(&mut f, "stream"));
    ok(f.hecate().ipc_request(remove("stream", false)));
    assert_eq!(spot(&mut f, &w1), before);
}

#[test]
fn unplugged_home_goes_to_the_focused_output() {
    let mut f = manual();
    let a = f.add_output("headless-1", (1920, 1080));
    let b = f.add_output("headless-2", (1280, 720));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    f.map_window(id, (300, 200), RED, None);
    let w2 = newest(&mut f);
    w2.data().loc = (1920 + 100, 100).into();
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    let before = spot(&mut f, &w1);

    f.hecate().do_action(Action::PowerOffOutputs, None);
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    // While streamed, the second monitor goes away.
    f.hecate().hecate.remove_output(&b);
    f.hecate().hecate.wm.refresh();
    ok(f.hecate().ipc_request(remove("stream", false)));
    assert_eq!(spot(&mut f, &w1), before);
    let rect = f.hecate().hecate.wm.window_rect(&w2);
    assert!(
        Wm::output_geometry(&a).contains_rect(rect),
        "window of the unplugged monitor moved to the focused one: {rect:?}"
    );
}

/// A uinput pointer, the way Moonlight's mouse reaches hecate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TestPointer;

impl Device for TestPointer {
    fn id(&self) -> String {
        "test-pointer".into()
    }
    fn name(&self) -> String {
        "test pointer".into()
    }
    fn has_capability(&self, capability: DeviceCapability) -> bool {
        capability == DeviceCapability::Pointer
    }
    fn usb_id(&self) -> Option<(u32, u32)> {
        None
    }
    fn syspath(&self) -> Option<std::path::PathBuf> {
        Some("/sys/devices/virtual/input/input99/event99".into())
    }
}

#[derive(Debug)]
struct TestInput;

#[derive(Debug)]
struct Motion(f64, f64);

impl Event<TestInput> for Motion {
    fn time(&self) -> InputTime {
        InputTime::from_millis(1)
    }
    fn device(&self) -> TestPointer {
        TestPointer
    }
}

impl PointerMotionEvent<TestInput> for Motion {
    fn delta_x(&self) -> f64 {
        self.0
    }
    fn delta_y(&self) -> f64 {
        self.1
    }
    fn delta_x_unaccel(&self) -> f64 {
        self.0
    }
    fn delta_y_unaccel(&self) -> f64 {
        self.1
    }
}

impl InputBackend for TestInput {
    type Device = TestPointer;
    type KeyboardKeyEvent = UnusedEvent;
    type PointerAxisEvent = UnusedEvent;
    type PointerButtonEvent = UnusedEvent;
    type PointerMotionEvent = Motion;
    type PointerMotionAbsoluteEvent = UnusedEvent;
    type GestureSwipeBeginEvent = UnusedEvent;
    type GestureSwipeUpdateEvent = UnusedEvent;
    type GestureSwipeEndEvent = UnusedEvent;
    type GesturePinchBeginEvent = UnusedEvent;
    type GesturePinchUpdateEvent = UnusedEvent;
    type GesturePinchEndEvent = UnusedEvent;
    type GestureHoldBeginEvent = UnusedEvent;
    type GestureHoldEndEvent = UnusedEvent;
    type TouchDownEvent = UnusedEvent;
    type TouchUpEvent = UnusedEvent;
    type TouchMotionEvent = UnusedEvent;
    type TouchCancelEvent = UnusedEvent;
    type TouchFrameEvent = UnusedEvent;
    type TabletToolAxisEvent = UnusedEvent;
    type TabletToolProximityEvent = UnusedEvent;
    type TabletToolTipEvent = UnusedEvent;
    type TabletToolButtonEvent = UnusedEvent;
    type SwitchToggleEvent = UnusedEvent;
    type SpecialEvent = ();
}

fn move_pointer(f: &mut Fixture, dx: f64, dy: f64) -> Point<f64, Logical> {
    f.hecate()
        .process_input_event(InputEvent::<TestInput>::PointerMotion {
            event: Motion(dx, dy),
        });
    f.hecate().hecate.pointer_location
}

#[test]
fn pointer_confined_during_takeover() {
    let mut f = manual();
    let a = f.add_output("headless-1", (1920, 1080));
    f.add_output("headless-2", (1280, 720));
    f.hecate().do_action(Action::PowerOffOutputs, None);
    // Remote input never lights the monitors; keep them dark whatever wakes on input.
    f.hecate().hecate.wake_outputs_on_input = false;
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    let v = f.hecate().hecate.wm.output_by_name("stream").unwrap().clone();
    let vgeo = Wm::output_geometry(&v).to_f64();
    assert_eq!(f.hecate().hecate.wm.barred.len(), 2);

    // -1000 would land on the second monitor; the big ones leave every output.
    for (dx, dy) in [(-1000., 0.), (-1000., -100.), (0., -10_000.), (10_000., 10_000.)] {
        let p = move_pointer(&mut f, dx, dy);
        assert!(vgeo.contains(p), "({dx}, {dy}) left the virtual output: {p:?}");
    }
    // Nothing can send focus or the pointer onto a dark monitor either.
    let wm = &f.hecate().hecate.wm;
    assert_eq!(wm.output_at((100., 100.).into()), None);
    assert_eq!(wm.resolve_output(&v, "left"), None);
    assert_eq!(wm.resolve_output(&v, "next"), Some(v.clone()));
    assert_eq!(wm.resolve_output(&v, "headless-1"), None);
    f.hecate()
        .do_action(Action::FocusOutput(OutputRef("left".into())), None);
    assert!(vgeo.contains(f.hecate().hecate.pointer_location));

    // A monitor that comes back on is reachable again.
    f.hecate().do_action(Action::PowerOnOutputs, None);
    assert!(f.hecate().hecate.wm.barred.is_empty());
    let center = vgeo.loc + vgeo.size.downscale(2.).to_point();
    f.hecate().warp_pointer(center);
    let p = move_pointer(&mut f, -1000., 0.);
    assert!(!vgeo.contains(p), "back on the monitors: {p:?}");
    f.hecate().do_action(Action::PowerOffOutputs, None);
    f.hecate().hecate.wake_outputs_on_input = false;
    assert_eq!(f.hecate().hecate.wm.barred.len(), 2);

    ok(f.hecate().ipc_request(remove("stream", false)));
    assert!(f.hecate().hecate.wm.barred.is_empty(), "free after the restore");
    let p = move_pointer(&mut f, -10_000., -10_000.);
    assert!(Wm::output_geometry(&a).to_f64().contains(p), "{p:?}");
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

#[test]
fn physical_wake_restores_windows() {
    use crate::input::InputOrigin;

    let mut f = manual();
    let a = f.add_output("headless-1", (1920, 1080));
    let b = f.add_output("headless-2", (1280, 720));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    let s2 = f.map_window(id, (300, 200), RED, None);
    let w2 = newest(&mut f);
    w1.data().loc = (100, 100).into();
    w2.data().loc = (1920 + 100, 100).into();
    f.hecate().do_action(Action::Maximize, Some(w2.clone()));
    f.double_roundtrip(id);
    f.ack_and_resize(id, &s2, RED);
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    let home_max = maximized_rect(&mut f, &b);
    let before = [spot(&mut f, &w1), spot(&mut f, &w2)];

    f.hecate().do_action(Action::PowerOffOutputs, None);
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    assert!(took_over(&mut f, "stream"));
    f.double_roundtrip(id);
    f.ack_and_resize(id, &s2, RED);

    // Streamed input changes nothing; a key at the desk ends it all.
    f.hecate().on_user_input(InputOrigin::Virtual);
    assert!(took_over(&mut f, "stream"));
    f.hecate().on_user_input(InputOrigin::Physical);
    f.double_roundtrip(id);
    assert!(f.hecate().hecate.wm.output_by_name("stream").is_none());
    assert!(!f.hecate().hecate.output_state[&a].powered_off);
    assert_eq!(
        [spot(&mut f, &w1), spot(&mut f, &w2)],
        before,
        "every window back exactly"
    );
    assert_eq!(configured(&mut f, id, &s2), (home_max.size.w, home_max.size.h));
    assert!(f.hecate().hecate.wm.barred.is_empty());
    assert_eq!(f.hecate().hecate.wm.focused_output.as_ref(), Some(&a));
}

// ---------------------------------------------------------------- X3 review fixes

/// An absolute pointer, physical (a VM's mouse) or uinput (Sunshine's `… (Absolute)` mouse),
/// that also starts touchpad hold gestures.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct AbsPointer {
    uinput: bool,
}

impl Device for AbsPointer {
    fn id(&self) -> String {
        format!("abs-pointer-{}", self.uinput)
    }
    fn name(&self) -> String {
        "abs pointer (Absolute)".into()
    }
    fn has_capability(&self, capability: DeviceCapability) -> bool {
        capability == DeviceCapability::Pointer
    }
    fn usb_id(&self) -> Option<(u32, u32)> {
        None
    }
    fn syspath(&self) -> Option<std::path::PathBuf> {
        Some(if self.uinput {
            "/sys/devices/virtual/input/input98/event98".into()
        } else {
            "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-3/1-3:1.0/input/input5/event4".into()
        })
    }
}

#[derive(Debug)]
struct AbsInput;

/// A position in 0..1 of the output it maps onto.
#[derive(Debug)]
struct AbsMotion(AbsPointer, f64, f64);

impl Event<AbsInput> for AbsMotion {
    fn time(&self) -> InputTime {
        InputTime::from_millis(1)
    }
    fn device(&self) -> AbsPointer {
        self.0.clone()
    }
}

impl smithay::backend::input::AbsolutePositionEvent<AbsInput> for AbsMotion {
    fn x(&self) -> f64 {
        self.1
    }
    fn y(&self) -> f64 {
        self.2
    }
    fn x_transformed(&self, width: i32) -> f64 {
        self.1 * width as f64
    }
    fn y_transformed(&self, height: i32) -> f64 {
        self.2 * height as f64
    }
}

impl smithay::backend::input::PointerMotionAbsoluteEvent<AbsInput> for AbsMotion {}

#[derive(Debug)]
struct Hold(AbsPointer);

impl Event<AbsInput> for Hold {
    fn time(&self) -> InputTime {
        InputTime::from_millis(1)
    }
    fn device(&self) -> AbsPointer {
        self.0.clone()
    }
}

impl smithay::backend::input::GestureBeginEvent<AbsInput> for Hold {
    fn fingers(&self) -> u32 {
        1
    }
}

impl smithay::backend::input::GestureHoldBeginEvent<AbsInput> for Hold {}

impl InputBackend for AbsInput {
    type Device = AbsPointer;
    type KeyboardKeyEvent = UnusedEvent;
    type PointerAxisEvent = UnusedEvent;
    type PointerButtonEvent = UnusedEvent;
    type PointerMotionEvent = UnusedEvent;
    type PointerMotionAbsoluteEvent = AbsMotion;
    type GestureSwipeBeginEvent = UnusedEvent;
    type GestureSwipeUpdateEvent = UnusedEvent;
    type GestureSwipeEndEvent = UnusedEvent;
    type GesturePinchBeginEvent = UnusedEvent;
    type GesturePinchUpdateEvent = UnusedEvent;
    type GesturePinchEndEvent = UnusedEvent;
    type GestureHoldBeginEvent = Hold;
    type GestureHoldEndEvent = UnusedEvent;
    type TouchDownEvent = UnusedEvent;
    type TouchUpEvent = UnusedEvent;
    type TouchMotionEvent = UnusedEvent;
    type TouchCancelEvent = UnusedEvent;
    type TouchFrameEvent = UnusedEvent;
    type TabletToolAxisEvent = UnusedEvent;
    type TabletToolProximityEvent = UnusedEvent;
    type TabletToolTipEvent = UnusedEvent;
    type TabletToolButtonEvent = UnusedEvent;
    type SwitchToggleEvent = UnusedEvent;
    type SpecialEvent = ();
}

pub(super) fn move_abs(f: &mut Fixture, uinput: bool, x: f64, y: f64) -> Point<f64, Logical> {
    f.hecate()
        .process_input_event(InputEvent::<AbsInput>::PointerMotionAbsolute {
            event: AbsMotion(AbsPointer { uinput }, x, y),
        });
    f.hecate().hecate.pointer_location
}

fn geo(f: &mut Fixture, name: &str) -> Rectangle<f64, Logical> {
    Wm::output_geometry(f.hecate().hecate.wm.output_by_name(name).unwrap()).to_f64()
}

/// H-1: Sunshine's absolute mouse moves the pointer on the stream, never on a dark monitor.
#[test]
fn absolute_pointer_follows_the_stream() {
    let mut f = manual();
    f.add_output("headless-1", (1920, 1080));
    f.add_output("headless-2", (1280, 720));
    f.hecate().do_action(Action::PowerOffOutputs, None);
    f.hecate().hecate.wake_outputs_on_input = false;
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    let vgeo = geo(&mut f, "stream");

    let p = move_abs(&mut f, true, 0.5, 0.5);
    assert_eq!(
        p,
        vgeo.loc + vgeo.size.downscale(2.).to_point(),
        "the stream's centre"
    );
    let p = move_abs(&mut f, true, 0.0, 0.0);
    assert_eq!(p, vgeo.loc, "the stream's corner");
    assert_eq!(
        f.hecate().hecate.wm.focused_output.as_ref().unwrap().name(),
        "stream"
    );
    // A physical absolute pointer can't reach a dark monitor either.
    let p = move_abs(&mut f, false, 0.1, 0.1);
    assert!(vgeo.contains(p), "physical absolute pointer on {p:?}");

    // At the desk: a virtual output added with the monitors on, being captured.
    ok(f.hecate().ipc_request(remove("stream", false)));
    f.hecate().do_action(Action::PowerOnOutputs, None);
    ok(f.hecate().ipc_request(add("desk", 1280, 720, 60_000)));
    let first = geo(&mut f, "headless-1");
    let desk = geo(&mut f, "desk");
    let p = move_abs(&mut f, true, 0.5, 0.5);
    assert!(first.contains(p), "nothing captured yet: today's rule, {p:?}");
    f.hecate()
        .hecate
        .virtual_outputs
        .by_name_mut("desk")
        .unwrap()
        .last_capture_request = Some(crate::utils::monotonic_time());
    let p = move_abs(&mut f, true, 0.5, 0.5);
    assert!(desk.contains(p), "the captured virtual output: {p:?}");
    let p = move_abs(&mut f, false, 0.5, 0.5);
    assert!(first.contains(p), "a physical one keeps the first output: {p:?}");
}

/// L-5: the clamp's fallback never picks a barred monitor.
#[test]
fn clamp_fallback_skips_dark_monitors() {
    let mut f = manual();
    f.add_output("headless-1", (1920, 1080));
    f.hecate().do_action(Action::PowerOffOutputs, None);
    f.hecate().hecate.wake_outputs_on_input = false;
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    let vgeo = geo(&mut f, "stream");
    // The monitor goes on, the pointer onto it, and the monitor off again.
    f.hecate().do_action(Action::PowerOnOutputs, None);
    f.hecate().warp_pointer((500., 500.).into());
    f.hecate().do_action(Action::PowerOffOutputs, None);
    f.hecate().hecate.wake_outputs_on_input = false;
    let p = move_pointer(&mut f, 5., 5.);
    assert!(
        vgeo.contains(p),
        "clamped onto the stream, not the dark monitor: {p:?}"
    );
}

/// M-2: a physical wake leaves a virtual output added at the desk alone.
#[test]
fn desk_virtual_output_survives_a_physical_wake() {
    use crate::input::InputOrigin;

    let mut f = manual();
    let monitor = f.add_output("headless-1", (1920, 1080));
    ok(f.hecate().ipc_request(add("tv", 1280, 720, 60_000)));
    assert!(!took_over(&mut f, "tv"));
    // The shell's idle handler turns the monitors off; someone nudges the mouse.
    f.hecate().do_action(Action::PowerOffOutputs, None);
    // Added in the dark, but another one holds the takeover: removed with it.
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    ok(f.hecate().ipc_request(add("other", 1280, 720, 60_000)));
    assert!(took_over(&mut f, "stream"));
    f.hecate().on_user_input(InputOrigin::Physical);
    assert!(!f.hecate().hecate.output_state[&monitor].powered_off);
    let vo = &f.hecate().hecate.virtual_outputs;
    assert!(vo.by_name("tv").is_some(), "the TV stream keeps running");
    assert!(vo.by_name("stream").is_none());
    assert!(vo.by_name("other").is_none());
}

/// L-1: a touchpad gesture starting counts as the user being there (the watcher wakes on
/// BTN_TOUCH); one from a uinput trackpad doesn't.
#[test]
fn touchpad_gesture_wakes() {
    let mut f = manual();
    let monitor = f.add_output("headless-1", (1920, 1080));
    f.hecate().do_action(Action::PowerOffOutputs, None);
    f.hecate()
        .process_input_event(InputEvent::<AbsInput>::GestureHoldBegin {
            event: Hold(AbsPointer { uinput: true }),
        });
    assert!(
        f.hecate().hecate.output_state[&monitor].powered_off,
        "uinput: still off"
    );
    f.hecate()
        .process_input_event(InputEvent::<AbsInput>::GestureHoldBegin {
            event: Hold(AbsPointer { uinput: false }),
        });
    assert!(
        !f.hecate().hecate.output_state[&monitor].powered_off,
        "physical: on"
    );
}

/// M-3: a powered-off monitor's surfaces get no frame callback from its redraws, only one
/// from the 1 s fallback.
#[test]
fn powered_off_output_is_paced_by_the_fallback() {
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::Anchor;

    let mut f = manual();
    let monitor = f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let layer = f.client(id).create_layer(None, Layer::Top, "bar");
    let surface = layer.surface.clone();
    layer.set_configure_props(super::client::LayerConfigureProps {
        size: Some((0, 30)),
        anchor: Some(Anchor::Top | Anchor::Left | Anchor::Right),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color(BLUE);
    layer.set_size(1920, 30);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    let window = f.map_window(id, (200, 100), BLUE, None);

    // On: a redraw answers at once.
    let cb = frame_callback(&mut f, id, &surface);
    f.dispatch();
    f.double_roundtrip(id);
    assert!(cb.done.load(Ordering::Relaxed), "on: answered by the redraw");

    f.hecate().do_action(Action::PowerOffOutputs, None);
    let layer_cb = frame_callback(&mut f, id, &surface);
    let window_cb = frame_callback(&mut f, id, &window);
    for _ in 0..5 {
        f.hecate().hecate.queue_redraw(&monitor);
        f.dispatch();
    }
    f.double_roundtrip(id);
    assert!(
        !layer_cb.done.load(Ordering::Relaxed),
        "off: no callback from redraws"
    );
    assert!(!window_cb.done.load(Ordering::Relaxed));

    // A second later (the redraw above answered the layer just now).
    f.hecate().hecate.start_time -= Duration::from_millis(1100);
    f.hecate().hecate.send_fallback_frame_callbacks();
    f.double_roundtrip(id);
    assert!(
        layer_cb.done.load(Ordering::Relaxed),
        "the fallback answers the layer"
    );
    assert!(window_cb.done.load(Ordering::Relaxed), "and the window");

    // Throttled to one a second: a second fallback right away sends nothing.
    let layer_cb = frame_callback(&mut f, id, &surface);
    f.hecate().hecate.send_fallback_frame_callbacks();
    f.double_roundtrip(id);
    assert!(!layer_cb.done.load(Ordering::Relaxed), "one per second");
}

/// L-3: a `copy_with_damage` of a dark monitor queued first doesn't stall the stream's
/// plain copies on the same screencopy manager.
#[test]
fn screencopy_queue_serves_each_output() {
    let Some((mut f, id, _)) = capture_fixture() else {
        return;
    };
    f.add_output("headless-1", (400, 300));
    f.dispatch();
    f.double_roundtrip(id);
    let monitor = f.client(id).output("headless-1");
    let stream = f.client(id).output("stream");

    // A first damage-tracked copy of the monitor is served; the second has no damage and
    // waits.
    for round in 0..2 {
        let frame = f.client(id).state.capture_output(&monitor, false);
        f.double_roundtrip(id);
        let buf = f.client(id).state.capture_buffer(&frame);
        frame.copy_with_damage(&buf.buffer);
        f.double_roundtrip(id);
        f.dispatch();
        f.double_roundtrip(id);
        let ready = f.client(id).state.copy_frame(&frame).ready;
        assert_eq!(ready, round == 0, "round {round}");
    }

    let frame = f.client(id).state.capture_output(&stream, false);
    f.double_roundtrip(id);
    let buf = f.client(id).state.capture_buffer(&frame);
    frame.copy(&buf.buffer);
    f.double_roundtrip(id);
    tick(&mut f);
    f.double_roundtrip(id);
    let info = f.client(id).state.copy_frame(&frame);
    assert!(
        info.ready && !info.failed,
        "the stream's copy is served: {info:?}"
    );
    assert_eq!(buf.rgb(200, 150), [255, 0, 0]);
}

/// L-4: names a monitor could get are refused.
#[test]
fn connector_names_are_refused() {
    let mut f = manual();
    let e = err(f.hecate().ipc_request(add("DP-3", 1280, 720, 60_000)));
    assert!(e.contains("a monitor"), "{e}");
    let e = err(f.hecate().ipc_request(add("HDMI-A-1", 1280, 720, 60_000)));
    assert!(e.contains("a monitor"), "{e}");
}

fn x_of(f: &mut Fixture, name: &str) -> i32 {
    geo(f, name).loc.x as i32
}

fn inside(f: &mut Fixture, w: &Window, name: &str) -> bool {
    let rect = f.hecate().hecate.wm.window_rect(w).to_f64();
    geo(f, name).contains_rect(rect)
}

/// M-1 A: a monitor removed and added again while streamed (an HPD drop in deep sleep)
/// comes back somewhere else; its windows go back relative to where it is now, the stream
/// moves out of its way and the monitor stays dark.
#[test]
fn restore_follows_a_monitor_that_moved() {
    let mut f = manual();
    let a = f.add_output("headless-1", (1920, 1080));
    f.add_output("headless-2", (1280, 720));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    f.map_window(id, (300, 200), RED, None);
    let w2 = newest(&mut f);
    let s3 = f.map_window(id, (500, 400), RED, None);
    let w3 = newest(&mut f);
    w1.data().loc = (100, 100).into();
    w2.data().loc = (1920 + 300, 200).into();
    f.hecate().do_action(Action::Maximize, Some(w3.clone()));
    f.double_roundtrip(id);
    f.ack_and_resize(id, &s3, RED);
    let w3_restore = w3.data().restore.unwrap();
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    f.hecate().warp_pointer((500., 500.).into());
    let before2 = spot(&mut f, &w2);

    f.hecate().do_action(Action::PowerOffOutputs, None);
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    f.double_roundtrip(id);
    f.ack_and_resize(id, &s3, RED);
    assert_eq!(x_of(&mut f, "stream"), 3200);
    f.hecate().hecate.remove_output(&a);
    f.dispatch();
    let a = f.add_output("headless-1", (1920, 1080));
    f.dispatch();
    assert_eq!(
        x_of(&mut f, "headless-1"),
        3200,
        "placed right of the monitors only"
    );
    assert_eq!(
        x_of(&mut f, "stream"),
        3200 + 1920,
        "the stream moved out of its way"
    );
    for (i, w) in [&w1, &w2, &w3].into_iter().enumerate() {
        assert!(inside(&mut f, w, "stream"), "window {i} moved with the stream");
    }
    assert!(
        f.hecate().hecate.output_state[&a].powered_off,
        "the returning monitor stays dark"
    );
    assert!(f.hecate().hecate.wm.barred.contains(&a));
    assert!(took_over(&mut f, "stream"));

    ok(f.hecate().ipc_request(remove("stream", false)));
    f.double_roundtrip(id);
    assert_eq!(
        w1.data().loc,
        (3200 + 100, 100).into(),
        "relative to the monitor's new place"
    );
    assert_eq!(spot(&mut f, &w2), before2, "the other monitor didn't move");
    let home_max = maximized_rect(&mut f, &a);
    assert_eq!(configured(&mut f, id, &s3), (home_max.size.w, home_max.size.h));
    f.ack_and_resize(id, &s3, RED);
    assert_eq!(f.hecate().hecate.wm.window_rect(&w3), home_max);
    assert_eq!(
        w3.data().restore.unwrap(),
        Rectangle::new(w3_restore.loc + Point::from((3200, 0)), w3_restore.size)
    );
    assert_eq!(f.hecate().hecate.pointer_location, (3200. + 500., 500.).into());
    assert_eq!(f.hecate().hecate.wm.focused_output.as_ref(), Some(&a));
}

/// M-1 B: every monitor gone when the stream ends. Nothing is dropped; the windows wait,
/// and go home as the monitors come back, one by one, wherever they are placed.
fn no_monitor_left_case(per_output: bool) {
    let mut f = if per_output {
        Fixture::with_toml("[workspaces]\nscope = \"per_output\"\ncount = 4")
    } else {
        Fixture::new()
    };
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    let a = f.add_output("headless-1", (1920, 1080));
    let b = f.add_output("headless-2", (1280, 720));
    let id = f.add_client();
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    f.map_window(id, (500, 350), RED, None);
    let w3 = newest(&mut f);
    f.hecate()
        .do_action(Action::MoveToWorkspace(WorkspaceRef::Index(3)), Some(w3.clone()));
    f.hecate().hecate.wm.focused_output = Some(b.clone());
    f.map_window(id, (300, 200), RED, None);
    let w2 = newest(&mut f);
    w1.data().loc = (100, 100).into();
    w3.data().loc = (200, 150).into();
    w2.data().loc = (1920 + 300, 200).into();
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    let windows = [&w1, &w2, &w3];
    let before: Vec<Spot> = windows.iter().map(|w| spot(&mut f, w)).collect();

    f.hecate().do_action(Action::PowerOffOutputs, None);
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    f.map_window(id, (200, 200), RED, None);
    let w6 = newest(&mut f);
    f.hecate().hecate.remove_output(&a);
    f.hecate().hecate.remove_output(&b);
    f.dispatch();
    ok(f.hecate().ipc_request(remove("stream", false)));
    f.dispatch();
    assert!(f.hecate().hecate.wm.outputs().next().is_none());
    assert!(f.hecate().hecate.virtual_outputs.parked.is_some(), "parked");
    for (i, w) in [&w1, &w2, &w3, &w6].into_iter().enumerate() {
        assert!(
            f.hecate().hecate.wm.workspace_of(w).is_some(),
            "window {i} still has a workspace"
        );
    }

    // The second monitor comes back first, at 0,0.
    let b = f.add_output("headless-2", (1280, 720));
    f.dispatch();
    assert_eq!(x_of(&mut f, "headless-2"), 0);
    assert!(f.hecate().hecate.virtual_outputs.parked.is_none());
    let mut want2 = Spot {
        loc: before[1].loc - Point::from((1920, 0)),
        ..spot(&mut f, &w2)
    };
    want2.group = before[1].group.clone();
    want2.workspace_index = before[1].workspace_index;
    assert_eq!(spot(&mut f, &w2), want2, "home, relative to where it is now");
    for (i, w) in [&w1, &w3, &w6].into_iter().enumerate() {
        assert!(
            inside(&mut f, w, "headless-2"),
            "window {i} waits on the monitor there is"
        );
    }
    assert_eq!(f.hecate().hecate.wm.output_for_window(&w6), Some(&b));

    // Then the first one, right of it.
    f.add_output("headless-1", (1920, 1080));
    f.dispatch();
    assert_eq!(x_of(&mut f, "headless-1"), 1280);
    for (i, w) in [&w1, &w3].into_iter().enumerate() {
        let b4 = &before[if i == 0 { 0 } else { 2 }];
        let want = Spot {
            loc: b4.loc + Point::from((1280, 0)),
            restore: None,
            workspace_index: b4.workspace_index,
            group: b4.group.clone(),
            minimized: false,
        };
        assert_eq!(spot(&mut f, w), want, "window {i} back on its monitor");
    }
    assert!(f.hecate().hecate.virtual_outputs.away.is_empty());
    assert_eq!(f.hecate().hecate.wm.output_for_window(&w6), Some(&b), "w6 stays");
}

#[test]
fn restore_with_no_monitor_left_global() {
    no_monitor_left_case(false);
}

#[test]
fn restore_with_no_monitor_left_per_output() {
    no_monitor_left_case(true);
}

/// M-1, pre-existing: in `per_output`, unplugging the last monitor dropped its windows.
#[test]
fn last_monitor_unplugged_keeps_windows() {
    let mut f = Fixture::with_toml("[workspaces]\nscope = \"per_output\"\ncount = 4");
    let a = f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    f.map_window(id, (300, 200), RED, None);
    let w2 = newest(&mut f);
    f.hecate()
        .do_action(Action::MoveToWorkspace(WorkspaceRef::Index(2)), Some(w2.clone()));
    let before = [spot(&mut f, &w1), spot(&mut f, &w2)];

    f.hecate().hecate.remove_output(&a);
    f.dispatch();
    assert_eq!([spot(&mut f, &w1), spot(&mut f, &w2)], before, "kept, detached");

    // The same monitor back: its own workspaces again.
    f.add_output("headless-1", (1920, 1080));
    f.dispatch();
    assert_eq!([spot(&mut f, &w1), spot(&mut f, &w2)], before);

    // Another one instead: it takes them, by index.
    let a = f.hecate().hecate.wm.output_by_name("headless-1").unwrap().clone();
    f.hecate().hecate.remove_output(&a);
    f.dispatch();
    f.add_output("headless-2", (1280, 720));
    f.dispatch();
    for (w, b) in [&w1, &w2].into_iter().zip(&before) {
        let s = spot(&mut f, w);
        assert_eq!(s.group.as_deref(), Some("headless-2"));
        assert_eq!(s.workspace_index, b.workspace_index);
        assert!(inside(&mut f, w, "headless-2"));
    }
    assert!(
        f.hecate()
            .hecate
            .wm
            .workspaces
            .iter()
            .all(|ws| ws.output.as_deref() == Some("headless-2")),
        "the detached workspaces are gone"
    );
}

/// M-1: a stream that starts again before the monitors are back takes the parked windows
/// with their old homes.
#[test]
fn new_stream_keeps_parked_homes() {
    let mut f = manual();
    let a = f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let w1 = newest(&mut f);
    w1.data().loc = (100, 100).into();
    let before = spot(&mut f, &w1);

    f.hecate().do_action(Action::PowerOffOutputs, None);
    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    f.hecate().hecate.remove_output(&a);
    f.dispatch();
    ok(f.hecate().ipc_request(remove("stream", false)));
    f.dispatch();
    assert!(f.hecate().hecate.virtual_outputs.parked.is_some());

    ok(f.hecate().ipc_request(add("stream", 1280, 720, 60_000)));
    assert!(took_over(&mut f, "stream"));
    assert!(f.hecate().hecate.virtual_outputs.parked.is_none());
    assert!(inside(&mut f, &w1, "stream"));

    let a = f.add_output("headless-1", (1920, 1080));
    f.dispatch();
    assert_eq!(x_of(&mut f, "headless-1"), 0);
    assert_eq!(x_of(&mut f, "stream"), 1920, "moved out of the monitor's way");
    assert!(f.hecate().hecate.output_state[&a].powered_off);
    ok(f.hecate().ipc_request(remove("stream", false)));
    assert_eq!(spot(&mut f, &w1), before);
}

/// The shell's pad activity (`notify_activity`) never ends a stream: the pad may be the
/// stream's own. Without a stream it wakes the monitors as before.
#[test]
fn notify_activity_keeps_a_dark_stream() {
    let mut f = manual();
    let monitor = f.add_output("headless-1", (1920, 1080));
    f.hecate().do_action(Action::PowerOffOutputs, None);
    f.hecate()
        .virtual_output_add("stream", 1280, 720, 60_000)
        .unwrap();
    assert!(f.hecate().hecate.virtual_outputs.iter().any(|v| v.added_dark));

    f.hecate().do_action(Action::NotifyActivity, None);
    assert!(f.hecate().hecate.output_state[&monitor].powered_off);
    assert!(f.hecate().hecate.virtual_outputs.has_name("stream"));
    assert!(f.hecate().hecate.wake_outputs_on_input);

    assert!(f.hecate().virtual_output_remove("stream"));
    f.hecate().do_action(Action::NotifyActivity, None);
    assert!(!f.hecate().hecate.output_state[&monitor].powered_off);
}
