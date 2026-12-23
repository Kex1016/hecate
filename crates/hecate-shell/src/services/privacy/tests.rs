use super::*;
use crate::services::audio::{Node, State as Sound, Stream as Out};
use crate::services::testing;

fn stream(app: &str, node: u32, source: &str, behind: &[&str]) -> Stream {
    Stream {
        sense: Sense::Microphone,
        app: app.into(),
        node,
        serial: node + 100,
        device: "Shure MV7".into(),
        source: source.into(),
        behind: behind.iter().map(|s| (*s).into()).collect(),
    }
}

fn source(name: &str, mute: bool) -> Node {
    Node {
        name: name.into(),
        mute,
        ..Default::default()
    }
}

#[test]
fn a_program_is_one_row_a_sense_and_keeps_its_start() {
    let p = Process { pid: 7, started: 1 };
    let mut f = Found {
        streams: vec![stream("discord", 1, "mv7", &["mv7"])],
        ..Default::default()
    };
    let sound = Sound::default();
    assert_eq!(f.uses(&sound, 100)[0].since, 100);
    f.streams.push(stream("discord", 2, "c920", &["c920"]));
    f.streams[1].device = "C920".into();
    f.holders.push(Holder {
        sense: Sense::Camera,
        process: p,
        app: "discord".into(),
        device: "C920".into(),
    });
    let u = f.uses(&sound, 160);
    assert_eq!(u.len(), 2);
    assert_eq!((u[0].since, u[0].device.as_str()), (100, "Shure MV7, C920"));
    assert_eq!(u[0].end(), Some(End::Mute(vec!["mv7".into(), "c920".into()])));
    assert_eq!((u[1].sense, u[1].since), (Sense::Camera, 160));
    assert_eq!(u[1].end(), Some(End::Quit(vec![p])));
    // the first stream ends, a new one starts: the clock is the new one's
    f.streams = vec![stream("discord", 1, "mv7", &["mv7"])];
    f.streams[0].serial = 999;
    assert_eq!(f.uses(&sound, 200)[1].since, 200);
}

#[test]
fn muted_needs_every_way_in_to_be_silent() {
    let app = stream("discord", 1, "rnnoise", &["mv7", "c920"]);
    let mut sound = Sound {
        sources: vec![
            source("mv7", true),
            source("c920", false),
            source("rnnoise", false),
        ],
        ..Default::default()
    };
    assert!(!muted(&app, &sound), "one of the two still hears");
    sound.sources[1].mute = true;
    assert!(muted(&app, &sound));
    sound.sources[0].mute = false;
    sound.sources[2].mute = true;
    assert!(muted(&app, &sound), "the filter itself is muted");
    sound.sources[2].mute = false;
    sound.source_outputs = vec![Out {
        index: 101,
        mute: true,
        ..Default::default()
    }];
    assert!(muted(&app, &sound), "only this program is muted");
    assert!(!muted(&app, &Sound::default()), "not known is not muted");
}

#[test]
fn two_programs_and_one_still_hears() {
    let mut f = Found {
        streams: vec![stream("a", 1, "mv7", &["mv7"]), stream("a", 2, "c920", &["c920"])],
        ..Default::default()
    };
    let sound = Sound {
        sources: vec![source("mv7", true), source("c920", false)],
        ..Default::default()
    };
    let uses = f.uses(&sound, 1);
    assert!(!uses[0].muted);
    let s = State {
        uses,
        ..Default::default()
    };
    assert_eq!(s.live_sources(), ["c920", "mv7"]);
}

#[test]
fn quitting_asks_only_the_process_that_was_listed() {
    let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    let p = names::Proc::default().process(child.id() as i32).unwrap();
    quit(Process {
        started: p.started + 1,
        ..p
    })
    .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        child.try_wait().unwrap().is_none(),
        "another process, same number"
    );
    quit(p).unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
}

/// The whole service on a real PipeWire: `HECATE_TEST_PIPEWIRE` (see [`testing`]).
#[tokio::test(flavor = "multi_thread")]
async fn follows_a_real_pipewire() {
    let Some(bus) = testing::bus() else { return };
    if !bus.pipewire {
        eprintln!("HECATE_TEST_PIPEWIRE not set: skipping");
        return;
    }
    let run = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let wait = Duration::from_secs(20);
    let h = Handle::<Privacy>::get();
    h.wait_for(wait, |s| s.status.is_ready()).await.expect("connects");
    assert!(
        run(
            "pactl",
            &[
                "load-module",
                "module-null-sink",
                "media.class=Audio/Source/Virtual",
                "sink_name=e2-mic",
                "sink_properties=node.description=Mic",
                "channel_map=mono",
            ],
        )
        .wait()
        .unwrap()
        .success()
    );
    let wav = std::env::temp_dir().join(format!("e2-{}.wav", std::process::id()));
    let mut rec = run("parecord", &["-d", "e2-mic", wav.to_str().unwrap()]);
    let s = h
        .wait_for(wait, |s| s.uses.iter().any(|u| u.app == "parecord"))
        .await
        .expect("a PulseAudio client shows");
    let u = s.uses.iter().find(|u| u.app == "parecord").unwrap().clone();
    assert_eq!(
        (u.sense, u.device.as_str(), u.muted),
        (Sense::Microphone, "Mic", false)
    );
    assert!(u.since > 0);
    let mut native = run("pw-record", &["--target", "e2-mic", wav.to_str().unwrap()]);
    h.wait_for(wait, |s| s.uses.len() == 2)
        .await
        .expect("a native one too");

    // recording the speakers is nobody listening
    let mut speakers = run("parecord", &["-d", "@DEFAULT_MONITOR@", "/dev/null"]);
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(1) {
        assert_eq!(h.state().uses.len(), 2, "{:?}", h.state());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // the shell's own meter isn't either, but somebody else who says so is
    let mark = format!("--property={}=1", crate::services::audio::MARK);
    let mut meter = run("parecord", &[&mark, "--raw", "-d", "e2-mic", "/dev/null"]);
    let claim =
        format!("parecord {mark} --raw --client-name=liar -d e2-mic /dev/null & trap \"kill $!\" TERM; wait");
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(1) {
        assert_eq!(h.state().uses.len(), 2, "{:?}", h.state());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut shell = run("sh", &["-c", &claim]);
    h.wait_for(wait, |s| {
        s.uses.len() == 3 && s.uses.iter().any(|u| u.app == "liar")
    })
    .await
    .expect("a claim alone hides nobody");
    let _ = meter.kill();
    let _ = meter.wait();
    // SAFETY: a signal to our own child, not waited for yet.
    unsafe { libc::kill(shell.id() as i32, libc::SIGTERM) };
    let _ = shell.wait();
    h.wait_for(wait, |s| s.uses.len() == 2).await.expect("it is gone");

    h.send(Command::End(u.end().unwrap()));
    h.wait_for(wait, |s| s.uses.len() == 2 && s.uses.iter().all(|u| u.muted))
        .await
        .expect("muted for both");
    h.send(Command::Unmute(u.sources.clone()));
    h.wait_for(wait, |s| s.uses.iter().all(|u| !u.muted))
        .await
        .expect("and back");

    let _ = native.kill();
    let _ = native.wait();
    h.wait_for(wait, |s| s.uses.len() == 1).await.expect("one gone");
    h.send(Command::End(End::Stop(u.streams.clone())));
    h.wait_for(wait, |s| s.uses.is_empty()).await.expect("ended");
    for c in [&mut rec, &mut speakers] {
        let _ = c.kill();
        let _ = c.wait();
    }
    let _ = std::fs::remove_file(wav);
}
