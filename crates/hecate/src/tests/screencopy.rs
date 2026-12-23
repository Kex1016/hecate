//! wlr-screencopy: what grim and screen recorders get back.
//!
//! Same scene as the render tests: 400×300 output, background #102030, a 100×100 red window
//! centred at (150, 100)..(250, 200).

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
    f.render("headless-1");
    Some((f, id, surface))
}

#[test]
fn capture_output_to_shm() {
    let Some((mut f, id, _)) = fixture() else { return };
    let o = f.client(id).output("headless-1");
    let frame = f.client(id).state.capture_output(&o, false);
    f.double_roundtrip(id);
    let info = f.client(id).state.copy_frame(&frame);
    let (format, w, h, stride) = info.shm.expect("buffer event");
    assert_eq!(format, wayland_client::protocol::wl_shm::Format::Xrgb8888 as u32);
    assert_eq!((w, h, stride), (400, 300, 1600));
    assert!(info.buffer_done, "v3 sends buffer_done");

    let buf = f.client(id).state.capture_buffer(&frame);
    frame.copy(&buf.buffer);
    f.double_roundtrip(id);
    let info = f.client(id).state.copy_frame(&frame);
    assert!(info.ready && !info.failed, "{info:?}");
    assert_eq!(buf.rgb(5, 5), BG, "background");
    assert_eq!(buf.rgb(200, 150), [255, 0, 0], "window");
    assert_eq!(buf.rgb(260, 150), BG, "right of the window");
}

#[test]
fn image_copy_capture_output_like_grim() {
    // grim 1.5 prefers ext-image-copy-capture: a session on the output, one frame into an shm
    // buffer of the advertised size, the whole buffer marked damaged (INT32_MAX), then capture.
    let Some((mut f, id, _)) = fixture() else { return };
    let o = f.client(id).output("headless-1");
    let session = f.client(id).state.capture_session_output(&o);
    f.double_roundtrip(id);
    let s = f.client(id).state.capture_session_state(&session);
    assert_eq!(s.buffer_size, Some((400, 300)), "{s:?}");
    assert!(
        s.shm_formats
            .contains(&(wayland_client::protocol::wl_shm::Format::Xrgb8888 as u32)),
        "{s:?}"
    );
    assert!(s.done >= 1 && !s.stopped, "{s:?}");

    let buf = f.client(id).state.new_capture_buffer(400, 300);
    let frame = f
        .client(id)
        .state
        .capture_frame_with_damage(&session, &buf, (0, 0, i32::MAX, i32::MAX));
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    let state = f.client(id).state.capture_frame_state(&frame);
    assert!(state.ready && !state.failed, "{state:?}");
    assert_eq!(buf.rgb(5, 5), BG, "background");
    assert_eq!(buf.rgb(200, 150), [255, 0, 0], "window");
    assert_eq!(buf.rgb(260, 150), BG, "right of the window");
}

#[test]
fn capture_region() {
    let Some((mut f, id, _)) = fixture() else { return };
    let o = f.client(id).output("headless-1");
    let frame = f.client(id).state.capture_region(&o, 140, 90, 40, 30);
    f.double_roundtrip(id);
    let (_, w, h, _) = f.client(id).state.copy_frame(&frame).shm.unwrap();
    assert_eq!((w, h), (40, 30));
    let buf = f.client(id).state.capture_buffer(&frame);
    frame.copy(&buf.buffer);
    f.double_roundtrip(id);
    assert!(f.client(id).state.copy_frame(&frame).ready);
    // Region (140, 90): the window starts at (150, 100), i.e. (10, 10) in the region.
    assert_eq!(buf.rgb(5, 5), BG);
    assert_eq!(buf.rgb(15, 15), [255, 0, 0]);
    assert_eq!(buf.rgb(39, 29), [255, 0, 0]);
}

#[test]
fn copy_with_damage_waits_for_changes() {
    let Some((mut f, id, surface)) = fixture() else {
        return;
    };
    let o = f.client(id).output("headless-1");

    // First damage-tracked copy has everything damaged.
    let frame = f.client(id).state.capture_output(&o, false);
    f.double_roundtrip(id);
    let buf = f.client(id).state.capture_buffer(&frame);
    frame.copy_with_damage(&buf.buffer);
    f.double_roundtrip(id);
    f.render("headless-1");
    f.double_roundtrip(id);
    let info = f.client(id).state.copy_frame(&frame);
    assert!(info.ready, "first frame: {info:?}");
    assert_eq!(info.damage, vec![(0, 0, 400, 300)], "full damage first");

    // Nothing changes: the next one waits.
    let frame = f.client(id).state.capture_output(&o, false);
    f.double_roundtrip(id);
    let buf = f.client(id).state.capture_buffer(&frame);
    frame.copy_with_damage(&buf.buffer);
    f.double_roundtrip(id);
    f.render("headless-1");
    f.double_roundtrip(id);
    assert!(
        !f.client(id).state.copy_frame(&frame).ready,
        "no damage, no frame"
    );

    // Repaint the window: the frame arrives with damage over the window only.
    let w = f.client(id).window(&surface);
    w.attach_shm(100, 100, BLUE);
    w.commit();
    f.double_roundtrip(id);
    f.render("headless-1");
    f.double_roundtrip(id);
    let info = f.client(id).state.copy_frame(&frame);
    assert!(info.ready, "frame after damage: {info:?}");
    assert!(!info.damage.is_empty());
    for (x, y, w, h) in &info.damage {
        assert!(
            *x >= 150 && *y >= 100 && x + w <= 250 && y + h <= 200,
            "damage {:?} outside the window",
            (x, y, w, h)
        );
    }
    assert_eq!(buf.rgb(200, 150), [0, 0, 255], "new content");
}

/// The real `grim`, when one is on PATH: a capture of an output written to a file has to come
/// out as a PNG with the scene in it. Ubuntu's grim 1.4 goes through wlr-screencopy, 1.5 and
/// later through ext-image-copy-capture, so this covers whichever the machine has.
///
/// `toml` configures the outputs; `outputs` are added in order; `target` is the one grim is
/// pointed at with `-o`, and it holds the 100×100 red window centred in a 400×300 scene.
fn real_grim_captures(toml: &str, outputs: &[(&str, (i32, i32))], target: &str) {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt as _;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let Some(grim) = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join("grim"))
            .find(|candidate| candidate.is_file())
    }) else {
        eprintln!("skipping: no grim on PATH");
        return;
    };
    eprintln!("using {}", grim.display());
    let mut f = Fixture::with_toml(&format!(
        "[general]\nbackground_color = \"#102030\"\n[border]\nwidth = 0\n{toml}"
    ));
    if !f.enable_rendering() {
        return;
    }
    for (name, size) in outputs {
        f.add_output(name, *size);
    }
    let id = f.add_client();
    // The window lands on the output with the pointer, i.e. the first one at (0, 0).
    let _surface = f.map_shm_window(id, (100, 100), RED);
    for (name, _) in outputs {
        f.render(name);
    }

    let dir = std::env::temp_dir().join(format!("hecate-grim-{}-{target}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("image-{target}.png"));

    // grim gets one end of a socket pair as its connection (`WAYLAND_SOCKET`), inherited on fd 3.
    let (server_end, client_end) = UnixStream::pair().unwrap();
    f.hecate()
        .hecate
        .display_handle
        .insert_client(server_end, Arc::new(crate::state::ClientState::default()))
        .unwrap();
    let raw = client_end.as_raw_fd();
    let mut command = std::process::Command::new(grim);
    command
        .args(["-o", target])
        .arg(&path)
        .env("WAYLAND_SOCKET", "3")
        .env_remove("WAYLAND_DISPLAY")
        .stderr(std::process::Stdio::piped());
    unsafe {
        command.pre_exec(move || {
            if libc::dup2(raw, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().expect("spawn grim");
    drop(client_end);

    let started = Instant::now();
    let status = loop {
        f.dispatch();
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            panic!("grim did not finish in 20 s");
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let mut stderr = String::new();
    std::io::Read::read_to_string(child.stderr.as_mut().unwrap(), &mut stderr).unwrap();
    assert!(status.success(), "grim exited with {status}: {stderr}");

    let bytes = std::fs::read(&path).expect("grim wrote the file");
    assert!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "{} bytes, not a PNG: {:?}",
        bytes.len(),
        &bytes[..bytes.len().min(8)]
    );
    let decoder = png::Decoder::new(std::io::Cursor::new(&bytes));
    let mut reader = decoder.read_info().expect("png header");
    let mut data = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut data).expect("png pixels");
    let (w, h) = (info.width as usize, info.height as usize);
    let channels = info.color_type.samples();
    let rgb = |x: usize, y: usize| {
        let i = (y * w + x) * channels;
        [data[i], data[i + 1], data[i + 2]]
    };
    eprintln!("{w}x{h} {:?} from {}", info.color_type, path.display());
    assert!(w >= 300 && h >= 200, "{w}x{h}: {stderr}");
    assert_eq!(rgb(5, 5), BG, "background corner");
    assert_eq!(rgb(w / 2, h / 2), [255, 0, 0], "window in the middle");
    assert_eq!(rgb(w - 6, h - 6), BG, "background corner");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn real_grim_writes_a_png_of_the_output() {
    real_grim_captures("", &[("headless-1", (400, 300))], "headless-1");
}

#[test]
fn real_grim_with_two_outputs_captures_the_named_one() {
    real_grim_captures(
        "[outputs.headless-1]\nposition = [0, 0]\n[outputs.headless-2]\nposition = [400, 0]",
        &[("headless-1", (400, 300)), ("headless-2", (640, 480))],
        "headless-1",
    );
}

#[test]
fn real_grim_captures_a_scaled_output() {
    real_grim_captures(
        "[outputs.headless-1]\nscale = 1.5",
        &[("headless-1", (600, 450))],
        "headless-1",
    );
}

#[test]
fn real_grim_captures_a_rotated_output() {
    real_grim_captures(
        "[outputs.headless-1]\ntransform = \"90\"",
        &[("headless-1", (300, 400))],
        "headless-1",
    );
}

/// A 100×100 overlay `namespace` in the top left corner.
fn overlay(
    f: &mut Fixture,
    id: super::client::ClientId,
    namespace: &str,
) -> wayland_client::protocol::wl_surface::WlSurface {
    use super::client::LayerConfigureProps;
    use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::{
        zwlr_layer_shell_v1::Layer, zwlr_layer_surface_v1::Anchor,
    };
    let output = f.client(id).state.outputs.keys().next().cloned();
    let layer = f
        .client(id)
        .create_layer(output.as_ref(), Layer::Overlay, namespace);
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((100, 100)),
        anchor: Some(Anchor::Top | Anchor::Left),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color(BLUE);
    layer.set_size(100, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    surface
}

const NO_CAPTURE: &str = "[general]\nbackground_color = \"#102030\"\n[border]\nwidth = 0\n\
    [animations]\nenable = false\n\
    [[layer_rules]]\nmatch = { namespace = \"^picker$\" }\nno_capture = true\n";

/// Both ways to capture the output `name`; the pixel at (50, 50) of each.
fn captured(f: &mut Fixture, id: super::client::ClientId, name: &str, tick: bool) -> [[u8; 3]; 2] {
    let o = f.client(id).output(name);
    let frame = f.client(id).state.capture_output(&o, false);
    f.double_roundtrip(id);
    let wlr = f.client(id).state.capture_buffer(&frame);
    frame.copy(&wlr.buffer);
    let session = f.client(id).state.capture_session_output(&o);
    f.double_roundtrip(id);
    let (w, h) = f
        .client(id)
        .state
        .capture_session_state(&session)
        .buffer_size
        .unwrap();
    let ext = f.client(id).state.new_capture_buffer(w as i32, h as i32);
    let ext_frame = f.client(id).state.capture_frame(&session, &ext);
    for _ in 0..3 {
        f.double_roundtrip(id);
        if tick {
            f.hecate().virtual_output_tick(name, 1);
        }
    }
    f.double_roundtrip(id);
    assert!(f.client(id).state.copy_frame(&frame).ready);
    assert!(f.client(id).state.capture_frame_state(&ext_frame).ready);
    [wlr.rgb(50, 50), ext.rgb(50, 50)]
}

/// X2 #7: the share picker's live previews showed the picker itself.
#[test]
fn a_no_capture_layer_is_on_the_screen_but_not_in_captures() {
    let mut f = Fixture::with_toml(NO_CAPTURE);
    if !f.enable_rendering() {
        return;
    }
    f.add_output("headless-1", (400, 300));
    let id = f.add_client();
    f.double_roundtrip(id);
    overlay(&mut f, id, "picker");
    f.render("headless-1")
        .assert_rgb(50, 50, [0, 0, 255], "on the screen");
    assert_eq!(captured(&mut f, id, "headless-1", false), [BG, BG]);

    overlay(&mut f, id, "other");
    assert_eq!(
        captured(&mut f, id, "headless-1", false),
        [[0, 0, 255]; 2],
        "only the rule's layers are left out"
    );
}

/// A stream of a virtual output is that output's screen: what is left out of it can't be seen
/// or used at all.
#[test]
fn a_no_capture_layer_stays_in_a_virtual_outputs_stream() {
    let mut f = Fixture::with_toml(NO_CAPTURE);
    if !f.enable_rendering() {
        return;
    }
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    f.hecate().virtual_output_add("stream", 640, 480, 60_000).unwrap();
    let id = f.add_client();
    f.double_roundtrip(id);
    overlay(&mut f, id, "picker");
    assert_eq!(captured(&mut f, id, "stream", true), [[0, 0, 255]; 2]);
}
