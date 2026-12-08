use super::*;

fn cider(open: bool, status: &str, lyrics: &str, id: &str) -> Arc<cider::State> {
    Arc::new(cider::State {
        enabled: true,
        open,
        status: status.into(),
        lyrics_status: lyrics.into(),
        track: Some(cider::Track {
            id: id.into(),
            ..Default::default()
        }),
        ..Default::default()
    })
}

#[test]
fn a_song_without_lyrics_hides_the_widget_after_a_while_and_the_next_one_brings_it_back() {
    let mut s = State::default();
    let _ = s.update(Msg::Cider(cider(true, "ok", "none", "a")), 0);
    let _ = s.update(Msg::Tick, 1_000);
    assert!(!s.gone, "just started");
    let _ = s.update(Msg::Tick, 1_000 + GONE_MS - 1);
    assert!(!s.gone);
    let _ = s.update(Msg::Tick, 1_000 + GONE_MS);
    assert!(s.gone);
    let _ = s.update(Msg::Cider(cider(true, "ok", "loading", "b")), 20_000);
    assert!(!s.gone, "a new track shows it again");
}

#[test]
fn a_problem_never_hides_it_and_brings_it_back() {
    let mut s = State::default();
    let _ = s.update(Msg::Cider(cider(true, "ok", "none", "a")), 0);
    let _ = s.update(Msg::Tick, 1);
    let _ = s.update(Msg::Tick, 1 + GONE_MS);
    assert!(s.gone);
    let _ = s.update(Msg::Cider(cider(true, "off", "none", "a")), 20_000);
    assert!(!s.gone, "cider went away: say why instead");
    let _ = s.update(Msg::Tick, 21_000);
    assert!(!s.lyrics_missing());
}

#[test]
fn lyrics_that_arrive_reset_the_wait() {
    let mut s = State::default();
    let _ = s.update(Msg::Cider(cider(true, "ok", "none", "a")), 0);
    let _ = s.update(Msg::Tick, 100);
    let _ = s.update(Msg::Cider(cider(true, "ok", "ok", "a")), 200);
    let _ = s.update(Msg::Tick, 100 + GONE_MS + 1);
    assert!(!s.gone);
    assert_eq!(s.none_since, 0);
}

#[test]
fn the_cells_cycle_through_three() {
    let mut s = State::default();
    for want in [1, 2, 0, 1] {
        let _ = s.update(Msg::Step, 0);
        assert_eq!(s.step, want);
    }
}
