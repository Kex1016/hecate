use super::*;

#[test]
fn the_probe_says_what_is_installed_configured_and_mounted() {
    assert_eq!(parse_probe("missing\n"), (false, false, false));
    assert_eq!(parse_probe("configured\n"), (true, true, false));
    assert_eq!(parse_probe("configured\nmounted\n"), (true, true, true));
    assert_eq!(parse_probe(""), (true, false, false));
}

#[test]
fn the_folder_lists_directories_first_and_counts_what_uploads() {
    let text = "f b.txt\nd Docs\nf .hidden\nd archive\n::queue\n{\"queue\":[{\"name\":\"Docs/a.pdf\"},{\"name\":\"Docs/b.pdf\"},{\"name\":\"b.txt\"}]}";
    let (entries, uploading) = parse_list(text);
    assert_eq!(uploading, 3);
    let names: Vec<_> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.dir, e.syncing))
        .collect();
    assert_eq!(
        names,
        [
            ("archive", true, 0),
            ("Docs", true, 2),
            (".hidden", false, 0),
            ("b.txt", false, 1)
        ]
    );
}

#[test]
fn a_folder_with_no_queue_or_a_broken_one_still_lists() {
    assert_eq!(parse_list("d a\n::queue\nnot json").0.len(), 1);
    assert_eq!(parse_list("d a\n::queue\nnot json").1, 0);
    assert_eq!(parse_list("").0.len(), 0);
    assert_eq!(parse_list("f x").0[0].name, "x");
}

#[test]
fn the_quota_needs_a_total() {
    assert_eq!(parse_about(r#"{"total": 200, "used": 50}"#), Some((50, 200)));
    assert_eq!(parse_about(r#"{"used": 50}"#), None);
    assert_eq!(parse_about("nope"), None);
}

#[test]
fn a_mount_error_that_sounds_like_the_session_asks_to_sign_in() {
    assert_eq!(mount_result("ok"), ("ok", String::new()));
    assert_eq!(
        mount_result("error 2FA required"),
        ("signIn", "sign in to iCloud again".into())
    );
    assert_eq!(
        mount_result("error systemd-run failed"),
        ("error", "systemd-run failed".into())
    );
    assert_eq!(
        mount_result("error Session expired"),
        ("signIn", "sign in to iCloud again".into())
    );
}

#[test]
fn the_mount_point_expands_the_home() {
    let mut c = Config::default();
    c.apple.drive.path = "~/iCloud".into();
    // SAFETY: the test only reads HOME afterwards, in this thread.
    let home = std::env::var("HOME").unwrap_or_default();
    assert_eq!(mount_point(&c), format!("{home}/iCloud"));
    c.apple.drive.path = "/mnt/cloud".into();
    assert_eq!(mount_point(&c), "/mnt/cloud");
}

#[test]
fn quoting_survives_a_quote() {
    assert_eq!(quote("it's"), r"'it'\''s'");
}
