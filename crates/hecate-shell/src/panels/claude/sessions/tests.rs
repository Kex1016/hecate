use haiiro_iced::testing::press_stays;

use super::*;
use crate::panels::claude::toasts::Entry;
use crate::services::claude::bridge::{Request, Session, State as Bridge};

fn entry(kind: Kind) -> Entry {
    Entry {
        key: "k".into(),
        kind,
        shown: true,
        session_id: "s".into(),
        request_id: "r".into(),
        repo: "hecate".into(),
        verb: "run".into(),
        subject: "ls".into(),
        command: String::new(),
        command_cut: false,
        summary: String::new(),
        error: String::new(),
        can_always: false,
        always_label: String::new(),
        always_where: String::new(),
        expire_at: 0,
    }
}

#[test]
fn a_toast_with_a_command_is_taller_than_one_without() {
    let bare = toast_height(&entry(Kind::Permission));
    let mut with = entry(Kind::Permission);
    with.command = "cargo build --release\ncargo test".into();
    assert!(toast_height(&with) > bare);
}

#[test]
fn a_long_command_adds_the_more_line_and_a_long_title_wraps() {
    let mut e = entry(Kind::Permission);
    e.command = "x".repeat(400);
    let long = toast_height(&e);
    e.command = "x".repeat(100);
    assert!(long > toast_height(&e));
    let mut short = entry(Kind::Permission);
    let base = toast_height(&short);
    short.subject = "s".repeat(60);
    assert!(toast_height(&short) > base);
}

#[test]
fn a_done_toast_grows_with_its_summary_up_to_three_lines() {
    let bare = toast_height(&entry(Kind::Done));
    let mut e = entry(Kind::Done);
    e.summary = "word ".repeat(10);
    let one = toast_height(&e);
    e.summary = "word ".repeat(200);
    let many = toast_height(&e);
    assert!(one > bare && many > one);
    e.summary = "word ".repeat(2000);
    assert_eq!(toast_height(&e), many, "capped at three lines");
}

#[test]
fn nothing_answers_a_permission_without_the_user() {
    // No shortcut and no IPC target may allow or deny: the panel only names its own toggles.
    let panel = ClaudeSessions::default();
    assert_eq!(panel.shortcuts(), ["claudeSessionsToggle"]);
    assert_eq!(panel.targets(), ["claudeSessions"]);
}

fn still() -> Ctx {
    let mut c = crate::config::Config::default();
    c.motion.reduced = true;
    Ctx::new(std::sync::Arc::new(c))
}

fn answers(m: &Message) -> bool {
    matches!(m, Message::Answer(..))
}

fn request(i: usize) -> Request {
    Request {
        id: format!("r{i}"),
        session_id: format!("s{i}"),
        subject: format!("job {i}"),
        ..Default::default()
    }
}

#[test]
fn a_held_answer_stays_with_its_session_when_another_asks() {
    let ctx = still();
    let session = |i: usize, state: &str, at| Session {
        id: format!("s{i}"),
        state: state.into(),
        updated_at: at,
        ..Default::default()
    };
    let panel = |sessions, requests| ClaudeSessions {
        bridge: std::sync::Arc::new(Bridge {
            available: true,
            sessions,
            requests,
            ..Default::default()
        }),
        ..Default::default()
    };
    let one = panel(
        vec![session(1, "waiting", 10), session(2, "working", 5)],
        vec![request(1)],
    );
    let two = panel(
        vec![session(1, "waiting", 10), session(2, "waiting", 20)],
        vec![request(1), request(2)],
    );
    press_stays(|| one.window(&ctx), || two.window(&ctx), answers);
}

#[test]
fn a_held_answer_stays_with_its_toast_when_another_comes_in() {
    let ctx = still();
    // one after the other, up to `n`
    let panel = |n: usize| {
        let mut p = ClaudeSessions::default();
        for n in 1..=n {
            let all: Vec<_> = (1..=n).map(request).collect();
            p.toasts.sync(&[], &all, false, 0);
        }
        p
    };
    for n in [1, 3] {
        let (before, after) = (panel(n), panel(n + 1));
        press_stays(|| before.toasts_view(&ctx), || after.toasts_view(&ctx), answers);
        press_stays(|| after.toasts_view(&ctx), || before.toasts_view(&ctx), answers);
    }
}

/// The toolkit sends a held key's repeats as fresh presses, also after the wait for a new request.
#[test]
fn a_held_letter_answers_one_request_only() {
    use haiiro_iced::iced::keyboard::key::Code;
    let ctx = still();
    let key = Physical::Code(Code::KeyA);
    let down = || Message::Key(Key::Character("a".into()), Modifiers::empty(), false, key, false);
    let asks = |id: &str| {
        std::sync::Arc::new(Bridge {
            available: true,
            sessions: vec![Session {
                id: "s1".into(),
                state: "waiting".into(),
                ..Default::default()
            }],
            requests: vec![Request {
                id: id.into(),
                ..request(1)
            }],
            ..Default::default()
        })
    };
    fn allowed(p: &ClaudeSessions) -> Vec<&str> {
        p.sent
            .iter()
            .map(|c| match c {
                bridge::Command::Allow(id) => id.as_str(),
                _ => "something else",
            })
            .collect()
    }
    let mut p = ClaudeSessions {
        open: true,
        ..Default::default()
    };
    let show = |p: &mut ClaudeSessions, id: &str| {
        let _ = p.on_bridge(asks(id), &ctx);
        p.arm.backdate();
    };
    show(&mut p, "one");
    let _ = p.update(down(), &ctx);
    assert_eq!(allowed(&p), ["one"]);
    show(&mut p, "two");
    let _ = p.update(down(), &ctx);
    assert_eq!(allowed(&p), ["one"], "still the press that answered the first");
    let _ = p.update(Message::KeyUp(key), &ctx);
    let _ = p.update(down(), &ctx);
    assert_eq!(allowed(&p), ["one", "two"]);
}

fn asked(id: &str) -> std::sync::Arc<Bridge> {
    std::sync::Arc::new(Bridge {
        available: true,
        sessions: vec![Session {
            id: "s1".into(),
            state: "waiting".into(),
            ..Default::default()
        }],
        requests: vec![Request {
            id: id.into(),
            ..request(1)
        }],
        ..Default::default()
    })
}

fn letter(c: &str, code: haiiro_iced::iced::keyboard::key::Code) -> Message {
    Message::Key(
        Key::Character(c.into()),
        Modifiers::empty(),
        false,
        Physical::Code(code),
        false,
    )
}

/// The request came in long before the panel: whoever is typing as it opens answers nothing.
#[test]
fn opening_the_panel_starts_the_wait_again() {
    use haiiro_iced::iced::keyboard::key::Code;
    let ctx = still();
    let mut p = ClaudeSessions::default();
    let _ = p.on_bridge(asked("one"), &ctx);
    p.arm.backdate();
    let _ = p.set_open(true);
    assert!(!p.arm.ready(), "not drawn yet");
    let _ = p.update(letter("a", Code::KeyA), &ctx);
    assert!(p.sent.is_empty(), "{:?}", p.sent);
    // typing starts the wait over, and the drawing of the question before doesn't count
    let before = p.asked;
    let _ = p.update(Message::Drawn(before), &ctx);
    let _ = p.update(letter("x", Code::KeyX), &ctx);
    assert_ne!(p.asked, before);
    let _ = p.update(Message::Drawn(before), &ctx);
    p.arm.backdate();
    let _ = p.update(Message::KeyUp(Physical::Code(Code::KeyA)), &ctx);
    let _ = p.update(letter("a", Code::KeyA), &ctx);
    assert_eq!(p.sent.len(), 1, "read, and pressed anew");
}

fn allow(id: &str, place: Place) -> Message {
    Message::Answer("s1".into(), id.into(), Decision::Allow, place)
}

/// A button that came up under the pointer, in the panel or as a toast.
#[test]
fn a_click_waits_as_the_keys_do() {
    let ctx = still();
    let mut p = ClaudeSessions::default();
    let _ = p.update(Message::Bridge(asked("one")), &ctx);
    let _ = p.set_open(true);
    for place in [Place::Panel, Place::Toast] {
        let _ = p.update(allow("one", place), &ctx);
    }
    assert!(p.sent.is_empty(), "{:?}", p.sent);
    p.arm.backdate();
    let _ = p.update(allow("one", Place::Toast), &ctx);
    assert!(p.sent.is_empty(), "the toast has its own wait");
    let _ = p.update(allow("one", Place::Panel), &ctx);
    assert_eq!(p.sent.len(), 1);
    p.waits[0].arm.backdate();
    let _ = p.update(allow("one", Place::Toast), &ctx);
    assert_eq!(p.sent.len(), 2);
}

/// Answering the first toast moves the next one up, under the pointer.
#[test]
fn a_toast_that_moves_waits_again_and_one_that_stays_does_not() {
    let ctx = still();
    let with = |ids: &[usize]| {
        std::sync::Arc::new(Bridge {
            available: true,
            requests: ids.iter().map(|i| request(*i)).collect(),
            ..Default::default()
        })
    };
    let mut p = ClaudeSessions::default();
    let _ = p.update(Message::Bridge(with(&[1])), &ctx);
    p.waits[0].arm.backdate();
    let _ = p.update(Message::Bridge(with(&[1, 2])), &ctx);
    assert!(p.waits[0].arm.may_click(), "the new one goes under it");
    assert!(!p.waits[1].arm.may_click());
    p.waits[1].arm.backdate();
    let _ = p.update(Message::Bridge(with(&[2])), &ctx);
    let _ = p.update(Message::ToastClosed("p:r1".into()), &ctx);
    assert_eq!(p.waits.len(), 1);
    assert!(!p.waits[0].arm.may_click(), "it moved up");
}

/// The rule is drawn whole, so the toast makes room for it.
#[test]
fn a_toast_grows_with_the_rule_it_offers() {
    let mut e = entry(Kind::Permission);
    e.can_always = true;
    e.always_label = "Bash(ls:*)".into();
    let one = toast_height(&e);
    e.always_label = "Bash(nix build:*), Bash(cargo test:*), Bash(git push --force:*)".into();
    assert!(toast_height(&e) > one);
}

/// Cut in the padding, a command can look like all of it, or like the title.
#[test]
fn a_toast_says_that_its_command_was_cut() {
    let mut e = entry(Kind::Permission);
    e.command = "ls -la".into();
    let whole = toast_height(&e);
    e.command_cut = true;
    assert_eq!(toast_command(&e), (vec!["ls -la".into()], Rest::Cut));
    assert!(toast_height(&e) > whole);
    e.command = "ls".into();
    assert_eq!(toast_command(&e).1, Rest::Cut);
}

#[test]
fn the_panel_says_that_a_command_was_cut() {
    let ctx = still();
    let height = |cut: bool| {
        let mut s = (*asked("one")).clone();
        s.requests[0].detail = "echo hi".into();
        s.requests[0].detail_cut = cut;
        let mut p = ClaudeSessions {
            open: true,
            ..Default::default()
        };
        let _ = p.on_bridge(s.into(), &ctx);
        let size = haiiro_iced::iced::Size::new(WIDTH, 900.);
        haiiro_iced::testing::Ui::sized(p.window(&ctx), size)
            .taken()
            .height
    };
    assert!(height(true) > height(false));
}

/// Two tools with the same values must not look the same.
#[test]
fn the_panel_names_the_tool_a_request_uses() {
    // without a font nothing is drawn, and nothing looks like nothing
    haiiro_iced::fonts::load();
    let ctx = still();
    let drawn = |tool: &str| {
        let mut s = (*asked("one")).clone();
        s.requests[0].verb = "use".into();
        s.requests[0].subject = tool.into();
        s.requests[0].detail = r#"{"id": 7}"#.into();
        let mut p = ClaudeSessions {
            open: true,
            ..Default::default()
        };
        let _ = p.on_bridge(s.into(), &ctx);
        let size = haiiro_iced::iced::Size::new(WIDTH, 900.);
        haiiro_iced::testing::Ui::sized(p.window(&ctx), size).draw()
    };
    assert!(drawn("files: read") == drawn("files: read"));
    assert!(drawn("files: read") != drawn("files: wipe"));
}

/// Eleven short lines fit in the characters, not in the block.
#[test]
fn a_command_of_many_lines_has_room_for_the_line_that_says_so() {
    let mut e = entry(Kind::Permission);
    e.command = ["echo"; 10].join("\n");
    let whole = toast_height(&e);
    e.command.push_str("\nrm -rf x");
    assert!(toast_height(&e) > whole);
}
