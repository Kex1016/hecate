use super::*;

#[test]
fn args_round_trip() {
    let mut o = Options::new(
        Mode::Replay { seconds: 90 },
        Target::Region(Rect {
            x: -1920,
            y: 12,
            width: 640,
            height: 360,
        }),
        "/home/me/videos/clips",
    );
    o.codec = Codec::Av1;
    o.container = Container::Mkv;
    o.quality = Quality::Small;
    o.fps = 144;
    o.cursor = false;
    o.system_audio = true;
    o.microphone = true;
    assert_eq!(Options::parse(&o.to_args()), Ok(o.clone()));
    o.mode = Mode::Record;
    o.target = Target::Window(42);
    assert_eq!(Options::parse(&o.to_args()), Ok(o.clone()));
    o.target = Target::Output("DP-1".into());
    assert_eq!(Options::parse(&o.to_args()), Ok(o));
}

#[test]
fn parse_refuses_what_it_does_not_know() {
    let a = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
    assert!(Options::parse(&a("record --output DP-1")).is_err(), "no --dir");
    assert!(Options::parse(&a("record --dir /tmp")).is_err(), "no target");
    assert!(Options::parse(&a("record --output DP-1 --dir /tmp --codec vp9")).is_err());
    assert!(Options::parse(&a("record --output DP-1 --dir /tmp --seconds 5")).is_err());
    assert!(Options::parse(&a("stream --output DP-1 --dir /tmp")).is_err());
    let o = Options::parse(&a("replay --seconds 4000 --output DP-1 --dir /tmp")).unwrap();
    assert_eq!(o.mode, Mode::Replay { seconds: REPLAY_MAX });
    let o = Options::parse(&a("replay --seconds 1 --output DP-1 --dir /tmp")).unwrap();
    assert_eq!(o.mode, Mode::Replay { seconds: REPLAY_MIN });
}

#[test]
fn rects() {
    let r = Rect {
        x: 10,
        y: -20,
        width: 300,
        height: 200,
    };
    assert_eq!(Rect::parse("10,-20,300x200"), Some(r));
    assert_eq!(Rect::parse("10,-20 300x200"), Some(r));
    assert_eq!(Rect::parse(&r.arg()), Some(r));
    assert_eq!(Rect::parse("10,20,0x5"), None);
    assert_eq!(Rect::parse("10,20"), None);
    assert_eq!(Rect::parse("a,b,cxd"), None);
}

#[test]
fn audio_tracks_follow_the_container() {
    let mut o = Options::new(Mode::Record, Target::Window(1), "/tmp");
    assert_eq!(o.audio_tracks(), 0);
    o.system_audio = true;
    assert_eq!(o.audio_tracks(), 1);
    o.microphone = true;
    assert_eq!(o.audio_tracks(), 1, "mp4 mixes");
    o.container = Container::Mkv;
    assert_eq!(o.audio_tracks(), 2, "mkv keeps the microphone apart");
    o.system_audio = false;
    assert_eq!(o.audio_tracks(), 1);
}

#[test]
fn commands_and_events() {
    for c in [Command::Stop, Command::Pause, Command::Resume, Command::Save] {
        assert_eq!(Command::parse(c.word()), Some(c));
    }
    assert_eq!(Command::parse(" stop\n"), Some(Command::Stop));
    assert_eq!(Command::parse("rm -rf"), None);
    let e = Event::Started {
        path: Some("/v/rec.mp4".into()),
        encoder: "vah264enc".into(),
        codec: Codec::H264,
        width: 2560,
        height: 1440,
        fallback: None,
    };
    let line = e.to_line();
    assert!(line.starts_with(r#"{"event":"started""#), "{line}");
    assert_eq!(Event::parse(&line), Some(e));
    let e = Event::Saved {
        path: "/v/clip.mp4".into(),
        seconds: 30.5,
        bytes: 1 << 20,
    };
    assert_eq!(Event::parse(&e.to_line()), Some(e));
    assert_eq!(Event::parse("not json"), None);
}

#[test]
fn the_board_numbers() {
    // board Recording: "high" is about 18 Mbit/s at 2560x1440 @ 60
    let kbps = video_kbps(Codec::H264, Quality::High, 2560, 1440, 60);
    assert!((17_500..=18_500).contains(&kbps), "{kbps}");
    // "at this length, codec and quality it holds about 68 MiB", "10 min would be 1.3 GiB"
    let b = replay_bytes(Codec::H264, Quality::High, Container::Mp4, 2560, 1440, 60, 1, 30);
    let mib = b as f64 / 1024.0 / 1024.0;
    assert!((63.0..=72.0).contains(&mib), "{mib}");
    let b = replay_bytes(Codec::H264, Quality::High, Container::Mp4, 2560, 1440, 60, 1, 600);
    assert_eq!(human_bytes(b), "1.3 GiB");
    // smaller codecs and qualities take less
    let h264 = replay_bytes(Codec::H264, Quality::High, Container::Mp4, 1920, 1080, 60, 0, 30);
    let av1 = replay_bytes(Codec::Av1, Quality::High, Container::Mp4, 1920, 1080, 60, 0, 30);
    let small = replay_bytes(Codec::H264, Quality::Small, Container::Mp4, 1920, 1080, 60, 0, 30);
    assert!(av1 < h264 && small < h264);
}

#[test]
fn words() {
    assert_eq!(human_bytes(500), "1 KiB");
    assert_eq!(human_bytes(68 * 1024 * 1024), "68 MiB");
    assert_eq!(human_seconds(30), "30 s");
    assert_eq!(human_seconds(120), "2 min");
    assert_eq!(human_seconds(90), "1 min 30 s");
    assert_eq!(clock(134), "02:14");
    assert_eq!(clock(3734), "1:02:14");
}

#[test]
fn user_dirs() {
    let home = Path::new("/home/me");
    let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_VIDEOS_DIR=\"$HOME/videos\"\n";
    assert_eq!(
        user_dir(text, "XDG_VIDEOS_DIR", home),
        Some(PathBuf::from("/home/me/videos"))
    );
    assert_eq!(
        user_dir("XDG_VIDEOS_DIR=\"$HOME/\"", "XDG_VIDEOS_DIR", home),
        None
    );
    assert_eq!(
        user_dir("XDG_VIDEOS_DIR=\"/srv/v\"", "XDG_VIDEOS_DIR", home),
        Some(PathBuf::from("/srv/v"))
    );
    assert_eq!(user_dir(text, "XDG_MUSIC_DIR", home), None);
    assert_eq!(folder("", || PathBuf::from("/d")), PathBuf::from("/d"));
    assert_eq!(folder("/x/y", || PathBuf::from("/d")), PathBuf::from("/x/y"));
}

#[test]
fn file_names_are_unique() {
    let dir = std::env::temp_dir().join(format!("memento-model-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = file_name(&dir, Mode::Record, Container::Mp4, 1_765_000_000);
    let name = a.file_name().unwrap().to_str().unwrap().to_owned();
    assert!(name.starts_with("rec-20") && name.ends_with(".mp4"), "{name}");
    std::fs::write(&a, b"x").unwrap();
    let b = file_name(&dir, Mode::Record, Container::Mp4, 1_765_000_000);
    assert_ne!(a, b);
    assert!(b.to_str().unwrap().ends_with("-2.mp4"));
    let c = file_name(&dir, Mode::Replay { seconds: 30 }, Container::Mkv, 1_765_000_000);
    assert!(c.file_name().unwrap().to_str().unwrap().starts_with("clip-"));
    std::fs::remove_dir_all(&dir).unwrap();
}
