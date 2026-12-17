use super::*;

fn fed(lines: &[&str]) -> (State, Vec<bool>) {
    let mut s = State::default();
    let removed = lines.iter().map(|l| parse_line(&mut s, l)).collect();
    (s, removed)
}

#[test]
fn the_battery_line_gives_both_buds_and_the_case() {
    let (s, _) = fed(&["\x1b[32mBattery status: Left: 80%, Right: 75%, Case: 40%\x1b[0m"]);
    assert!(s.connected);
    assert_eq!((s.left, s.right, s.case_level, s.headset), (80, 75, 40, -1));
    assert_eq!(s.lower_bud(), 75);
    assert!(!s.is_headset());
}

#[test]
fn a_headset_has_one_level_and_no_buds() {
    let (s, _) = fed(&[
        "Battery status: Left: 80%, Right: 75%, Case: 40%",
        "Battery status: Headset: 55%",
    ]);
    assert!(s.is_headset());
    assert_eq!((s.left, s.right, s.case_level, s.headset), (-1, -1, -1, 55));
    assert_eq!(s.lower_bud(), 55);
}

#[test]
fn levels_outside_zero_to_a_hundred_are_unknown() {
    let (s, _) = fed(&["Battery status: Left: -1%, Right: 101%, Case: 20%"]);
    assert_eq!((s.left, s.right, s.case_level), (-1, -1, 20));
    assert_eq!(s.lower_bud(), -1);
}

#[test]
fn the_primary_pod_says_which_state_is_which_bud() {
    let (s, _) = fed(&["Primary Pod: Right", "Primary - InEar, Secondary - NotInEar"]);
    assert_eq!((s.left_state.as_str(), s.right_state.as_str()), ("out", "inEar"));
    let (s, _) = fed(&["Primary Pod: Left", "Primary - InCase, Secondary - Disconnected"]);
    assert_eq!(
        (s.left_state.as_str(), s.right_state.as_str()),
        ("inCase", "unknown")
    );
}

#[test]
fn a_bud_leaving_an_ear_while_both_were_in_says_so_once() {
    let (s, removed) = fed(&[
        "Primary Pod: Left",
        "Primary - InEar, Secondary - InEar",
        "Primary - InEar, Secondary - NotInEar",
        "Primary - NotInEar, Secondary - NotInEar",
    ]);
    assert_eq!(removed, [false, false, true, false]);
    assert!(!s.left_in() && !s.right_in());
}

#[test]
fn the_noise_mode_comes_from_either_wording() {
    let (s, _) = fed(&["Noise control mode received: NoiseCancellation"]);
    assert_eq!(s.noise_mode, "anc");
    let (s, _) = fed(&["Noise control mode is already set to: 2"]);
    assert_eq!(s.noise_mode, "transparency");
    let (s, _) = fed(&[
        "Noise control mode received: Adaptive",
        "Noise control mode received: Strange",
    ]);
    assert_eq!(s.noise_mode, "adaptive", "an unknown word changes nothing");
}

#[test]
fn name_and_model_are_kept_and_a_disconnect_forgets_the_rest() {
    let (mut s, _) = fed(&[
        "Device Name: Kex's AirPods Pro",
        "Model Number: A2084",
        "Battery status: Left: 1%, Right: 2%, Case: 3%",
    ]);
    assert_eq!(
        (s.name.as_str(), s.model_number.as_str()),
        ("Kex's AirPods Pro", "A2084")
    );
    s.installed = true;
    parse_line(&mut s, "Device disconnected: AA:BB");
    assert!(!s.connected && s.left == -1 && s.name.is_empty());
    assert!(s.installed, "what the probe found stays");
}

#[test]
fn every_mode_has_a_control_argument() {
    for (id, _, ctl) in MODES {
        assert_eq!(ctl, format!("noise:{id}"));
    }
}
