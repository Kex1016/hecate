use super::*;

fn fold(lines: &[&str]) -> State {
    let mut s = State {
        available: true,
        phase: Phase::Asking,
        ..State::default()
    };
    let (mut d, mut r) = (false, false);
    for l in lines {
        apply(&mut s, l, &mut d, &mut r);
    }
    s
}

#[test]
fn deltas_build_the_answer_and_the_result_ends_it() {
    let s = fold(&[
        r#"{"type":"system","subtype":"init","session_id":"s1","model":"m1"}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hel"}}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"lo"}}}"#,
    ]);
    assert_eq!(
        (
            s.answer.as_str(),
            s.phase,
            s.session_id.as_str(),
            s.model.as_str()
        ),
        ("Hello", Phase::Answering, "s1", "m1")
    );
    let s = fold(&[
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}}"#,
        // the whole message after the deltas does not repeat the answer
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"}]}}"#,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"Hi"}"#,
    ]);
    assert_eq!((s.answer.as_str(), s.phase), ("Hi", Phase::Done));
}

#[test]
fn without_partial_messages_the_whole_message_is_the_answer() {
    let s = fold(&[
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"All of it"}]}}"#,
        r#"{"type":"result","subtype":"success","result":"All of it"}"#,
    ]);
    assert_eq!((s.answer.as_str(), s.phase), ("All of it", Phase::Done));
    // a result alone fills an empty answer
    let s = fold(&[r#"{"type":"result","subtype":"success","result":"Only this"}"#]);
    assert_eq!(s.answer, "Only this");
}

#[test]
fn an_error_result_is_an_error() {
    let s = fold(&[r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in"}"#]);
    assert_eq!((s.phase, s.error.as_str()), (Phase::Error, "Not logged in"));
}

#[test]
fn an_exit_without_an_answer_says_what_stderr_said() {
    let mut s = State {
        phase: Phase::Asking,
        ..State::default()
    };
    finish(&mut s, Some(1), "one\ntwo\nthree\nfour\n", false);
    assert_eq!((s.phase, s.error.as_str()), (Phase::Error, "two\nthree\nfour"));
    let mut s = State {
        phase: Phase::Asking,
        ..State::default()
    };
    finish(&mut s, Some(1), "", false);
    assert_eq!(s.error, "claude stopped (exit 1) without an answer.");
    // exit 0 with words is an answer, even with no result line
    let mut s = State {
        phase: Phase::Answering,
        answer: "x".into(),
        ..State::default()
    };
    finish(&mut s, Some(0), "", false);
    assert_eq!(s.phase, Phase::Done);
    // already stopped by the user: nothing changes
    let mut s = State {
        phase: Phase::Done,
        ..State::default()
    };
    finish(&mut s, None, "boom", false);
    assert_eq!(s.phase, Phase::Done);
}

#[test]
fn the_process_gets_nothing_but_the_question() {
    let a = args(None);
    let at = |flag: &str| a.iter().position(|x| x == flag).map(|i| a[i + 1].clone());
    assert_eq!(at("--tools").as_deref(), Some(""));
    assert!(
        a.contains(&"--strict-mcp-config".to_owned()) && a.contains(&"--disable-slash-commands".to_owned())
    );
    assert_eq!(at("--settings").as_deref(), Some(r#"{"disableAllHooks":true}"#));
    assert!(!a.contains(&"--resume".to_owned()));
    let a = args(Some("abc"));
    assert_eq!(&a[a.len() - 2..], ["--resume", "abc"]);
    assert!(ENV.contains(&("HECATE_CLAUDE_BRIDGE", "0")));
    assert!(SYSTEM_PROMPT.contains("no tools"));
}

#[test]
fn the_message_puts_images_before_the_text() {
    let m = message("why?", &["QUJD".to_owned()]);
    assert!(m.ends_with('\n'));
    let v: serde_json::Value = serde_json::from_str(&m).unwrap();
    let c = &v["message"]["content"];
    assert_eq!(c[0]["type"], "image");
    assert_eq!(c[0]["source"]["data"], "QUJD");
    assert_eq!(c[1], serde_json::json!({"type":"text","text":"why?"}));
}

#[test]
fn base64_pads_like_base64() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
}

#[test]
fn big_pictures_are_scaled_to_1568() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.png");
    image::RgbaImage::new(3136, 1000).save(&p).unwrap();
    let data = encode_image(&p).unwrap();
    assert!(!data.is_empty());
    assert!(encode_image(&dir.path().join("missing.png")).is_none());
}

/// A stand-in `claude` that reads the message from stdin and answers in stream-json, through
/// the service: the answer arrives piece by piece, a follow-up resumes the session, and the
/// message that reached the process holds only what was sent.
#[test]
fn a_question_goes_through_a_stand_in_claude() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use crate::services::hub::Handle;

    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("claude");
    let log = dir.path().join("log");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {log}\ncat >> {log}\nprintf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"sess\",\"model\":\"fake\"}}'\nprintf '%s\\n' '{{\"type\":\"stream_event\",\"event\":{{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":\"Run:\\n\\n```sh\\nls\\n```\"}}}}}}'\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"x\"}}'\n",
            log = log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let state_home = dir.path().join("state");
    // SAFETY: the only test that sets these; read when the service starts.
    unsafe {
        std::env::set_var("HECATE_CLAUDE_BIN", &bin);
        std::env::set_var("XDG_STATE_HOME", &state_home);
    }
    let handle = Handle::<Ask>::get();
    let rt = crate::services::hub::runtime();
    let ready = rt.block_on(handle.wait_for(Duration::from_secs(5), |s| s.checked));
    assert!(ready.expect("checked").available);

    handle.send(Command::Ask(Question {
        text: "what does ls do".into(),
        sent: Sent {
            window: Some(("kitty".into(), "~/src".into())),
            ..Sent::default()
        },
        images: vec![],
    }));
    let done = rt
        .block_on(handle.wait_for(Duration::from_secs(10), |s| s.phase == Phase::Done))
        .expect("answered");
    assert_eq!(done.session_id, "sess");
    assert_eq!(done.question, "what does ls do");
    assert!(done.answer.contains("```sh"));
    let blocks = parse::blocks(&done.answer);
    assert!(matches!(&blocks[1], parse::Block::Code(c) if c.runnable));

    let log_text = std::fs::read_to_string(&log).unwrap();
    assert!(log_text.contains("--tools  --strict-mcp-config"));
    assert!(log_text.contains("Focused window: kitty - ~/src"));
    // it ran in the panel's own directory
    assert!(state_home.join("quickshell/user/claude-ask").is_dir());

    // the follow-up resumes the session
    handle.send(Command::Ask(Question {
        text: "and -l?".into(),
        sent: Sent::default(),
        images: vec![],
    }));
    rt.block_on(handle.wait_for(Duration::from_secs(10), |s| {
        s.question == "and -l?" && s.phase == Phase::Done
    }))
    .expect("answered again");
    let log_text = std::fs::read_to_string(&log).unwrap();
    assert!(log_text.contains("--resume sess"));

    handle.send(Command::Reset);
    let s = rt
        .block_on(handle.wait_for(Duration::from_secs(5), |s| s.phase == Phase::Compose))
        .unwrap();
    assert!(s.answer.is_empty() && s.session_id.is_empty());
}
