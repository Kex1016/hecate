//! The output state file: profiles per set of connected monitors, laid over `[outputs]`.

use hecate_ipc::{OutputProfiles, Payload, Reply, Request};
use serde_json::json;

use super::fixture::Fixture;

fn state_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("hecate-profiles-{}-{name}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fixture(dir: &std::path::Path) -> Fixture {
    // The config's value (what Nix writes) is only the default.
    Fixture::with_toml(&format!(
        "[output_state]\npath = \"{}\"\n[outputs.headless-1]\nscale = 1.0\n",
        dir.join("outputs.toml").display()
    ))
}

fn scale(f: &mut Fixture, name: &str) -> f64 {
    let o = f.hecate().hecate.wm.output_by_name(name).unwrap().clone();
    o.current_scale().fractional_scale()
}

fn profiles(f: &mut Fixture, req: OutputProfiles) -> hecate_ipc::OutputProfilesStatus {
    match f.hecate().ipc_request(Request::OutputProfiles(req)) {
        Some(Reply::Ok(Payload::OutputProfiles(s))) => s,
        other => panic!("{other:?}"),
    }
}

fn unplug(f: &mut Fixture, name: &str) {
    let crate::state::State { backend, hecate } = f.hecate();
    backend.headless().unplug(hecate, name);
    f.dispatch();
}

const ONE: &str = "hecate headless headless-1";

#[test]
fn a_saved_profile_follows_its_monitor_set() {
    let dir = state_dir("follow");
    let mut f = fixture(&dir);
    f.add_output("headless-1", (1920, 1080));
    f.dispatch();
    let st = profiles(&mut f, OutputProfiles::Status);
    assert_eq!(st.monitors, [ONE]);
    assert_eq!(st.connectors[ONE], "headless-1");
    assert!(!st.active);
    assert_eq!(scale(&mut f, "headless-1"), 1.0);

    // Orrery applies through wlr-output-management (a runtime override), then keeps it.
    f.hecate()
        .set_override("outputs.headless-1.scale", json!(2.0))
        .unwrap();
    assert_eq!(scale(&mut f, "headless-1"), 2.0);
    let st = profiles(&mut f, OutputProfiles::Save);
    assert!(st.active);
    assert_eq!(st.profiles.len(), 1);
    assert_eq!(st.profiles[0].outputs[ONE]["scale"], 2.0);
    assert_eq!(st.profiles[0].outputs[ONE]["mode"], "1920x1080@60.000");
    assert!(
        f.hecate().hecate.overrides.is_empty(),
        "the profile holds what the override did"
    );
    assert_eq!(scale(&mut f, "headless-1"), 2.0, "nothing moved");
    let text = std::fs::read_to_string(dir.join("outputs.toml")).unwrap();
    assert!(text.contains(ONE), "{text}");

    // A second monitor: a set with no profile, so the config's values.
    f.add_output("headless-2", (1920, 1080));
    f.dispatch();
    let st = profiles(&mut f, OutputProfiles::Status);
    assert_eq!(st.monitors.len(), 2);
    assert!(!st.active);
    assert_eq!(scale(&mut f, "headless-1"), 1.0);

    // Unplugged again: the profile is back.
    unplug(&mut f, "headless-2");
    assert!(profiles(&mut f, OutputProfiles::Status).active);
    assert_eq!(scale(&mut f, "headless-1"), 2.0);

    // `reset` goes back to the config and forgets it.
    let st = profiles(&mut f, OutputProfiles::Reset { monitors: None });
    assert!(!st.active);
    assert!(st.profiles.is_empty());
    assert_eq!(scale(&mut f, "headless-1"), 1.0);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_last_profile_is_in_force_from_the_first_frame() {
    let dir = state_dir("startup");
    let mut f = fixture(&dir);
    f.add_output("headless-1", (1920, 1080));
    f.dispatch();
    f.hecate()
        .set_override("outputs.headless-1.scale", json!(1.5))
        .unwrap();
    profiles(&mut f, OutputProfiles::Save);
    drop(f);

    // The next session: the output comes up at the saved scale, before any refresh ran.
    let mut f = fixture(&dir);
    assert_eq!(f.hecate().hecate.config.outputs["headless-1"].scale, Some(1.5));
    f.add_output("headless-1", (1920, 1080));
    assert_eq!(scale(&mut f, "headless-1"), 1.5);
    f.dispatch();
    assert_eq!(scale(&mut f, "headless-1"), 1.5);
    assert!(profiles(&mut f, OutputProfiles::Status).active);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn runtime_overrides_still_win_and_a_bad_file_is_reported() {
    let dir = state_dir("bad");
    std::fs::write(dir.join("outputs.toml"), "this is = not [toml").unwrap();
    let mut f = fixture(&dir);
    f.add_output("headless-1", (1920, 1080));
    f.dispatch();
    let st = profiles(&mut f, OutputProfiles::Status);
    assert!(st.error.as_deref().unwrap().contains("parsing"), "{st:?}");
    assert_eq!(scale(&mut f, "headless-1"), 1.0);

    // Saving writes a good file over it.
    f.hecate()
        .set_override("outputs.headless-1.scale", json!(2.0))
        .unwrap();
    let st = profiles(&mut f, OutputProfiles::Save);
    assert_eq!(st.error, None);
    // An override set after the save goes over the profile.
    f.hecate()
        .set_override("outputs.headless-1.scale", json!(3.0))
        .unwrap();
    assert_eq!(scale(&mut f, "headless-1"), 3.0);
    f.hecate()
        .unset_override(hecate_ipc::Unset::Path("outputs.headless-1.scale".into()))
        .unwrap();
    assert_eq!(scale(&mut f, "headless-1"), 2.0);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn off_means_no_file() {
    let mut f = Fixture::with_toml("[output_state]\nenable = false\n");
    f.add_output("headless-1", (1920, 1080));
    f.dispatch();
    assert_eq!(profiles(&mut f, OutputProfiles::Status).path, None);
    let r = f
        .hecate()
        .ipc_request(Request::OutputProfiles(OutputProfiles::Save));
    assert!(matches!(r, Some(Reply::Error(e)) if e.contains("off")));
}

/// A virtual output (remote play) is no monitor: adding it keeps the profile in force, so the
/// monitors don't fall back to the config's values under a stream, and `save` leaves it out.
#[test]
fn a_virtual_output_is_not_a_monitor() {
    let dir = state_dir("virtual");
    let mut f = fixture(&dir);
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    f.add_output("headless-1", (1920, 1080));
    f.dispatch();
    f.hecate()
        .set_override("outputs.headless-1.scale", json!(2.0))
        .unwrap();
    assert!(profiles(&mut f, OutputProfiles::Save).active);

    f.hecate()
        .virtual_output_add("stream", 1280, 720, 60_000)
        .unwrap();
    f.dispatch();
    let st = profiles(&mut f, OutputProfiles::Status);
    assert_eq!(st.monitors, [ONE]);
    assert!(st.active, "the monitor's profile stays in force");
    assert_eq!(scale(&mut f, "headless-1"), 2.0);

    let st = profiles(&mut f, OutputProfiles::Save);
    assert_eq!(st.profiles.len(), 1);
    assert_eq!(st.profiles[0].monitors, [ONE]);

    assert!(f.hecate().virtual_output_remove("stream"));
    f.dispatch();
    assert!(profiles(&mut f, OutputProfiles::Status).active);
    assert_eq!(scale(&mut f, "headless-1"), 2.0);
}
