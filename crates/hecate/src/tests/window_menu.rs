//! The window menu: what opens it, what it lists and does, and when it stays shut.

use smithay::backend::input::{ButtonState, InputEvent, InputTime, KeyState};
use smithay::desktop::Window;
use smithay::utils::{Logical, Point, Rectangle};
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::{ClientId, KeyboardEvent};
use super::fixture::Fixture;
use super::remote::Wheel;
use crate::config::action::Action;
use crate::config::keys::{BTN_LEFT, BTN_RIGHT};
use crate::input::touch::TouchSlot;
use crate::render::look::{Look, SET};
use crate::wm::window::Maximized;
use crate::wm::{WindowExt, Wm};

const RED: [u8; 4] = [255, 0, 0, 255];

const ESC: u32 = 1;
const KEY_3: u32 = 4;
const Q: u32 = 16;
const TAB: u32 = 15;
const ENTER: u32 = 28;
const F: u32 = 33;
const M: u32 = 50;
const ALT: u32 = 56;
const SPACE: u32 = 57;
const F9: u32 = 67;
const F10: u32 = 68;
const UP: u32 = 103;
const LEFT: u32 = 105;
const RIGHT: u32 = 106;
const DOWN: u32 = 108;
const SUPER: u32 = 125;

const FRAME: &str = "[general]\ngaps = 8\n[border]\nwidth = 5\n[animations]\nenable = false\n";

fn setup(toml: &str) -> (Fixture, ClientId) {
    let mut f = Fixture::with_toml(&format!("{FRAME}{toml}"));
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    (f, id)
}

fn window(f: &mut Fixture, id: ClientId, app: &str) -> (WlSurface, Window) {
    let surface = f.map_window(id, (400, 300), RED, Some(app));
    let w = f.windows().into_iter().find(|w| w.app_id() == app).unwrap();
    (surface, w)
}

fn key(f: &mut Fixture, code: u32, state: KeyState) {
    f.hecate().handle_key((code + 8).into(), state, InputTime::now());
}

fn tap(f: &mut Fixture, code: u32) {
    key(f, code, KeyState::Pressed);
    key(f, code, KeyState::Released);
    f.dispatch();
}

fn with(f: &mut Fixture, held: u32, code: u32) {
    key(f, held, KeyState::Pressed);
    tap(f, code);
    key(f, held, KeyState::Released);
    f.dispatch();
}

fn alt_space(f: &mut Fixture) {
    with(f, ALT, SPACE);
}

fn go(f: &mut Fixture, to: Point<f64, Logical>) {
    let at = f.hecate().hecate.seat.get_pointer().unwrap().current_location();
    f.hecate().pointer_motion(to - at, to - at, InputTime::now());
    f.dispatch();
}

fn click(f: &mut Fixture, button: u32) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        f.hecate().pointer_button(button, state, InputTime::now());
        f.dispatch();
    }
}

fn on_row(f: &mut Fixture, text: &str) {
    let at = f.hecate().hecate.window_menu.row(text);
    go(f, at);
}

fn is_out(f: &mut Fixture) -> bool {
    f.hecate().hecate.window_menu.is_open()
}

fn picked(f: &mut Fixture) -> Vec<String> {
    f.hecate().hecate.window_menu.picked()
}

fn texts(f: &mut Fixture) -> (Vec<String>, Vec<String>) {
    f.hecate().hecate.window_menu.texts()
}

/// The middle of the left side of `w`'s frame.
fn on_frame(f: &mut Fixture, w: &Window) -> Point<f64, Logical> {
    let r = f.hecate().hecate.wm.window_rect(w);
    Point::from((r.loc.x as f64 - 3., (r.loc.y + r.size.h / 2) as f64))
}

/// The keys and buttons the client was told of since the last time.
fn keys_told(f: &mut Fixture, id: ClientId, surface: &WlSurface) -> usize {
    f.double_roundtrip(id);
    f.client(id)
        .state
        .recent_keyboard_events(surface)
        .filter(|e| matches!(e, KeyboardEvent::Key { .. }))
        .count()
}

#[test]
fn a_right_click_on_the_frame_opens_it_at_the_pointer() {
    let (mut f, id) = setup("");
    let (_, other) = window(&mut f, id, "other");
    let (_, w) = window(&mut f, id, "app");
    other.data().place((1000, 500).into());
    w.data().place((300, 200).into());
    let at = on_frame(&mut f, &other);
    go(&mut f, at);
    click(&mut f, BTN_RIGHT);
    assert!(is_out(&mut f), "still out once the button is up");
    assert_eq!(f.focused(), Some(other.clone()), "the click focused it");
    let menu = f.hecate().hecate.window_menu.boxes()[0];
    assert_eq!(menu.loc, Point::from((at.x - 8., at.y + 6.)));
    assert_eq!(picked(&mut f), [""; 0], "nothing under the pointer yet");

    on_row(&mut f, "always on top");
    assert_eq!(picked(&mut f), ["always on top"]);
    click(&mut f, BTN_LEFT);
    assert!(!is_out(&mut f));
    assert!(other.data().always_on_top && !w.data().always_on_top);

    // Inside the frame the click is the app's.
    go(&mut f, at + Point::from((50., 0.)));
    click(&mut f, BTN_RIGHT);
    assert!(!is_out(&mut f));
}

#[test]
fn the_frame_of_a_window_over_another_is_its_own() {
    let (mut f, id) = setup("");
    let (_, below) = window(&mut f, id, "below");
    let (_, above) = window(&mut f, id, "above");
    below.data().place((300, 200).into());
    above.data().place((500, 300).into());
    let at = on_frame(&mut f, &above);
    let inside = f.hecate().hecate.wm.window_rect(&below).to_f64().contains(at);
    assert!(inside, "the frame lies over the contents of the other window");
    go(&mut f, at);
    click(&mut f, BTN_LEFT);
    assert_eq!(
        f.focused(),
        Some(above.clone()),
        "the click stayed on the upper window"
    );
    click(&mut f, BTN_RIGHT);
    assert!(is_out(&mut f), "and a right click opens its menu");

    // The lower window's frame under the contents of the upper one is not there to be clicked.
    tap(&mut f, ESC);
    below.data().place((600, 350).into());
    let at = on_frame(&mut f, &below);
    go(&mut f, at);
    click(&mut f, BTN_LEFT);
    assert_eq!(f.focused(), Some(above));
}

#[test]
fn clicks_go_through_a_window_that_lets_them() {
    let (mut f, id) = setup("");
    let (_, below) = window(&mut f, id, "below");
    let (surface, above) = window(&mut f, id, "above");
    below.data().place((300, 200).into());
    above.data().place((500, 300).into());
    // An overlay takes no clicks at all: its region for them is empty.
    let state = &mut f.client(id).state;
    let region = state.compositor.as_ref().unwrap().create_region(&state.qh, ());
    surface.set_input_region(Some(&region));
    surface.commit();
    f.double_roundtrip(id);

    let over = Point::from((600., 400.));
    for w in [&below, &above] {
        assert!(f.hecate().hecate.wm.window_rect(w).to_f64().contains(over));
    }
    go(&mut f, over);
    click(&mut f, BTN_LEFT);
    assert_eq!(f.focused(), Some(below), "the click went to the window below");
    click(&mut f, BTN_RIGHT);
    assert!(!is_out(&mut f), "and the right one opened no menu");

    // Its frame is still there to be taken.
    f.hecate().hecate.wm.raise(&above);
    let at = on_frame(&mut f, &above);
    go(&mut f, at);
    click(&mut f, BTN_LEFT);
    assert_eq!(f.focused(), Some(above));
}

#[test]
fn a_right_click_bound_to_something_else_stays_that() {
    let (mut f, id) =
        setup("[mouse_binds]\n\"BTN_RIGHT\" = { action = \"toggle_overview\", context = \"border\" }\n");
    let (_, w) = window(&mut f, id, "app");
    let at = on_frame(&mut f, &w);
    go(&mut f, at);
    click(&mut f, BTN_RIGHT);
    assert!(!is_out(&mut f));
    assert!(f.hecate().hecate.overview.open);
}

#[test]
fn it_lists_what_the_window_can_do_and_the_keys_for_it() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    w.data().omnipresent = true;
    alt_space(&mut f);
    let (menu, beside) = texts(&mut f);
    assert_eq!(
        menu,
        [
            "minimise",
            "maximise [Mod+F]",
            "fullscreen [Mod+Shift+F]",
            "always on top [Mod+Alt+Space]",
            "on every workspace ✓",
            "move to workspace ›",
            "snap ›",
            "close [Mod+Q]",
        ],
        "one screen: no row for the others"
    );
    assert!(beside.is_empty());
    assert_eq!(picked(&mut f), ["minimise"], "by key the first row is picked");
    // It follows what changes while it is out.
    f.hecate().set_maximized(&w, Maximized::Both);
    f.hecate().hecate.config.snapping.layouts = false;
    f.add_output("DP-2", (1280, 1024));
    f.dispatch();
    let (menu, _) = texts(&mut f);
    assert_eq!(menu[1], "maximise ✓");
    assert_eq!(menu[6], "move to monitor ›");
    assert_eq!(menu.len(), 8);
}

#[test]
fn it_hangs_from_the_label_by_key_and_the_key_puts_it_away() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    w.data().place((300, 200).into());
    alt_space(&mut f);
    let menu = f.hecate().hecate.window_menu.boxes()[0];
    let frame = crate::render::border::extents_for(&f.hecate().hecate.config, &w)
        .around(Rectangle::new((300, 200).into(), (400, 300).into()));
    assert_eq!(menu.loc, (frame.loc + Point::from((20, 20))).to_f64());
    alt_space(&mut f);
    assert!(!is_out(&mut f));
}

#[test]
fn the_keys_move_and_run() {
    let (mut f, id) = setup("");
    let (surface, w) = window(&mut f, id, "app");
    alt_space(&mut f);
    keys_told(&mut f, id, &surface);
    tap(&mut f, UP);
    assert_eq!(picked(&mut f), ["close"], "around the end");
    tap(&mut f, DOWN);
    tap(&mut f, TAB);
    assert_eq!(picked(&mut f), ["maximise"]);
    tap(&mut f, M);
    assert_eq!(
        picked(&mut f),
        ["move to workspace"],
        "a letter jumps to the next"
    );
    tap(&mut f, M);
    assert_eq!(picked(&mut f), ["minimise"]);
    with(&mut f, ALT, F);
    assert_eq!(picked(&mut f), ["fullscreen"], "also with Alt still down");
    tap(&mut f, F10);
    assert!(is_out(&mut f), "a key it doesn't know does nothing");
    assert_eq!(
        keys_told(&mut f, id, &surface),
        2,
        "the app saw Alt go down and up"
    );
    tap(&mut f, ENTER);
    assert!(!is_out(&mut f) && w.data().fullscreen);
    assert_eq!(keys_told(&mut f, id, &surface), 0, "nor the enter that ran it");
}

#[test]
fn workspaces_open_beside_it() {
    let (mut f, id) = setup("[workspaces]\ncount = 4\n");
    let (_, zen) = window(&mut f, id, "zen");
    let (_, w) = window(&mut f, id, "org.kde.kitty");
    let ids: Vec<u64> = {
        let wm = &mut f.hecate().hecate.wm;
        let output = wm.outputs().next().unwrap().clone();
        wm.workspaces_for(&output).iter().map(|ws| ws.id).collect()
    };
    f.hecate().hecate.wm.move_window_to_workspace(&zen, ids[1]);
    f.hecate().focus_window(&w);
    alt_space(&mut f);
    for _ in 0..2 {
        tap(&mut f, M);
    }
    assert!(texts(&mut f).1.is_empty());
    tap(&mut f, RIGHT);
    let (_, beside) = texts(&mut f);
    assert_eq!(
        beside[..3],
        ["1  kitty", "2  zen [Mod+Shift+2]", "3 [Mod+Shift+3]"]
    );
    assert_eq!(
        picked(&mut f),
        ["move to workspace", "2  zen"],
        "not the one the window is on"
    );
    tap(&mut f, ESC);
    assert_eq!(picked(&mut f), ["move to workspace"], "one step back");
    tap(&mut f, ENTER);
    tap(&mut f, LEFT);
    assert_eq!(picked(&mut f), ["move to workspace"]);
    tap(&mut f, RIGHT);
    tap(&mut f, KEY_3);
    assert_eq!(picked(&mut f)[1], "3");
    tap(&mut f, ENTER);
    assert!(!is_out(&mut f));
    assert_eq!(w.data().workspace, ids[2]);
    let wm = &f.hecate().hecate.wm;
    assert!(wm.is_workspace_active(ids[0]), "the view stays where it was");
}

#[test]
fn the_other_monitors_are_named() {
    let (mut f, id) = setup("");
    f.add_output("DP-2", (1280, 1024));
    let (_, w) = window(&mut f, id, "app");
    let at = on_frame(&mut f, &w);
    go(&mut f, at);
    click(&mut f, BTN_RIGHT);
    on_row(&mut f, "move to monitor");
    let (_, beside) = texts(&mut f);
    assert_eq!(beside.len(), 1);
    assert!(beside[0].starts_with("DP-2"), "{beside:?}");
    assert!(beside[0].contains("Mod+Shift+Ctrl+") || beside[0].contains("Mod+Ctrl+Shift+"));
    // Straight across, onto the row and down.
    let name = f.hecate().hecate.window_menu.picked();
    assert_eq!(name, ["move to monitor"], "only the row that opened it");
    let sub = f.hecate().hecate.window_menu.boxes()[1];
    go(&mut f, sub.loc + Point::from((40., 15.)));
    assert_eq!(picked(&mut f).len(), 2);
    click(&mut f, BTN_LEFT);
    let output = f.hecate().hecate.wm.output_for_window(&w).unwrap().name();
    assert_eq!(output, "DP-2");
}

/// The way from a row to what it opened goes over the rows below it.
#[test]
fn a_pointer_on_its_way_to_the_box_keeps_it_open() {
    let (mut f, id) = setup("[workspaces]\ncount = 9\n");
    let (_, w) = window(&mut f, id, "app");
    w.data().place((300, 200).into());
    let at = on_frame(&mut f, &w);
    go(&mut f, at);
    click(&mut f, BTN_RIGHT);
    on_row(&mut f, "move to workspace");
    let snap = f.hecate().hecate.window_menu.row("snap");
    let from = f.hecate().hecate.window_menu.row("move to workspace");
    assert!(snap.y > from.y);
    go(&mut f, from + Point::from((60., snap.y - from.y)));
    assert_eq!(texts(&mut f).1.len(), 9, "on the way");
    go(&mut f, snap + Point::from((0., 2.)));
    assert_eq!(picked(&mut f), ["snap"]);
    assert!(texts(&mut f).1.is_empty(), "and closed by going to another row");
}

#[test]
fn snap_opens_the_picker_for_its_window() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    window(&mut f, id, "other");
    f.hecate().do_action(Action::WindowMenu, Some(w.clone()));
    on_row(&mut f, "snap");
    click(&mut f, BTN_LEFT);
    assert!(!is_out(&mut f));
    assert!(f.hecate().hecate.snap_layouts.picking);
    // And the picker keeps the menu away.
    f.hecate().do_action(Action::WindowMenu, Some(w));
    assert!(!is_out(&mut f));
}

#[test]
fn a_press_beside_it_puts_it_away_and_reaches_no_app() {
    let (mut f, id) = setup("");
    let (surface, w) = window(&mut f, id, "app");
    w.data().place((1000, 600).into());
    f.hecate().do_action(Action::WindowMenu, None);
    f.dispatch();
    let focus = |f: &mut Fixture| f.hecate().hecate.seat.get_pointer().unwrap().current_focus();
    let inside = Point::from((1390., 890.));
    go(&mut f, inside);
    assert!(focus(&mut f).is_none(), "the app has no pointer while it is out");
    click(&mut f, BTN_LEFT);
    assert!(!is_out(&mut f));
    assert!(focus(&mut f).is_some(), "and has it back before it moves");
    f.double_roundtrip(id);
    drop(surface);
    assert!(f.hecate().hecate.swallowed_buttons.is_empty());
}

/// Fingers and the pen: a tap runs a row on lifting, one beside it closes, sliding off does not.
#[test]
fn touch_and_pen() {
    let slot = |n: u32| TouchSlot::from(Some(n));
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    let now = InputTime::now;
    let open = |f: &mut Fixture| {
        f.hecate().do_action(Action::WindowMenu, Some(w.clone()));
        f.dispatch();
    };
    open(&mut f);
    let row = f.hecate().hecate.window_menu.row("always on top");
    f.hecate().touch_down(slot(0), row, now());
    assert!(!w.data().always_on_top);
    f.hecate().touch_up(slot(0), now());
    assert!(!is_out(&mut f) && w.data().always_on_top);

    open(&mut f);
    f.hecate().touch_down(slot(0), row, now());
    f.hecate().touch_motion(slot(0), (1900., 1000.).into(), now());
    f.hecate().touch_up(slot(0), now());
    assert!(is_out(&mut f) && w.data().always_on_top, "slid off it");
    f.hecate().touch_down(slot(0), (1900., 1000.).into(), now());
    assert!(is_out(&mut f));
    f.hecate().touch_up(slot(0), now());
    assert!(f.hecate().hecate.window_menu.idle());

    open(&mut f);
    assert!(f.hecate().window_menu_pen(row, true));
    assert!(!w.data().always_on_top, "the pen's tip is a click");
    assert!(
        f.hecate().window_menu_pen(row, false),
        "its lift is the menu's too"
    );
    assert!(f.hecate().hecate.window_menu.idle());
    assert!(!f.hecate().window_menu_pen(row, true));
}

/// Every way in is shut under the lock, and one that was open is gone and did nothing.
#[test]
fn nothing_opens_or_acts_under_the_lock() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    alt_space(&mut f);
    tap(&mut f, DOWN);
    f.hecate()
        .touch_down(TouchSlot::from(Some(0)), (5., 5.).into(), InputTime::now());
    let locker = f.add_client();
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    assert!(!is_out(&mut f));
    f.hecate().touch_up(TouchSlot::from(Some(0)), InputTime::now());

    alt_space(&mut f);
    tap(&mut f, ENTER);
    f.hecate().do_action(Action::WindowMenu, Some(w.clone()));
    assert!(!f.hecate().open_window_menu(&w, (100., 100.).into()));
    let at = on_frame(&mut f, &w);
    go(&mut f, at);
    click(&mut f, BTN_RIGHT);
    assert!(f.hecate().hecate.window_menu.idle());
    assert!(!w.data().minimized && w.data().maximized == Maximized::No);
    f.client(locker).unlock_session();
    f.double_roundtrip(locker);
    f.dispatch();
    assert!(!is_out(&mut f), "nor after it");
}

#[test]
fn it_goes_with_what_takes_its_place() {
    let (mut f, id) = setup("");
    f.hecate().do_action(Action::WindowMenu, None);
    assert!(!is_out(&mut f), "no window, no menu");
    let (_, w) = window(&mut f, id, "app");
    let out = |f: &mut Fixture| {
        f.hecate().do_action(Action::WindowMenu, Some(w.clone()));
        f.dispatch();
        assert!(is_out(f));
    };
    out(&mut f);
    f.hecate().open_overview();
    f.dispatch();
    assert!(!is_out(&mut f), "the overview");
    f.hecate().close_overview(None);
    out(&mut f);
    with(&mut f, SUPER, TAB);
    f.hecate().do_action(
        Action::Workspace(crate::config::action::WorkspaceRef::Index(2)),
        None,
    );
    f.dispatch();
    assert!(!is_out(&mut f), "another workspace");
    f.hecate().do_action(
        Action::Workspace(crate::config::action::WorkspaceRef::Index(1)),
        None,
    );
    f.dispatch();
    out(&mut f);
    f.hecate().set_minimized(&w, true);
    f.dispatch();
    assert!(!is_out(&mut f), "the window is minimised");
    f.hecate().set_minimized(&w, false);
    f.dispatch();
    out(&mut f);
    f.kill_client(id);
    f.dispatch();
    f.dispatch();
    assert!(f.hecate().hecate.window_menu.idle(), "the window is gone");
}

/// The keys the rows name work while it is out, and close it; volume keys leave it.
#[test]
fn binds_work_while_it_is_out() {
    let (mut f, id) = setup(
        "[binds]\n\"F9\" = { action = \"toggle_keybinds\", allow_when_locked = true, allow_when_inhibited = true }\n\
         \"M\" = \"toggle_overview\"\n",
    );
    let (_, w) = window(&mut f, id, "app");
    alt_space(&mut f);
    with(&mut f, SUPER, F);
    assert!(!is_out(&mut f));
    assert_eq!(w.data().maximized, Maximized::Both);
    alt_space(&mut f);
    tap(&mut f, F9);
    assert!(is_out(&mut f) && !f.hecate().hecate.keybinds_enabled);
    tap(&mut f, F9);
    tap(&mut f, M);
    assert!(is_out(&mut f), "a letter is the menu's before it is a bind");
    assert!(!f.hecate().hecate.overview.open);
    with(&mut f, SUPER, Q);
    assert!(!is_out(&mut f));
}

/// A prompt with the keyboard to itself keeps the menu shut, and its keys.
#[test]
fn a_prompt_closes_it() {
    let (mut f, id) = setup("");
    let (_, w) = window(&mut f, id, "app");
    alt_space(&mut f);
    super::layers::exclusive_layer(&mut f, id, "polkit");
    f.dispatch();
    assert!(!is_out(&mut f));
    f.hecate().do_action(Action::WindowMenu, Some(w));
    assert!(!is_out(&mut f));
}

/// The wheel goes through the rows, one a notch, and nothing below scrolls.
#[test]
fn the_wheel_moves_in_it() {
    let (mut f, id) = setup("");
    window(&mut f, id, "app");
    alt_space(&mut f);
    for down in [120., 120., -120.] {
        f.hecate()
            .process_input_event::<super::remote::Fake>(InputEvent::PointerAxis { event: Wheel(down) });
    }
    assert_eq!(picked(&mut f), ["maximise"]);
}

/// At the largest text it is twice the size, and all of it stays on a small screen.
#[test]
fn larger_text_fits_a_small_screen() {
    for (name, scale) in [("large", 1.5), ("larger", 2.)] {
        let mut f = Fixture::with_toml(FRAME);
        let output = f.add_output("headless-1", (1366, 768));
        let id = f.add_client();
        let (_, w) = window(&mut f, id, "app");
        w.data().place((900, 400).into());
        SET.set(Look { scale, strong: true });
        f.hecate().do_action(Action::WindowMenu, Some(w.clone()));
        f.dispatch();
        for _ in 0..2 {
            tap(&mut f, M);
        }
        tap(&mut f, RIGHT);
        let screen = Wm::usable_area(&output, &f.hecate().hecate.config).to_f64();
        let boxes = f.hecate().hecate.window_menu.boxes();
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes[0].size.w, 320. * scale);
        for b in boxes {
            assert!(screen.contains_rect(b), "{name}: {b:?} in {screen:?}");
        }
        // The pointer finds the rows where they are drawn.
        tap(&mut f, LEFT);
        on_row(&mut f, "always on top");
        assert_eq!(picked(&mut f), ["always on top"]);
        click(&mut f, BTN_LEFT);
        assert!(w.data().always_on_top);
        SET.set(Look::default());
    }
}

#[test]
fn it_is_drawn_and_then_nothing_is() {
    for scale in [1., 1.5] {
        let (mut f, id) = setup("");
        if !f.enable_rendering() {
            return;
        }
        let (_, w) = window(&mut f, id, "app");
        w.data().place((300, 200).into());
        f.dispatch();
        let blank = f.render("headless-1").bytes;
        SET.set(Look { scale, strong: false });
        f.hecate().do_action(Action::WindowMenu, Some(w));
        f.dispatch();
        for _ in 0..2 {
            tap(&mut f, M);
        }
        tap(&mut f, RIGHT);
        let shot = f.render("headless-1");
        let rose = [0xeb, 0xbc, 0xba];
        let [menu, sub] = f.hecate().hecate.window_menu.boxes()[..] else {
            panic!("two boxes")
        };
        // The mark of the picked row is in both.
        for b in [menu, sub] {
            let (x, y) = (b.loc.x as i32, b.loc.y as i32);
            let marked = (y..y + b.size.h as i32).any(|y| (x..x + 24).any(|x| shot.pixel(x, y)[..3] == rose));
            assert!(marked, "at {scale}");
        }
        f.hecate().close_window_menu();
        f.dispatch();
        assert!(f.render("headless-1").bytes == blank, "gone without a trace");
        SET.set(Look::default());
    }
}

/// Every pixel of the text becomes four at twice the size.
#[test]
fn its_text_is_drawn_larger() {
    let marks = |scale: f64| {
        let (mut f, id) = setup("");
        if !f.enable_rendering() {
            return None;
        }
        let (_, w) = window(&mut f, id, "app");
        SET.set(Look { scale, strong: false });
        f.hecate().do_action(Action::WindowMenu, Some(w));
        SET.set(Look::default());
        f.dispatch();
        // The picked row's mark.
        tap(&mut f, M);
        let shot = f.render("headless-1");
        let rose = |x| {
            let here = |y: &i32| shot.pixel(x, *y)[..3] == [0xeb, 0xbc, 0xba];
            (0..1080).filter(here).count()
        };
        Some((0..1920).map(rose).sum::<usize>())
    };
    let (Some(usual), Some(larger)) = (marks(1.), marks(2.)) else {
        return;
    };
    assert!(usual > 0);
    assert_eq!(larger, 4 * usual);
}
