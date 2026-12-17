use super::*;

#[test]
fn the_corner_is_remembered_across_the_panel_and_the_menu() {
    let _t = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_corner(Corner::BottomLeft);
    assert_eq!(corner(Corner::TopRight), Corner::BottomLeft);
    set_corner(Corner::TopLeft);
    assert_eq!(corner(Corner::BottomRight), Corner::TopLeft);
    CORNER.store(0, Ordering::Relaxed);
    assert_eq!(corner(Corner::BottomRight), Corner::BottomRight);
}

#[test]
fn the_surface_sits_in_its_corner_and_never_takes_input() {
    let state = State::new();
    for (c, a) in [
        (Corner::TopLeft, Anchor::Top | Anchor::Left),
        (Corner::BottomRight, Anchor::Bottom | Anchor::Right),
    ] {
        let s = spec(&state, c);
        assert_eq!(s.anchor, a);
        assert!(s.events_transparent, "click-through");
        assert!(
            matches!(s.keyboard, KeyboardInteractivity::None),
            "never the game's keyboard"
        );
    }
}

#[test]
fn it_is_off_until_asked_and_hides_under_the_pad_page() {
    let _t = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut w = Wisp::default();
    let ctx = Ctx::new(Default::default());
    assert!(w.surfaces(&ctx).is_empty(), "off by default");
    w.shown = true;
    assert_eq!(w.surfaces(&ctx).len(), 1);
    INTERACTIVE.store(true, Ordering::Relaxed);
    assert!(w.surfaces(&ctx).is_empty(), "the menu's page replaces it");
    INTERACTIVE.store(false, Ordering::Relaxed);
}
