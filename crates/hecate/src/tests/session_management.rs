//! xdg-session-management: an app's windows come back by name.

use smithay::utils::{Logical, Rectangle};
use wayland_client::Proxy;
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::ClientId;
use super::fixture::Fixture;
use crate::config::action::Edge;
use crate::protocols::session_management::client::xdg_session_manager_v1::{Reason, XdgSessionManagerV1};
use crate::protocols::session_management::client::xdg_session_v1::{Event, XdgSessionV1};
use crate::protocols::session_management::client::xdg_toplevel_session_v1::XdgToplevelSessionV1;
use crate::wm::WindowExt;
use crate::wm::window::Maximized;

const RED: [u8; 4] = [255, 0, 0, 255];
const PLACE: (i32, i32, i32, i32) = (100, 50, 900, 700);

fn setup() -> (Fixture, ClientId) {
    let mut f = Fixture::with_toml("[border]\nwidth = 0\n");
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    (f, id)
}

fn get(f: &mut Fixture, id: ClientId, reason: Reason, session: Option<&str>) -> XdgSessionV1 {
    let client = f.client(id);
    let manager: XdgSessionManagerV1 = client.state.bind();
    let session = manager.get_session(reason, session.map(str::to_owned), &client.qh, ());
    f.double_roundtrip(id);
    session
}

/// The events a session got, as `created`, `restored` or `replaced`.
fn events(f: &mut Fixture, id: ClientId, session: &XdgSessionV1) -> Vec<&'static str> {
    let events = &f.client(id).state.session_events;
    let mine = events.iter().filter(|(s, _)| s == session);
    mine.map(|(_, e)| match e {
        Event::Created { .. } => "created",
        Event::Restored => "restored",
        Event::Replaced => "replaced",
    })
    .collect()
}

fn session_id(f: &mut Fixture, id: ClientId, session: &XdgSessionV1) -> String {
    let events = &f.client(id).state.session_events;
    let id = events.iter().find_map(|(s, e)| match e {
        Event::Created { session_id } if s == session => Some(session_id.clone()),
        _ => None,
    });
    id.expect("a new session has an id")
}

/// Open a window under `name`.
fn open(
    f: &mut Fixture,
    id: ClientId,
    session: &XdgSessionV1,
    name: &str,
    restore: bool,
) -> (WlSurface, XdgToplevelSessionV1) {
    let client = f.client(id);
    let qh = client.qh.clone();
    let window = client.create_window();
    window.set_app_id("app");
    window.set_size(640, 480);
    let surface = window.surface.clone();
    let handle = if restore {
        session.restore_toplevel(&window.xdg_toplevel, name.into(), &qh, ())
    } else {
        session.add_toplevel(&window.xdg_toplevel, name.into(), &qh, ())
    };
    window.commit();
    f.double_roundtrip(id);
    f.ack_and_resize(id, &surface, RED);
    (surface, handle)
}

fn rect(f: &mut Fixture) -> Rectangle<i32, Logical> {
    let w = f.windows().pop().unwrap();
    f.hecate().hecate.wm.window_rect(&w)
}

fn put(f: &mut Fixture, id: ClientId, surface: &WlSurface) {
    let w = f.windows().pop().unwrap();
    let (x, y, width, h) = PLACE;
    let to = Rectangle::new((x, y).into(), (width, h).into());
    f.hecate().set_window_rect(&w, to);
    f.double_roundtrip(id);
    f.ack_and_resize(id, surface, RED);
    f.hecate().note_windows();
}

fn is_put(f: &mut Fixture) -> bool {
    let r = rect(f);
    (r.loc.x, r.loc.y, r.size.w, r.size.h) == PLACE
}

/// The error a client's connection ends with, if it does.
fn error(f: &mut Fixture, id: ClientId) -> Option<(String, u32)> {
    let mut client = f.detach_client(id);
    client.send_sync();
    for _ in 0..5 {
        f.dispatch();
        let _ = client
            .event_loop
            .dispatch(std::time::Duration::ZERO, &mut client.state);
    }
    let error = client.connection.protocol_error()?;
    Some((error.object_interface, error.code))
}

/// A session with one window, `main`, put at `PLACE`. Its app is gone.
fn left_behind(f: &mut Fixture, id: ClientId) -> String {
    let session = get(f, id, Reason::Launch, None);
    let name = session_id(f, id, &session);
    let (surface, _) = open(f, id, &session, "main", false);
    put(f, id, &surface);
    f.kill_client(id);
    name
}

#[test]
fn a_window_comes_back_by_its_name() {
    let (mut f, id) = setup();
    let session = left_behind(&mut f, id);
    assert!(f.windows().is_empty());

    let id = f.add_client();
    let again = get(&mut f, id, Reason::Launch, Some(&session));
    assert_eq!(events(&mut f, id, &again), ["restored"]);
    let (_, handle) = open(&mut f, id, &again, "main", true);
    assert!(is_put(&mut f));
    let restored = &f.client(id).state.toplevels_restored;
    assert_eq!(restored, &[(handle, 0)], "before the first configure");

    open(&mut f, id, &again, "other", true);
    assert_eq!(f.client(id).state.toplevels_restored.len(), 1, "never seen");
}

#[test]
fn another_new_window_starts_over_under_the_same_name() {
    let (mut f, id) = setup();
    let session = left_behind(&mut f, id);
    f.hecate().hecate.config.placement.remember = false;
    let id = f.add_client();
    let again = get(&mut f, id, Reason::Launch, Some(&session));
    open(&mut f, id, &again, "main", false);
    assert!(f.client(id).state.toplevels_restored.is_empty());
    assert!(!is_put(&mut f));
}

#[test]
fn an_unknown_session_is_a_new_one() {
    let (mut f, id) = setup();
    let session = get(&mut f, id, Reason::Launch, Some("nobody's"));
    assert_eq!(events(&mut f, id, &session), ["created"]);
    let new = session_id(&mut f, id, &session);
    assert_eq!(new.len(), 32);
    let other = get(&mut f, id, Reason::Launch, None);
    assert_ne!(session_id(&mut f, id, &other), new);
}

/// After a crash the window goes back to its workspace; a fresh start opens it in view.
#[test]
fn only_a_recovered_app_goes_back_to_its_workspace() {
    for (reason, index) in [
        (Reason::Launch, 1),
        (Reason::Recover, 4),
        (Reason::SessionRestore, 4),
    ] {
        let (mut f, id) = setup();
        let session = get(&mut f, id, Reason::Launch, None);
        let name = session_id(&mut f, id, &session);
        let (surface, _) = open(&mut f, id, &session, "main", false);
        put(&mut f, id, &surface);
        let w = f.windows().pop().unwrap();
        let wm = &mut f.hecate().hecate.wm;
        let out = wm.outputs().next().unwrap().clone();
        let ws = wm.workspace_at_index(&out, 4).unwrap();
        f.hecate().send_to_workspace(&w, ws);
        f.hecate().snap_to_edge(&w, Edge::Left);
        f.double_roundtrip(id);
        f.kill_client(id);

        let id = f.add_client();
        let session = get(&mut f, id, reason, Some(&name));
        let (surface, _) = open(&mut f, id, &session, "main", true);
        let w = f.windows().pop().unwrap();
        let wm = &f.hecate().hecate.wm;
        assert_eq!(wm.workspace_index(w.data().workspace), Some(index), "{reason:?}");
        assert_eq!(rect(&mut f), Rectangle::new((0, 0).into(), (960, 1080).into()));
        f.hecate().unsnap(&w);
        f.double_roundtrip(id);
        f.ack_and_resize(id, &surface, RED);
        assert!(is_put(&mut f), "its own place");
    }
}

#[test]
fn a_maximized_window_comes_back_maximized() {
    let (mut f, id) = setup();
    let session = get(&mut f, id, Reason::Launch, None);
    let name = session_id(&mut f, id, &session);
    let (surface, _) = open(&mut f, id, &session, "main", false);
    put(&mut f, id, &surface);
    let w = f.windows().pop().unwrap();
    f.hecate().set_maximized(&w, Maximized::Vertical);
    f.double_roundtrip(id);
    f.kill_client(id);

    let id = f.add_client();
    let session = get(&mut f, id, Reason::Launch, Some(&name));
    open(&mut f, id, &session, "main", true);
    let w = f.windows().pop().unwrap();
    assert_eq!(w.data().maximized, Maximized::Vertical);
    assert_eq!(rect(&mut f), Rectangle::new((100, 0).into(), (900, 1080).into()));
}

#[test]
fn a_second_client_takes_the_session_over() {
    let (mut f, id) = setup();
    let session = get(&mut f, id, Reason::Launch, None);
    let name = session_id(&mut f, id, &session);
    let (surface, _) = open(&mut f, id, &session, "main", false);
    put(&mut f, id, &surface);

    let other = f.add_client();
    let taken = get(&mut f, other, Reason::Launch, Some(&name));
    f.roundtrip(id);
    assert_eq!(events(&mut f, id, &session), ["created", "replaced"]);
    assert_eq!(events(&mut f, other, &taken), ["restored"]);
    // What the first one still says has no effect.
    session.remove_toplevel("main".into());
    session.remove();
    f.double_roundtrip(id);
    f.hecate().hecate.config.placement.remember = false;
    open(&mut f, other, &taken, "main", true);
    assert_eq!(f.client(other).state.toplevels_restored.len(), 1);
}

#[test]
fn what_an_app_removes_is_gone() {
    let (mut f, id) = setup();
    let session = get(&mut f, id, Reason::Launch, None);
    let name = session_id(&mut f, id, &session);
    let (surface, handle) = open(&mut f, id, &session, "a", false);
    put(&mut f, id, &surface);
    handle.rename("b".into());
    f.double_roundtrip(id);
    let known = |f: &mut Fixture, n: &str| {
        let memory = &f.hecate().hecate.window_memory.memory;
        memory.session_window(&name, n).is_some()
    };
    assert!(!known(&mut f, "a") && known(&mut f, "b"));
    // The handle isn't needed to keep the window up to date.
    handle.destroy();
    session.remove_toplevel("b".into());
    f.double_roundtrip(id);
    f.hecate().note_windows();
    assert!(!known(&mut f, "b"));

    open(&mut f, id, &session, "c", false);
    f.hecate().note_windows();
    assert!(known(&mut f, "c"));
    session.remove();
    f.double_roundtrip(id);
    f.hecate().note_windows();
    assert!(!known(&mut f, "c"));
}

#[test]
fn a_sandboxed_app_cant_use_another_apps_session() {
    let (mut f, id) = setup();
    let name = left_behind(&mut f, id);
    let inside = f.add_flatpak_client("org.example.App");
    let session = get(&mut f, inside, Reason::Launch, Some(&name));
    assert_eq!(events(&mut f, inside, &session), ["created"]);
    let its = session_id(&mut f, inside, &session);
    open(&mut f, inside, &session, "main", false);
    f.hecate().note_windows();

    let other = f.add_flatpak_client("org.example.Other");
    let theirs = get(&mut f, other, Reason::Launch, Some(&its));
    assert_eq!(events(&mut f, other, &theirs), ["created"]);
    f.roundtrip(inside);
    assert_eq!(events(&mut f, inside, &session), ["created"], "not replaced");
    f.kill_client(inside);
    let inside = f.add_flatpak_client("org.example.App");
    let again = get(&mut f, inside, Reason::Launch, Some(&its));
    assert_eq!(events(&mut f, inside, &again), ["restored"]);
}

#[test]
fn misuse_ends_the_client() {
    let session_error = |code| Some((XdgSessionV1::interface().name.to_owned(), code));
    let manager_error = |code| Some((XdgSessionManagerV1::interface().name.to_owned(), code));

    let (mut f, id) = setup();
    let session = get(&mut f, id, Reason::Launch, None);
    let name = session_id(&mut f, id, &session);
    let client = f.client(id);
    let manager: XdgSessionManagerV1 = client.state.bind();
    manager.get_session(Reason::Launch, Some(name), &client.qh, ());
    assert_eq!(error(&mut f, id), manager_error(1), "in_use");

    let id = f.add_client();
    let client = f.client(id);
    let manager: XdgSessionManagerV1 = client.state.bind();
    let msg = crate::protocols::session_management::client::xdg_session_manager_v1::Request::GetSession {
        reason: wayland_client::WEnum::Unknown(9),
        session_id: None,
    };
    let data = client.qh.make_data::<XdgSessionV1, ()>(());
    manager.send_constructor::<XdgSessionV1>(msg, data).unwrap();
    assert_eq!(error(&mut f, id), manager_error(3), "invalid_reason");

    let id = f.add_client();
    let session = get(&mut f, id, Reason::Launch, None);
    open(&mut f, id, &session, "a", false);
    let client = f.client(id);
    let qh = client.qh.clone();
    let window = client.create_window();
    session.add_toplevel(&window.xdg_toplevel, "a".into(), &qh, ());
    assert_eq!(error(&mut f, id), session_error(1), "name_in_use");

    let id = f.add_client();
    let session = get(&mut f, id, Reason::Launch, None);
    let surface = f.map_window(id, (300, 200), RED, Some("app"));
    let client = f.client(id);
    let qh = client.qh.clone();
    session.restore_toplevel(&client.window(&surface).xdg_toplevel, "a".into(), &qh, ());
    assert_eq!(error(&mut f, id), session_error(2), "already_mapped");

    let id = f.add_client();
    let session = get(&mut f, id, Reason::Launch, None);
    let other = get(&mut f, id, Reason::Launch, None);
    let (surface, _) = open(&mut f, id, &session, "a", false);
    let client = f.client(id);
    let qh = client.qh.clone();
    other.add_toplevel(&client.window(&surface).xdg_toplevel, "b".into(), &qh, ());
    assert_eq!(error(&mut f, id), session_error(4), "already_added");
}
