//! Windows open where they were (`wm/placement.rs`).

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{Logical, Rectangle};
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::ClientId;
use super::fixture::Fixture;
use crate::wm::placement::memory::{Memory, WindowState};
use crate::wm::window::Maximized;
use crate::wm::{WindowExt, Wm};

const RED: [u8; 4] = [255, 0, 0, 255];
const BARE: &str = "[border]\nwidth = 0\n";

fn setup(toml: &str) -> (Fixture, ClientId) {
    let mut f = Fixture::with_toml(&format!("{BARE}{toml}"));
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    (f, id)
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
    Rectangle::new((x, y).into(), (w, h).into())
}

/// Open a window that draws itself at the size it is told, or at 640x480.
fn open(f: &mut Fixture, id: ClientId, app: &str, title: &str) -> (WlSurface, Window) {
    open_with(f, id, app, title, |_| ())
}

fn open_with(
    f: &mut Fixture,
    id: ClientId,
    app: &str,
    title: &str,
    prepare: impl FnOnce(&mut super::client::Window),
) -> (WlSurface, Window) {
    let window = f.client(id).create_window();
    window.set_app_id(app);
    window.xdg_toplevel.set_title(title.to_owned());
    let surface = window.surface.clone();
    window.set_size(640, 480);
    prepare(window);
    window.commit();
    f.double_roundtrip(id);
    f.ack_and_resize(id, &surface, RED);
    let window = f.windows().pop().unwrap();
    (surface, window)
}

fn close(f: &mut Fixture, id: ClientId, surface: &WlSurface) {
    let window = f.client(id).window(surface);
    window.xdg_toplevel.destroy();
    window.xdg_surface.destroy();
    window.surface.destroy();
    f.double_roundtrip(id);
}

fn put(f: &mut Fixture, id: ClientId, surface: &WlSurface, w: &Window, to: Rectangle<i32, Logical>) {
    f.hecate().set_window_rect(w, to);
    f.double_roundtrip(id);
    f.ack_and_resize(id, surface, RED);
    assert_eq!(at(f, w), to);
}

fn at(f: &mut Fixture, w: &Window) -> Rectangle<i32, Logical> {
    f.hecate().hecate.wm.window_rect(w)
}

/// Keep what is remembered, and start over with it.
fn relogin(f: &mut Fixture, toml: &str) -> (Fixture, ClientId) {
    f.hecate().note_windows();
    let memory: Memory = f.hecate().hecate.window_memory.memory.clone();
    let (mut f, id) = setup(toml);
    f.hecate().hecate.window_memory.start_from(memory);
    (f, id)
}

#[test]
fn an_app_opens_where_and_as_large_as_it_was() {
    let (mut f, id) = setup("");
    let (surface, w) = open(&mut f, id, "app", "one");
    assert_eq!(
        at(&mut f, &w),
        rect(640, 300, 640, 480),
        "centred, the first time"
    );
    put(&mut f, id, &surface, &w, rect(100, 50, 900, 700));
    close(&mut f, id, &surface);
    assert!(f.windows().is_empty());

    let (surface, w) = open(&mut f, id, "app", "another title");
    assert_eq!(at(&mut f, &w), rect(100, 50, 900, 700));
    let (_, other) = open(&mut f, id, "other", "one");
    assert_eq!(at(&mut f, &other).size, (640, 480).into(), "another app");
    close(&mut f, id, &surface);

    let (mut f, id) = relogin(&mut f, "");
    let (_, w) = open(&mut f, id, "app", "one");
    assert_eq!(at(&mut f, &w), rect(100, 50, 900, 700), "after a login too");
}

#[test]
fn nothing_is_remembered_with_the_setting_off() {
    let (mut f, id) = setup("[placement]\nremember = false\n");
    let (surface, w) = open(&mut f, id, "app", "one");
    put(&mut f, id, &surface, &w, rect(100, 50, 900, 700));
    close(&mut f, id, &surface);
    let (_, w) = open(&mut f, id, "app", "one");
    assert_eq!(at(&mut f, &w), rect(640, 300, 640, 480));
}

#[test]
fn a_window_nobody_moved_leaves_nothing() {
    let (mut f, id) = setup("");
    let (surface, _) = open(&mut f, id, "app", "one");
    close(&mut f, id, &surface);
    f.hecate().note_windows();
    let place = f.hecate().hecate.window_memory.memory.clone();
    assert!(!format!("{place:?}").contains("app"), "{place:?}");
}

/// Any app can say it is another one.
#[test]
fn a_sandboxed_app_has_its_own_places() {
    let (mut f, id) = setup("");
    let (surface, w) = open(&mut f, id, "browser", "one");
    put(&mut f, id, &surface, &w, rect(100, 50, 900, 700));
    close(&mut f, id, &surface);

    let inside = f.add_flatpak_client("org.example.App");
    let (surface, w) = open(&mut f, inside, "browser", "one");
    assert_eq!(at(&mut f, &w).size, (640, 480).into(), "not the browser's");
    put(&mut f, inside, &surface, &w, rect(300, 200, 500, 400));
    close(&mut f, inside, &surface);

    let (_, w) = open(&mut f, id, "browser", "one");
    assert_eq!(at(&mut f, &w), rect(100, 50, 900, 700));
    let (_, w) = open(&mut f, inside, "browser", "one");
    assert_eq!(at(&mut f, &w), rect(300, 200, 500, 400));
}

#[test]
fn more_windows_of_an_app_dont_cover_each_other() {
    let (mut f, id) = setup("");
    let (surface, w) = open(&mut f, id, "app", "one");
    put(&mut f, id, &surface, &w, rect(100, 50, 900, 700));
    close(&mut f, id, &surface);

    let (first, w) = open(&mut f, id, "app", "one");
    assert_eq!(at(&mut f, &w), rect(100, 50, 900, 700));
    let (second, w) = open(&mut f, id, "app", "one");
    assert_eq!(at(&mut f, &w), rect(140, 90, 900, 700), "aside");
    let (_, w) = open(&mut f, id, "app", "two");
    assert_eq!(at(&mut f, &w).size, (640, 480).into(), "another kind of window");
    close(&mut f, id, &second);
    close(&mut f, id, &first);
    let (_, w) = open(&mut f, id, "app", "one");
    assert_eq!(at(&mut f, &w).loc, (100, 50).into(), "the step aside isn't kept");
}

#[test]
fn a_splash_screen_doesnt_take_the_apps_place() {
    let (mut f, id) = setup("");
    let (surface, w) = open(&mut f, id, "app", "main");
    put(&mut f, id, &surface, &w, rect(100, 50, 900, 700));
    close(&mut f, id, &surface);

    let (splash, w) = open_with(&mut f, id, "app", "splash", |w| {
        w.xdg_toplevel.set_min_size(640, 480);
        w.xdg_toplevel.set_max_size(640, 480);
    });
    assert_eq!(at(&mut f, &w), rect(640, 300, 640, 480));
    let (_, w) = open(&mut f, id, "app", "a document");
    assert_eq!(at(&mut f, &w), rect(100, 50, 900, 700), "the first real window");
    close(&mut f, id, &splash);
}

#[test]
fn window_rules_win() {
    let rules = "[[window_rules]]\nmatch = { app_id = \"app\" }\nposition = [7, 9]\n";
    let (mut f, id) = setup(rules);
    let (surface, w) = open(&mut f, id, "app", "one");
    put(&mut f, id, &surface, &w, rect(100, 50, 900, 700));
    close(&mut f, id, &surface);
    let (_, w) = open(&mut f, id, "app", "one");
    assert_eq!(at(&mut f, &w), rect(7, 9, 900, 700), "the size isn't in the rule");
}

#[test]
fn a_maximized_window_goes_back_to_its_own_place() {
    let (mut f, id) = setup("");
    let (surface, w) = open(&mut f, id, "app", "one");
    put(&mut f, id, &surface, &w, rect(100, 50, 900, 700));
    f.hecate().set_maximized(&w, Maximized::Both);
    f.double_roundtrip(id);
    f.ack_and_resize(id, &surface, RED);
    close(&mut f, id, &surface);

    let (surface, w) = open_with(&mut f, id, "app", "one", |w| w.xdg_toplevel.set_maximized());
    assert_eq!(at(&mut f, &w).size, (1920, 1080).into(), "the app asked for it");
    f.hecate().set_maximized(&w, Maximized::No);
    f.double_roundtrip(id);
    f.ack_and_resize(id, &surface, RED);
    assert_eq!(at(&mut f, &w), rect(100, 50, 900, 700));
}

#[test]
fn a_smaller_screen_gets_it_whole() {
    let (mut f, id) = setup("");
    let (surface, w) = open(&mut f, id, "app", "one");
    put(&mut f, id, &surface, &w, rect(820, 280, 1100, 800));
    close(&mut f, id, &surface);
    f.hecate().note_windows();
    let memory = f.hecate().hecate.window_memory.memory.clone();

    let mut f = Fixture::with_toml(BARE);
    f.hecate().hecate.window_memory.start_from(memory);
    f.add_output("headless-1", (1280, 720));
    let id = f.add_client();
    let (_, w) = open(&mut f, id, "app", "one");
    assert_eq!(at(&mut f, &w), rect(180, 0, 1100, 720));
}

/// The windows of a monitor that goes away are moved, but not by the user.
#[test]
fn an_unplugged_monitor_changes_nothing() {
    let (mut f, id) = setup("");
    let second = f.add_output("headless-2", (1280, 720));
    let (surface, w) = open(&mut f, id, "app", "one");
    put(&mut f, id, &surface, &w, rect(1920 + 300, 200, 800, 500));
    f.hecate().remember_place(&w);
    f.hecate().hecate.remove_output(&second);
    f.double_roundtrip(id);
    f.ack_and_resize(id, &surface, RED);
    assert!(at(&mut f, &w).loc.x < 1920, "on the monitor that is left");
    let (state, own) = f.hecate().window_state(&w).unwrap();
    assert!(!own);
    assert_eq!(state.output.as_deref(), Some("headless-2"));
    assert_eq!(state.place.unwrap().rect, [300, 200, 800, 500]);
    close(&mut f, id, &surface);
    let (_, w) = open(&mut f, id, "app", "one");
    assert_eq!(
        at(&mut f, &w),
        rect(450, 300, 800, 500),
        "the same spot as on that monitor"
    );
}

fn output(f: &mut Fixture, name: &str) -> Output {
    f.hecate().hecate.wm.output_by_name(name).unwrap().clone()
}

/// What the shell does after a login: ask, then open the apps.
fn ask(f: &mut Fixture) -> Vec<String> {
    let windows = f.hecate().last_session();
    windows.into_iter().map(|w| w.app_id).collect()
}

fn two_monitors(toml: &str) -> (Fixture, ClientId) {
    let (mut f, id) = setup(&format!("[workspaces]\nscope = \"per_output\"\n{toml}"));
    f.add_output("headless-2", (1280, 720));
    (f, id)
}

#[test]
fn reopened_apps_go_back_to_their_monitor_and_workspace() {
    let (mut f, id) = two_monitors("");
    let (a, w) = open(&mut f, id, "a", "a");
    put(&mut f, id, &a, &w, rect(1920 + 300, 100, 800, 500));
    let second = output(&mut f, "headless-2");
    let ws = f.hecate().hecate.wm.workspace_at_index(&second, 3).unwrap();
    f.hecate().send_to_workspace(&w, ws);
    let (_, w) = open(&mut f, id, "b", "b");
    f.hecate().set_minimized(&w, true);
    let (_, w) = open(&mut f, id, "c", "c");
    f.hecate().set_maximized(&w, Maximized::Both);
    f.double_roundtrip(id);

    f.hecate().note_windows();
    let memory = f.hecate().hecate.window_memory.memory.clone();
    let (mut f, id) = two_monitors("");
    f.hecate().hecate.window_memory.start_from(memory);
    let mut apps = ask(&mut f);
    apps.sort();
    assert_eq!(apps, ["a", "b", "c"]);
    assert!(ask(&mut f).is_empty(), "once");

    let (_, w) = open(&mut f, id, "a", "a");
    assert_eq!(at(&mut f, &w), rect(1920 + 300, 100, 800, 500));
    let wm = &f.hecate().hecate.wm;
    let ws = wm.workspace_of(&w).unwrap();
    assert_eq!(ws.output.as_deref(), Some("headless-2"));
    assert_eq!(wm.workspace_index(ws.id), Some(3));
    assert!(!wm.is_workspace_active(ws.id), "out of view, as it was");
    let (_, w) = open(&mut f, id, "b", "b");
    assert!(w.data().minimized);
    let (_, w) = open(&mut f, id, "c", "c");
    assert_eq!(w.data().maximized, Maximized::Both);
    assert_eq!(at(&mut f, &w), rect(0, 0, 1920, 1080));
    let (_, w) = open(&mut f, id, "a", "a");
    assert_eq!(at(&mut f, &w).loc.x / 1920, 0, "a second one is a new window");
}

#[test]
fn without_reopening_an_app_opens_on_the_workspace_in_view() {
    let (mut f, id) = setup("");
    let (_, w) = open(&mut f, id, "a", "a");
    let out = output(&mut f, "headless-1");
    let ws = f.hecate().hecate.wm.workspace_at_index(&out, 3).unwrap();
    f.hecate().send_to_workspace(&w, ws);
    let (mut f, id) = relogin(&mut f, "");
    let (_, w) = open(&mut f, id, "a", "a");
    let wm = &f.hecate().hecate.wm;
    assert!(wm.is_workspace_active(wm.workspace_of(&w).unwrap().id));
}

/// Windows come back in any order, and `auto` workspaces only exist while something is on them.
#[test]
fn reopened_apps_share_a_workspace_only_as_before() {
    let auto = "[workspaces]\nkind = \"auto\"\n";
    let (mut f, id) = setup(auto);
    let out = output(&mut f, "headless-1");
    for (i, app) in ["one", "two", "three", "also three"].into_iter().enumerate() {
        let (_, w) = open(&mut f, id, app, app);
        let ws = f
            .hecate()
            .hecate
            .wm
            .workspace_at_index(&out, i.min(2) + 1)
            .unwrap();
        f.hecate().send_to_workspace(&w, ws);
    }
    let index = |f: &mut Fixture, app: &str| {
        let wm = &f.hecate().hecate.wm;
        let w = wm.all_windows().find(|w| w.app_id() == app).unwrap();
        wm.workspace_index(w.data().workspace).unwrap()
    };
    assert_eq!(["one", "two", "three"].map(|a| index(&mut f, a)), [1, 2, 3]);

    let (mut f, id) = relogin(&mut f, auto);
    assert_eq!(ask(&mut f).len(), 4);
    for app in ["three", "one", "also three", "two"] {
        open(&mut f, id, app, app);
    }
    let now = ["one", "two", "three", "also three"].map(|a| index(&mut f, a));
    assert_eq!(now, [1, 2, 3, 3]);
}

#[test]
fn what_a_shutdown_closes_was_still_open() {
    use std::time::Duration;
    let (mut f, id) = setup("");
    let (a, _) = open(&mut f, id, "a", "a");
    let (b, _) = open(&mut f, id, "b", "b");
    let (c, _) = open(&mut f, id, "c", "c");
    f.hecate().note_windows();
    let last = |f: &mut Fixture| -> Vec<String> {
        f.hecate().note_windows();
        let last = &f.hecate().hecate.window_memory.memory.last;
        last.windows.iter().map(|w| w.app_id.clone()).collect()
    };
    close(&mut f, id, &a);
    assert_eq!(last(&mut f), ["b", "c", "a"], "it may be the shutdown");
    f.hecate().pass_time(Duration::from_secs(16));
    assert_eq!(last(&mut f), ["b", "c"], "it wasn't");
    close(&mut f, id, &b);
    f.hecate().pass_time(Duration::from_secs(5));
    // The session menu closes every window, then ends the session.
    close(&mut f, id, &c);
    f.hecate().note_logout();
    assert_eq!(last(&mut f), ["c"], "not what was closed before the logout");
}

#[test]
fn apps_that_bring_the_session_down_arent_opened_again() {
    use std::time::Duration;
    let (mut f, id) = setup("");
    open(&mut f, id, "a", "a");
    let (mut f, _) = relogin(&mut f, "");
    assert_eq!(ask(&mut f), ["a"]);
    let crashed = f.hecate().hecate.window_memory.memory.clone();
    let (mut g, _) = setup("");
    g.hecate().hecate.window_memory.start_from(crashed);
    assert!(ask(&mut g).is_empty());

    f.hecate().pass_time(Duration::from_secs(31));
    let (mut f, _) = relogin(&mut f, "");
    assert_eq!(ask(&mut f), ["a"], "it went well for a while");
    f.hecate().pass_time(Duration::from_secs(121));
    let (mut f, _) = relogin(&mut f, "");
    assert!(ask(&mut f).is_empty(), "it never came back");
}

#[test]
fn only_a_shell_that_starts_with_the_session_is_told() {
    let (mut f, id) = setup("");
    open(&mut f, id, "a", "a");
    let (mut f, _) = relogin(&mut f, "");
    f.hecate().pass_time(std::time::Duration::from_secs(121));
    assert!(ask(&mut f).is_empty());
}

#[test]
fn the_file_has_no_title() {
    let (mut f, id) = setup("");
    let (surface, w) = open(&mut f, id, "app", "Dear diary");
    put(&mut f, id, &surface, &w, rect(100, 50, 900, 700));
    f.hecate().remember_place(&w);
    f.hecate().note_windows();
    let body = f.hecate().hecate.window_memory.memory.body();
    let body = String::from_utf8(body).unwrap();
    assert!(body.contains("\"app\""), "{body}");
    assert!(!body.contains("diary"), "{body}");
    assert_ne!(f.hecate().window_state(&w).unwrap().0, WindowState::default());
    assert!(
        f.hecate()
            .hecate
            .wm
            .outputs()
            .all(|o| Wm::output_geometry(o).loc.x == 0)
    );
}

#[test]
fn the_shell_is_told_over_ipc() {
    use hecate_ipc::{LastWindow, Payload, Reply, Request};
    let (mut f, id) = setup("");
    open(&mut f, id, "a", "a");
    let (mut f, _) = relogin(&mut f, "");
    f.hecate().hecate.config.autostart = vec![vec!["foot".into(), "htop".into()]];
    let reply = f.hecate().ipc_request(Request::LastSession).unwrap();
    let Reply::Ok(payload) = &reply else {
        panic!("{reply:?}");
    };
    let window = LastWindow {
        app_id: "a".into(),
        sandbox_app_id: None,
    };
    let told = Payload::LastSession {
        last_session: vec![window],
        autostart: vec![vec!["foot".into(), "htop".into()]],
    };
    assert_eq!(*payload, told);
    let line = serde_json::to_string(payload).unwrap();
    assert_eq!(serde_json::from_str::<Payload>(&line).unwrap(), told, "{line}");
}

/// It opens over its window, wherever a window of the app was.
#[test]
fn a_dialog_has_no_place_of_its_own() {
    let (mut f, id) = setup("");
    let (surface, w) = open(&mut f, id, "app", "one");
    put(&mut f, id, &surface, &w, rect(100, 50, 900, 700));
    let top = f.client(id).window(&surface).xdg_toplevel.clone();
    let dialog = |f: &mut Fixture| open_with(f, id, "app", "sure?", |w| w.set_parent(Some(&top)));
    let (sheet, w) = dialog(&mut f);
    let centred = rect(230, 160, 640, 480);
    assert_eq!(at(&mut f, &w), centred);
    put(&mut f, id, &sheet, &w, rect(0, 0, 500, 300));
    close(&mut f, id, &sheet);
    let (_, w) = dialog(&mut f);
    assert_eq!(at(&mut f, &w), centred);
}

/// Dragged by an edge: remembered at the size the app ends up with, without waiting for it to
/// close.
#[test]
fn a_resize_counts_once_the_app_has_its_last_size() {
    use crate::config::keys::BTN_LEFT;
    use crate::wm::window::ResizeEdge;
    use smithay::backend::input::{ButtonState, InputTime};
    let (mut f, id) = setup("");
    let (surface, w) = open(&mut f, id, "app", "one");
    let known = |f: &mut Fixture| {
        let memory = &f.hecate().hecate.window_memory.memory;
        memory.place("app", "", true).map(|p| p.rect)
    };
    f.hecate().warp_pointer((1270., 770.).into());
    f.hecate()
        .pointer_button(BTN_LEFT, ButtonState::Pressed, InputTime::now());
    f.hecate()
        .start_interactive_resize(&w, ResizeEdge::BottomRight, None);
    f.hecate()
        .pointer_motion((60., 40.).into(), (60., 40.).into(), InputTime::now());
    f.double_roundtrip(id);
    f.hecate()
        .pointer_button(BTN_LEFT, ButtonState::Released, InputTime::now());
    f.double_roundtrip(id);
    assert_eq!(known(&mut f), None, "the app still has its old size");
    f.ack_and_resize(id, &surface, RED);
    assert_eq!(known(&mut f), Some([640, 300, 700, 520]));
}
