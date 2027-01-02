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

/// Long enough on screen, with nobody typing.
fn wait(r: &mut Restart) {
    r.arm.backdate();
    r.quiet = None;
}

/// Asked, and there to be answered.
fn read() -> Restart {
    let mut r = fresh();
    wait(&mut r);
    let _ = r.update(Message::Seen(true), &ctx());
    r
}

/// A held for as long as it takes.
fn hold(r: &mut Restart) {
    let _ = r.update(button(Button::A, true), &ctx());
    for _ in 0..HOLD_A.as_millis() / STEP.as_millis() {
        tick_after(r, STEP);
    }
}

/// The next tick, this long after the one before.
fn tick_after(r: &mut Restart, gap: Duration) {
    r.hold = r.hold.map(|(held, last)| (held, last - gap));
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
    let _ = r.update(Message::Queried(1, Kept::default()), &ctx());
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
    wait(&mut r);
    let _ = r.update(Message::Seen(true), &ctx());
    let _ = r.update(y(), &ctx());
    assert!(!r.querying);
    let _ = r.update(Message::KeyUp(Physical::Code(Code::KeyY)), &ctx());
    // a key that is held is typing as well
    wait(&mut r);
    let _ = r.update(y(), &ctx());
    assert!(r.querying);
}

#[test]
fn a_yes_waits_for_the_end_of_the_words() {
    let _pads = menu::test_pads();
    let mut r = fresh();
    wait(&mut r);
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

fn kept(blocking: Vec<Blocker>, unknown: bool) -> Kept {
    Kept { blocking, unknown }
}

/// Crossroads hung: that is no "nothing keeps it".
#[test]
fn no_answer_from_the_apps_is_asked_about() {
    let _pads = menu::test_pads();
    let mut r = read();
    hold(&mut r);
    let _ = r.update(Message::Queried(1, kept(vec![], true)), &ctx());
    assert!(r.open && r.restarts == 0);
    let _ = r.update(Message::Drawn(2), &ctx());
    wait(&mut r);
    let _ = r.update(Message::Seen(true), &ctx());
    hold(&mut r);
    assert_eq!(r.restarts, 1, "asked once, not for ever");
}

#[test]
fn an_app_that_keeps_the_session_is_asked_about() {
    let _pads = menu::test_pads();
    let mut r = read();
    hold(&mut r);
    let _ = r.update(Message::Queried(1, kept(vec![keeps()], false)), &ctx());
    assert!(r.open && r.restarts == 0);
    // a new question: the yes to the one before says nothing to it
    let _ = r.update(Message::Yes(1), &ctx());
    let _ = r.update(Message::Tick, &ctx());
    assert_eq!(r.restarts, 0);
    let _ = r.update(Message::Drawn(2), &ctx());
    wait(&mut r);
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
    let _ = r.update(Message::Queried(1, Kept::default()), &ctx());
    assert_eq!(r.restarts, 0);
    // nor does it answer a question asked since
    r.ask();
    let _ = r.update(Message::Queried(1, Kept::default()), &ctx());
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

/// It can come up in the middle of a sentence. Nothing in the line answers it, its Enter included.
#[test]
fn typing_on_answers_nothing() {
    let _pads = menu::test_pads();
    let mut r = fresh();
    for c in "any way, type y or n here\n".chars() {
        // 200 ms a key; the arm has long been ready
        r.arm.backdate();
        r.quiet = r.quiet.map(|t| t - Duration::from_millis(200));
        let _ = r.update(Message::Seen(true), &ctx());
        let (k, code) = match c {
            '\n' => (Key::Named(Named::Enter), Code::Enter),
            'y' => (Key::Character("y".into()), Code::KeyY),
            'n' => (Key::Character("n".into()), Code::KeyN),
            c => (Key::Character(c.to_string().into()), Code::KeyA),
        };
        let _ = r.update(key(k, code), &ctx());
        let _ = r.update(Message::KeyUp(Physical::Code(code)), &ctx());
        assert!(r.open && !r.querying, "{c:?} answered");
    }
    // a pause, and the same key is an answer
    wait(&mut r);
    let _ = r.update(y(), &ctx());
    assert!(r.querying);
}

/// After a stall the release may still be in the queue behind the ticks.
#[test]
fn a_stall_is_not_a_held_a() {
    let _pads = menu::test_pads();
    let mut r = read();
    let _ = r.update(button(Button::A, true), &ctx());
    for _ in 0..3 {
        tick_after(&mut r, Duration::from_secs(5));
    }
    let _ = r.update(button(Button::A, false), &ctx());
    let _ = r.update(Message::Tick, &ctx());
    assert!(r.open && !r.querying);
}

#[test]
fn a_new_window_has_to_be_read_again() {
    let _pads = menu::test_pads();
    let mut r = read();
    let _ = r.update(Message::Drawn(1), &ctx());
    let _ = r.update(y(), &ctx());
    let _ = r.update(Message::Yes(1), &ctx());
    let _ = r.update(button(Button::B, true), &ctx());
    assert!(r.open && !r.querying && !r.arm.ready());
}

/// Where each frame takes 300 ms the ticks come late, and in heaps.
#[test]
fn a_held_a_restarts_on_a_slow_screen_too() {
    let _pads = menu::test_pads();
    let mut r = read();
    let _ = r.update(button(Button::A, true), &ctx());
    for _ in 0..HOLD_A.as_millis() / STEP.as_millis() {
        tick_after(&mut r, Duration::from_millis(300));
        for _ in 0..10 {
            let _ = r.update(Message::Tick, &ctx());
        }
    }
    assert!(r.querying);
}

/// Until the pads are the question's, Steam hears what is pressed.
#[test]
fn a_pad_that_was_not_taken_answers_nothing() {
    let _pads = menu::test_pads();
    let mut r = read();
    r.grabbed = None;
    let _ = r.pad(
        evdev::Input::Event(PadEvent {
            pad: 1,
            button: Button::B,
            pressed: true,
        }),
        &ctx(),
    );
    assert!(r.open);
}

#[test]
fn a_game_that_was_started_since_is_seen() {
    let proc = tempfile::tempdir().unwrap();
    let run = |pid: &str, line: &[u8]| {
        std::fs::create_dir(proc.path().join(pid)).unwrap();
        std::fs::write(proc.path().join(pid).join("cmdline"), line).unwrap();
    };
    run("1", b"/home/a/.steam/steam.sh\0-gamepadui\0");
    run("2", b"grep\0reaper SteamLaunch AppId=730\0");
    assert!(!game_runs(proc.path()));
    run("3", b"/home/a/.steam/reaper\0SteamLaunch\0AppId=730\0--\0game\0");
    assert!(game_runs(proc.path()));
}
