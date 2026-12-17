use super::*;

#[test]
fn a_record_needs_a_command() {
    assert_eq!(parse(""), None);
    assert_eq!(parse("{}"), None);
    assert_eq!(parse(r#"{"command":""}"#), None);
    let r = parse(r#"{"command":"make","status":2,"durationMs":125000,"cwd":"/home/a/src","output":"boom"}"#)
        .unwrap();
    assert_eq!(
        (r.command.as_str(), r.status.as_str(), r.duration_ms),
        ("make", "2", 125000)
    );
    assert_eq!(parse(r#"{"command":"ls"}"#).unwrap().status, "?");
}

#[test]
fn durations_and_directories_read_short() {
    assert_eq!(took(42_400), "42s");
    assert_eq!(took(185_000), "3m 5s");
    assert_eq!(short_cwd("/home/a/src", "/home/a"), "~/src");
    assert_eq!(short_cwd("/srv", ""), "/srv");
}

#[test]
fn what_is_sent_is_the_command_status_directory_and_last_output() {
    let mut r = Record {
        command: "cargo build".into(),
        status: "101".into(),
        duration_ms: 1,
        cwd: "/home/a/src".into(),
        output: String::new(),
    };
    assert_eq!(
        sent_text(&r, "/home/a"),
        "command: cargo build\nexit status: 101\ndirectory: ~/src"
    );
    r.output = format!("{}tail", "x".repeat(2000));
    let sent = sent_text(&r, "/home/a");
    assert!(sent.contains("last output:\n"));
    assert!(sent.ends_with("xxxtail"));
    assert_eq!(sent.lines().last().unwrap().chars().count(), 1500);
}

#[test]
fn a_new_failure_clears_the_old_answer_and_the_same_one_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.json");
    std::fs::write(&file, r#"{"command":"a"}"#).unwrap();
    let mut t = ClaudeFailToast::default();
    t.reload_from(&file);
    assert_eq!(t.rec.as_ref().unwrap().command, "a");
    t.answer = "because".into();
    // saved again with the same record
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&file, r#"{"command":"a"}"#).unwrap();
    t.reload_from(&file);
    assert_eq!(t.answer, "because");
    // a different one
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&file, r#"{"command":"b"}"#).unwrap();
    t.reload_from(&file);
    assert!(t.answer.is_empty());
    // emptied: dismissed
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&file, "").unwrap();
    t.reload_from(&file);
    assert!(t.rec.is_none());
}
