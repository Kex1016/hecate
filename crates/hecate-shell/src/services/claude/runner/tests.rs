use super::*;

#[test]
fn nothing_but_the_text_reaches_claude() {
    let a = args("be brief");
    for needle in [
        "--tools",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-session-persistence",
    ] {
        assert!(a.iter().any(|x| x == needle), "{needle}");
    }
    assert!(a.windows(2).any(|w| w == ["--system-prompt", "be brief"]));
    assert!(
        a.windows(2)
            .any(|w| w[0] == "--settings" && w[1].contains("disableAllHooks"))
    );
}

#[test]
fn a_run_feeds_stdin_and_reads_stdout_and_errors() {
    use crate::services::testing::write_script;
    // a run works in `ask_dir()`, which reads the environment other tests change
    let _env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("hecate-runner-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ok = dir.join("ok");
    write_script(&ok, "#!/bin/sh\nread line\nprintf 'got: %s\\n' \"$line\"\n");
    let bad = dir.join("bad");
    write_script(
        &bad,
        "#!/bin/sh\ncat >/dev/null\necho 'Rate Limited' >&2\nexit 3\n",
    );
    let silent = dir.join("silent");
    write_script(&silent, "#!/bin/sh\nexit 4\n");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let go = |bin: &std::path::Path, input: &str| {
        rt.block_on(run_with(bin.to_path_buf(), "s".into(), input.into()))
    };
    assert_eq!(go(&ok, "hello"), Ok("got: hello".into()));
    assert_eq!(go(&bad, "x"), Err("rate limited".into()));
    assert_eq!(go(&silent, "x"), Err("claude exited with 4".into()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_system_prompt_is_left_out() {
    let a = args("");
    assert!(!a.iter().any(|x| x == "--system-prompt"));
    assert_eq!(a.last().map(String::as_str), Some("text"));
}

#[test]
fn a_run_that_never_ends_is_given_up_and_killed() {
    use crate::services::testing::write_script;
    let _env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let (bin, pid) = (dir.path().join("stuck"), dir.path().join("pid"));
    write_script(
        &bin,
        &format!("#!/bin/sh\necho $$ > {}\nexec sleep 60\n", pid.display()),
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let r = rt.block_on(limited(Duration::from_secs(2), bin, "s".into(), "x".into()));
    assert_eq!(r, Err("claude took too long".into()));
    let pid = std::fs::read_to_string(&pid).unwrap();
    // killed is not yet gone on a busy machine
    let gone = || {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).unwrap_or_default();
        stat.is_empty() || stat.contains(") Z")
    };
    let ends = std::time::Instant::now() + Duration::from_secs(10);
    while !gone() && std::time::Instant::now() < ends {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(gone());
}
