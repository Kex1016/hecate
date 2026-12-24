//! The Alt+Tab switcher drawn by the compositor: order, keys, the modifier release, windows
//! coming and going, and drawing.

use smithay::backend::input::{InputTime, KeyState};
use smithay::desktop::Window;
use smithay::utils::{Point, Rectangle};

use super::client::ClientId;
use super::fixture::Fixture;
use crate::alttab::layout::Geometry;
use crate::config::action::Action;
use crate::render::look::{Look, SET};
use crate::wm::WindowExt;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const ALT: u32 = 56 + 8;
const SHIFT: u32 = 42 + 8;
const TAB: u32 = 15 + 8;
const ESC: u32 = 1 + 8;
const RETURN: u32 = 28 + 8;
const RIGHT: u32 = 106 + 8;
const KEY_F: u32 = 33 + 8;

fn setup() -> (Fixture, ClientId) {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    f.manual_clock();
    let id = f.add_client();
    (f, id)
}

/// Three windows mapped a, b, c: c has focus, then b, then a.
fn three() -> (Fixture, ClientId, [Window; 3]) {
    let (mut f, id) = setup();
    for (c, name) in [(RED, "a"), (GREEN, "b"), (BLUE, "c")] {
        f.map_window(id, (300, 200), c, Some(name));
    }
    let w = f.windows();
    (f, id, [w[0].clone(), w[1].clone(), w[2].clone()])
}

fn key(f: &mut Fixture, id: ClientId, code: u32, state: KeyState) {
    f.hecate().handle_key(code.into(), state, InputTime::now());
    f.double_roundtrip(id);
}

fn press(f: &mut Fixture, id: ClientId, code: u32) {
    key(f, id, code, KeyState::Pressed);
}

fn release(f: &mut Fixture, id: ClientId, code: u32) {
    key(f, id, code, KeyState::Released);
}

fn tap(f: &mut Fixture, id: ClientId, code: u32) {
    press(f, id, code);
    release(f, id, code);
}

/// Let the show delay pass.
fn wait_shown(f: &mut Fixture) {
    f.advance_clock(200);
    f.dispatch();
    assert!(f.hecate().hecate.alt_tab.shown, "shown after the delay");
}

fn names(f: &mut Fixture) -> Vec<String> {
    f.hecate()
        .hecate
        .alt_tab
        .entries
        .iter()
        .map(|w| w.app_id())
        .collect()
}

fn selected(f: &mut Fixture) -> String {
    f.hecate()
        .hecate
        .alt_tab
        .selected()
        .map(|w| w.app_id())
        .unwrap_or_default()
}

fn focused(f: &mut Fixture) -> String {
    f.focused().map(|w| w.app_id()).unwrap_or_default()
}

#[test]
fn nothing_opens_without_windows() {
    let (mut f, _) = setup();
    f.hecate().do_action(Action::AltTabNext, None);
    assert!(!f.hecate().hecate.alt_tab.open);
}

#[test]
fn windows_are_in_most_recently_used_order_and_next_starts_on_the_previous() {
    let (mut f, _, [a, ..]) = three();
    f.hecate().focus_window(&a);
    f.hecate().do_action(Action::AltTabNext, None);
    assert_eq!(names(&mut f), ["a", "c", "b"]);
    assert_eq!(selected(&mut f), "c");
}

#[test]
fn prev_starts_on_the_least_recently_used() {
    let (mut f, _, _) = three();
    f.hecate().do_action(Action::AltTabPrev, None);
    assert_eq!(names(&mut f), ["c", "b", "a"]);
    assert_eq!(selected(&mut f), "a");
}

#[test]
fn the_default_alt_tab_bind_opens_it() {
    let (mut f, id, _) = three();
    press(&mut f, id, ALT);
    tap(&mut f, id, TAB);
    assert!(f.hecate().hecate.alt_tab.open);
    assert_eq!(selected(&mut f), "b");
    // Alt+Shift+Tab goes back round, with or without its own bind.
    press(&mut f, id, SHIFT);
    tap(&mut f, id, TAB);
    release(&mut f, id, SHIFT);
    assert_eq!(selected(&mut f), "c");
}

#[test]
fn a_quick_tap_switches_without_showing() {
    let (mut f, id, _) = three();
    press(&mut f, id, ALT);
    tap(&mut f, id, TAB);
    assert!(!f.hecate().hecate.alt_tab.shown);
    release(&mut f, id, ALT);
    let t = &f.hecate().hecate.alt_tab;
    assert!(!t.open && t.anim.is_none() && t.entries.is_empty());
    assert_eq!(focused(&mut f), "b");
    // And back again: the two most recent windows swap.
    press(&mut f, id, ALT);
    tap(&mut f, id, TAB);
    release(&mut f, id, ALT);
    assert_eq!(focused(&mut f), "c");
}

#[test]
fn holding_alt_shows_it_and_tab_walks_on() {
    let (mut f, id, _) = three();
    press(&mut f, id, ALT);
    tap(&mut f, id, TAB);
    wait_shown(&mut f);
    tap(&mut f, id, TAB);
    assert_eq!(selected(&mut f), "a");
    tap(&mut f, id, TAB);
    assert_eq!(selected(&mut f), "c", "wraps round");
    tap(&mut f, id, RIGHT);
    assert_eq!(selected(&mut f), "b", "arrows move it too");
    tap(&mut f, id, TAB);
    release(&mut f, id, ALT);
    assert!(!f.hecate().hecate.alt_tab.open);
    assert_eq!(focused(&mut f), "a");
}

#[test]
fn escape_closes_and_keeps_focus() {
    let (mut f, id, _) = three();
    press(&mut f, id, ALT);
    tap(&mut f, id, TAB);
    wait_shown(&mut f);
    tap(&mut f, id, ESC);
    assert!(!f.hecate().hecate.alt_tab.open);
    release(&mut f, id, ALT);
    assert_eq!(focused(&mut f), "c", "the Alt release switches nothing now");
}

#[test]
fn only_the_switchers_keys_are_kept_from_the_window() {
    use super::client::KeyboardEvent;
    let (mut f, id) = setup();
    let surface = f.map_window(id, (300, 200), RED, Some("a"));
    f.map_window(id, (300, 200), BLUE, Some("b"));
    let b = f.windows()[1].clone();
    let _ = surface;
    let surface_b = f.client(id).state.windows.last().unwrap().surface.clone();
    f.hecate().focus_window(&b);
    f.double_roundtrip(id);
    let _ = f.client(id).state.recent_keyboard_events(&surface_b).count();
    f.hecate().do_action(Action::AltTabNext, None);
    tap(&mut f, id, TAB);
    tap(&mut f, id, KEY_F);
    let keys: Vec<u32> = f
        .client(id)
        .state
        .recent_keyboard_events(&surface_b)
        .filter_map(|e| match e {
            KeyboardEvent::Key { key, .. } => Some(*key),
            _ => None,
        })
        .collect();
    assert_eq!(
        keys,
        [KEY_F - 8, KEY_F - 8],
        "F reached the window (press and release), Tab did not"
    );
}

#[test]
fn opened_without_modifiers_it_waits_for_return() {
    let (mut f, id, _) = three();
    f.hecate().do_action(Action::AltTabNext, None);
    tap(&mut f, id, KEY_F);
    assert!(f.hecate().hecate.alt_tab.open, "a key release doesn't switch");
    tap(&mut f, id, RETURN);
    assert!(!f.hecate().hecate.alt_tab.open);
    assert_eq!(focused(&mut f), "b");
}

#[test]
fn commit_and_cancel_actions() {
    let (mut f, _, _) = three();
    f.hecate().do_action(Action::AltTabNext, None);
    f.hecate().do_action(Action::AltTabCancel, None);
    assert!(!f.hecate().hecate.alt_tab.open);
    assert_eq!(focused(&mut f), "c");
    f.hecate().do_action(Action::AltTabPrev, None);
    f.hecate().do_action(Action::AltTabCommit, None);
    assert_eq!(focused(&mut f), "a");
    // Committing with nothing open does nothing.
    f.hecate().do_action(Action::AltTabCommit, None);
    assert_eq!(focused(&mut f), "a");
}

#[test]
fn a_window_that_closes_drops_out_and_the_selection_stays() {
    let (mut f, id, [a, ..]) = three();
    f.hecate().do_action(Action::AltTabPrev, None);
    assert_eq!(selected(&mut f), "a");
    let _ = a;
    // b goes away.
    let surface = f.client(id).state.windows[1].surface.clone();
    f.client(id).window(&surface).xdg_toplevel.destroy();
    f.double_roundtrip(id);
    f.dispatch();
    assert_eq!(names(&mut f), ["c", "a"]);
    assert_eq!(selected(&mut f), "a");
}

#[test]
fn the_selected_window_closing_moves_the_selection() {
    let (mut f, id, _) = three();
    f.hecate().do_action(Action::AltTabPrev, None);
    let surface = f.client(id).state.windows[0].surface.clone();
    f.client(id).window(&surface).xdg_toplevel.destroy();
    f.double_roundtrip(id);
    f.dispatch();
    assert_eq!(names(&mut f), ["c", "b"]);
    assert_eq!(selected(&mut f), "b", "the last one now");
}

#[test]
fn locking_closes_it_at_once() {
    let (mut f, id, _) = three();
    f.hecate().do_action(Action::AltTabNext, None);
    wait_shown(&mut f);
    f.client(id).lock_session();
    f.double_roundtrip(id);
    f.double_roundtrip(id);
    assert!(f.hecate().hecate.wm.is_locked());
    let t = &f.hecate().hecate.alt_tab;
    assert!(!t.open && t.anim.is_none(), "gone at once");
    f.hecate().do_action(Action::AltTabNext, None);
    assert!(!f.hecate().hecate.alt_tab.open, "nothing opens while locked");
}

#[test]
fn the_overview_and_alt_tab_do_not_stack() {
    let (mut f, _, _) = three();
    f.hecate().open_overview();
    f.hecate().do_action(Action::AltTabNext, None);
    assert!(!f.hecate().hecate.alt_tab.open, "not over the overview");
    f.hecate().close_overview(None);
    f.hecate().do_action(Action::AltTabNext, None);
    f.hecate().open_overview();
    f.dispatch();
    assert!(!f.hecate().hecate.alt_tab.open, "the overview closes it");
}

#[test]
fn minimized_windows_are_listed_and_come_back_when_picked() {
    let (mut f, _, [a, ..]) = three();
    f.hecate().set_minimized(&a, true);
    f.hecate().do_action(Action::AltTabPrev, None);
    assert!(names(&mut f).contains(&"a".to_string()));
    assert_eq!(selected(&mut f), "a");
    f.hecate().do_action(Action::AltTabCommit, None);
    assert!(!a.data().minimized);
    assert_eq!(focused(&mut f), "a");
}

#[test]
fn a_window_on_another_workspace_switches_there() {
    use crate::config::action::WorkspaceRef;
    let (mut f, _, [a, ..]) = three();
    f.hecate().focus_window(&a);
    f.hecate()
        .do_action(Action::MoveToWorkspace(WorkspaceRef::Index(2)), None);
    let ws = a.data().workspace;
    assert!(!f.hecate().hecate.wm.is_workspace_active(ws));
    f.hecate().do_action(Action::AltTabPrev, None);
    // a was focused last: first in the list, so prev from 0 wraps to the oldest; pick a.
    let i = f
        .hecate()
        .hecate
        .alt_tab
        .entries
        .iter()
        .position(|w| *w == a)
        .unwrap();
    f.hecate().hecate.alt_tab.index = i;
    f.hecate().do_action(Action::AltTabCommit, None);
    assert!(f.hecate().hecate.wm.is_workspace_active(ws));
    assert_eq!(focused(&mut f), "a");
}

#[test]
fn it_is_drawn_after_the_delay_and_shows_the_cards() {
    let (mut f, id) = setup();
    if !f.enable_rendering() {
        return;
    }
    let _ = id;
    let mut f = {
        // A look with known colours.
        let mut f = Fixture::with_toml(
            "[general]\nbackground_color = \"#102030\"\n[border]\nbackground = \"#203040\"\n\
             [border.color]\nactive = \"#00ffff\"\n[border.label]\ncolor = \"#ffffff\"\n\
             [animations]\nenable = false\n",
        );
        if !f.enable_rendering() {
            return;
        }
        f.add_output("headless-1", (1920, 1080));
        f.manual_clock();
        f
    };
    let id = f.add_client();
    f.map_window(id, (300, 200), RED, Some("a"));
    f.map_window(id, (300, 200), BLUE, Some("b"));
    f.hecate().do_action(Action::AltTabNext, None);
    let geo = f.hecate().hecate.alt_tab.geometry.clone().unwrap();
    let p = geo.panel;
    // Not yet: the delay.
    let frame = f.render("headless-1");
    let fill = (p.loc.x + 12, p.loc.y + p.size.h - 3 - 5 - 2);
    assert_ne!(
        &frame.pixel(fill.0, fill.1)[..3],
        [0x20, 0x30, 0x40],
        "nothing during the delay"
    );
    f.advance_clock(200);
    f.dispatch();
    let frame = f.render("headless-1");
    frame.assert_rgb(
        p.loc.x,
        p.loc.y + p.size.h / 2,
        [0, 255, 255],
        "the outer frame line",
    );
    frame.assert_rgb(p.loc.x + 2, p.loc.y + p.size.h / 2, [0x20, 0x30, 0x40], "the gap");
    frame.assert_rgb(
        p.loc.x + 3,
        p.loc.y + p.size.h / 2,
        [0, 255, 255],
        "the inner line",
    );
    frame.assert_rgb(
        p.loc.x + 8,
        p.loc.y + p.size.h / 2,
        [0x20, 0x30, 0x40],
        "the surface",
    );
    // The selected card (b is focused, so a) shows a's red, the other one blue.
    let card = |i: usize| geo.cards[i].preview;
    let centre = |r: smithay::utils::Rectangle<i32, smithay::utils::Logical>| {
        (r.loc.x + r.size.w / 2, r.loc.y + r.size.h / 2)
    };
    let (x, y) = centre(card(1));
    frame.assert_rgb(x, y, [255, 0, 0], "a's preview, second card");
    let (x, y) = centre(card(0));
    frame.assert_rgb(x, y, [0, 0, 255], "b's preview, first card");
    // The selected preview has the double frame line in the frame colour.
    let c = card(1);
    frame.assert_rgb(
        c.loc.x,
        c.loc.y + c.size.h / 2,
        [0, 255, 255],
        "selected preview line",
    );
    frame.assert_rgb(
        c.loc.x + 3,
        c.loc.y + c.size.h / 2,
        [0, 255, 255],
        "its second line",
    );
    let c0 = card(0);
    assert_ne!(
        &frame.pixel(c0.loc.x, c0.loc.y + c0.size.h / 2)[..3],
        [0, 255, 255],
        "not on the other one"
    );
    // The windows themselves are still drawn underneath, outside the panel.
    let red = f.windows()[0].clone();
    let rect = f.hecate().hecate.wm.window_rect(&red);
    if !p.contains((rect.loc.x + 2, rect.loc.y + 2)) {
        frame.assert_rgb(
            rect.loc.x + 2,
            rect.loc.y + 2,
            [255, 0, 0],
            "the desktop under it",
        );
    }
}

#[test]
fn clicking_a_card_switches_to_it() {
    let (mut f, id, _) = three();
    f.hecate().do_action(Action::AltTabNext, None);
    wait_shown(&mut f);
    let card = f.hecate().hecate.alt_tab.geometry.as_ref().unwrap().cards[2].rect;
    let pos = (card.loc.x as f64 + 20., card.loc.y as f64 + 20.).into();
    assert!(
        f.hecate()
            .alt_tab_button(pos, crate::config::keys::BTN_LEFT, true)
    );
    assert!(
        f.hecate()
            .alt_tab_button(pos, crate::config::keys::BTN_LEFT, false),
        "its release too"
    );
    f.double_roundtrip(id);
    assert!(!f.hecate().hecate.alt_tab.open);
    assert_eq!(focused(&mut f), "a");
    // Outside the panel nothing is taken.
    f.hecate().do_action(Action::AltTabNext, None);
    wait_shown(&mut f);
    assert!(
        !f.hecate()
            .alt_tab_button((5., 5.).into(), crate::config::keys::BTN_LEFT, true)
    );
}

#[test]
fn the_open_transition_runs_and_ends() {
    let mut f = Fixture::with_toml(
        "[animations.layer_open]\nstyle = \"pixelate\"\nms = 300\ncell = 16\ncurve = \"linear\"\n\
         [animations.layer_close]\nstyle = \"pixelate\"\nms = 300\ncell = 16\ncurve = \"linear\"\n",
    );
    f.add_output("headless-1", (1920, 1080));
    f.manual_clock();
    let id = f.add_client();
    f.map_window(id, (300, 200), RED, Some("a"));
    f.map_window(id, (300, 200), BLUE, Some("b"));
    f.hecate().do_action(Action::AltTabNext, None);
    let now = f.hecate().hecate.wm.clock.now();
    assert!(
        !f.hecate().hecate.alt_tab.animating(now),
        "waiting out the delay is a timer's, not a frame's"
    );
    wait_shown(&mut f);
    let now = f.hecate().hecate.wm.clock.now();
    assert!(f.hecate().hecate.alt_tab.anim.is_some());
    assert!(f.hecate().hecate.alt_tab.animating(now));
    f.advance_clock(400);
    f.dispatch();
    let now = f.hecate().hecate.wm.clock.now();
    assert!(f.hecate().hecate.alt_tab.anim.is_none());
    assert!(!f.hecate().hecate.alt_tab.animating(now));
    // Closing keeps it visible until the transition is over, then forgets the windows.
    f.hecate().do_action(Action::AltTabCancel, None);
    let now = f.hecate().hecate.wm.clock.now();
    assert!(f.hecate().hecate.alt_tab.is_visible(now));
    f.advance_clock(400);
    f.dispatch();
    let t = &f.hecate().hecate.alt_tab;
    assert!(t.anim.is_none() && t.entries.is_empty() && t.geometry.is_none());
}

#[test]
fn many_windows_scroll_to_keep_the_selection_in_view() {
    let (mut f, id) = setup();
    for i in 0..12 {
        f.map_window(id, (200, 100), RED, Some(&format!("w{i}")));
    }
    f.hecate().do_action(Action::AltTabPrev, None);
    let g = f.hecate().hecate.alt_tab.geometry.clone().unwrap();
    let shown: Vec<usize> = g.cards.iter().map(|c| c.index).collect();
    assert!(shown.contains(&11), "the last one is in view: {shown:?}");
    assert!(g.panel.size.w <= 1920);
    f.hecate().do_action(Action::AltTabNext, None);
    let g = f.hecate().hecate.alt_tab.geometry.clone().unwrap();
    assert_eq!(g.cards[0].index, 0, "wrapped to the start");
}

fn frames_drawn(f: &mut Fixture) -> u32 {
    f.hecate()
        .hecate
        .output_state
        .values()
        .map(|s| s.frame_callback_sequence)
        .sum()
}

/// R2 #10: waiting out the show delay drew a frame per refresh.
#[test]
fn the_show_delay_draws_nothing_and_still_ends_by_itself() {
    let mut f = Fixture::with_toml("[animations]\nenable = false");
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (300, 200), RED, Some("a"));
    f.map_window(id, (300, 200), GREEN, Some("b"));
    for _ in 0..5 {
        f.dispatch();
    }
    f.hecate().do_action(Action::AltTabNext, None);
    f.dispatch();
    let opened = frames_drawn(&mut f);
    let start = std::time::Instant::now();
    while !f.hecate().hecate.alt_tab.shown {
        assert!(start.elapsed().as_secs() < 10, "never shown");
        assert_eq!(frames_drawn(&mut f), opened, "a frame during the delay");
        // Only what wakes the compositor by itself: its own event loop, no client.
        std::thread::sleep(std::time::Duration::from_millis(5));
        f.dispatch();
    }
    assert!(start.elapsed() >= std::time::Duration::from_millis(100));
    f.dispatch();
    assert!(frames_drawn(&mut f) > opened, "then it is drawn");
}

/// R2 #10: a title that keeps changing left a text buffer for every one it had.
#[test]
fn changing_titles_do_not_pile_up_text_buffers() {
    let (mut f, id, _) = three();
    if !f.enable_rendering() {
        return;
    }
    let window = f.client(id).state.windows[0].surface.clone();
    f.hecate().do_action(Action::AltTabNext, None);
    wait_shown(&mut f);
    f.advance_clock(2000);
    f.dispatch();
    f.render("headless-1");
    let before = f.hecate().hecate.alt_tab.cache.len();
    assert!(before > 0);
    for i in 0..20 {
        let w = f.client(id).window(&window);
        w.set_title(&format!("track {i}"));
        w.commit();
        f.double_roundtrip(id);
        f.render("headless-1");
    }
    let after = f.hecate().hecate.alt_tab.cache.len();
    assert!(after <= before + 2, "{before} buffers became {after}");
}

/// Larger text makes the switcher larger. It stays on every screen, and a click finds the card it
/// is on.
#[test]
fn it_follows_the_text_size() {
    for (name, size) in [
        ("wide", (1920, 1080)),
        ("small", (1366, 768)),
        ("tall", (1080, 1920)),
        ("tiny", (800, 600)),
    ] {
        let mut f = Fixture::new();
        f.add_output("headless-1", size);
        f.manual_clock();
        let id = f.add_client();
        for app in ["a", "b", "c"] {
            f.map_window(id, (300, 200), RED, Some(app));
        }
        let mut open = |scale: f64| {
            SET.set(Look { scale, strong: false });
            f.hecate().do_action(Action::AltTabNext, None);
            let g = f.hecate().hecate.alt_tab.geometry.clone().unwrap();
            f.hecate().do_action(Action::AltTabCancel, None);
            g
        };
        let (usual, larger) = (open(1.), open(2.));
        let screen = Rectangle::from_size(size.into());
        assert!(screen.contains_rect(larger.panel), "{name}: {:?}", larger.panel);
        assert!(
            larger.cards.iter().all(|c| larger.panel.contains_rect(c.rect)),
            "{name}"
        );
        assert!(larger.panel.contains_rect(larger.footer), "{name}");
        let line = |g: &Geometry| g.cards[0].caption.size.h;
        assert_eq!(line(&larger), 2 * line(&usual), "{name}");
        if name == "wide" || name == "small" {
            assert_eq!(larger.cards.len(), 3, "{name}: narrower cards rather than fewer");
        }
        f.hecate().do_action(Action::AltTabNext, None);
        wait_shown(&mut f);
        let card = f.hecate().hecate.alt_tab.geometry.as_ref().unwrap().cards[0];
        let corner = card.rect.loc + card.rect.size - Point::from((3, 3));
        let button = crate::config::keys::BTN_LEFT;
        assert!(f.hecate().alt_tab_button(corner.to_f64(), button, true));
        assert_eq!(
            focused(&mut f),
            "c",
            "{name}: the first card is the window in front"
        );
        SET.set(Look::default());
    }
}

/// Every pixel of the text becomes four at twice the size.
#[test]
fn its_text_is_drawn_larger() {
    let toml = "[border.tint]\ngold = \"#ffee00\"\n[animations]\nenable = false\n";
    let marks = |scale: f64| {
        let mut f = Fixture::with_toml(toml);
        if !f.enable_rendering() {
            return None;
        }
        f.add_output("headless-1", (1920, 1080));
        f.manual_clock();
        let id = f.add_client();
        f.map_window(id, (300, 200), RED, Some("a"));
        SET.set(Look { scale, strong: false });
        f.hecate().do_action(Action::AltTabNext, None);
        SET.set(Look::default());
        wait_shown(&mut f);
        let frame = f.render("headless-1");
        let c = f.hecate().hecate.alt_tab.geometry.as_ref().unwrap().cards[0].caption;
        let gold = |x, y| frame.pixel(x, y)[..3] == [0xff, 0xee, 0];
        let row = |y| (c.loc.x..c.loc.x + c.size.w).filter(|x| gold(*x, y)).count();
        Some((c.loc.y..c.loc.y + c.size.h).map(row).sum::<usize>())
    };
    let (Some(usual), Some(larger)) = (marks(1.), marks(2.)) else {
        return;
    };
    assert!(usual > 0);
    assert_eq!(larger, 4 * usual);
}
