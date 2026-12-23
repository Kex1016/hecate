//! Windows whose screen is unplugged. Every case ends with the same check: each window is on some
//! screen.

use smithay::backend::input::{InputTime, KeyState};
use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle};

use super::client::ClientId;
use super::fixture::Fixture;
use crate::config::action::{Action, Edge, WorkspaceRef};
use crate::wm::window::Maximized;
use crate::wm::{WindowExt, Wm};

const RED: [u8; 4] = [255, 0, 0, 255];
const BTN_LEFT: u32 = 0x110;
const SHIFT: u32 = 42 + 8;
const PAGE_DOWN: u32 = 109 + 8;

/// Both workspace scopes.
const SCOPES: [&str; 2] = ["", "[workspaces]\nscope = \"per_output\"\ncount = 4\n"];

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
    let wm = &f.hecate().hecate.wm;
    let minimized = w.data().minimized;
    let lists = wm.workspaces.iter().flat_map(|ws| {
        let shown = ws.windows.iter().map(|w| (w, false));
        shown
            .chain(ws.minimized.iter().map(|w| (w, true)))
            .map(|(w, min)| (w, min, ws.output.clone()))
    });
    let found: Vec<_> = lists
        .filter(|(x, ..)| *x == w)
        .map(|(_, min, on)| (min, on))
        .collect();
    let owner = (wm.scope == crate::config::WorkspaceScope::PerOutput).then(|| o.name());
    assert_eq!(
        found,
        [(minimized, owner)],
        "in one list of one workspace of that screen"
    );
}

#[test]
fn windows_go_to_the_screen_that_is_left() {
    for toml in SCOPES {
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
    for toml in SCOPES {
        let (mut f, id, a, b) = setup(toml);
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
}

/// Every screen goes, then they come back in the other order, or another one comes instead.
#[test]
fn windows_wait_while_there_is_no_screen() {
    for toml in SCOPES {
        let (mut f, id, a, b) = setup(toml);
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

/// Another monitor in the same port: home is there, but smaller.
#[test]
fn home_on_a_smaller_monitor_is_in_view() {
    for toml in SCOPES {
        for maximized in [false, true] {
            let mut f = Fixture::with_toml(toml);
            f.add_output("headless-1", (1920, 1080));
            let big = f.add_output("headless-2", (3840, 2160));
            let id = f.add_client();
            let w = window(&mut f, id, &big, (2700, 1600));
            if maximized {
                f.hecate().set_maximized(&w, Maximized::Both);
            }
            unplug(&mut f, &big);
            let small = f.add_output("headless-2", (1024, 768));
            f.dispatch();
            is_on(&mut f, &w, &small);
            f.hecate().set_maximized(&w, Maximized::No);
            is_on(&mut f, &w, &small);
        }
    }
}

/// What fills the screen fills the next one, and what is minimized stays so.
#[test]
fn fitted_and_minimized_windows_stay_what_they_are() {
    for toml in SCOPES {
        let (mut f, id, a, b) = setup(toml);
        let full = window(&mut f, id, &a, (100, 100));
        f.hecate().set_fullscreen(&full, true, None);
        let max = window(&mut f, id, &a, (200, 100));
        f.hecate().set_maximized(&max, Maximized::Both);
        let minimized = window(&mut f, id, &a, (300, 100));
        f.hecate().set_minimized(&minimized, true);
        unplug(&mut f, &a);
        for w in [&full, &max, &minimized] {
            is_on(&mut f, w, &b);
        }
        assert_eq!(rect(&full), Wm::output_geometry(&b));
        assert!(rect(&max).size.w > 1200);
        f.hecate().set_minimized(&minimized, false);
        is_on(&mut f, &minimized, &b);

        let a = f.add_output("headless-1", (1920, 1080));
        f.dispatch();
        for w in [&full, &max, &minimized] {
            is_on(&mut f, w, &a);
        }
        assert_eq!(rect(&full), Wm::output_geometry(&a));
    }
}

/// The workspaces change sides while a monitor is away.
#[test]
fn a_new_workspace_scope_keeps_the_way_home() {
    for (before, after) in [(0, 1), (1, 0)] {
        let (mut f, id, _, b) = setup(SCOPES[before]);
        let w = window(&mut f, id, &b, (500, 200));
        unplug(&mut f, &b);
        f.hecate().apply_config(toml::from_str(SCOPES[after]).unwrap());
        f.dispatch();
        let b = f.add_output("headless-2", (1280, 720));
        f.dispatch();
        is_on(&mut f, &w, &b);
    }
}

/// Every workspace is made anew, and each window is still on its screen, shown there.
#[test]
fn a_new_workspace_scope_hides_no_window() {
    for (before, after) in [(0, 1), (1, 0)] {
        let (mut f, id, a, b) = setup(SCOPES[before]);
        for o in [&a, &b] {
            f.hecate().hecate.wm.focused_output = Some(o.clone());
            f.hecate()
                .do_action(Action::Workspace(WorkspaceRef::Index(2)), None);
        }
        let left = window(&mut f, id, &a, (100, 100));
        let right = window(&mut f, id, &b, (500, 200));
        let minimized = window(&mut f, id, &b, (600, 300));
        f.hecate().set_minimized(&minimized, true);
        f.hecate().apply_config(toml::from_str(SCOPES[after]).unwrap());
        for (w, o) in [(&left, &a), (&right, &b), (&minimized, &b)] {
            is_on(&mut f, w, o);
        }
        for (w, o) in [(&left, &a), (&right, &b)] {
            assert!(f.hecate().hecate.wm.windows_on_output(o).contains(w), "not shown");
        }
    }
}

/// The scope changes while there is no screen at all.
#[test]
fn a_new_workspace_scope_waits_for_a_screen() {
    for (before, after) in [(0, 1), (1, 0)] {
        for name in ["headless-2", "headless-3"] {
            let (mut f, id, a, b) = setup(SCOPES[before]);
            let on_a = window(&mut f, id, &a, (100, 100));
            let on_b = window(&mut f, id, &b, (500, 200));
            f.hecate().set_minimized(&on_b, true);
            unplug(&mut f, &a);
            unplug(&mut f, &b);
            f.hecate().apply_config(toml::from_str(SCOPES[after]).unwrap());
            f.dispatch();
            let o = f.add_output(name, (1280, 720));
            f.dispatch();
            is_on(&mut f, &on_a, &o);
            is_on(&mut f, &on_b, &o);
        }
    }
}

/// Fewer workspaces: what was in the others goes to the last one, minimized or not.
#[test]
fn fewer_workspaces_keep_minimized_windows_minimized() {
    let (mut f, id, a, _) = setup("[workspaces]\ncount = 4\n");
    let w = window(&mut f, id, &a, (100, 100));
    f.hecate()
        .do_action(Action::MoveToWorkspace(WorkspaceRef::Index(4)), Some(w.clone()));
    f.hecate().set_minimized(&w, true);
    f.hecate()
        .apply_config(toml::from_str("[workspaces]\ncount = 2\n").unwrap());
    is_on(&mut f, &w, &a);
}

/// A monitor that comes back shows the workspace it showed, and so its windows.
#[test]
fn a_screen_that_is_back_shows_its_workspace() {
    let (mut f, id, _, b) = setup(SCOPES[1]);
    f.hecate().hecate.wm.focused_output = Some(b.clone());
    f.hecate()
        .do_action(Action::Workspace(WorkspaceRef::Index(2)), None);
    let w = window(&mut f, id, &b, (500, 200));
    unplug(&mut f, &b);
    let b = f.add_output("headless-2", (1280, 720));
    f.dispatch();
    is_on(&mut f, &w, &b);
    assert!(
        f.hecate().hecate.wm.windows_on_output(&b).contains(&w),
        "not shown"
    );
}

/// Sent to another workspace while its monitor is away: that is moved, so it stays.
#[test]
fn a_window_sent_to_another_workspace_stays() {
    let (mut f, id, a, b) = setup(SCOPES[1]);
    let sent = window(&mut f, id, &b, (500, 200));
    let left = window(&mut f, id, &b, (500, 200));
    unplug(&mut f, &b);
    f.hecate().do_action(
        Action::MoveToWorkspace(WorkspaceRef::Index(3)),
        Some(sent.clone()),
    );
    let b = f.add_output("headless-2", (1280, 720));
    f.dispatch();
    is_on(&mut f, &sent, &a);
    is_on(&mut f, &left, &b);
}

/// What fills one screen fills the next when its workspace, or it alone, is sent there.
#[test]
fn windows_sent_to_another_screen_fit_it() {
    let (mut f, id, a, b) = setup(SCOPES[1]);
    let full = window(&mut f, id, &a, (100, 100));
    f.hecate().set_fullscreen(&full, true, None);
    let max = window(&mut f, id, &a, (200, 100));
    f.hecate().set_maximized(&max, Maximized::Both);
    let plain = window(&mut f, id, &a, (0, 0));
    f.hecate().hecate.wm.focused_output = Some(a.clone());
    let next = || crate::config::action::OutputRef("next".into());
    f.hecate().do_action(Action::MoveWorkspaceToOutput(next()), None);
    for w in [&full, &max, &plain] {
        is_on(&mut f, w, &b);
    }
    assert_eq!(rect(&full), Wm::output_geometry(&b));
    let corner = rect(&plain).loc - Wm::output_geometry(&b).loc;
    assert_eq!(corner, (0, 0).into(), "the same spot there");

    let alone = window(&mut f, id, &a, (0, 0));
    f.hecate()
        .do_action(Action::MoveToOutput(next()), Some(alone.clone()));
    is_on(&mut f, &alone, &b);
    let corner = rect(&alone).loc - Wm::output_geometry(&b).loc;
    assert_eq!(corner, (0, 0).into(), "the same spot there");
}

/// The same for the ways there that name a workspace: the action, and the overview's keys and
/// drops.
#[test]
fn a_workspace_on_another_screen_takes_windows_at_its_size() {
    let toml = format!("{}[overview]\nstrip = true\n", SCOPES[1]);
    let press = |f: &mut Fixture, id: ClientId, code: u32, state: KeyState| {
        f.hecate().handle_key(code.into(), state, InputTime::now());
        f.double_roundtrip(id);
    };
    let centre = |r: Rectangle<i32, Logical>| (r.loc + r.size.to_point().downscale(2)).to_f64();
    for way in ["action", "drop", "page down"] {
        for full in [true, false] {
            let (mut f, id, a, b) = setup(&toml);
            let w = window(&mut f, id, &a, (100, 100));
            if full {
                f.hecate().set_fullscreen(&w, true, None);
            } else {
                f.hecate().set_maximized(&w, Maximized::Both);
            }
            assert_eq!(rect(&w), Wm::output_geometry(&a));
            let state = f.hecate();
            state.hecate.wm.focused_output = Some(b.clone());
            let to = state.hecate.wm.active_workspace_id(&b);
            match way {
                "action" => {
                    let there = WorkspaceRef::Index(1);
                    state.do_action(Action::MoveToWorkspace(there), Some(w.clone()));
                }
                "drop" => {
                    state.open_overview();
                    let slot = &state.hecate.overview.per_output["headless-1"][0];
                    let start = centre(slot.slot.content);
                    let strip = &state.hecate.overview.strips["headless-2"];
                    let thumb = strip.iter().find(|t| t.workspace == to).expect("its thumbnail");
                    let end = centre(thumb.content);
                    state.overview_button(start, BTN_LEFT, true);
                    state.overview_motion(start + Point::from((20., 0.)));
                    state.overview_motion(end);
                    state.overview_button(end, BTN_LEFT, false);
                }
                _ => {
                    state.open_overview();
                    state.hecate.overview.selected = Some(w.clone());
                    press(&mut f, id, SHIFT, KeyState::Pressed);
                    press(&mut f, id, PAGE_DOWN, KeyState::Pressed);
                    press(&mut f, id, PAGE_DOWN, KeyState::Released);
                    press(&mut f, id, SHIFT, KeyState::Released);
                }
            }
            assert_eq!(rect(&w), Wm::output_geometry(&b), "{way}, full screen: {full}");
            is_on(&mut f, &w, &b);
        }
    }
}
