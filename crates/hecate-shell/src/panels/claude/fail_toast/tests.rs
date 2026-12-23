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
    std::fs::write(&file, r#"{"command":"a"}"#).unwrap();
    t.reload_from(&file);
    assert_eq!(t.answer, "because");
    // a different one
    std::fs::write(&file, r#"{"command":"b"}"#).unwrap();
    t.reload_from(&file);
    assert!(t.answer.is_empty());
    // emptied: dismissed
    std::fs::write(&file, "").unwrap();
    t.reload_from(&file);
    assert!(t.rec.is_none());
}

fn stamp(t: &ClaudeFailToast, ctx: &Ctx) -> Option<u64> {
    let key = SurfaceKey {
        panel: "claudeFailToast",
        key: "toast".into(),
        output: None,
    };
    Panel::stamp(t, &key, ctx)
}

#[test]
fn it_redraws_only_for_what_it_shows() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.json");
    std::fs::write(&file, r#"{"command":"a"}"#).unwrap();
    let ctx = Ctx::new(std::sync::Arc::new(crate::config::Config::default()));
    let mut t = ClaudeFailToast::default();
    t.reload_from(&file);
    let shown = stamp(&t, &ctx);
    assert!(shown.is_some());
    t.reload_from(&file);
    assert_eq!(stamp(&t, &ctx), shown, "nothing new to draw");
    t.context = true;
    let with_context = stamp(&t, &ctx);
    assert_ne!(with_context, shown);
    t.answer = "because".into();
    assert_ne!(stamp(&t, &ctx), with_context);
}

#[tokio::test]
async fn a_written_record_is_noticed_without_polling() {
    use futures::StreamExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("user/failed-command.json");
    let mut changes = Box::pin(changes(file.clone()));
    let mut next = async |ms| tokio::time::timeout(Duration::from_millis(ms), changes.next()).await;
    assert_eq!(next(5000).await, Ok(Some(())), "the watch began");
    assert!(next(300).await.is_err(), "nothing was written");
    std::fs::write(&file, r#"{"command":"a"}"#).unwrap();
    assert_eq!(next(5000).await, Ok(Some(())));
    std::fs::read_to_string(&file).unwrap();
    assert!(next(300).await.is_err(), "reading it is no change");
    // the whole state directory is cleared and made again
    std::fs::remove_dir_all(dir.path().join("user")).unwrap();
    while next(500).await.is_ok() {}
    assert!(file.parent().unwrap().is_dir());
    std::fs::write(&file, r#"{"command":"b"}"#).unwrap();
    assert_eq!(next(5000).await, Ok(Some(())), "watched again");
}
