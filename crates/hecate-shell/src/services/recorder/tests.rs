use std::time::{Duration, Instant};

use hecate_memento_model::{Codec, Container, Event, Mode, Quality, Target};

use super::options::{self, Key, Request, record_key};
use super::*;
use crate::config::schema::ScreenRecord;
use crate::services::hub::Handle;

fn recording(label: &str) -> Recording {
    Recording {
        request: Request::output(label),
        phase: Phase::Starting,
        path: None,
        started: None,
        paused_at: None,
        paused_for: Duration::ZERO,
        encoder: String::new(),
        codec: None,
        fallback: None,
        size: None,
        system_audio: false,
        microphone: false,
    }
}

#[test]
fn settings_become_memento_options() {
    let mut cfg = ScreenRecord::default();
    let o = options::options(&cfg, Mode::Record, &Request::output("DP-1"));
    assert_eq!(o.target, Target::Output("DP-1".into()));
    assert_eq!(
        (o.codec, o.container, o.quality, o.fps),
        (Codec::H264, Container::Mp4, Quality::High, 60)
    );
    assert!(o.cursor && !o.system_audio && !o.microphone);
    assert!(o.dir.ends_with("recordings"), "{:?}", o.dir);
    cfg.codec = "av1".into();
    cfg.container = "mkv".into();
    cfg.quality = "small".into();
    cfg.frame_rate = 1000;
    cfg.pointer = false;
    cfg.save_path = "/srv/rec".into();
    cfg.clips_path = "/srv/clips".into();
    cfg.system_audio = true;
    let mut r = Request::output("DP-1");
    r.microphone = Some(true);
    let o = options::options(&cfg, Mode::Record, &r);
    assert_eq!(
        (o.codec, o.container, o.quality, o.fps),
        (Codec::Av1, Container::Mkv, Quality::Small, 240)
    );
    assert!(!o.cursor && o.system_audio && o.microphone);
    assert_eq!(o.dir, std::path::PathBuf::from("/srv/rec"));
    let o = options::options(&cfg, Mode::Replay { seconds: 30 }, &r);
    assert_eq!(o.dir, std::path::PathBuf::from("/srv/clips"));
    // nonsense falls back to the defaults
    cfg.codec = "vp9".into();
    cfg.replay.seconds = 2;
    assert_eq!(options::options(&cfg, Mode::Record, &r).codec, Codec::H264);
    assert_eq!(options::replay_seconds(&cfg), 5);
    cfg.replay.seconds = 100_000;
    assert_eq!(options::replay_seconds(&cfg), 600);
}

#[test]
fn the_record_key_stops_then_saves_then_starts() {
    assert_eq!(record_key(true, true), Key::Stop);
    assert_eq!(record_key(true, false), Key::Stop);
    assert_eq!(record_key(false, true), Key::SaveClip);
    assert_eq!(record_key(false, false), Key::Start);
}

#[test]
fn the_estimate_follows_settings() {
    let mut cfg = ScreenRecord::default();
    let high = options::replay_estimate(&cfg, 2560, 1440);
    let mib = high / (1 << 20);
    assert!(
        (64..=72).contains(&mib),
        "board Recording says about 68 MiB: {mib}"
    );
    cfg.replay.seconds = 600;
    assert_eq!(
        hecate_memento_model::human_bytes(options::replay_estimate(&cfg, 2560, 1440)),
        "1.3 GiB"
    );
    cfg.replay.seconds = 30;
    cfg.codec = "av1".into();
    assert!(options::replay_estimate(&cfg, 2560, 1440) < high);
}

#[test]
fn events_move_a_recording_along() {
    let t0 = Instant::now();
    let mut s = State {
        recording: Some(recording("DP-1")),
        ..State::default()
    };
    let note = apply(
        &mut s,
        Who::Recording,
        Event::Started {
            path: Some("/v/rec.mp4".into()),
            encoder: "vah264enc".into(),
            codec: Codec::H264,
            width: 2560,
            height: 1440,
            fallback: None,
        },
        t0,
        1,
    );
    assert!(note.is_none());
    let r = s.recording.as_ref().unwrap();
    assert_eq!(r.phase, Phase::Running);
    assert_eq!(r.elapsed(t0 + Duration::from_secs(10)), Duration::from_secs(10));
    apply(
        &mut s,
        Who::Recording,
        Event::Paused,
        t0 + Duration::from_secs(10),
        2,
    );
    assert!(s.recording.as_ref().unwrap().paused());
    assert_eq!(
        s.recording
            .as_ref()
            .unwrap()
            .elapsed(t0 + Duration::from_secs(25)),
        Duration::from_secs(10),
        "the clock stands still while paused"
    );
    apply(
        &mut s,
        Who::Recording,
        Event::Resumed,
        t0 + Duration::from_secs(30),
        3,
    );
    assert_eq!(
        s.recording
            .as_ref()
            .unwrap()
            .elapsed(t0 + Duration::from_secs(34)),
        Duration::from_secs(14)
    );
    assert_eq!(s.key(), Key::Stop);
    let note = apply(
        &mut s,
        Who::Recording,
        Event::Stopped {
            path: Some("/v/rec.mp4".into()),
            seconds: 134.2,
            bytes: 38 << 20,
        },
        t0,
        4,
    )
    .unwrap();
    assert!(s.recording.is_none());
    assert_eq!(note.summary, "recording saved");
    assert_eq!(note.body, "02:14 · 38 MiB\n/v/rec.mp4");
    assert_eq!(note.path.as_deref(), Some("/v/rec.mp4"));
    assert_eq!(s.saved.len(), 1);
    assert_eq!(s.saved[0].kind, Kind::Recording);
    assert_eq!(s.key(), Key::Start);
}

#[test]
fn a_fallback_and_a_failure_are_said() {
    let mut s = State {
        recording: Some(recording("DP-1")),
        ..State::default()
    };
    let note = apply(
        &mut s,
        Who::Recording,
        Event::Started {
            path: Some("/v/rec.mp4".into()),
            encoder: "x264enc".into(),
            codec: Codec::H264,
            width: 1920,
            height: 1080,
            fallback: Some("no VA-API encoder; recording on the CPU with x264".into()),
        },
        Instant::now(),
        1,
    )
    .unwrap();
    assert!(note.body.contains("x264"));
    let note = apply(
        &mut s,
        Who::Recording,
        Event::Error {
            message: "can't capture".into(),
            fatal: true,
        },
        Instant::now(),
        2,
    )
    .unwrap();
    assert!(note.critical);
    assert_eq!(s.error, Some((2, "can't capture".into())));
    // a recording that wrote nothing leaves no file to offer
    let note = apply(
        &mut s,
        Who::Recording,
        Event::Stopped {
            path: None,
            seconds: 0.0,
            bytes: 0,
        },
        Instant::now(),
        3,
    );
    assert!(note.is_none());
    assert!(s.recording.is_none() && s.saved.is_empty());
}

#[test]
fn the_replay_buffer_arms_holds_and_saves() {
    let mut s = State::default();
    s.replay.phase = ReplayPhase::Starting;
    apply(
        &mut s,
        Who::Replay,
        Event::Started {
            path: None,
            encoder: "vah264enc".into(),
            codec: Codec::H264,
            width: 2560,
            height: 1440,
            fallback: None,
        },
        Instant::now(),
        1,
    );
    assert!(s.replay.armed());
    assert_eq!(s.key(), Key::SaveClip);
    apply(
        &mut s,
        Who::Replay,
        Event::Buffered {
            seconds: 30.5,
            bytes: 68 << 20,
        },
        Instant::now(),
        2,
    );
    assert_eq!(s.replay.held_bytes, 68 << 20);
    s.replay.saving = true;
    let note = apply(
        &mut s,
        Who::Replay,
        Event::Saved {
            path: "/v/clips/clip.mp4".into(),
            seconds: 30.4,
            bytes: 61 << 20,
        },
        Instant::now(),
        3,
    )
    .unwrap();
    assert!(!s.replay.saving);
    assert_eq!(note.summary, "last 30 s saved");
    assert_eq!(s.saved[0].kind, Kind::Clip);
    // a clip that can't be written says so, the buffer stays armed
    s.replay.saving = true;
    let note = apply(
        &mut s,
        Who::Replay,
        Event::Error {
            message: "nothing recorded yet".into(),
            fatal: false,
        },
        Instant::now(),
        4,
    )
    .unwrap();
    assert_eq!(note.summary, "the clip wasn't saved");
    assert!(s.replay.armed() && !s.replay.saving);
    // the saved list keeps the newest few
    for i in 0..40 {
        push_saved(
            &mut s,
            Saved {
                kind: Kind::Clip,
                path: format!("/v/{i}"),
                seconds: 1.0,
                bytes: 1,
            },
        );
    }
    assert_eq!(s.saved.len(), SAVED);
    assert_eq!(s.saved.last().unwrap().path, "/v/39");
    let j = s.json(Instant::now());
    assert_eq!(j["replay"]["phase"], "armed");
    assert!(j["recording"].is_null());
}

#[test]
fn a_stop_before_the_first_frame_says_nothing_was_recorded() {
    let nothing = || Event::Stopped {
        path: None,
        seconds: 0.0,
        bytes: 0,
    };
    let mut s = State {
        recording: Some(recording("DP-1")),
        ..State::default()
    };
    s.recording.as_mut().unwrap().phase = Phase::Stopping;
    let note = apply(&mut s, Who::Recording, nothing(), Instant::now(), 1).expect("said");
    assert_eq!(note.summary, "nothing was recorded");
    assert!(s.recording.is_none() && s.saved.is_empty());
    // one that failed on its own said why already
    s.recording = Some(recording("DP-1"));
    assert_eq!(apply(&mut s, Who::Recording, nothing(), Instant::now(), 2), None);
}

/// A stand-in `hecate-memento`: answers `stop`, `pause` and `resume` the way the real one does,
/// records its arguments, and is slow to exit, as the real one can be. With a file `crash`
/// beside it, it dies at once instead.
fn fake(dir: &std::path::Path) -> std::path::PathBuf {
    let bin = dir.join("hecate-memento");
    let args = dir.join("args");
    let file = dir.join("rec.mp4");
    let crash = dir.join("crash");
    crate::services::testing::write_script(
        &bin,
        &format!(
            r#"#!/bin/sh
if [ -e {crash} ]; then exit 3; fi
echo "$@" > {args}
printf 'x' > {file}
echo '{{"event":"started","path":"{file}","encoder":"x264enc","codec":"h264","width":640,"height":360,"fallback":null}}'
while read -r word; do
  case "$word" in
    pause) echo '{{"event":"paused"}}' ;;
    resume) echo '{{"event":"resumed"}}' ;;
    stop) break ;;
  esac
done
echo '{{"event":"stopped","path":"{file}","seconds":3.0,"bytes":1}}'
sleep 2
"#,
            args = args.display(),
            file = file.display(),
            crash = crash.display(),
        ),
    );
    bin
}

#[test]
fn the_service_runs_memento_and_follows_it() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake(dir.path());
    let _env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // SAFETY: held under ENV_LOCK with the other tests that set variables; set before the
    // service starts and read only by it.
    unsafe { std::env::set_var("HECATE_MEMENTO", &bin) };
    let rt = crate::services::hub::runtime();
    rt.block_on(async {
        let h = Handle::<Recorder>::get();
        h.wait_for(Duration::from_secs(5), |s| s.status.is_ready())
            .await
            .expect("ready");
        let mut req = Request::output("HDMI-A-1");
        req.system_audio = Some(true);
        h.send(Command::Key(req));
        let s = h
            .wait_for(Duration::from_secs(5), |s| {
                s.recording.as_ref().is_some_and(|r| r.phase == Phase::Running)
            })
            .await
            .expect("recording");
        assert_eq!(s.recording.as_ref().unwrap().encoder, "x264enc");
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(args.starts_with("record --output HDMI-A-1 "), "{args}");
        assert!(args.contains("--system-audio"), "{args}");
        // a second start while one runs is ignored
        h.send(Command::Start(Request::output("DP-1")));
        h.send(Command::TogglePause);
        h.wait_for(Duration::from_secs(5), |s| {
            s.recording.as_ref().is_some_and(Recording::paused)
        })
        .await
        .expect("paused");
        h.send(Command::TogglePause);
        h.wait_for(Duration::from_secs(5), |s| {
            s.recording.as_ref().is_some_and(|r| !r.paused())
        })
        .await
        .expect("resumed");
        // the record key stops it
        h.send(Command::Key(Request::output("DP-1")));
        let s = h
            .wait_for(Duration::from_secs(5), |s| {
                s.recording.is_none() && !s.saved.is_empty()
            })
            .await
            .expect("stopped");
        assert_eq!(s.saved[0].kind, Kind::Recording);
        assert!(s.saved[0].path.ends_with("rec.mp4"));
        // saving with the buffer off is an error, not a crash
        h.send(Command::SaveClip);
        let s = h
            .wait_for(Duration::from_secs(5), |s| s.error.is_some())
            .await
            .expect("error");
        assert!(s.error.as_ref().unwrap().1.contains("replay buffer"));
        // a memento that dies mid-recording leaves no recording behind, and one that is still
        // exiting after its `stopped` doesn't hold up the next start
        std::fs::write(dir.path().join("crash"), "").unwrap();
        h.send(Command::Start(Request::output("DP-1")));
        let s = h
            .wait_for(Duration::from_secs(5), |s| {
                s.recording.is_none() && s.error.as_ref().is_some_and(|e| e.1.contains("before finishing"))
            })
            .await;
        assert!(s.is_some(), "a crash is reported");
    });
}
