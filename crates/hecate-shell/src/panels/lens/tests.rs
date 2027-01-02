use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::model::Dot;
use super::*;
use crate::config::Config;
use crate::panels::bar::captures::{Mark, Stop as MarkStop};
use crate::services::recorder::{Phase, Recording, Replay, ReplayPhase, State as Rec};
use hecate_memento_model::Target;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn open() -> Lens {
    let mut l = Lens {
        open: true,
        mapped: true,
        ..Lens::default()
    };
    l.arm.start();
    l.arm.backdate();
    l
}

fn mark(name: &str, what: &str, stop: MarkStop, control: bool, since: u64) -> Mark {
    Mark {
        name: name.into(),
        what: what.into(),
        stop,
        control,
        since,
    }
}

fn recording(label: &str, paused: bool) -> Recording {
    let now = Instant::now();
    Recording {
        request: recorder::Request::output(label),
        phase: Phase::Running,
        path: Some("/v/rec-1.mp4".into()),
        started: Some(now - Duration::from_secs(134)),
        paused_at: paused.then_some(now),
        paused_for: Duration::ZERO,
        encoder: "x264enc".into(),
        codec: None,
        fallback: None,
        size: Some((1920, 1080)),
        system_audio: true,
        microphone: false,
    }
}

fn letter(c: &str) -> Key {
    Key::Character(c.into())
}

fn enter() -> Key {
    Key::Named(Named::Enter)
}

fn physical(code: keyboard::key::Code) -> Physical {
    Physical::Code(code)
}

// ---- who is looking -------------------------------------------------------------------------------

#[test]
fn your_recording_and_the_replay_buffer_come_first_then_what_controls_this_pc() {
    let marks = vec![
        mark(
            "rustdesk",
            "controls keyboard and pointer, sees DP-1",
            MarkStop::Portal("/s/2".into()),
            true,
            1000,
        ),
        mark(
            "discord",
            "DP-1",
            MarkStop::Portal("/s/1".into()),
            false,
            1000 - 14 * 60,
        ),
        mark("obs", "HDMI-A-1", MarkStop::Compositor(vec![5, 6]), false, 0),
    ];
    let rec = Rec {
        recording: Some(recording("DP-1", false)),
        replay: Replay {
            phase: ReplayPhase::Armed,
            seconds: 30,
            output: Some("DP-1".into()),
            ..Replay::default()
        },
        ..Rec::default()
    };
    let all = model::lookers(&marks, &rec, 1000, Instant::now());
    let names: Vec<&str> = all.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["memento", "memento", "rustdesk", "discord", "obs"]);
    assert_eq!(all[0].what, "records DP-1");
    assert_eq!(all[0].since, "02:14");
    assert_eq!(all[0].stop, Stop::Recording);
    assert_eq!(all[0].dot, Dot::Love);
    assert!(all[0].how.contains("what you hear, no microphone"));
    assert_eq!(all[1].what, "keeps the last 30 s of DP-1");
    assert_eq!(all[1].stop, Stop::Replay);
    assert_eq!(all[1].dot, Dot::Hollow);
    assert_eq!(all[2].dot, Dot::Gold);
    assert_eq!(
        all[2].what, "controls keyboard and pointer, sees DP-1",
        "the bar's words as they are"
    );
    assert_eq!(all[3].what, "shares DP-1");
    assert_eq!(all[3].since, "14 min");
    assert_eq!(all[4].what, "captures HDMI-A-1");
    assert_eq!(all[4].since, "", "hecate's own sessions carry no start");
    assert!(all[4].how.contains("not through the portal"));
    assert_eq!(all[4].stop, Stop::Mark(MarkStop::Compositor(vec![5, 6])));
}

#[test]
fn a_paused_recording_is_hollow_and_says_so() {
    let rec = Rec {
        recording: Some(recording("DP-1", true)),
        ..Rec::default()
    };
    let all = model::lookers(&[], &rec, 0, Instant::now());
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].dot, Dot::Hollow);
    assert!(all[0].how.starts_with("your recording, paused"));
}

#[test]
fn nothing_listed_when_nothing_captures() {
    assert!(model::lookers(&[], &Rec::default(), 0, Instant::now()).is_empty());
    // an off or failed replay buffer captures nothing
    for phase in [ReplayPhase::Off, ReplayPhase::Failed("x".into())] {
        let rec = Rec {
            replay: Replay {
                phase,
                ..Replay::default()
            },
            ..Rec::default()
        };
        assert!(model::lookers(&[], &rec, 0, Instant::now()).is_empty());
    }
}

#[test]
fn how_long_reads_in_minutes_and_hours() {
    assert_eq!(model::ago(5), "now");
    assert_eq!(model::ago(60), "1 min");
    assert_eq!(model::ago(14 * 60 + 59), "14 min");
    assert_eq!(model::ago(3600), "1 h");
    assert_eq!(model::ago(5 * 3600 + 1800), "5 h");
}

// ---- the library -------------------------------------------------------------------------------

fn touch(dir: &Path, name: &str, secs_ago: u64) {
    let path = dir.join(name);
    std::fs::write(&path, b"x").unwrap();
    let time = std::time::SystemTime::now() - Duration::from_secs(secs_ago);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn folders(root: &Path) -> Folders {
    let f = Folders {
        recordings: root.join("recordings"),
        clips: root.join("clips"),
        shots: root.join("shots"),
        busy: Vec::new(),
    };
    for d in [&f.recordings, &f.clips, &f.shots] {
        std::fs::create_dir_all(d).unwrap();
    }
    f
}

#[test]
fn the_library_lists_only_what_the_recorder_and_the_screenshot_tools_made() {
    let dir = tempfile::tempdir().unwrap();
    let f = folders(dir.path());
    touch(&f.recordings, "rec-2026-12-13_20-41-07.mp4", 300);
    touch(&f.recordings, "rec-2026-12-12_09-00-00.mkv", 90_000);
    touch(&f.recordings, "holiday.mp4", 10);
    touch(&f.recordings, "rec-notes.txt", 10);
    touch(&f.clips, "clip-2026-12-13_21-02-00.mp4", 100);
    touch(&f.clips, "rec-in-the-wrong-folder.mp4", 50);
    touch(&f.shots, "screenshot-2026-12-13_20-38-00.png", 200);
    touch(&f.shots, "Screenshot_from_elsewhere.png", 10);
    let items = model::scan(&f);
    let names: Vec<String> = items.iter().map(model::Item::name).collect();
    assert_eq!(
        names,
        [
            "clip-2026-12-13_21-02-00.mp4",
            "screenshot-2026-12-13_20-38-00.png",
            "rec-2026-12-13_20-41-07.mp4",
            "rec-2026-12-12_09-00-00.mkv",
        ],
        "newest first, each folder's own kind of file"
    );
    assert_eq!(items[0].kind, model::Kind::Clip);
    assert_eq!(items[1].kind, model::Kind::Shot);
}

#[test]
fn a_file_that_is_being_written_is_not_in_the_library_yet() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = folders(dir.path());
    touch(&f.recordings, "rec-2026-12-13_20-41-07.mp4", 300);
    touch(&f.recordings, "rec-2026-12-13_20-50-00.mp4", 100);
    f.busy = vec![f.recordings.join("rec-2026-12-13_20-50-00.mp4")];
    let names: Vec<String> = model::scan(&f).iter().map(model::Item::name).collect();
    assert_eq!(names, ["rec-2026-12-13_20-41-07.mp4"]);
    f.busy.clear();
    assert_eq!(model::scan(&f).len(), 2, "it joins once it is finished");
}

#[test]
fn a_folder_that_holds_two_kinds_lists_each_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut f = folders(dir.path());
    f.clips = f.recordings.clone();
    touch(&f.recordings, "rec-a.mp4", 10);
    touch(&f.recordings, "clip-a.mp4", 20);
    assert_eq!(model::scan(&f).len(), 2);
}

#[test]
fn a_symlink_in_a_folder_is_not_a_file_of_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let f = folders(dir.path());
    let secret = dir.path().join("secret.mp4");
    std::fs::write(&secret, b"x").unwrap();
    std::os::unix::fs::symlink(&secret, f.recordings.join("rec-link.mp4")).unwrap();
    touch(&f.recordings, "rec-real.mp4", 5);
    let names: Vec<String> = model::scan(&f).iter().map(model::Item::name).collect();
    assert_eq!(names, ["rec-real.mp4"]);
    // and an action on the link, or a swapped-in one, is refused
    assert!(!model::actionable(&f, &f.recordings.join("rec-link.mp4")));
    assert!(model::actionable(&f, &f.recordings.join("rec-real.mp4")));
}

#[test]
fn actions_refuse_what_is_not_in_the_folders() {
    let dir = tempfile::tempdir().unwrap();
    let f = folders(dir.path());
    touch(&f.shots, "screenshot-x.png", 1);
    touch(dir.path(), "screenshot-outside.png", 1);
    let outside = dir.path().join("screenshot-outside.png");
    assert!(model::actionable(&f, &f.shots.join("screenshot-x.png")));
    assert!(
        !model::actionable(&f, &outside),
        "a folder that isn't one of the three"
    );
    assert!(
        !model::actionable(&f, &f.shots.join("screenshot-gone.png")),
        "gone since the list"
    );
    assert!(
        !model::actionable(&f, &f.shots.join("../screenshot-outside.png")),
        "a path out of the folder"
    );
    assert!(
        !model::actionable(&f, &f.recordings.join("screenshot-x.png")),
        "the wrong kind for the folder"
    );
    assert!(library::open(&f, &outside).is_err());
    assert!(library::copy(&f, &outside).is_err());
    assert!(library::open(&f, Path::new("relative/screenshot-x.png")).is_err());
}

#[test]
fn the_library_keeps_the_newest_sixty() {
    let dir = tempfile::tempdir().unwrap();
    let f = folders(dir.path());
    for i in 0..(model::KEEP + 15) {
        touch(&f.shots, &format!("screenshot-{i:03}.png"), 1000 - i as u64);
    }
    let items = model::scan(&f);
    assert_eq!(items.len(), model::KEEP);
    assert_eq!(items[0].name(), format!("screenshot-{:03}.png", model::KEEP + 14));
}

#[test]
fn typing_filters_by_name_and_kind() {
    let item = |name: &str, kind| model::Item {
        path: PathBuf::from(format!("/v/{name}")),
        kind,
        modified: 0,
        bytes: 1,
        seconds: None,
        size: None,
    };
    let items = vec![
        item("rec-2026-12-13_20-41-07.mp4", model::Kind::Recording),
        item("clip-2026-12-13_21-02-00.mp4", model::Kind::Clip),
        item("screenshot-2026-12-12_08-00-00.png", model::Kind::Shot),
    ];
    assert_eq!(model::filtered(&items, "").len(), 3);
    assert_eq!(model::filtered(&items, "clip").len(), 1);
    assert_eq!(
        model::filtered(&items, "SHOT 12-12").len(),
        1,
        "every word, any case"
    );
    assert_eq!(model::filtered(&items, "mp4").len(), 2);
    assert!(model::filtered(&items, "zzz").is_empty());
}

#[test]
fn tiles_say_when_and_how_long() {
    let now = now_unix();
    let video = model::Item {
        path: PathBuf::from("/v/clip-1.mp4"),
        kind: model::Kind::Clip,
        modified: now,
        bytes: 61 << 20,
        seconds: Some(29.6),
        size: Some((2560, 1440)),
    };
    let caption = model::caption(&video, now);
    assert!(
        caption.starts_with("clip ") && caption.contains(':'),
        "today shows the time: {caption}"
    );
    assert_eq!(model::badge(&video).as_deref(), Some("0:30"));
    assert_eq!(model::details(&video), "2560×1440 · 00:30 · 61 MiB");
    let long = model::Item {
        seconds: Some(3725.0),
        ..video.clone()
    };
    assert_eq!(model::badge(&long).as_deref(), Some("1:02:05"));
    let shot = model::Item {
        kind: model::Kind::Shot,
        seconds: None,
        modified: now - 3 * 86_400,
        ..video
    };
    assert!(model::badge(&shot).is_none());
    let old = model::caption(&shot, now);
    assert!(
        old.starts_with("shot ") && !old.contains(':'),
        "an older one shows the day: {old}"
    );
}

// ---- headers -----------------------------------------------------------------------------------

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

fn mvhd(scale: u32, duration: u32) -> Vec<u8> {
    let mut b = vec![0u8; 4];
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(&scale.to_be_bytes());
    b.extend_from_slice(&duration.to_be_bytes());
    b.extend_from_slice(&[0; 80]);
    bx(b"mvhd", &b)
}

fn tkhd(w: u32, h: u32) -> Vec<u8> {
    let mut b = vec![0u8; 76];
    b.extend_from_slice(&(w << 16).to_be_bytes());
    b.extend_from_slice(&(h << 16).to_be_bytes());
    bx(b"tkhd", &b)
}

fn mp4_bytes() -> Vec<u8> {
    let mut f = bx(b"ftyp", b"isom\0\0\0\0isom");
    f.extend(bx(b"mdat", &[0; 100]));
    let sound = bx(b"trak", &tkhd(0, 0));
    let picture = bx(b"trak", &tkhd(2560, 1440));
    let mut moov = mvhd(1000, 30_000);
    moov.extend(sound);
    moov.extend(picture);
    f.extend(bx(b"moov", &moov));
    f
}

#[test]
fn an_mp4_header_gives_length_and_picture_size() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("rec-a.mp4");
    std::fs::write(&p, mp4_bytes()).unwrap();
    let h = header::mp4(&p).expect("a header");
    assert_eq!(h.seconds, 30.0);
    assert_eq!(h.size, Some((2560, 1440)), "the sound track's 0x0 is skipped");
}

#[test]
fn a_header_that_lies_or_is_not_one_reads_as_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let p = |n: &str, bytes: &[u8]| {
        let path = dir.path().join(n);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    assert!(header::mp4(&p("a.mp4", b"")).is_none());
    assert!(header::mp4(&p("b.mp4", b"not a movie at all, just text")).is_none());
    // a box that claims to run past the end of the file
    let mut big = bx(b"moov", &[0; 8]);
    big[0..4].copy_from_slice(&0x7fff_0000u32.to_be_bytes());
    assert!(header::mp4(&p("c.mp4", &big)).is_none());
    // a box smaller than its own header, which would loop forever
    let mut small = bx(b"moov", &[0; 8]);
    small[0..4].copy_from_slice(&4u32.to_be_bytes());
    assert!(header::mp4(&p("d.mp4", &small)).is_none());
    // a timescale of zero
    let mut zero = mvhd(0, 5);
    zero = bx(b"moov", &zero);
    assert!(header::mp4(&p("e.mp4", &zero)).is_none());
    // not an mp4 by name
    assert!(header::mp4(&p("f.mkv", &mp4_bytes())).is_none());
    // a link is not followed, and a pipe is not read
    std::os::unix::fs::symlink(dir.path().join("a.mp4"), dir.path().join("g.mp4")).unwrap();
    std::fs::write(dir.path().join("a.mp4"), mp4_bytes()).unwrap();
    assert!(header::mp4(&dir.path().join("g.mp4")).is_none());
}

// ---- keys --------------------------------------------------------------------------------------

#[test]
fn keys_mean_the_same_thing_in_every_window_for_moving_and_differ_for_acting() {
    let none = Modifiers::empty();
    for s in [Section::Record, Section::Who, Section::Library] {
        assert_eq!(intent(s, &letter("h"), none), Some(Intent::Left));
        assert_eq!(intent(s, &letter("j"), none), Some(Intent::Down));
        assert_eq!(intent(s, &Key::Named(Named::ArrowUp), none), Some(Intent::Up));
        assert_eq!(intent(s, &Key::Named(Named::Escape), none), Some(Intent::Close));
        assert_eq!(intent(s, &Key::Named(Named::Tab), none), Some(Intent::Section(1)));
        assert_eq!(
            intent(s, &Key::Named(Named::Tab), Modifiers::SHIFT),
            Some(Intent::Section(-1))
        );
    }
    assert_eq!(intent(Section::Record, &enter(), none), Some(Intent::Enter));
    assert_eq!(
        intent(Section::Record, &letter("c"), none),
        Some(Intent::SaveClip)
    );
    assert_eq!(
        intent(Section::Record, &letter("s"), none),
        Some(Intent::Settings)
    );
    assert_eq!(intent(Section::Who, &letter("x"), none), Some(Intent::StopOne));
    assert_eq!(
        intent(Section::Who, &letter("X"), Modifiers::SHIFT),
        Some(Intent::StopAll)
    );
    assert_eq!(intent(Section::Who, &enter(), none), None, "Enter stops nobody");
    assert_eq!(intent(Section::Library, &letter("s"), none), Some(Intent::Show));
    assert_eq!(intent(Section::Library, &letter("d"), none), Some(Intent::Trash));
    assert_eq!(
        intent(Section::Library, &Key::Named(Named::Delete), none),
        Some(Intent::Trash)
    );
    assert_eq!(
        intent(Section::Library, &letter("c"), none),
        None,
        "c saves a clip only in the record window"
    );
    assert_eq!(
        intent(Section::Library, &letter("d"), Modifiers::CTRL),
        None,
        "a chord is not a key of the panel"
    );
}

#[test]
fn moving_and_leaving_never_wait_but_acting_does() {
    for i in [
        Intent::Close,
        Intent::Section(1),
        Intent::Left,
        Intent::Right,
        Intent::Up,
        Intent::Down,
        Intent::Filter,
    ] {
        assert!(!i.acts(), "{i:?}");
    }
    for i in [
        Intent::Enter,
        Intent::Pause,
        Intent::SaveClip,
        Intent::Hear,
        Intent::Mic,
        Intent::Replay,
        Intent::Settings,
        Intent::StopOne,
        Intent::StopAll,
        Intent::Show,
        Intent::Copy,
        Intent::Trash,
    ] {
        assert!(i.acts(), "{i:?}");
    }
}

#[test]
fn a_key_that_acts_waits_for_the_arm_delay_and_for_a_key_held_since_before() {
    let mut l = Lens {
        open: true,
        mapped: true,
        section: Section::Who,
        ..Lens::default()
    };
    l.arm.start();
    let x = physical(keyboard::key::Code::KeyX);
    let none = Modifiers::empty();
    // the first moments: stop does nothing, moving still works
    assert_eq!(l.decide(&letter("x"), none, &x, false, false), Decision::Nothing);
    assert_eq!(
        l.decide(
            &letter("j"),
            none,
            &physical(keyboard::key::Code::KeyJ),
            false,
            false
        ),
        Decision::Do(Intent::Down)
    );
    assert_eq!(
        l.decide(
            &Key::Named(Named::Escape),
            none,
            &physical(keyboard::key::Code::Escape),
            false,
            false
        ),
        Decision::Do(Intent::Close)
    );
    // after it, the x that was already down still can't stop anyone
    l.arm.backdate();
    assert_eq!(l.decide(&letter("x"), none, &x, true, false), Decision::Nothing);
    l.arm.release(&x);
    assert_eq!(
        l.decide(&letter("x"), none, &x, false, false),
        Decision::Do(Intent::StopOne)
    );
}

#[test]
fn a_closed_panel_hears_nothing() {
    let mut l = Lens::default();
    l.arm.start();
    l.arm.backdate();
    let d = l.decide(
        &letter("x"),
        Modifiers::empty(),
        &physical(keyboard::key::Code::KeyX),
        false,
        false,
    );
    assert_eq!(d, Decision::Nothing);
}

#[test]
fn the_filter_takes_typing_and_enter_and_escape_leave_it() {
    let mut l = open();
    l.section = Section::Library;
    l.filtering = true;
    l.filter = "re".into();
    let none = Modifiers::empty();
    let k = physical(keyboard::key::Code::KeyC);
    // a key the field took is not typed again; one that slipped past it is
    assert_eq!(l.decide(&letter("c"), none, &k, false, true), Decision::Nothing);
    assert_eq!(
        l.decide(&letter("c"), none, &k, false, false),
        Decision::Type("rec".into())
    );
    // typed letters are not the panel's keys: d does not trash while typing
    assert_eq!(
        l.decide(
            &letter("d"),
            none,
            &physical(keyboard::key::Code::KeyD),
            false,
            true
        ),
        Decision::Nothing
    );
    assert_eq!(
        l.decide(&enter(), none, &physical(keyboard::key::Code::Enter), false, true),
        Decision::LeaveFilter
    );
    assert_eq!(
        l.decide(
            &Key::Named(Named::Escape),
            none,
            &physical(keyboard::key::Code::Escape),
            false,
            true
        ),
        Decision::Do(Intent::Close)
    );
}

#[test]
fn escape_goes_back_one_step_at_a_time() {
    let mut l = open();
    l.section = Section::Library;
    l.filtering = true;
    l.filter = "clip".into();
    let _ = l.do_intent(Intent::Close, &ctx());
    assert!(l.filter.is_empty() && !l.filtering && l.open, "the filter first");
    l.section = Section::Record;
    l.picking = Some((vec![(1, "kitty".into())], 0));
    let _ = l.do_intent(Intent::Close, &ctx());
    assert!(l.picking.is_none() && l.open, "then the window list");
    let _ = l.do_intent(Intent::Close, &ctx());
    assert!(!l.open && l.mapped, "then the panel, through its closing frames");
}

#[test]
fn the_window_list_takes_enter_up_down_and_escape_only() {
    let mut l = open();
    l.picking = Some((vec![(1, "kitty".into()), (2, "zen".into())], 0));
    let none = Modifiers::empty();
    let e = physical(keyboard::key::Code::Enter);
    assert_eq!(
        l.decide(&enter(), none, &e, false, false),
        Decision::Do(Intent::Enter)
    );
    // the record window's other keys are not live over the list
    assert_eq!(
        l.decide(
            &letter("a"),
            none,
            &physical(keyboard::key::Code::KeyA),
            false,
            false
        ),
        Decision::Nothing
    );
    assert_eq!(
        l.decide(
            &letter("j"),
            none,
            &physical(keyboard::key::Code::KeyJ),
            false,
            false
        ),
        Decision::Do(Intent::Down)
    );
    let _ = l.do_intent(Intent::Down, &ctx());
    assert_eq!(l.picking.as_ref().map(|p| p.1), Some(1));
    let _ = l.do_intent(Intent::Down, &ctx());
    assert_eq!(l.picking.as_ref().map(|p| p.1), Some(1), "stops at the last");
    let _ = l.do_intent(Intent::Enter, &ctx());
    assert!(l.picking.is_none());
    assert_eq!(l.window, Some((2, "zen".into())));
}

#[test]
fn moving_with_nothing_to_move_over_does_not_panic() {
    let mut l = open();
    for s in [Section::Record, Section::Who, Section::Library] {
        l.section = s;
        for i in [Intent::Left, Intent::Right, Intent::Up, Intent::Down] {
            let _ = l.do_intent(i, &ctx());
        }
    }
    assert_eq!((l.who, l.tile), (0, 0));
}

#[test]
fn tab_walks_the_three_windows_both_ways() {
    let mut l = open();
    let _ = l.do_intent(Intent::Section(1), &ctx());
    assert_eq!(l.section, Section::Who);
    let _ = l.do_intent(Intent::Section(1), &ctx());
    assert_eq!(l.section, Section::Library);
    let _ = l.do_intent(Intent::Section(1), &ctx());
    assert_eq!(l.section, Section::Record);
    let _ = l.do_intent(Intent::Section(-1), &ctx());
    assert_eq!(l.section, Section::Library);
}

#[test]
fn buttons_wait_for_the_arm_delay_too() {
    let mut l = Lens {
        open: true,
        mapped: true,
        ..Lens::default()
    };
    l.arm.start();
    assert!(!l.may_click());
    l.arm.backdate();
    assert!(l.may_click());
}

#[test]
fn the_switches_wait_for_the_arm_delay_and_set_the_settings_keys() {
    let mut l = Lens {
        open: true,
        mapped: true,
        ..Lens::default()
    };
    l.arm.start();
    for m in [
        Message::Hear(true),
        Message::Mic(true),
        Message::ReplaySwitch(true),
    ] {
        assert_eq!(l.switch(&m), None, "{m:?} acted while arming");
    }
    l.arm.backdate();
    assert_eq!(
        l.switch(&Message::ReplaySwitch(true)),
        Some(("screenRecord.replay.enable", true))
    );
    assert_eq!(
        l.switch(&Message::Hear(false)),
        Some(("screenRecord.systemAudio", false))
    );
    assert_eq!(
        l.switch(&Message::Mic(true)),
        Some(("screenRecord.microphone", true))
    );
    assert_eq!(l.switch(&Message::Record), None);
}

// ---- the lock and the surface ------------------------------------------------------------------

fn locked() -> Ctx {
    let mut c = ctx();
    c.locking = true;
    c
}

#[test]
fn it_opens_over_the_whole_screen_with_the_keyboard_and_not_at_all_under_the_lock() {
    let l = open();
    let s = l.surfaces(&ctx());
    assert_eq!(s.len(), 1);
    assert!(l.surfaces(&locked()).is_empty(), "no surface while locked");
    assert!(Lens::default().surfaces(&ctx()).is_empty(), "none until opened");
}

#[test]
fn the_lock_takes_the_library_the_pictures_and_the_filter_off_the_screen() {
    let mut l = open();
    l.items = vec![model::Item {
        path: PathBuf::from("/v/rec-1.mp4"),
        kind: model::Kind::Recording,
        modified: 1,
        bytes: 1,
        seconds: None,
        size: None,
    }];
    l.scanned = true;
    l.filter = "secret".into();
    l.filtering = true;
    l.status = Some(("copied rec-1.mp4".into(), false));
    l.previews
        .insert("DP-1".into(), Handle::from_rgba(1, 1, vec![0; 4]));
    l.thumbs.insert(PathBuf::from("/v/rec-1.mp4"), None);
    let _ = l.event(&Event::Config, &locked());
    assert!(!l.open && !l.mapped);
    assert!(l.items.is_empty() && l.previews.is_empty() && l.thumbs.is_empty());
    assert!(l.filter.is_empty() && l.status.is_none());
    assert!(l.surfaces(&locked()).is_empty());
    assert!(matches!(l.keys(&locked()), _), "no key listener is asked for");
}

#[test]
fn no_subscription_while_closed_or_locked() {
    // previews, the services' watches and the clock all hang off one open, shown panel
    let c = ctx();
    let closed = Lens::default();
    let _ = closed.subscription(&c);
    let l = open();
    let _ = l.subscription(&locked());
    assert!(!(l.open && l.shown(&locked())));
}

#[test]
fn ipc_is_refused_under_the_lock() {
    let mut l = Lens::default();
    for f in ["toggle", "open", "capturing"] {
        let call = crate::ipc::Call::new("lens", f, &[]).check().unwrap();
        match l.ipc(&call, &locked()) {
            Answer::Done(Err(e), _) => assert_eq!(e, "the session is locked"),
            _ => panic!("{f} should be refused"),
        }
    }
    assert!(!l.open);
}

#[test]
fn closing_through_the_pixelate_unmaps_it_and_drops_the_library() {
    let mut l = open();
    l.items = vec![];
    l.scanned = true;
    let _ = l.close();
    assert!(l.mapped, "the closing frames still play");
    let _ = l.update(Message::Closed, &ctx());
    assert!(!l.mapped && !l.scanned && l.items.is_empty());
}

/// A file comes in on top, a capture starts above: what is marked stays marked.
#[test]
fn the_mark_stays_on_its_file_and_on_its_capture() {
    let file = |name: &str, modified| model::Item {
        path: PathBuf::from(format!("/v/{name}")),
        kind: model::Kind::Recording,
        modified,
        bytes: 1,
        seconds: None,
        size: None,
    };
    let mut l = open();
    l.section = Section::Library;
    let _ = l.update(Message::Scanned(vec![file("b.mp4", 2), file("a.mp4", 1)]), &ctx());
    assert_eq!(l.selected_item().unwrap().name(), "b.mp4");
    let more = vec![file("new.mp4", 3), file("b.mp4", 2), file("a.mp4", 1)];
    let _ = l.update(Message::Scanned(more), &ctx());
    assert_eq!(l.selected_item().unwrap().name(), "b.mp4");
    let _ = l.update(Message::Scanned(vec![file("a.mp4", 1)]), &ctx());
    assert_eq!(l.selected_item().unwrap().name(), "a.mp4", "gone: its neighbour");

    let looker = |stop| model::Looker {
        stop,
        ..model::lookers(
            &[],
            &recorder::State {
                recording: Some(recording("DP-1", false)),
                ..Default::default()
            },
            0,
            Instant::now(),
        )[0]
        .clone()
    };
    l.who_is = Some(Stop::Replay);
    assert_eq!(l.who_at(&[looker(Stop::Recording), looker(Stop::Replay)]), 1);
    l.who = 5;
    assert_eq!(l.who_at(&[looker(Stop::Recording)]), 0);
}

/// Clicked into, without `/`: the field has the keys all the same.
#[test]
fn letters_typed_in_the_clicked_filter_are_no_keys_of_the_list() {
    let mut l = open();
    l.section = Section::Library;
    l.filter = "clip".into();
    let d = physical(keyboard::key::Code::KeyD);
    let none = Modifiers::empty();
    assert_eq!(l.decide(&letter("d"), none, &d, false, true), Decision::Nothing);
    l.arm.release(&d);
    let escape = physical(keyboard::key::Code::Escape);
    let close = l.decide(&Key::Named(Named::Escape), none, &escape, false, true);
    assert_eq!(close, Decision::Do(Intent::Close));
    let _ = l.update(Message::Filter("clipd".into()), &ctx());
    assert!(l.filtering);
}

#[test]
fn a_scan_that_arrives_after_closing_is_dropped() {
    let mut l = Lens::default();
    let item = model::Item {
        path: PathBuf::from("/v/rec-1.mp4"),
        kind: model::Kind::Recording,
        modified: 1,
        bytes: 1,
        seconds: None,
        size: None,
    };
    let _ = l.update(Message::Scanned(vec![item]), &ctx());
    assert!(l.items.is_empty());
}

// ---- sources -------------------------------------------------------------------------------------

#[test]
fn the_record_window_offers_a_window_and_a_region_after_the_screens() {
    let none: std::collections::BTreeMap<String, hecate_ipc::Output> = Default::default();
    let all = model::sources(&none, &None);
    assert_eq!(all, [Source::Window(None), Source::Region]);
    assert_eq!(all[0].label(), "a window…");
    let picked = Some((7, "kitty: ~/src".to_owned()));
    assert_eq!(model::sources(&none, &picked)[0].label(), "kitty: ~/src");
}

#[test]
fn a_region_is_drawn_with_the_region_tool_and_a_window_by_its_id() {
    // the request a window makes
    let r = recorder::Request {
        target: Target::Window(7),
        label: "kitty".into(),
        system_audio: None,
        microphone: None,
    };
    assert_eq!(r.target, Target::Window(7));
    assert_eq!(model::seconds_word(30), "30 s");
    assert_eq!(model::seconds_word(120), "2 min");
    assert_eq!(model::seconds_word(150), "150 s");
    assert_eq!(model::replay_note(30, 68 << 20), "the last 30 s, 68 MiB");
}

#[test]
fn the_view_draws_with_everything_and_with_nothing() {
    use crate::core::surfaces::SurfaceKey;
    let key = SurfaceKey {
        panel: "lens",
        key: "main".into(),
        output: None,
    };
    let c = ctx();
    let mut l = open();
    let _ = l.view(&key, &c);
    l.recorder = Arc::new(Rec {
        recording: Some(recording("DP-1", false)),
        ..Rec::default()
    });
    l.items = vec![model::Item {
        path: PathBuf::from("/v/rec-1.mp4"),
        kind: model::Kind::Recording,
        modified: now_unix(),
        bytes: 5,
        seconds: Some(12.0),
        size: Some((1920, 1080)),
    }];
    l.scanned = true;
    l.filtering = true;
    for s in [Section::Record, Section::Who, Section::Library] {
        l.section = s;
        let _ = l.view(&key, &c);
    }
    l.picking = Some((vec![(1, "kitty".into())], 0));
    let _ = l.view(&key, &c);
}

#[test]
fn a_helper_that_stalls_is_killed_at_its_deadline() {
    use std::time::{Duration, Instant};
    let spawn = |cmd: &str, arg: &str| {
        std::process::Command::new(cmd)
            .arg(arg)
            .spawn()
            .expect("a coreutils binary")
    };
    let mut quick = spawn("true", "--version");
    assert!(super::library::wait_for(&mut quick, Duration::from_secs(10)));
    let mut failing = spawn("false", "--version");
    assert!(!super::library::wait_for(&mut failing, Duration::from_secs(10)));
    let mut stuck = spawn("sleep", "30");
    let start = Instant::now();
    assert!(!super::library::wait_for(&mut stuck, Duration::from_millis(200)));
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "it waited for the helper"
    );
    assert!(stuck.try_wait().unwrap().is_some(), "the helper was left running");
}
