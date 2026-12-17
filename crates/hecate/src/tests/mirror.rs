//! Output mirroring: an output that shows another one's picture (`outputs.<name>.mirror`).
//!
//! The source is 400×300 with a 100×100 red window centred at (150, 100)..(250, 200).

use hecate_ipc::{MirrorScaling, OutputProfiles, Payload, Reply, Request};

use super::fixture::{Fixture, Frame};

const RED: [u8; 4] = [255, 0, 0, 255];
const BG: [u8; 3] = [0x10, 0x20, 0x30];
const BLACK: [u8; 3] = [0, 0, 0];

fn fixture(extra: &str) -> Fixture {
    Fixture::with_toml(&format!(
        "[general]\nbackground_color = \"#102030\"\n[border]\nwidth = 0\n{extra}"
    ))
}

/// A source with a red window and a mirror of `mirror_size`, rendered.
fn rendered(extra: &str, mirror_size: (i32, i32)) -> Option<(Fixture, Frame)> {
    let mut f = fixture(extra);
    if !f.enable_rendering() {
        return None;
    }
    f.add_output("headless-1", (400, 300));
    f.add_output("headless-2", mirror_size);
    f.dispatch();
    let id = f.add_client();
    f.map_shm_window(id, (100, 100), RED);
    let frame = f.render("headless-2");
    Some((f, frame))
}

fn request(f: &mut Fixture, req: Request) -> Result<(), String> {
    let reply = f.hecate().ipc_request(req);
    f.dispatch();
    match reply {
        Some(Reply::Ok(_)) => Ok(()),
        Some(Reply::Error(e)) => Err(e),
        None => Err("no reply".into()),
    }
}

fn mirror(output: &str, source: Option<&str>) -> Request {
    Request::Mirror {
        output: output.into(),
        source: source.map(Into::into),
        scaling: None,
    }
}

fn in_layout(f: &mut Fixture) -> Vec<String> {
    let mut names: Vec<String> = f.hecate().hecate.wm.outputs().map(|o| o.name()).collect();
    names.sort();
    names
}

fn outputs(f: &mut Fixture) -> std::collections::BTreeMap<String, hecate_ipc::Output> {
    match f.hecate().ipc_request(Request::Outputs) {
        Some(Reply::Ok(Payload::Outputs(o))) => o,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_mirror_fits_the_source_with_black_bars() {
    let mirror = "[outputs.headless-2]\nmirror = \"headless-1\"";
    let Some((_f, frame)) = rendered(mirror, (800, 400)) else {
        return;
    };
    // 400×300 fits 800×400 as 533×400 at x = 133.
    frame.assert_rgb(400, 200, [255, 0, 0], "the window, in the middle");
    frame.assert_rgb(60, 200, BLACK, "the left bar");
    frame.assert_rgb(740, 200, BLACK, "the right bar");
    frame.assert_rgb(140, 10, BG, "the source's background, just inside the left edge");
    frame.assert_rgb(660, 390, BG, "and just inside the right edge");
    // The window (150..250 of 400) is 333..467 on the mirror.
    frame.assert_rgb(325, 200, BG, "left of the window");
    frame.assert_rgb(340, 200, [255, 0, 0], "the window's left edge, scaled");
    frame.assert_rgb(475, 200, BG, "right of the window");
}

#[test]
fn a_stretched_mirror_fills_every_edge() {
    let mirror = "[outputs.headless-2]\nmirror = \"headless-1\"\nmirror_scaling = \"stretch\"";
    let Some((_f, frame)) = rendered(mirror, (800, 400)) else {
        return;
    };
    frame.assert_rgb(5, 200, BG, "no bar on the left");
    frame.assert_rgb(795, 200, BG, "nor on the right");
    // x doubles, y grows by 4/3: the window is 300..500 × 133..267.
    frame.assert_rgb(305, 200, [255, 0, 0], "the window, twice as wide");
    frame.assert_rgb(295, 200, BG, "left of it");
    frame.assert_rgb(400, 140, [255, 0, 0], "its top, 4/3 lower");
    frame.assert_rgb(400, 125, BG, "above it");
}

#[test]
fn a_rotated_source_is_mirrored_as_it_looks() {
    let toml = "[outputs.headless-1]\ntransform = \"90\"\n[outputs.headless-2]\nmirror = \"headless-1\"";
    let Some((_f, frame)) = rendered(toml, (800, 400)) else {
        return;
    };
    // The source looks 300×400: it fits 800×400 as 300×400 at x = 250.
    frame.assert_rgb(240, 200, BLACK, "the left bar");
    frame.assert_rgb(260, 200, BG, "the picture");
    frame.assert_rgb(560, 200, BLACK, "the right bar");
    frame.assert_rgb(
        400,
        200,
        [255, 0, 0],
        "the window, centred on the upright desktop",
    );
}

#[test]
fn a_mirror_is_not_part_of_the_layout() {
    let mut f = fixture("[outputs.headless-2]\nmirror = \"headless-1\"");
    f.add_output("headless-1", (400, 300));
    f.add_output("headless-2", (800, 400));
    let id = f.add_client();
    f.double_roundtrip(id);
    assert_eq!(in_layout(&mut f), ["headless-1"]);
    let names: Vec<String> = f.client(id).state.outputs.values().cloned().collect();
    assert_eq!(names, ["headless-1"], "no wl_output for the mirror");
    let o = outputs(&mut f);
    let m = o["headless-2"].mirror.as_ref().expect("listed as a mirror");
    assert_eq!(m.source, "headless-1");
    assert_eq!(m.scaling, MirrorScaling::Fit);
    assert!(o["headless-2"].logical.is_none(), "no area of its own");
    assert!(o["headless-1"].mirror.is_none());
    // Output management still sees both monitors, both lit.
    let crate::state::State { backend, hecate } = f.hecate();
    let heads = backend.heads(hecate);
    assert_eq!(heads.len(), 2);
    assert!(heads.iter().all(|h| h.current.is_some()));
}

#[test]
fn a_source_frame_queues_one_on_its_mirrors() {
    let mut f = fixture("[outputs.headless-2]\nmirror = \"headless-1\"");
    f.add_output("headless-1", (400, 300));
    let mirror = f.add_output("headless-2", (800, 400));
    let source = f.hecate().hecate.wm.output_by_name("headless-1").unwrap().clone();
    f.dispatch();
    let crate::state::State { backend, hecate } = f.hecate();
    hecate.output_state.get_mut(&mirror).unwrap().redraw_queued = false;
    hecate.redraw(backend, &source);
    assert!(hecate.output_state[&mirror].redraw_queued);
}

#[test]
fn mirroring_is_switched_at_runtime() {
    let mut f = fixture("");
    f.add_output("headless-1", (400, 300));
    f.add_output("headless-2", (800, 400));
    let id = f.add_client();
    f.double_roundtrip(id);
    assert_eq!(in_layout(&mut f), ["headless-1", "headless-2"]);

    request(&mut f, mirror("headless-2", Some("headless-1"))).unwrap();
    f.double_roundtrip(id);
    assert_eq!(in_layout(&mut f), ["headless-1"]);
    let mirror_output = f
        .hecate()
        .hecate
        .output_state
        .keys()
        .find(|o| o.name() == "headless-2")
        .unwrap()
        .clone();
    assert!(f.hecate().hecate.is_mirror(&mirror_output));
    let late = f.add_client();
    f.double_roundtrip(late);
    let names: Vec<String> = f.client(late).state.outputs.values().cloned().collect();
    assert_eq!(names, ["headless-1"], "its wl_output went away");

    // Stretch, then fit again, without leaving the mirror.
    request(
        &mut f,
        Request::Mirror {
            output: "headless-2".into(),
            source: Some("headless-1".into()),
            scaling: Some(MirrorScaling::Stretch),
        },
    )
    .unwrap();
    let o = outputs(&mut f);
    assert_eq!(
        o["headless-2"].mirror.as_ref().unwrap().scaling,
        MirrorScaling::Stretch
    );

    request(&mut f, mirror("headless-2", None)).unwrap();
    f.double_roundtrip(id);
    assert_eq!(in_layout(&mut f), ["headless-1", "headless-2"]);
    assert!(outputs(&mut f)["headless-2"].mirror.is_none());
    let late = f.add_client();
    f.double_roundtrip(late);
    let mut names: Vec<String> = f.client(late).state.outputs.values().cloned().collect();
    names.sort();
    assert_eq!(names, ["headless-1", "headless-2"], "a wl_output again");
}

#[test]
fn off_wins_over_the_config() {
    let mut f = fixture("[outputs.headless-2]\nmirror = \"headless-1\"");
    f.add_output("headless-1", (400, 300));
    f.add_output("headless-2", (800, 400));
    f.dispatch();
    assert_eq!(in_layout(&mut f), ["headless-1"]);
    request(&mut f, mirror("headless-2", None)).unwrap();
    assert_eq!(in_layout(&mut f), ["headless-1", "headless-2"]);
    // `unset` gives the config back.
    request(
        &mut f,
        Request::Unset(hecate_ipc::Unset::Path("outputs.headless-2.mirror".into())),
    )
    .unwrap();
    assert_eq!(in_layout(&mut f), ["headless-1"]);
}

#[test]
fn bad_mirrors_are_refused() {
    let mut f = fixture("");
    f.add_output("headless-1", (400, 300));
    f.add_output("headless-2", (800, 400));
    f.dispatch();
    let e = request(&mut f, mirror("headless-9", Some("headless-1"))).unwrap_err();
    assert!(e.contains("no output"), "{e}");
    let e = request(&mut f, mirror("headless-2", Some("headless-9"))).unwrap_err();
    assert!(e.contains("no output"), "{e}");
    let e = request(&mut f, mirror("headless-1", Some("headless-1"))).unwrap_err();
    assert!(e.contains("itself"), "{e}");
    request(&mut f, mirror("headless-2", Some("headless-1"))).unwrap();
    let e = request(&mut f, mirror("headless-1", Some("headless-2"))).unwrap_err();
    assert!(e.contains("loop"), "{e}");
    assert_eq!(in_layout(&mut f), ["headless-1"], "nothing changed");

    for (toml, what) in [
        ("[outputs.a]\nmirror = \"a\"", "itself"),
        ("[outputs.a]\nmirror = true", "or false"),
        ("[outputs.a]\nmirror = \"b\"\n[outputs.b]\nmirror = \"a\"", "loop"),
    ] {
        let e = crate::config::load::from_toml_str(toml).unwrap_err().to_string();
        assert!(e.contains(what), "{toml}: {e}");
    }
}

#[test]
fn a_mirror_of_a_mirror_shows_the_first_source() {
    let mut f = fixture(
        "[outputs.headless-2]\nmirror = \"headless-1\"\n[outputs.headless-3]\nmirror = \"headless-2\"",
    );
    f.add_output("headless-1", (400, 300));
    f.add_output("headless-2", (800, 400));
    f.add_output("headless-3", (800, 400));
    f.dispatch();
    assert_eq!(in_layout(&mut f), ["headless-1"]);
    assert_eq!(
        outputs(&mut f)["headless-3"].mirror.as_ref().unwrap().source,
        "headless-1"
    );
}

#[test]
fn a_mirror_whose_source_goes_is_a_desktop_again() {
    let mut f = fixture("[outputs.headless-2]\nmirror = \"headless-1\"");
    f.add_output("headless-2", (800, 400));
    f.dispatch();
    // No source yet: a desktop of its own.
    assert_eq!(in_layout(&mut f), ["headless-2"]);
    f.add_output("headless-1", (400, 300));
    f.dispatch();
    assert_eq!(in_layout(&mut f), ["headless-1"], "the source came: a mirror now");
    let crate::state::State { backend, hecate } = f.hecate();
    backend.headless().unplug(hecate, "headless-1");
    f.dispatch();
    assert_eq!(in_layout(&mut f), ["headless-2"]);
    assert!(outputs(&mut f)["headless-2"].mirror.is_none());
}

#[test]
fn power_and_gamma_follow_the_source() {
    let mut f = fixture("[outputs.headless-2]\nmirror = \"headless-1\"");
    let source = f.add_output("headless-1", (400, 300));
    let mirror = f.add_output("headless-2", (800, 400));
    f.dispatch();

    let crate::state::State { backend, hecate } = f.hecate();
    backend.set_output_powered(hecate, &source, false);
    assert!(hecate.output_state[&mirror].powered_off, "off with its source");
    backend.set_outputs_powered(hecate, true);
    assert!(!hecate.output_state[&mirror].powered_off, "and on again");

    let warm: Vec<u16> = (0..3)
        .flat_map(|_| (0..256u32).map(|i| (i * 200) as u16))
        .collect();
    f.hecate().set_output_gamma(&source, Some(warm.clone())).unwrap();
    let gamma = &f.hecate().backend.headless().gamma;
    assert_eq!(
        gamma.get("headless-2"),
        Some(&warm),
        "night light on the mirror too"
    );
    f.hecate().set_output_gamma(&source, None).unwrap();
    assert!(!f.hecate().backend.headless().gamma.contains_key("headless-2"));
}

#[test]
fn a_saved_profile_names_the_source_by_monitor() {
    let dir = std::env::temp_dir().join(format!("hecate-mirror-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("outputs.toml");
    let mut f = fixture(&format!("[output_state]\npath = \"{}\"", path.display()));
    f.add_output("headless-1", (400, 300));
    f.add_output("headless-2", (800, 400));
    f.dispatch();
    request(&mut f, mirror("headless-2", Some("headless-1"))).unwrap();
    request(&mut f, Request::OutputProfiles(OutputProfiles::Save)).unwrap();
    assert!(
        f.hecate().hecate.overrides.is_empty(),
        "the profile holds the mirror"
    );
    assert_eq!(in_layout(&mut f), ["headless-1"], "still mirroring");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("mirror = \"hecate headless headless-1\""), "{text}");

    // Off, saved: `false` in the profile.
    request(&mut f, mirror("headless-2", None)).unwrap();
    request(&mut f, Request::OutputProfiles(OutputProfiles::Save)).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("mirror = false"), "{text}");
    assert_eq!(in_layout(&mut f), ["headless-1", "headless-2"]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn what_changes_on_the_source_changes_on_the_mirror() {
    let mirror = "[outputs.headless-2]\nmirror = \"headless-1\"";
    let mut f = fixture(mirror);
    if !f.enable_rendering() {
        return;
    }
    f.add_output("headless-1", (400, 300));
    f.add_output("headless-2", (800, 400));
    f.dispatch();
    let id = f.add_client();
    let surface = f.map_shm_window(id, (100, 100), RED);
    f.render("headless-2")
        .assert_rgb(400, 200, [255, 0, 0], "red first");
    // Only the window is damaged: the mirror's copy is drawn again there alone.
    let window = f.client(id).window(&surface);
    window.attach_shm(100, 100, [0, 255, 0, 255]);
    window.commit();
    f.double_roundtrip(id);
    let frame = f.render("headless-2");
    frame.assert_rgb(400, 200, [0, 255, 0], "green now");
    frame.assert_rgb(340, 140, [0, 255, 0], "to the window's edges");
    frame.assert_rgb(140, 10, BG, "the rest as it was");
}

#[test]
fn nothing_behind_the_lock_shows_on_a_mirror() {
    let mirror = "[outputs.headless-2]\nmirror = \"headless-1\"";
    let Some((mut f, frame)) = rendered(mirror, (800, 400)) else {
        return;
    };
    frame.assert_rgb(400, 200, [255, 0, 0], "the window, before the lock");
    let locker = f.add_client();
    f.double_roundtrip(locker);
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    f.double_roundtrip(locker);
    assert!(f.client(locker).state.session_locked);
    let source = f.render("headless-1");
    let frame = f.render("headless-2");
    assert_ne!(&frame.pixel(400, 200)[..3], &[255, 0, 0], "the window is gone");
    // The mirror shows what the source shows: its lock.
    let (s, m) = (source.pixel(200, 150), frame.pixel(400, 200));
    assert!(
        s.iter()
            .zip(m.iter())
            .take(3)
            .all(|(a, b)| (*a as i32 - *b as i32).abs() <= 3),
        "source {s:?}, mirror {m:?}"
    );
}
