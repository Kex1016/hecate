use super::*;
use crate::panels::claude::toasts::Entry;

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
