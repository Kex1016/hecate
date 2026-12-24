//! The mouse.

use super::*;
use haiiro_iced::iced::mouse::{Button, Event as M};

impl Tab {
    pub fn down(&mut self, col: u16, row: u16) {
        self.mouse(col, row, M::ButtonPressed(Button::Left));
    }

    /// The window is made anew for every event here, so what it keeps of a drag is said by hand.
    pub fn act(&mut self, act: MouseAct, col: u16, row: u16, mods: Modifiers) {
        self.act_beyond(act, col, row, mods, 0);
    }

    fn act_beyond(&mut self, act: MouseAct, col: u16, row: u16, mods: Modifiers, beyond: i32) {
        let spot = Spot {
            col,
            row,
            x: f32::from(col) * 8. + 1.,
            y: f32::from(row) * 16. + 8.,
            beyond,
        };
        self.hear(Message::Input(Input::Mouse(Mouse {
            act,
            spot,
            mods,
            held: None,
        })));
    }

    fn drag(&mut self, from: (u16, u16), to: (u16, u16), mods: Modifiers) {
        let (button, count) = (Button::Left, 1);
        self.act(MouseAct::Down { button, count }, from.0, from.1, mods);
        self.act(MouseAct::Move, to.0, to.1, mods);
        self.act(MouseAct::Up { button }, to.0, to.1, mods);
    }
}

pub const NONE: Modifiers = Modifiers::empty();

#[test]
fn a_drag_selects_and_never_copies() {
    let mut t = tab("printf 'alpha beta\\ngamma delta\\n'; cat");
    t.shows("delta");
    t.drag((6, 0), (5, 1), NONE);
    t.until("selected", |t| t.primary.clone().filter(|p| p == "beta\ngamma"));
    assert_eq!(
        t.clipboard, None,
        "the clipboard only changes when it is asked to"
    );
    assert_eq!(t.hand.section(), None, "at the prompt it is no mode");
    t.run("copy");
    t.until("copied", |t| t.clipboard.clone().filter(|c| c == "beta\ngamma"));
    assert!(t.settle().selected.is_some());
    // typing goes on, and what was selected isn't any more
    t.typed("x");
    assert_eq!(t.settle().selected, None);
    t.shows("x");
}

#[test]
fn two_clicks_take_a_word_and_three_a_line() {
    let mut t = tab("echo 'alpha beta gamma'; cat");
    t.shows("gamma");
    let button = Button::Left;
    for (count, text) in [(2, "beta"), (3, "alpha beta gamma")] {
        t.act(MouseAct::Down { button, count }, 7, 0, NONE);
        t.act(MouseAct::Up { button }, 7, 0, NONE);
        t.until(text, |t| t.primary.clone().filter(|p| p == text));
    }
    // a click alone takes nothing
    t.primary = None;
    t.act(MouseAct::Down { button, count: 1 }, 7, 0, NONE);
    t.act(MouseAct::Up { button }, 7, 0, NONE);
    assert_eq!(t.settle().selected, None);
    assert_eq!(t.primary, None);
}

#[test]
fn a_block_with_ctrl() {
    let mut t = tab("printf 'abcdef\\nghijkl\\n'; cat");
    t.shows("ghijkl");
    t.drag((1, 0), (4, 1), Modifiers::CTRL);
    t.until("a block", |t| t.primary.clone().filter(|p| p == "bcd\nhij"));
}

#[test]
fn a_program_that_takes_the_mouse_gets_it_unless_shift_is_held() {
    let mut t =
        tab("stty raw -echo; printf '\\033[?1002;1006hready'; dd bs=1 count=9 2>/dev/null | od -c; cat");
    t.shows("ready");
    t.until("the mouse is its", |t| t.term.frame().mouse.then_some(()));
    t.drag((0, 0), (5, 0), Modifiers::SHIFT);
    t.until("shift selects", |t| t.primary.clone().filter(|p| p == "ready"));
    let button = Button::Left;
    t.act(MouseAct::Down { button, count: 1 }, 2, 0, NONE);
    // ESC [ < 0 ; 3 ; 1 M
    t.shows("<   0   ;   3   ;   1   M");
}

#[test]
fn the_wheel_is_arrows_for_a_full_screen_program_without_the_mouse() {
    let mut t = tab("stty raw -echo; printf '\\033[?1049hfull'; dd bs=1 count=9 2>/dev/null | od -c; cat");
    t.shows("full");
    t.until("its screen", |t| t.term.frame().alternate.then_some(()));
    t.act(MouseAct::Wheel { rows: 3, cols: 0 }, 2, 0, NONE);
    t.shows("[   B 033   [   B 033   [   B");
    assert_eq!(t.hand.section(), None);
}

#[test]
fn a_drag_past_the_edge_goes_on() {
    let mut t = tab("i=1; while [ $i -le 100 ]; do echo \"line $i\"; i=$((i+1)); done; cat");
    t.shows("line 100");
    let button = Button::Left;
    t.act(MouseAct::Down { button, count: 1 }, 3, 5, NONE);
    t.act_beyond(MouseAct::Move, 3, 0, NONE, -2);
    t.until("the view goes along", |t| {
        (t.term.frame().scroll.below() > 20).then_some(())
    });
    t.act_beyond(MouseAct::Up { button }, 3, 0, NONE, -2);
    let text = t.until("selected", |t| t.primary.clone());
    assert!(text.lines().count() > 20, "{text}");
    let below = t.term.frame().scroll.below();
    std::thread::sleep(PULL * 3);
    t.settle();
    assert_eq!(t.term.frame().scroll.below(), below, "it ended with the button");
}

#[test]
fn a_middle_click_pastes_what_is_selected() {
    let mut t = tab("cat");
    t.primary = Some("picked".into());
    let button = Button::Middle;
    t.act(MouseAct::Down { button, count: 1 }, 3, 2, NONE);
    t.act(MouseAct::Up { button }, 3, 2, NONE);
    t.shows("picked");
}

#[test]
fn ctrl_shows_a_link_and_a_click_opens_it() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("a.rs"), "").unwrap();
    let mut t = tab(&format!("echo {}/a.rs:7; cat", folder.path().display()));
    t.shows("a.rs");
    t.act(MouseAct::Move, 4, 0, Modifiers::CTRL);
    t.until("it is shown", |t| t.hand.hover.clone());
    t.act(MouseAct::Move, 4, 0, NONE);
    assert!(t.hand.hover.is_none());
    // ctrl alone shows it, too
    t.event(named(Named::Control));
    t.until("it is shown", |t| t.hand.hover.clone());
    let button = Button::Left;
    t.act(MouseAct::Down { button, count: 1 }, 4, 0, Modifiers::CTRL);
    t.act(MouseAct::Up { button }, 4, 0, Modifiers::CTRL);
    t.until("opened", |t| t.hosts.pop());
}

#[test]
fn a_link_that_changes_under_the_button_is_shown_first() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["a.rs", "b.rs"] {
        std::fs::write(folder.path().join(name), "").unwrap();
    }
    let mut t = tab(&format!(
        "cd {}; printf 'a.rs:7'; read a; printf '\\033[H\\033[Kb.rs:7\\n'; cat",
        folder.path().display()
    ));
    t.shows("a.rs");
    t.act(MouseAct::Move, 2, 0, Modifiers::CTRL);
    t.until("it is shown", |t| t.hand.hover.clone());
    let button = Button::Left;
    t.act(MouseAct::Down { button, count: 1 }, 2, 0, Modifiers::CTRL);
    t.press(Named::Enter);
    t.shows("b.rs");
    t.act(MouseAct::Up { button }, 2, 0, Modifiers::CTRL);
    let link = t.until("it asks", |t| t.hand.picked().cloned());
    assert!(link.target.address().ends_with("b.rs:7"));
    assert!(t.hosts.is_empty());
    t.press(Named::Enter);
    t.until("opened", |t| t.hosts.pop());
}

#[test]
fn a_ctrl_click_on_a_trick_shows_it_first() {
    let mut t =
        tab("printf '\\033]8;;file:///etc/passwd\\033\\\\https://docs.haiiro.moe\\033]8;;\\033\\\\\\n'; cat");
    t.shows("docs.haiiro.moe");
    let button = Button::Left;
    t.act(MouseAct::Down { button, count: 1 }, 4, 0, Modifiers::CTRL);
    t.act(MouseAct::Up { button }, 4, 0, Modifiers::CTRL);
    t.until("it asks", |t| t.hand.picked().map(|_| ()));
    t.settle();
    assert!(t.hosts.is_empty());
    t.press(Named::Escape);
    t.settle();
    assert_eq!(t.hand.mode, Mode::Prompt);
}

#[test]
fn the_menu_does_what_it_says() {
    let mut t = tab(&format!(
        "{MARKS} run 'echo one; echo two'; mark A; printf '> '; mark B; cat"
    ));
    t.shows("two\n>");
    let button = Button::Right;
    let menu = |t: &mut Tab| {
        t.act(MouseAct::Down { button, count: 1 }, 1, 1, NONE);
        t.act(MouseAct::Up { button }, 1, 1, NONE);
        t.until("all of its entries", |t| {
            t.hand.menu.as_ref().filter(|m| m.waits == 0)?.output
        });
    };
    menu(&mut t);
    let items = view::items(t.hand.menu.as_ref().unwrap(), &t.seen());
    let at = items
        .iter()
        .position(|i| i.words == "copy this command's output")
        .unwrap();
    assert!(!items[0].on, "nothing is selected");
    let id = t.hand.menu.as_ref().unwrap().id;
    t.hear(Message::Own(Own::Menu(id, at)));
    t.until("copied", |t| t.clipboard.clone().filter(|c| c == "one\ntwo"));
    assert!(t.hand.menu.is_none());
    // by key, and the program hears nothing of it
    menu(&mut t);
    t.clipboard = Some("three".into());
    t.typed("p");
    t.shows("> three");
    menu(&mut t);
    t.press(Named::Escape);
    assert!(t.hand.menu.is_none());
    // a click beside it only closes it
    menu(&mut t);
    t.down(57, 12);
    assert!(t.hand.menu.is_none());
    assert_eq!(t.hand.drag, Some(Drag::Done));
}

#[test]
fn a_click_moves_the_place_in_scroll_mode() {
    let mut t = tab("printf 'a\\nb\\nc\\nd\\n'; cat");
    t.shows("d");
    t.run("scroll");
    t.settle();
    t.drag((0, 1), (0, 1), NONE);
    assert_eq!(t.settle().place, Some(1));
    t.drag((0, 1), (1, 2), NONE);
    t.until("it selects now", |t| {
        (t.hand.section() == Some("select")).then_some(())
    });
    t.run("move line 1");
    assert_eq!(
        t.settle().selected.map(|s| s.lines),
        Some(3),
        "keys go on with it"
    );
}
