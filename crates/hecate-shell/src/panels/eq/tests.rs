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
