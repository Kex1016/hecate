use super::*;

fn node(name: &str, volume: f64, mute: bool) -> audio::Node {
    audio::Node {
        name: name.into(),
        volume,
        mute,
        ..Default::default()
    }
}

fn state(sink: (f64, bool), source: (f64, bool)) -> audio::State {
    audio::State {
        sinks: vec![node("out", sink.0, sink.1)],
        sources: vec![node("in", source.0, source.1)],
        default_sink: "out".into(),
        default_source: "in".into(),
        ..Default::default()
    }
}

#[test]
fn what_changed() {
    let a = state((0.5, false), (0.3, false));
    assert_eq!(audio_change(&a, &a.clone()), None);
    assert_eq!(
        audio_change(&a, &state((0.52, false), (0.3, false))),
        Some(Indicator::Volume)
    );
    assert_eq!(
        audio_change(&a, &state((0.5, true), (0.3, false))),
        Some(Indicator::Volume)
    );
    assert_eq!(
        audio_change(&a, &state((0.5, false), (0.3, true))),
        Some(Indicator::Mic)
    );
    // another default device is not a level change
    let mut other = state((0.9, false), (0.3, false));
    other.sinks[0].name = "hdmi".into();
    other.default_sink = "hdmi".into();
    assert_eq!(audio_change(&a, &other), None);
    let mut protected = a.clone();
    protected.protection = Some((1, "too loud".into()));
    assert_eq!(
        audio_change(&a, &protected),
        Some(Indicator::Protection("too loud".into()))
    );
}

#[test]
fn brightness_of_the_focused_output() {
    let mon = |o: &str, b: f64| brightness::Monitor {
        output: o.into(),
        kind: brightness::Kind::Backlight { device: "x".into() },
        brightness: b,
        max_raw: 100,
    };
    let old = brightness::State {
        monitors: vec![mon("eDP-1", 0.5), mon("DP-2", 0.7)],
        ..Default::default()
    };
    let mut new = old.clone();
    new.monitors[1].brightness = 0.75;
    assert!(brightness_changed(&old, &new, Some("DP-2")));
    assert!(!brightness_changed(&old, &new, Some("eDP-1")));
    assert!(brightness_changed(&old, &new, None));
    // first scan: monitors appear
    assert!(!brightness_changed(&brightness::State::default(), &old, None));
}

#[test]
fn shows_times_out_and_unmaps_after_the_close_frames() {
    let ctx = Ctx::new(Default::default());
    let mut osd = OsdPanel::default();
    assert!(osd.surfaces(&ctx).is_empty());
    let call = crate::ipc::Call::new("osdVolume", "trigger", &[])
        .check()
        .unwrap();
    assert!(matches!(osd.ipc(&call, &ctx), Answer::Done(Ok(None), _)));
    assert_eq!(osd.surfaces(&ctx).len(), 1);
    // a stale timer from an earlier trigger keeps it up
    let _ = osd.update(Message::Timeout(osd.serial - 1), &ctx);
    assert!(osd.shown);
    let _ = osd.update(Message::Timeout(osd.serial), &ctx);
    assert!(!osd.shown);
    assert_eq!(
        osd.surfaces(&ctx).len(),
        1,
        "mapped until the close frames played"
    );
    let _ = osd.update(Message::Closed, &ctx);
    assert!(osd.surfaces(&ctx).is_empty());
}

#[test]
fn muted_reads_muted() {
    let ctx = Ctx::new(Default::default());
    let mut osd = OsdPanel::default();
    let _ = osd.update(Message::Audio(Arc::new(state((0.5, false), (0.3, false)))), &ctx);
    assert_eq!(osd.content(&ctx), Osd::Level("vol".into(), 50.));
    osd.audio = Some(Arc::new(state((0.5, true), (0.3, false))));
    assert_eq!(osd.content(&ctx), Osd::State("vol".into(), "muted".into(), true));
}

#[test]
fn layout_switch_names_both() {
    let ctx = Ctx::new(Default::default());
    let mut osd = OsdPanel::default();
    let layouts = |i| hecate_ipc::KeyboardLayouts {
        names: vec!["English (US)".into(), "Japanese".into()],
        current_idx: i,
    };
    let ev = |i| {
        Event::Compositor(Arc::new(hecate_ipc::Event::KeyboardLayoutsChanged {
            keyboard_layouts: layouts(i),
        }))
    };
    let _ = osd.event(&ev(0), &ctx);
    assert!(!osd.mapped, "the first value is not a change");
    let _ = osd.event(
        &Event::Compositor(Arc::new(hecate_ipc::Event::KeyboardLayoutSwitched { idx: 1 })),
        &ctx,
    );
    assert!(osd.mapped);
    assert_eq!(osd.content(&ctx), Osd::Layout("us".into(), "ja".into()));
}
