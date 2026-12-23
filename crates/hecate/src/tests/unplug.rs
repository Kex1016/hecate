//! Windows whose screen is unplugged. Every case ends with the same check: each window is on some
//! screen.

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle};

use super::client::ClientId;
use super::fixture::Fixture;
use crate::config::action::{Action, Edge};
use crate::wm::window::Maximized;
use crate::wm::{WindowExt, Wm};

const RED: [u8; 4] = [255, 0, 0, 255];

fn setup(toml: &str) -> (Fixture, ClientId, Output, Output) {
    let mut f = Fixture::with_toml(toml);
    let a = f.add_output("headless-1", (1920, 1080));
    let b = f.add_output("headless-2", (1280, 720));
    let id = f.add_client();
    (f, id, a, b)
}

fn window(f: &mut Fixture, id: ClientId, on: &Output, at: (i32, i32)) -> Window {
    f.hecate().hecate.wm.focused_output = Some(on.clone());
    f.map_window(id, (400, 300), RED, None);
    let w = f.windows().pop().unwrap();
    let loc = Wm::output_geometry(on).loc + Point::from(at);
    w.data().loc = loc;
    w
}

fn unplug(f: &mut Fixture, o: &Output) {
    f.hecate().hecate.remove_output(o);
    f.dispatch();
}

/// Where a window is asked to be.
fn rect(w: &Window) -> Rectangle<i32, Logical> {
    let size = w.toplevel_surface().with_pending_state(|s| s.size);
    Rectangle::new(w.data().loc, size.unwrap_or_else(|| w.geometry().size))
}

/// All of the window is on `o`, and it is in a workspace.
#[track_caller]
fn is_on(f: &mut Fixture, w: &Window, o: &Output) {
    let (r, screen) = (rect(w), Wm::output_geometry(o));
    assert!(screen.contains_rect(r), "{r:?} is not on {screen:?}");
    assert!(f.hecate().hecate.wm.workspace_of(w).is_some());
}

#[test]
fn windows_go_to_the_screen_that_is_left() {
    for toml in ["", "[workspaces]\nscope = \"per_output\"\ncount = 4"] {
        for gone in [0, 1] {
            let (mut f, id, a, b) = setup(toml);
            let (gone, left) = if gone == 0 { (a, b) } else { (b, a) };
            let shown = window(&mut f, id, &gone, (500, 200));
            let minimized = window(&mut f, id, &gone, (700, 300));
            f.hecate().do_action(Action::Minimize, Some(minimized.clone()));
            let stays = window(&mut f, id, &left, (100, 100));
            let before = rect(&stays);
            unplug(&mut f, &gone);
            is_on(&mut f, &shown, &left);
            is_on(&mut f, &minimized, &left);
            assert_eq!(rect(&stays), before);
        }
    }
}

/// A monitor that sleeps can look unplugged, so it gets its windows back.
#[test]
fn windows_go_home_when_their_screen_is_back() {
    let (mut f, id, a, b) = setup("");
    let left = window(&mut f, id, &b, (500, 200));
    let moved = window(&mut f, id, &b, (600, 250));
    let half = window(&mut f, id, &b, (700, 300));
    f.hecate().snap_to_edge(&half, Edge::Right);
    let before = [rect(&left), rect(&half)];
    unplug(&mut f, &b);
    is_on(&mut f, &half, &a);
    assert!(rect(&half).size.h > 720, "fills its half of the other screen");
    is_on(&mut f, &moved, &a);
    moved.data().loc = (10, 10).into();

    let b = f.add_output("headless-2", (1280, 720));
    f.dispatch();
    assert_eq!([rect(&left), rect(&half)], before);
    assert_eq!(moved.data().loc, (10, 10).into(), "moved since, so it stays");
    f.hecate().unsnap(&half);
    is_on(&mut f, &half, &b);
}

/// Every screen goes, then they come back in the other order, or another one comes instead.
#[test]
fn windows_wait_while_there_is_no_screen() {
    let (mut f, id, a, b) = setup("");
    let on_a = window(&mut f, id, &a, (100, 100));
    let on_b = window(&mut f, id, &b, (500, 200));
    unplug(&mut f, &a);
    is_on(&mut f, &on_a, &b);
    unplug(&mut f, &b);

    let other = f.add_output("headless-3", (1024, 768));
    f.dispatch();
    is_on(&mut f, &on_a, &other);
    is_on(&mut f, &on_b, &other);

    for (name, w, at) in [
        ("headless-2", &on_b, (500, 200)),
        ("headless-1", &on_a, (100, 100)),
    ] {
        let o = f.add_output(
            name,
            if name == "headless-1" {
                (1920, 1080)
            } else {
                (1280, 720)
            },
        );
        f.dispatch();
        is_on(&mut f, w, &o);
        assert_eq!(
            rect(w).loc,
            Wm::output_geometry(&o).loc + Point::from(at),
            "{name}"
        );
    }
}

/// Maximized on one screen, and the one it goes back to is unplugged.
#[test]
fn a_window_goes_back_to_a_screen_that_is_there() {
    let (mut f, id, a, b) = setup("");
    let w = window(&mut f, id, &b, (500, 200));
    let home = rect(&w);
    w.data().loc = (100, 100).into();
    f.hecate().set_maximized(&w, Maximized::Both);
    w.data().restore = Some(home);
    unplug(&mut f, &b);
    f.hecate().set_maximized(&w, Maximized::No);
    is_on(&mut f, &w, &a);
}

/// A window left on a virtual screen that is removed while a monitor is lit.
#[test]
fn a_virtual_screen_leaves_its_windows() {
    let (mut f, id, a, _) = setup("");
    f.hecate().hecate.virtual_outputs.manual_clock = true;
    let add = |f: &mut Fixture| {
        let request = hecate_ipc::Request::OutputVirtual(hecate_ipc::OutputVirtual::Add {
            name: "stream".into(),
            width: 1280,
            height: 720,
            refresh_mhz: 60_000,
        });
        f.hecate().ipc_request(request);
        f.dispatch();
        f.hecate().hecate.wm.output_by_name("stream").unwrap().clone()
    };
    let stream = add(&mut f);
    let w = window(&mut f, id, &stream, (500, 200));
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    f.hecate().virtual_output_remove("stream");
    f.dispatch();
    is_on(&mut f, &w, &a);
    let at = rect(&w);
    add(&mut f);
    f.add_output("headless-3", (800, 600));
    f.dispatch();
    assert_eq!(rect(&w), at, "a new stream doesn't take it back");
}
