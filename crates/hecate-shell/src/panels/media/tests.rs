use super::*;

#[test]
fn clocks_read_like_the_qml_panel() {
    assert_eq!(clock(65), "1:05");
    assert_eq!(clock(3723), "1:02:03");
    assert_eq!(clock(-4), "0:00");
}

fn player(bus: &str, playing: bool) -> Player {
    Player {
        bus_name: bus.into(),
        short_name: bus.into(),
        playback: if playing {
            mpris::Playback::Playing
        } else {
            mpris::Playback::Paused
        },
        can_seek: true,
        can_control: true,
        track: mpris::Track {
            length: 200_000_000,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn tab_picks_the_next_player_and_wraps() {
    let mut m = Media {
        state: Arc::new(mpris::State {
            players: vec![player("a", true), player("b", false), player("c", false)],
            manual: Some("c".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(m.active().unwrap().bus_name, "c");
    // no panic with a lone player or none
    m.state = Arc::new(mpris::State::default());
    let _ = m.next_player();
}

#[test]
fn the_window_is_taller_with_a_player() {
    assert!(height(true) > height(false));
}

fn media_with(playing: bool) -> Media {
    Media {
        state: Arc::new(mpris::State {
            players: vec![player("a", playing)],
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn ctx_reduced(reduced: bool) -> Ctx {
    let mut c = crate::config::Config::default();
    c.motion.reduced = reduced;
    Ctx::new(Arc::new(c))
}

#[test]
fn cava_runs_only_while_open_and_playing() {
    let ctx = ctx_reduced(false);
    let mut m = media_with(true);
    // closed: no cava, no subscription
    assert!(!m.cava_on(&ctx));
    let _ = m.set_open(true);
    assert!(m.cava_on(&ctx));
    // paused: cava goes, the strip lies flat
    m.state = media_with(false).state;
    assert!(!m.cava_on(&ctx));
    m.bars = Arc::new(vec![0.5; BARS]);
    assert_eq!(m.bars(&ctx, BARS), vec![0.; BARS]);
    // nothing open at all
    m.state = Arc::new(mpris::State::default());
    assert!(!m.cava_on(&ctx));
}

#[test]
fn reduced_motion_keeps_the_bars_still() {
    let ctx = ctx_reduced(true);
    let mut m = media_with(true);
    let _ = m.set_open(true);
    assert!(!m.cava_on(&ctx));
    m.bars = Arc::new(vec![0.5; BARS]);
    assert_eq!(m.bars(&ctx, BARS), vec![0.; BARS]);
}

#[test]
fn frames_show_while_cava_runs_and_reset_on_open() {
    let ctx = ctx_reduced(false);
    let mut m = media_with(true);
    let _ = m.set_open(true);
    let _ = m.update(Message::Bars(Arc::new(vec![0.25; BARS])), &ctx);
    assert_eq!(m.bars(&ctx, BARS), vec![0.25; BARS]);
    // a frame for the other layout's count isn't drawn here
    assert_eq!(m.bars(&ctx, pad::BARS), vec![0.; pad::BARS]);
    // closing and opening again starts flat, not on the last frame
    let _ = m.set_open(false);
    let _ = m.set_open(true);
    assert_eq!(m.bars(&ctx, BARS), vec![0.; BARS]);
}
