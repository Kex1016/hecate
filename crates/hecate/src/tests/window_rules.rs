//! Window rules: every match field narrows the rule, every property reaches the window.

use smithay::reexports::wayland_protocols::xdg::toplevel_tag::v1::client::xdg_toplevel_tag_manager_v1::XdgToplevelTagManagerV1;

use super::fixture::Fixture;
use crate::wm::WindowExt as _;

const RED: [u8; 4] = [255, 0, 0, 255];

fn fixture(rule: &str) -> Fixture {
    let mut f = Fixture::with_toml(&format!("[[window_rules]]\n{rule}\n"));
    f.add_output("headless-1", (1920, 1080));
    f
}

#[test]
fn a_tag_rule_leaves_untagged_windows_alone() {
    let mut f = fixture("match = { tag = \"overlay\" }\nalways_on_top = true");
    let id = f.add_client();
    f.map_window(id, (100, 100), RED, Some("app"));
    assert!(!f.windows()[0].data().always_on_top);
}

#[test]
fn an_x11_rule_leaves_wayland_windows_alone() {
    let mut f = fixture("match = { is_x11 = true }\nalways_on_top = true");
    let id = f.add_client();
    f.map_window(id, (100, 100), RED, Some("app"));
    assert!(!f.windows()[0].data().always_on_top);
}

#[test]
fn a_tag_rule_follows_the_tag() {
    let mut f = fixture("match = { tag = \"over*\" }\nalways_on_top = true\nopacity = 0.5");
    let id = f.add_client();
    let tags: XdgToplevelTagManagerV1 = f.client(id).state.bind();

    // Set before the window is there.
    let window = f.client(id).state.create_window();
    let surface = window.surface.clone();
    tags.set_toplevel_tag(&window.xdg_toplevel, "overlay".into());
    window.commit();
    f.double_roundtrip(id);
    let window = f.client(id).window(&surface);
    window.attach_shm(100, 100, RED);
    window.ack_last_and_commit();
    f.double_roundtrip(id);
    assert!(f.windows()[0].data().always_on_top);

    // Set later, which changes what a rule sets while the window is up.
    let surface = f.map_window(id, (100, 100), RED, Some("app"));
    assert_eq!(f.windows()[1].data().rules.opacity, None);
    let toplevel = f.client(id).window(&surface).xdg_toplevel.clone();
    tags.set_toplevel_tag(&toplevel, "over there".into());
    f.double_roundtrip(id);
    assert_eq!(f.windows()[1].tag().as_deref(), Some("over there"));
    assert_eq!(f.windows()[1].data().rules.opacity, Some(0.5));
}

#[test]
fn an_x11_rule_matches_the_windows_of_the_x11_server() {
    let mut f = fixture("match = { is_x11 = true }\nalways_on_top = true");
    // The test's clients live in this process, so it plays xwayland-satellite.
    f.hecate().hecate.satellite_pids.add(std::process::id() as i32);
    let id = f.add_client();
    f.map_window(id, (100, 100), RED, Some("app"));
    assert!(f.windows()[0].data().always_on_top);
}

#[test]
fn a_rule_can_change_the_border_line_and_its_label() {
    let mut f = fixture("match = { app_id = \"app\" }\nborder = { style = \"double\", label = false }");
    let id = f.add_client();
    f.map_window(id, (100, 100), RED, Some("app"));
    let border = f.windows()[0].data().rules.border.clone().unwrap();
    assert_eq!(border.style, Some(crate::config::BorderLine::Double));
    assert_eq!(border.label, Some(false));
}
