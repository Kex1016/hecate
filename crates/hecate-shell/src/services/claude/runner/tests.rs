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
    let dir = std::env::temp_dir().join(format!("hecate-runner-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ok = dir.join("ok");
    std::fs::write(&ok, "#!/bin/sh\nread line\nprintf 'got: %s\\n' \"$line\"\n").unwrap();
    let bad = dir.join("bad");
    std::fs::write(
        &bad,
        "#!/bin/sh\ncat >/dev/null\necho 'Rate Limited' >&2\nexit 3\n",
    )
    .unwrap();
    let silent = dir.join("silent");
    std::fs::write(&silent, "#!/bin/sh\nexit 4\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    for p in [&ok, &bad, &silent] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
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
