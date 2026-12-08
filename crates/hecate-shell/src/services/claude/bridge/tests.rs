use super::*;

fn state_line() -> String {
    json!({
        "type": "state",
        "sessions": [{
            "id": "s1", "cwd": "/home/k/src/cakeos", "dir": "~/src/cakeos", "name": "cakeos",
            "state": "waiting", "waitingFor": "permission", "activity": "running nix build",
            "terminal": { "name": "kitty", "pid": 4242, "windowId": "7", "tty": "/dev/pts/3" },
            "requests": ["r1"], "startedAt": 5, "updatedAt": 6, "unknownField": 1
        }, "not a session"],
        "requests": [{
            "id": "r1", "sessionId": "s1", "tool": "Bash", "verb": "run", "subject": "nix build",
            "detail": "nix build .#x", "canAlways": true, "alwaysLabel": "Bash(nix build:*) in this repo"
        }]
    })
    .to_string()
}

#[test]
fn a_state_line_replaces_the_lists() {
    let mut s = State::default();
    assert_eq!(receive(&mut s, &state_line()).as_deref(), Some("state"));
    assert_eq!(s.sessions.len(), 1);
    let session = &s.sessions[0];
    assert_eq!(
        (session.state.as_str(), session.waiting_for.as_str()),
        ("waiting", "permission")
    );
    assert_eq!(session.terminal.pid, 4242);
    assert_eq!(session.terminal.window_id, "7");
    assert_eq!(session.requests, ["r1"]);
    assert_eq!(s.requests[0].verb, "run");
    assert!(s.requests[0].can_always);
    receive(&mut s, r#"{"type":"state","sessions":[],"requests":[]}"#);
    assert!(s.sessions.is_empty() && s.requests.is_empty());
}

#[test]
fn hello_error_look_and_noise() {
    let mut s = State::default();
    assert_eq!(
        receive(&mut s, r#"{"type":"hello","v":1,"socket":"/run/user/1/x.sock"}"#).as_deref(),
        Some("hello")
    );
    assert!(s.available);
    assert_eq!(s.socket, "/run/user/1/x.sock");
    receive(
        &mut s,
        r#"{"type":"error","code":"running","message":"another bridge"}"#,
    );
    assert_eq!(s.error, "another bridge");
    receive(&mut s, r#"{"type":"hello","v":1,"socket":"/s"}"#);
    assert_eq!(s.error, "");
    receive(&mut s, r#"{"type":"event","name":"look","session":"s9"}"#);
    receive(&mut s, r#"{"type":"event","name":"look","session":"s9"}"#);
    assert_eq!((s.looks, s.look.as_str()), (2, "s9"));
    // events that only repeat what the state said change nothing
    let before = s.clone();
    receive(
        &mut s,
        r#"{"type":"event","name":"sessionDone","session":{"id":"x"}}"#,
    );
    assert_eq!(s, before);
    assert_eq!(receive(&mut s, "garbage"), None);
    assert_eq!(receive(&mut s, "[1]"), None);
}

#[test]
fn answers_as_the_bridge_reads_them() {
    let v = |c: Command| serde_json::from_str::<Value>(&encode(&c)).unwrap();
    assert_eq!(
        v(Command::Allow("r1".into())),
        json!({"type":"decide","id":"r1","behavior":"allow","scope":"once"})
    );
    assert_eq!(
        v(Command::AllowAlways("r1".into())),
        json!({"type":"decide","id":"r1","behavior":"allow","scope":"always"})
    );
    assert_eq!(
        v(Command::Deny {
            id: "r1".into(),
            message: String::new(),
            stop: false
        }),
        json!({"type":"decide","id":"r1","behavior":"deny"})
    );
    assert_eq!(
        v(Command::Deny {
            id: "r1".into(),
            message: "no".into(),
            stop: true
        }),
        json!({"type":"decide","id":"r1","behavior":"deny","message":"no","interrupt":true})
    );
    assert_eq!(
        v(Command::HandBack("r1".into())),
        json!({"type":"pass","id":"r1"})
    );
    assert_eq!(
        v(Command::Dismiss("s1".into())),
        json!({"type":"dismiss","session":"s1"})
    );
    assert!(encode(&Command::Allow("r".into())).ends_with('\n'));
}

#[test]
fn off_by_default_and_needs_both_switches() {
    let mut c = Config::default();
    assert!(!wanted(&c));
    c.claude.enable = true;
    assert!(wanted(&c));
    c.claude.bridge.enable = false;
    assert!(!wanted(&c));
}

/// The real `bridge.py` and `hook.py` against each other through this service: a permission
/// request from a hook shows up, an `Allow` reaches the hook as an allow, and nothing is
/// allowed by default. Skipped where `python3` is missing.
#[test]
fn a_hook_request_is_answered_through_the_service() {
    use std::io::Write;
    use std::time::Duration;

    use crate::services::hub::Handle;

    let _env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let hook = script("claude/hook.py");
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
        || !hook.exists()
    {
        eprintln!("skipped: no python3 or hook.py");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("b.sock");
    // SAFETY: the only test that sets these; the bridge child reads them at start.
    unsafe {
        std::env::set_var("HECATE_CLAUDE_SOCKET", &socket);
    }
    let mut config = Config::default();
    config.claude.enable = true;
    config.claude.bridge.notifications = false;
    crate::services::hub::configure(&Arc::new(config));

    let handle = Handle::<Bridge>::get();
    let rt = crate::services::hub::runtime();
    let up = rt.block_on(handle.wait_for(Duration::from_secs(10), |s| s.available));
    assert!(up.is_some(), "the bridge did not come up: {:?}", handle.state());

    let input = json!({
        "session_id": "sess-1", "hook_event_name": "PermissionRequest", "cwd": "/tmp",
        "tool_name": "Bash", "tool_input": { "command": "echo hi" }
    });
    let mut child = std::process::Command::new("python3")
        .arg(&hook)
        .env("HECATE_CLAUDE_SOCKET", &socket)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();

    let seen = rt.block_on(handle.wait_for(Duration::from_secs(10), |s| !s.requests.is_empty()));
    let seen = seen.expect("the request did not arrive");
    assert_eq!(seen.requests[0].verb, "run");
    assert_eq!(seen.requests[0].detail, "echo hi");
    assert_eq!(seen.sessions[0].state, "waiting");
    handle.send(Command::Allow(seen.requests[0].id.clone()));

    let out = child.wait_with_output().unwrap();
    let said: Value = serde_json::from_slice(&out.stdout).expect("the hook printed a decision");
    assert_eq!(said["hookSpecificOutput"]["decision"]["behavior"], "allow");
    let gone = rt.block_on(handle.wait_for(Duration::from_secs(10), |s| s.requests.is_empty()));
    assert!(gone.is_some());
}
