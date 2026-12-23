use super::*;

#[test]
fn moving_a_band_makes_the_curve_custom_and_unsaved() {
    let mut e = Eq {
        preset: "Flat".into(),
        ..Eq::default()
    };
    assert!(e.set_band(2, 4.4));
    assert_eq!(e.bands[2], 4.);
    assert_eq!(e.preset, "Custom");
    assert!(e.pending);
    // the same value again changes nothing, and the range holds
    assert!(!e.set_band(2, 4.2));
    assert!(e.set_band(3, 40.));
    assert_eq!(e.bands[3], 12.);
    assert!(!e.set_band(10, 1.));
}

#[test]
fn built_in_curves_are_known() {
    assert_eq!(built_in("Bass").unwrap()[1], 7.);
    assert_eq!(built_in("Classic").unwrap()[9], 4.);
    assert!(built_in("night").is_none());
}

#[test]
fn the_window_stays_on_the_screen() {
    let full = height(false, false);
    // normal text on 1920×1080: the board's place
    assert_eq!(
        place(Some((1920., 1080.)), full),
        (LEFT - 12, TOP - 12, full as u32 + 24)
    );
    // larger text on 1920×1080, then on 1366×768: moved in, then cut to the screen
    let (left, top, tall) = place(Some((960., 540.)), full);
    assert!(left as f32 + WIDTH + 24. <= 960. && top + tall as i32 <= 540);
    let (left, top, tall) = place(Some((683., 384.)), full);
    assert!(left as f32 + WIDTH + 24. <= 683. && top + tall as i32 <= 384);
}
