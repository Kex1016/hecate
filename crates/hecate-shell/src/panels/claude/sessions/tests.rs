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
        summary: String::new(),
        error: String::new(),
        can_always: false,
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
        p.bridge = asks(id);
        let _ = p.refresh_arm();
        let _ = p.update(Message::Armed(p.arm_generation), &ctx);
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
