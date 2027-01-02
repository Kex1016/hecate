use super::*;
use crate::config::Config;
use std::sync::Arc;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn screen(n: &str) -> Choice {
    Choice {
        key: format!("o:{n}"),
        short: n.into(),
        label: n.into(),
        screen: true,
        source: json!({ "output": n }),
    }
}

fn win(id: u64) -> Choice {
    Choice {
        key: format!("w:{id}"),
        short: format!("w{id}"),
        label: format!("w{id}"),
        screen: false,
        source: json!({ "window": id }),
    }
}

fn ask(multiple: bool) -> Ask {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = format!(
        "/share/test/{}",
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    Ask::from_question(
        &id,
        &json!({ "app_name": "discord", "monitors": true, "windows": true, "multiple": multiple,
                 "cursor": "embedded", "persist": 2, "again": "" }),
    )
}

/// A picker open on three screens and seven windows, the first screen selected.
fn share(multiple: bool) -> Share {
    let mut s = Share::default();
    s.begin(ask(multiple), &ctx());
    s.arm.backdate();
    s.seen = true;
    s.screens = vec![screen("DP-1"), screen("DP-2"), screen("HDMI-A-1")];
    s.windows = (1..=7).map(win).collect();
    s.category = Category::Screens;
    s.selected = "o:DP-1".into();
    s.chosen = if multiple {
        vec!["o:DP-1".into()]
    } else {
        Vec::new()
    };
    s
}

/// The answer the picker gave.
fn answered(s: &mut Share, m: Message) -> Value {
    let id = s.ask.as_ref().unwrap().id.clone();
    let _ = s.update(m, &ctx());
    crate::core::portal::take_answer(&id).expect("an answer")
}

#[test]
fn reads_the_question() {
    let a = ask(true);
    assert_eq!(a.app_name, "discord");
    assert!(a.monitors && a.windows && a.multiple && a.pointer_asked());
    assert_eq!(a.persist, 2);
    let a = Ask::from_question("/x", &json!({}));
    assert_eq!(a.app_name, "a program");
    assert!(a.monitors && !a.windows && !a.pointer_asked());
}

#[test]
fn arrows_and_hjkl_move_within_the_grid_and_tab_switches() {
    let mut s = share(false);
    let _ = s.update(Message::Key(Key::Named(Named::ArrowDown)), &ctx());
    assert_eq!(s.selected, "o:HDMI-A-1");
    let _ = s.update(Message::Key(Key::Character("l".into())), &ctx());
    assert_eq!(s.selected, "o:HDMI-A-1");
    let _ = s.update(Message::Key(Key::Named(Named::Tab)), &ctx());
    assert_eq!(s.category, Category::Windows);
    assert_eq!(s.selected, "w:1");
    let _ = s.update(Message::Key(Key::Character("j".into())), &ctx());
    assert_eq!(s.selected, "w:5");
    let _ = s.update(Message::Select("o:DP-2".into()), &ctx());
    assert_eq!(s.category, Category::Screens);
    assert_eq!(preview_keys(&s).len(), 10, "every source is previewed");
}

#[test]
fn enter_shares_the_selected_one_with_the_settings() {
    let mut s = share(false);
    let _ = s.update(Message::Pointer(0), &ctx());
    let _ = s.update(Message::Remember(1), &ctx());
    let a = answered(&mut s, Message::Key(Key::Named(Named::Enter)));
    assert_eq!(
        a,
        json!({ "response": 0, "sources": [{"output": "DP-1"}], "cursor": "hidden", "remember": true })
    );
    assert!(!s.open() && s.mapped, "closes through the pixelate");
    let _ = s.update(Message::Closed, &ctx());
    assert!(s.surfaces(&ctx()).is_empty());
}

#[test]
fn no_share_in_the_first_moments_nor_from_a_held_key() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    let enter = Physical::Code(Code::Enter);
    let press = |repeat| Message::Press(Key::Named(Named::Enter), enter, repeat);
    let mut s = share(false);
    s.arm.start();
    let id = s.ask.as_ref().unwrap().id.clone();
    let _ = s.update(press(false), &ctx());
    let _ = s.update(Message::Share("o:DP-1".into()), &ctx());
    assert!(s.open(), "Enter and the button do nothing at once");
    s.arm.backdate();
    s.seen = true;
    let _ = s.update(press(true), &ctx());
    assert!(
        s.open(),
        "the Enter held since the picker opened still does nothing"
    );
    let _ = s.update(Message::KeyUp(enter), &ctx());
    s.arm.age(std::time::Duration::from_millis(1100));
    let _ = s.update(press(false), &ctx());
    assert!(!s.open());
    assert_eq!(crate::core::portal::take_answer(&id).unwrap()["response"], 0);
    // Esc refuses at once.
    let mut s = share(false);
    s.arm.start();
    let id = s.ask.as_ref().unwrap().id.clone();
    let _ = s.update(
        Message::Press(Key::Named(Named::Escape), Physical::Code(Code::Escape), false),
        &ctx(),
    );
    assert_eq!(crate::core::portal::take_answer(&id).unwrap()["response"], 1);
}

#[test]
fn p_and_r_flip_the_pointer_and_remember() {
    let mut s = share(false);
    let shown = s.pointer_shown;
    let _ = s.update(Message::Key(Key::Character("p".into())), &ctx());
    let _ = s.update(Message::Key(Key::Character("r".into())), &ctx());
    assert_eq!(s.pointer_shown, !shown);
    assert!(s.remember);
    let _ = s.update(Message::Key(Key::Character("r".into())), &ctx());
    assert!(!s.remember);
}

#[test]
fn space_chooses_several_when_the_app_takes_several() {
    let mut s = share(true);
    let _ = s.update(Message::Key(Key::Named(Named::Tab)), &ctx());
    let _ = s.update(Message::Key(Key::Named(Named::Space)), &ctx());
    let _ = s.update(Message::Key(Key::Character("l".into())), &ctx());
    let _ = s.update(Message::Key(Key::Named(Named::Space)), &ctx());
    assert_eq!(s.chosen, ["o:DP-1", "w:1", "w:2"]);
    let _ = s.update(Message::Key(Key::Named(Named::Space)), &ctx());
    assert_eq!(s.chosen, ["o:DP-1", "w:1"], "space again drops it");
    let a = answered(&mut s, Message::Key(Key::Named(Named::Enter)));
    assert_eq!(a["sources"], json!([{"output": "DP-1"}, {"window": 1}]));
    assert_eq!(a["cursor"], "shown");
    // One at a time: space does nothing.
    let mut s = share(false);
    let _ = s.update(Message::Key(Key::Named(Named::Space)), &ctx());
    assert!(s.chosen.is_empty());
}

#[test]
fn escape_cancels_and_asks_again_first() {
    let mut s = share(false);
    let a = answered(&mut s, Message::Key(Key::Named(Named::Escape)));
    assert_eq!(a, json!({ "response": 1 }));

    let mut s = Share::default();
    let mut q = ask(false);
    q.again = "kitty: ~/src/hecate".into();
    s.begin(q, &ctx());
    assert!(s.again);
    let _ = s.update(Message::Key(Key::Character("j".into())), &ctx());
    assert!(s.again, "the picker waits for enter");
    s.arm.backdate();
    s.seen = true;
    let _ = s.update(Message::Key(Key::Named(Named::Enter)), &ctx());
    assert!(!s.again && s.open());
}

#[test]
fn the_asker_closing_drops_the_picker_without_an_answer() {
    let mut s = share(false);
    let id = s.ask.as_ref().unwrap().id.clone();
    let _ = s.portal_close("/r/other", &ctx());
    assert!(s.open());
    let _ = s.portal_close(&id, &ctx());
    assert!(!s.open());
    assert!(crate::core::portal::take_answer(&id).is_none());
}

#[test]
fn a_changed_window_is_selected_not_shared() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    let q = |multiple: bool| {
        Ask::from_question(
            "/share/test/again",
            &json!({ "app_name": "discord", "app_id": "com.example.Thief", "monitors": true, "windows": true,
                     "multiple": multiple, "again": "kitty: ~/src", "preselect": [{"window": 5}, {"output": "gone"}] }),
        )
    };
    let mut s = share(false);
    s.preselect(&q(false));
    assert_eq!((s.category, s.selected.as_str()), (Category::Windows, "w:5"));
    assert!(s.chosen.is_empty());
    s.preselect(&q(true));
    assert_eq!(s.chosen, ["w:5"]);
    // Nothing of it on offer: the first screen, as always.
    s.windows.clear();
    s.preselect(&q(true));
    assert_eq!(s.chosen, ["o:DP-1"]);
    assert_eq!(q(false).app_id, "com.example.Thief");

    // The Enter that opens the picker doesn't share as well.
    let mut s = share(false);
    s.again = true;
    let enter = Physical::Code(Code::Enter);
    let press = |repeat| Message::Press(Key::Named(Named::Enter), enter, repeat);
    let _ = s.update(press(false), &ctx());
    assert!(!s.again);
    let _ = s.update(press(false), &ctx());
    assert!(s.open(), "a second Enter at once");
    s.arm.backdate();
    s.seen = true;
    let _ = s.update(press(true), &ctx());
    assert!(s.open(), "the same Enter, held");
    // The toolkit's own repeats say they aren't.
    let _ = s.update(press(false), &ctx());
    assert!(s.open(), "still held");
    let _ = s.update(Message::Share("w:5".into()), &ctx());
    assert!(s.open(), "nor through a focused button");
    let _ = s.update(Message::KeyUp(enter), &ctx());
    s.arm.age(std::time::Duration::from_millis(1100));
    let _ = s.update(press(false), &ctx());
    assert!(!s.open(), "pressed again");
}

/// Two remembered things that are one window now: Space takes it out for good.
#[test]
fn a_source_is_preselected_once() {
    let ask = Ask::from_question(
        "/share/test/twice",
        &json!({ "app_name": "obs", "app_id": "obs", "monitors": true, "windows": true,
                 "multiple": true, "again": "kitty", "preselect": [{"window": 5}, {"window": 5}] }),
    );
    let mut s = share(false);
    s.preselect(&ask);
    assert_eq!(s.chosen, ["w:5"]);
}

/// The pointer and remember switches can be under the screen's edge: nothing shares until the
/// end of the dialog has been shown.
#[test]
fn nothing_shares_before_the_end_was_shown() {
    let mut s = share(false);
    s.seen = false;
    let id = s.ask.as_ref().unwrap().id.clone();
    let _ = s.update(Message::Key(Key::Named(Named::Enter)), &ctx());
    let _ = s.update(Message::Share("o:DP-1".into()), &ctx());
    assert!(s.open(), "shared unseen");
    let _ = s.update(Message::Seen(true), &ctx());
    let _ = s.update(Message::Key(Key::Named(Named::Enter)), &ctx());
    assert!(!s.open());
    assert_eq!(crate::core::portal::take_answer(&id).unwrap()["response"], 0);
}

/// A program takes its question back while "share" is held, and another one's comes up.
#[test]
fn a_held_share_does_not_share_with_the_next_program() {
    for multiple in [false, true] {
        let one = share(multiple);
        let (fresh, mut two) = (share(multiple), share(multiple));
        two.begin(ask(multiple), &ctx());
        (two.screens, two.windows) = (fresh.screens, fresh.windows);
        (two.selected, two.chosen) = (fresh.selected, fresh.chosen);
        two.seen = true;
        let said = haiiro_iced::testing::held(iced::Size::new(1080., 800.), || one.dialog(), || two.dialog());
        assert!(said.iter().any(|(was, _)| {
            matches!(
                was[..],
                [Message::Share(_)] | [Message::Key(Key::Named(Named::Enter))]
            )
        }));
        for (was, got) in said {
            assert!(got.is_empty(), "pressed {was:?}, said {got:?}");
        }
    }
}

/// The picker, or "asks again" before it, can come up in the middle of a sentence.
#[test]
fn typing_on_shares_nothing() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    use std::time::Duration;
    let enter = Physical::Code(Code::Enter);
    for (multiple, again) in [(false, false), (true, false), (false, true)] {
        let mut s = share(multiple);
        s.again = again;
        s.arm.start();
        let _ = s.update(Message::Drawn, &ctx());
        for (key, code) in crate::core::arm::line() {
            s.arm.age(Duration::from_millis(200));
            let what = format!("{key:?}");
            let _ = s.update(Message::Press(key, code, false), &ctx());
            let _ = s.update(Message::KeyUp(code), &ctx());
            assert!(s.open() && s.again == again, "{what} answered");
            assert!(!s.remember, "{what} remembers");
        }
        let _ = s.update(Message::Share("o:DP-1".into()), &ctx());
        assert!(s.open(), "the button right after the line");
        // a pause, and the same key is an answer
        s.arm.age(Duration::from_millis(1100));
        let press = Message::Press(Key::Named(Named::Enter), enter, false);
        let _ = s.update(press, &ctx());
        assert_eq!((s.open(), s.again), (again, false));
    }
}

/// Behind the lock screen it isn't seen, so its wait starts at the unlock.
#[test]
fn a_picker_behind_the_lock_waits_to_be_seen() {
    let c = ctx();
    let mut locked = ctx();
    locked.locking = true;
    let mut s = share(false);
    let _ = s.event(&Event::Outputs, &locked);
    assert!(s.surfaces(&locked).is_empty());
    assert_eq!(s.surfaces(&c).len(), 1, "unlocked");
    let yes = || Message::Share("o:DP-1".into());
    let _ = s.update(yes(), &c);
    assert!(s.open(), "it isn't back on screen yet");
    let _ = s.update(Message::Drawn, &c);
    let _ = s.update(Message::Seen(true), &c);
    let _ = s.update(yes(), &c);
    assert!(s.open(), "it has only just come back");
    s.arm.age(std::time::Duration::from_millis(1100));
    let _ = s.update(yes(), &c);
    assert!(!s.open());
}

#[test]
fn a_windows_own_title_stays_a_line() {
    let w = "\u{202e}one\n\n\ntwo";
    let a = Ask::from_question("/x", &json!({ "app_name": w, "again": w }));
    for t in [a.app_name, a.again] {
        assert!(!t.contains(['\n', '\u{202e}']), "{t:?}");
    }
}

/// Up, Up, Enter was meant for a terminal, but an arrow on a picker that was read picks.
#[test]
fn recalling_a_command_shares_nothing_and_an_arrow_still_picks() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    let enter = || Message::Press(Key::Named(Named::Enter), Physical::Code(Code::Enter), false);
    let mut s = share(false);
    s.arm.start();
    let _ = s.update(Message::Drawn, &ctx());
    for (wait, key, code) in crate::core::arm::recall() {
        s.arm.age(wait);
        let _ = s.update(Message::Press(key, code, false), &ctx());
        let _ = s.update(Message::KeyUp(code), &ctx());
    }
    let _ = s.update(enter(), &ctx());
    assert!(s.open(), "the Enter of the command");
    let _ = s.update(Message::KeyUp(Physical::Code(Code::Enter)), &ctx());

    s.arm.age(std::time::Duration::from_millis(1100));
    let down = Physical::Code(Code::ArrowDown);
    let _ = s.update(Message::Press(Key::Named(Named::ArrowDown), down, false), &ctx());
    let _ = s.update(enter(), &ctx());
    assert!(!s.open(), "an arrow, then Enter at once");
}
