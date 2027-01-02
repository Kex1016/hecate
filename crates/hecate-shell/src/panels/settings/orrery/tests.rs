//! Orrery's tests: the layout rules, the plan an apply sends, and the page's draft edits.

use std::collections::BTreeMap;

use serde_json::json;

use super::layout::{self, Picture, Rect, Screen, Transform, Vrr};
use super::*;

fn two() -> Vec<Screen> {
    vec![
        test_screen("DP-1", 2560, 1440, 0, 0),
        test_screen("HDMI-A-1", 1920, 1080, 2560, 0),
    ]
}

fn orrery(screens: Vec<Screen>) -> Orrery {
    Orrery {
        draft: screens.clone(),
        screens,
        loaded: true,
        ..Orrery::default()
    }
}

#[test]
fn logical_size_follows_scale_and_rotation() {
    let mut s = test_screen("DP-1", 2560, 1440, 0, 0);
    assert_eq!(s.logical_size(), (2560.0, 1440.0));
    s.scale = 2.0;
    assert_eq!(s.logical_size(), (1280.0, 720.0));
    s.transform = Transform(1);
    assert_eq!(s.logical_size(), (720.0, 1280.0));
    s.transform = Transform(5); // flipped-90 is sideways too
    assert_eq!(s.logical_size(), (720.0, 1280.0));
    assert_eq!(Transform(5).with_degrees(180), Transform(6));
    assert_eq!(
        Transform::from_config_name("flipped-270").config_name(),
        "flipped-270"
    );
}

#[test]
fn off_and_mirrored_screens_stand_on_the_shelf() {
    let mut v = two();
    v.push(test_screen("DP-2", 1920, 1080, 0, 0));
    v[2].enabled = false;
    let r = layout::arrange(&v);
    assert_eq!(r[0], Rect::new(0.0, 0.0, 2560.0, 1440.0));
    assert!(r[2].x >= 2560.0 + 1920.0 + 200.0, "{:?}", r[2]);
    v[2].enabled = true;
    v[2].mirror = Some("DP-1".into());
    assert!(layout::arrange(&v)[2].x > 4480.0);
}

#[test]
fn hjkl_picks_the_screen_that_way() {
    let mut v = two();
    v.push(test_screen("DP-2", 1920, 1080, 0, 1440));
    let r = layout::arrange(&v);
    assert_eq!(layout::neighbour(&r, 0, (1, 0)), Some(1));
    assert_eq!(layout::neighbour(&r, 0, (0, 1)), Some(2));
    assert_eq!(layout::neighbour(&r, 1, (-1, 0)), Some(0));
    assert_eq!(layout::neighbour(&r, 0, (-1, 0)), None);
}

#[test]
fn shift_hjkl_hops_to_the_next_edge() {
    let v = two();
    // HDMI-A-1 right of DP-1: left goes to DP-1's left side, aligned at the top
    assert_eq!(layout::hop(&v, 1, (-1, 0)), Some((-1920, 0)));
    // up: above DP-1, the nearest lined-up place
    let up = layout::hop(&v, 1, (0, -1)).unwrap();
    assert_eq!(up.1, -1080);
    // down from the top right: along DP-1's right side, bottom edges lined up
    assert_eq!(layout::hop(&v, 1, (0, 1)), Some((2560, 360)));
    // a lone screen has nowhere to go
    assert_eq!(layout::hop(&v[..1], 0, (1, 0)), None);
}

#[test]
fn the_page_keeps_the_layout_at_the_origin() {
    let mut o = orrery(two());
    o.selected = 1;
    o.hop((-1, 0));
    assert_eq!((o.draft[1].x, o.draft[1].y), (0, 0));
    assert_eq!((o.draft[0].x, o.draft[0].y), (1920, 0));
}

#[test]
fn a_drag_near_an_edge_snaps_to_it() {
    let others = [Rect::new(0.0, 0.0, 2560.0, 1440.0)];
    let s = layout::snap(Rect::new(2590.0, 20.0, 1920.0, 1080.0), &others, 40.0);
    assert_eq!((s.x, s.y), (2560.0, 0.0));
    assert!(matches!(s.line, Some(layout::SnapLine::Vertical { x, .. }) if x == 2560.0));
    // far away: where it was, no line
    let s = layout::snap(Rect::new(4000.0, 900.0, 1920.0, 1080.0), &others, 40.0);
    assert_eq!((s.x, s.y, s.line), (4000.0, 900.0, None));
}

#[test]
fn a_drop_that_overlaps_or_floats_settles_on_an_edge() {
    let mut v = two();
    v[1].x = 2000; // overlapping DP-1
    v[1].y = 100;
    layout::settle(&mut v, 1);
    assert_eq!((v[1].x, v[1].y), (2560, 100));
    let mut v = two();
    v[1].x = 3000; // a gap
    layout::settle(&mut v, 1);
    assert_eq!(v[1].x, 2560);
    assert!(layout::problem(&v).is_none());
}

#[test]
fn a_bigger_screen_pushes_its_neighbour_out() {
    let mut o = orrery(two());
    // DP-1 at 1280x720 then back to 2560x1440: HDMI-A-1 stays beside it
    o.selected = 0;
    o.step(Field::Mode, 1);
    assert_eq!(o.draft[0].current_mode().map(|m| (m.w, m.h)), Some((1280, 720)));
    let mut d = o.draft.clone();
    d[0].mode = Some(0);
    layout::make_room(&mut d, 0);
    assert_eq!(d[1].x, 2560);
    assert!(layout::problem(&d).is_none());
}

#[test]
fn problems_are_named_before_anything_is_sent() {
    let mut v = two();
    v[1].x = 100;
    assert_eq!(layout::problem(&v).as_deref(), Some("DP-1 and HDMI-A-1 overlap"));
    let mut v = two();
    v[0].enabled = false;
    v[1].enabled = false;
    assert!(layout::problem(&v).unwrap().contains("at least one"));
    let mut v = two();
    v[1].mirror = Some("DP-9".into());
    assert!(layout::problem(&v).unwrap().contains("isn't plugged in"));
}

#[test]
fn the_plan_moves_only_what_changed() {
    let now = two();
    let mut want = now.clone();
    want[1].y = 200;
    let p = plan(&now, &want);
    assert_eq!(p.wlr.len(), 1);
    let c = &p.wlr[0];
    assert_eq!(
        (c.name.as_str(), c.enabled, c.position),
        ("HDMI-A-1", true, Some((2560, 200)))
    );
    assert_eq!((c.mode, c.scale, c.transform), (None, None, None));
    assert_eq!(p.paths, ["outputs.HDMI-A-1.enable", "outputs.HDMI-A-1.position"]);
    assert!(p.sets.is_empty() && p.mirror.is_empty() && p.unmirror.is_empty());
    assert!(plan(&now, &now).is_empty());
}

#[test]
fn the_plan_sets_what_wlr_output_management_cant_say() {
    let now = two();
    let mut want = now.clone();
    want[0].vrr = Vrr::Fullscreen;
    want[0].focus_at_startup = true;
    let p = plan(&now, &want);
    assert!(p.wlr.is_empty());
    assert_eq!(
        p.sets,
        [
            ("outputs.DP-1.adaptive_sync".to_owned(), json!("fullscreen")),
            ("outputs.DP-1.focus_at_startup".to_owned(), json!(true)),
        ]
    );
}

#[test]
fn the_plan_mirrors_and_unmirrors_through_ipc() {
    let now = two();
    let mut want = now.clone();
    want[1].mirror = Some("DP-1".into());
    want[1].picture = Picture::Stretch;
    want[1].x = 0; // a mirror's place doesn't matter
    let p = plan(&now, &want);
    assert!(p.wlr.is_empty(), "{:?}", p.wlr);
    assert_eq!(
        p.mirror,
        [("HDMI-A-1".to_owned(), "DP-1".to_owned(), Picture::Stretch)]
    );
    assert!(p.paths.contains(&"outputs.HDMI-A-1.mirror_scaling".to_owned()));
    // and back: unmirror first, then its place
    let back = plan(&want, &now);
    assert_eq!(back.unmirror, ["HDMI-A-1"]);
    assert_eq!(back.wlr[0].position, Some((2560, 0)));
}

#[test]
fn turning_a_screen_on_sends_all_of_it() {
    let mut now = two();
    now[1].enabled = false;
    now[1].mode = None;
    let mut o = orrery(now.clone());
    o.selected = 1;
    o.toggle(Field::Enabled);
    let s = &o.draft[1];
    assert!(s.enabled);
    assert_eq!(s.mode, Some(0));
    assert_eq!((s.x, s.y), (2560, 0));
    let p = plan(&now, &o.draft);
    let c = &p.wlr[0];
    assert!(c.mode.is_some() && c.position.is_some() && c.scale.is_some() && c.transform.is_some());
}

#[test]
fn turning_a_source_off_frees_its_mirrors() {
    let mut v = two();
    v.push(test_screen("DP-2", 1920, 1080, 0, 0));
    v[2].mirror = Some("DP-1".into());
    let mut o = orrery(v);
    o.selected = 0;
    o.toggle(Field::Enabled);
    assert!(!o.draft[0].enabled);
    assert_eq!(o.draft[2].mirror, None);
    assert!(
        layout::problem(&o.draft).is_none(),
        "{:?}",
        layout::problem(&o.draft)
    );
}

#[test]
fn m_cycles_the_mirror_round_to_none() {
    let mut v = two();
    v.push(test_screen("DP-2", 1920, 1080, 4480, 0));
    let mut o = orrery(v);
    o.selected = 2;
    o.cycle_mirror();
    assert_eq!(o.draft[2].mirror.as_deref(), Some("DP-1"));
    o.cycle_mirror();
    assert_eq!(o.draft[2].mirror.as_deref(), Some("HDMI-A-1"));
    o.cycle_mirror();
    assert_eq!(o.draft[2].mirror, None);
    assert!(o.draft[2].in_layout());
    assert!(layout::problem(&o.draft).is_none());
}

#[test]
fn only_one_screen_has_focus_at_startup() {
    let mut v = two();
    v[1].focus_at_startup = true;
    let mut o = orrery(v);
    o.selected = 0;
    o.toggle(Field::Focus);
    assert!(o.draft[0].focus_at_startup);
    assert!(!o.draft[1].focus_at_startup);
}

#[test]
fn refresh_and_scale_step_through_what_is_offered() {
    let mut o = orrery(two());
    o.selected = 0;
    o.step(Field::Refresh, -1); // 60 -> 144 (fastest first)
    assert_eq!(o.draft[0].current_mode().map(|m| m.hz()), Some(144));
    o.step(Field::Scale, 1);
    assert_eq!(o.draft[0].scale, 1.25);
    o.draft[0].scale = 1.1; // something the config said
    o.step(Field::Scale, 1);
    assert_eq!(o.draft[0].scale, 1.25);
}

/// Drags in logical coordinates through a 1:10 canvas.
fn drag(o: &mut Orrery, from: (f64, f64), to: (f64, f64)) {
    let fit = Fit {
        scale: 0.1,
        ox: 0.0,
        oy: 0.0,
    };
    o.pointer_moved(from.0, from.1, fit);
    o.pressed();
    o.pointer_moved(to.0, to.1, fit);
    o.released();
}

#[test]
fn a_screen_dropped_on_another_mirrors_it() {
    let mut o = orrery(two());
    drag(&mut o, (3000.0, 500.0), (1000.0, 500.0));
    assert_eq!(o.draft[1].mirror.as_deref(), Some("DP-1"));
    assert_eq!(o.selected, 1);
    // dragged back off the shelf onto empty space: its own screen, against DP-1
    let shelf = layout::arrange(&o.draft)[1];
    drag(&mut o, (shelf.x + 10.0, shelf.y + 10.0), (2600.0, 1500.0));
    assert_eq!(o.draft[1].mirror, None);
    assert!(o.draft[1].rect().touches(&o.draft[0].rect()));
    assert!(layout::problem(&o.draft).is_none());
}

#[test]
fn a_drag_snaps_and_moves_the_screen() {
    let mut o = orrery(two());
    // grab HDMI-A-1 and drop it a little under DP-1
    drag(&mut o, (3000.0, 100.0), (440.0, 1540.0));
    assert_eq!(o.draft[1].mirror, None);
    let (x, y) = (o.draft[1].x, o.draft[1].y);
    let dp1 = o.draft[0].rect();
    assert_eq!(f64::from(y), dp1.bottom(), "({x}, {y})");
    assert!(layout::problem(&o.draft).is_none());
}

#[test]
fn nothing_is_edited_while_keep_is_asked() {
    let mut o = orrery(two());
    o.pending = Some(Pending {
        before: o.screens.clone(),
        paths: vec![],
        started: Instant::now(),
        deadline: Instant::now() + KEEP_FOR,
        generation: 1,
        answered: false,
    });
    o.selected = 1;
    o.hop((-1, 0));
    o.toggle(Field::Enabled);
    drag(&mut o, (3000.0, 500.0), (1000.0, 500.0));
    assert!(!o.edited());
    assert!(rows(&o).iter().all(|e| match e {
        super::super::items::Entry::Setting(s) => !s.enabled,
        _ => true,
    }));
}

#[test]
fn the_pending_file_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pending.json");
    // SAFETY: tests that read this variable run in this test only
    unsafe { std::env::set_var("HECATE_SHELL_ORRERY_PENDING", &path) };
    let before = two();
    write_pending(&before, &["outputs.DP-1.mode".into()]).unwrap();
    let file: PendingFile = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(file.before, before);
    assert_eq!(file.paths, ["outputs.DP-1.mode"]);
    clear_pending();
    assert!(!path.exists());
    unsafe { std::env::remove_var("HECATE_SHELL_ORRERY_PENDING") };
}

#[test]
fn heads_and_hecates_outputs_make_screens() {
    let heads = vec![
        wlr::Head {
            name: "DP-10".into(),
            description: String::new(),
            make: "LG".into(),
            model: "27GP850".into(),
            serial: "104NT".into(),
            physical: (597, 336),
            modes: test_screen("x", 2560, 1440, 0, 0).modes,
            enabled: true,
            current: Some(1),
            x: 0,
            y: 0,
            transform: Transform(1),
            scale: 1.0,
            vrr: Some(true),
        },
        wlr::Head {
            name: "DP-2".into(),
            description: String::new(),
            make: "LG".into(),
            model: "OLED55".into(),
            serial: String::new(),
            physical: (0, 0),
            modes: test_screen("x", 3840, 2160, 0, 0).modes,
            enabled: true,
            current: Some(0),
            x: 0,
            y: 0,
            transform: Transform::NORMAL,
            scale: 1.0,
            vrr: None,
        },
    ];
    let mut outputs = BTreeMap::new();
    let out: hecate_ipc::Output = serde_json::from_value(json!({
        "name": "DP-2", "make": "LG", "model": "OLED55", "serial": null, "physical_size": null,
        "modes": [], "current_mode": null, "vrr_supported": false, "vrr_enabled": false,
        "logical": null, "is_focused": false, "usable_area": null,
        "mirror": { "source": "DP-10", "scaling": "stretch" }
    }))
    .unwrap();
    outputs.insert("DP-2".to_owned(), out);
    let config = json!({ "DP-10": { "adaptive_sync": "fullscreen", "focus_at_startup": true } });
    let v = screens_from(&heads, &outputs, &config);
    assert_eq!(v[0].name, "DP-2", "natural order: DP-2 before DP-10");
    assert_eq!(v[0].mirror.as_deref(), Some("DP-10"));
    assert_eq!(v[0].picture, Picture::Stretch);
    assert!(!v[0].vrr_supported);
    assert_eq!(v[1].vrr, Vrr::Fullscreen);
    assert!(v[1].focus_at_startup);
    assert_eq!(v[1].logical_size(), (1440.0, 2560.0));
    assert_eq!(v[1].ppi(), Some(109));
    let (title, rest) = header(&v[1]);
    assert_eq!(title, "DP-10 · LG 27GP850");
    assert!(rest.contains("597×336 mm") && rest.contains("109 ppi"), "{rest}");
}

#[test]
fn rows_follow_what_the_screen_is() {
    let mut v = two();
    v[1].mirror = Some("DP-1".into());
    let mut o = orrery(v);
    o.selected = 1;
    let names: Vec<String> = rows(&o)
        .into_iter()
        .filter_map(|e| match e {
            super::super::items::Entry::Setting(s) => Some(s.name),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["mirrors", "picture", "mode", "refresh", "enabled"]);
    o.selected = 0;
    let names: Vec<String> = rows(&o)
        .into_iter()
        .filter_map(|e| match e {
            super::super::items::Entry::Setting(s) => Some(s.name),
            _ => None,
        })
        .collect();
    assert_eq!(
        names,
        [
            "mode",
            "refresh",
            "scale",
            "rotation",
            "variable refresh",
            "hdr",
            "enabled",
            "focus at startup"
        ]
    );
    assert_eq!(tile_foot(&o.draft[0]), "2560×1440 @ 60 · 1×");
    assert_eq!(tile_foot(&o.draft[1]), "mirror · fit, with bars");
}

#[test]
fn the_canvas_fit_round_trips() {
    let f = Fit::new(Rect::new(0.0, 0.0, 4480.0, 1440.0), 1000.0, 250.0, 20.0);
    let (x, y) = f.to_canvas(2560.0, 720.0);
    let (lx, ly) = f.to_logical(x, y);
    assert!((lx - 2560.0).abs() < 1e-6 && (ly - 720.0).abs() < 1e-6);
    assert!(f.scale <= 0.25);
}

/// The drag knows its screen by number, and the numbers are others once a screen has gone.
#[test]
fn a_drag_ends_when_the_screens_change() {
    let mut o = orrery(two());
    let fit = Fit {
        scale: 0.1,
        ox: 0.0,
        oy: 0.0,
    };
    o.pointer_moved(3000.0, 500.0, fit);
    o.pressed();
    o.pointer_moved(3100.0, 500.0, fit);
    assert!(o.drag.is_some());
    o.loaded(Ok(Snapshot {
        screens: two()[..1].to_vec(),
        ..Snapshot::default()
    }));
    assert!(o.drag.is_none());
    o.pointer_moved(3200.0, 500.0, fit);
    o.released();
    assert_eq!(o.draft.len(), 1);
}

#[test]
fn a_screen_without_modes_has_none_to_step_to() {
    let mut screens = two();
    screens[0].modes.clear();
    screens[0].mode = None;
    let mut o = orrery(screens);
    o.step(Field::Mode, 1);
    o.step(Field::Refresh, 1);
    assert_eq!(o.draft[0].mode, None);
}
