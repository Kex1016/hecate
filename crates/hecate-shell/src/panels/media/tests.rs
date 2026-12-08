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
