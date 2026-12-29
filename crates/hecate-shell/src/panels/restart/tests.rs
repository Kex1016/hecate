use std::sync::Arc;

use super::*;
use crate::config::Config;
use crate::panels::gamepad::menu::button::PadEvent;
use iced::keyboard::key::Code;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn locked() -> Ctx {
    Ctx {
        locking: true,
        ..ctx()
    }
}

fn button(button: Button, pressed: bool) -> Message {
    Message::Pad(evdev::Input::Event(PadEvent {
        pad: 1,
        button,
        pressed,
    }))
}

fn key(key: Key, code: Code) -> Message {
    Message::Key(key, Modifiers::empty(), false, Physical::Code(code), false)
}

fn y() -> Message {
    key(Key::Character("y".into()), Code::KeyY)
}

/// Asked, on screen, and not read yet.
fn fresh() -> Restart {
    let mut r = Restart::default();
    r.ask();
    let _ = r.update(Message::Drawn(1), &ctx());
    r
}

/// Asked, and there to be answered.
fn read() -> Restart {
    let mut r = fresh();
    r.arm.backdate();
    let _ = r.update(Message::Seen(true), &ctx());
    r
}

/// A held for as long as it takes.
fn hold(r: &mut Restart) {
    let _ = r.update(button(Button::A, true), &ctx());
    r.hold = r.hold.map(|t| t - HOLD_A);
    let _ = r.update(Message::Tick, &ctx());
}

fn keeps() -> Blocker {
    Blocker {
        app_id: "app.zen_browser.zen".into(),
        flags: blockers::LOGOUT,
        reason: "Download in progress".into(),
    }
}

#[test]
fn a_held_a_restarts_and_a_short_one_does_not() {
    let _pads = menu::test_pads();
    let mut r = read();
    let _ = r.update(button(Button::A, true), &ctx());
    let _ = r.update(Message::Tick, &ctx());
    let _ = r.update(button(Button::A, false), &ctx());
    let _ = r.update(Message::Tick, &ctx());
    assert!(r.open && !r.querying, "let go too early");
    hold(&mut r);
    assert!(r.querying, "the apps are asked first");
    let _ = r.update(Message::Queried(1, vec![]), &ctx());
    assert_eq!((r.restarts, r.open), (1, false));
}

/// Whatever was pressed in Steam as the question came up answers nothing, "later" included:
/// that would lose the question.
#[test]
fn nothing_answers_before_it_was_read() {
    let _pads = menu::test_pads();
    let mut r = fresh();
    for m in [
        button(Button::A, true),
        button(Button::B, true),
        y(),
        Message::Yes(1),
    ] {
        let _ = r.update(m, &ctx());
        assert!(r.open && r.hold.is_none() && !r.querying);
    }
    // the y from before is still down
    r.arm.backdate();
    let _ = r.update(Message::Seen(true), &ctx());
    let _ = r.update(y(), &ctx());
    assert!(!r.querying);
    let _ = r.update(Message::KeyUp(Physical::Code(Code::KeyY)), &ctx());
    let _ = r.update(y(), &ctx());
    assert!(r.querying);
}

#[test]
fn a_yes_waits_for_the_end_of_the_words() {
    let _pads = menu::test_pads();
    let mut r = fresh();
    r.arm.backdate();
    let _ = r.update(y(), &ctx());
    hold(&mut r);
    let _ = r.update(Message::Yes(1), &ctx());
    assert!(r.open && !r.querying, "Seen(true) was never said");
}

#[test]
fn later_closes_it() {
    let _pads = menu::test_pads();
    for m in [
        button(Button::B, true),
        key(Key::Named(Named::Escape), Code::Escape),
        key(Key::Character("n".into()), Code::KeyN),
        Message::Later(1),
    ] {
        let mut r = read();
        let _ = r.update(m, &ctx());
        assert!(!r.open);
        assert_eq!(r.surfaces(&ctx()).len(), 1, "drawn while it pixelates out");
        let _ = r.update(Message::Closed, &ctx());
        assert!(r.surfaces(&ctx()).is_empty());
        assert_eq!(r.restarts, 0);
    }
}

#[test]
fn an_app_that_keeps_the_session_is_asked_about() {
    let _pads = menu::test_pads();
    let mut r = read();
    hold(&mut r);
    let _ = r.update(Message::Queried(1, vec![keeps()]), &ctx());
    assert!(r.open && r.restarts == 0);
    // a new question: the yes to the one before says nothing to it
    let _ = r.update(Message::Yes(1), &ctx());
    let _ = r.update(Message::Tick, &ctx());
    assert_eq!(r.restarts, 0);
    let _ = r.update(Message::Drawn(2), &ctx());
    r.arm.backdate();
    let _ = r.update(Message::Seen(true), &ctx());
    hold(&mut r);
    assert_eq!(r.restarts, 1);
}

/// "Later" while the apps are still being asked holds.
#[test]
fn an_answer_after_later_restarts_nothing() {
    let _pads = menu::test_pads();
    let mut r = read();
    hold(&mut r);
    let _ = r.update(Message::Later(1), &ctx());
    let _ = r.update(Message::Queried(1, vec![]), &ctx());
    assert_eq!(r.restarts, 0);
    // nor does it answer a question asked since
    r.ask();
    let _ = r.update(Message::Queried(1, vec![]), &ctx());
    assert!(r.open && r.restarts == 0);
}

#[test]
fn it_has_the_pads_only_while_it_can_be_answered() {
    let _pads = menu::test_pads();
    let taken = || evdev::grab_until().is_some();
    let asking = || menu::ASKING.load(Ordering::Relaxed);
    let mut r = read();
    assert!(taken() && asking());
    // the lock needs the pad, and nothing is drawn or answered under it
    let _ = r.update(Message::Tick, &locked());
    assert!(!taken() && !asking() && r.surfaces(&locked()).is_empty());
    let _ = r.update(y(), &locked());
    let _ = r.update(button(Button::B, true), &locked());
    assert!(r.open && !r.querying);
    // back with the unlock, and it has to be read again
    let _ = r.update(Message::Tick, &ctx());
    assert!(taken() && asking() && !r.arm.ready());
    // the reader gave them back by itself
    evdev::grab(None);
    let _ = r.update(Message::Pad(evdev::Input::Grabbed(false)), &ctx());
    assert!(taken());
    let _ = r.update(Message::Later(1), &ctx());
    assert!(!taken() && !asking());
}

/// The shell menu that was open closes without giving away the question's pads.
#[test]
fn the_shell_menu_leaves_the_pads_alone() {
    let _pads = menu::test_pads();
    let c = ctx();
    let mut m = menu::ShellMenu::default();
    let _ = m.shortcut("padMenuOpen", true, &c);
    assert!(m.open);
    let mut r = read();
    let _ = m.update(menu::Message::Tick, &c);
    assert!(!m.open && evdev::grab_until().is_some());
    let _ = m.shortcut("padMenuOpen", true, &c);
    assert!(!m.open, "nor does it open over the question");
    let _ = r.update(Message::Later(1), &c);
}

#[test]
fn with_gamepads_off_the_pads_stay_steams() {
    let _pads = menu::test_pads();
    let mut config = Config::default();
    config.gamepad.enable = false;
    let c = Ctx::new(Arc::new(config));
    let mut r = Restart::default();
    r.ask();
    let _ = r.update(Message::Drawn(1), &c);
    assert!(evdev::grab_until().is_none() && r.open);
    let _ = r.update(Message::Later(1), &c);
}

#[test]
fn asking_twice_is_one_question() {
    let _pads = menu::test_pads();
    let mut r = read();
    r.ask();
    assert_eq!(r.asked, 1);
    assert!(r.arm.ready());
    let _ = r.update(Message::Later(1), &ctx());
}
