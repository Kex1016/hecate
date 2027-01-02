//! wlr-output-power-management (DPMS from wlopm / a shell's idle handling).

use smithay::reexports::wayland_protocols_wlr::output_power_management::v1::client::zwlr_output_power_v1::Mode;

use super::fixture::Fixture;
use crate::config::action::Action;

#[test]
fn set_mode_powers_output_and_everyone_hears() {
    let mut f = Fixture::new();
    let output = f.add_output("headless-1", (1920, 1080));
    let a = f.add_client();
    let b = f.add_client();
    f.double_roundtrip(a);
    f.double_roundtrip(b);
    let oa = f.client(a).output("headless-1");
    let ob = f.client(b).output("headless-1");
    let ca = f.client(a).state.get_output_power(&oa);
    let cb = f.client(b).state.get_output_power(&ob);
    f.double_roundtrip(a);
    f.double_roundtrip(b);
    assert_eq!(
        f.client(a).state.power_status(&ca),
        (vec![Mode::On], false),
        "initial mode"
    );

    ca.set_mode(Mode::Off);
    f.double_roundtrip(a);
    f.double_roundtrip(b);
    assert!(f.hecate().hecate.output_state[&output].powered_off);
    assert_eq!(f.client(a).state.power_status(&ca).0.last(), Some(&Mode::Off));
    assert_eq!(
        f.client(b).state.power_status(&cb).0.last(),
        Some(&Mode::Off),
        "other clients notified"
    );

    // The compositor turning outputs on is reported too.
    f.hecate().do_action(Action::PowerOnOutputs, None);
    f.double_roundtrip(b);
    assert!(!f.hecate().hecate.output_state[&output].powered_off);
    assert_eq!(f.client(b).state.power_status(&cb).0.last(), Some(&Mode::On));
}

#[test]
fn power_off_action_is_reported() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.double_roundtrip(id);
    let o = f.client(id).output("headless-1");
    let c = f.client(id).state.get_output_power(&o);
    f.double_roundtrip(id);
    f.hecate().do_action(Action::PowerOffOutputs, None);
    f.double_roundtrip(id);
    assert_eq!(f.client(id).state.power_status(&c).0, vec![Mode::On, Mode::Off]);
    assert!(f.hecate().hecate.wake_outputs_on_input);
}

#[test]
fn removed_output_fails_control() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    f.add_output("headless-2", (1920, 1080));
    let id = f.add_client();
    f.double_roundtrip(id);
    let o = f.client(id).output("headless-2");
    let c = f.client(id).state.get_output_power(&o);
    f.double_roundtrip(id);
    f.hecate()
        .set_override("outputs.headless-2.enable", serde_json::json!(false))
        .unwrap();
    f.double_roundtrip(id);
    assert!(
        f.client(id).state.power_status(&c).1,
        "failed after the output went away"
    );
}

/// The `notify_activity` action (the shell's pad service): outputs turned off for idle come
/// back on, as with any input.
#[test]
fn notify_activity_wakes_outputs_turned_off() {
    let mut f = Fixture::new();
    let output = f.add_output("headless-1", (1920, 1080));
    f.hecate().do_action(Action::PowerOffOutputs, None);
    assert!(f.hecate().hecate.output_state[&output].powered_off);
    let reply = f.hecate().ipc_request(hecate_ipc::Request::Action {
        action: serde_json::json!("notify_activity"),
        target: None,
    });
    assert!(matches!(reply, Some(hecate_ipc::Reply::Ok(_))), "{reply:?}");
    assert!(!f.hecate().hecate.output_state[&output].powered_off);
    assert!(!f.hecate().hecate.wake_outputs_on_input);
    // Outputs that are on stay on.
    f.hecate().do_action(Action::NotifyActivity, None);
    assert!(!f.hecate().hecate.output_state[&output].powered_off);
}

fn lit(f: &mut Fixture) -> Vec<String> {
    let mut names: Vec<String> = f.hecate().hecate.wm.outputs().map(|o| o.name()).collect();
    names.sort();
    names
}

fn enable(f: &mut Fixture, name: &str, on: bool) {
    f.hecate()
        .set_override(&format!("outputs.{name}.enable"), serde_json::json!(on))
        .unwrap();
    f.dispatch();
}

/// A laptop whose panel is off in the config, undocked: the config never leaves no output (CA2).
#[test]
fn the_last_connected_output_stays_on_whatever_the_config_says() {
    let mut f = Fixture::with_toml("[outputs.headless-1]\nenable = false\n");
    f.add_output("headless-1", (1920, 1080));
    assert_eq!(lit(&mut f), ["headless-1"], "started without the dock");

    // docked: what the config says goes
    f.add_output("headless-2", (1920, 1080));
    f.dispatch();
    assert_eq!(lit(&mut f), ["headless-2"]);

    // undocked, and docked again
    let unplug = |f: &mut Fixture, name: &str| {
        let s = f.hecate();
        s.backend.headless().unplug(&mut s.hecate, name);
        f.dispatch();
    };
    unplug(&mut f, "headless-2");
    assert_eq!(lit(&mut f), ["headless-1"]);
    f.add_output("headless-2", (1920, 1080));
    f.dispatch();
    assert_eq!(lit(&mut f), ["headless-2"]);
}

#[test]
fn switching_every_output_off_keeps_the_one_that_was_on() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    f.add_output("headless-2", (1920, 1080));
    enable(&mut f, "headless-1", false);
    assert_eq!(lit(&mut f), ["headless-2"]);
    enable(&mut f, "headless-2", false);
    assert_eq!(lit(&mut f), ["headless-2"]);
    enable(&mut f, "headless-1", true);
    assert_eq!(lit(&mut f), ["headless-1"]);
}

/// A stream's output counts as one that is on, until it goes.
#[test]
fn a_virtual_output_lets_the_monitor_be_switched_off_while_it_lasts() {
    let mut f = Fixture::new();
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    f.add_output("headless-1", (1920, 1080));
    f.hecate()
        .virtual_output_add("stream", 1280, 720, 60_000)
        .unwrap();
    enable(&mut f, "headless-1", false);
    assert_eq!(lit(&mut f), ["stream"]);
    assert!(f.hecate().virtual_output_remove("stream"));
    f.dispatch();
    assert_eq!(lit(&mut f), ["headless-1"]);
}
