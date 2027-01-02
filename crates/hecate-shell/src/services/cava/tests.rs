use super::*;

#[test]
fn the_config_asks_for_the_bars_shown_and_sleeps_in_silence() {
    let c = config(42);
    assert!(c.contains("bars = 42\n"));
    assert!(c.contains("sleep_timer = 1\n"));
    assert!(c.contains("framerate = 30\n"));
    assert!(c.contains("method = raw\n"));
    assert!(c.contains("data_format = ascii\n"));
    assert!(c.contains("ascii_max_range = 1000\n"));
    assert!(c.contains("channels = mono\n"));
}

#[test]
fn lines_become_values_from_0_to_1() {
    assert_eq!(parse("0;500;1000;\n", 3), Some(vec![0., 0.5, 1.]));
    // autosens can overshoot for a frame
    assert_eq!(parse("1200;0;0;", 3), Some(vec![1., 0., 0.]));
    // a line cut short, or not numbers, is skipped
    assert_eq!(parse("0;500;", 3), None);
    assert_eq!(parse("0;x;1;", 3), None);
    assert_eq!(parse("", 3), None);
}

#[test]
fn silence_is_a_flat_row() {
    assert_eq!(*silent(4), vec![0.; 4]);
}

/// A stand-in cava: writes its pid, prints the given frames, then waits to be killed.
fn fake(dir: &std::path::Path, frames: &str) -> std::ffi::OsString {
    let bin = dir.join("cava");
    crate::services::testing::write_script(
        &bin,
        &format!(
            "#!/bin/sh\n[ \"$1\" = -p ] && [ -f \"$2\" ] || exit 3\necho $$ > {pid}\nprintf '{frames}'\nexec sleep 600\n",
            pid = dir.join("pid").display()
        ),
    );
    bin.into_os_string()
}

fn alive(pid: &str) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
        && !std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .unwrap_or_default()
            .contains(") Z ")
}

#[test]
fn frames_pass_once_each_and_cava_dies_with_the_listener() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake(
        dir.path(),
        "0;0;0;\\n0;0;0;\\n100;200;300;\\n100;200;300;\\n100;200;300;\\nbad\\n0;0;0;\\n",
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let task = tokio::spawn(run_with(bin, dir.path().join("cava-3.conf"), 3, tx));
        let mut got = Vec::new();
        for _ in 0..3 {
            let f = tokio::time::timeout(Duration::from_secs(10), rx.recv())
                .await
                .expect("a frame")
                .expect("open");
            got.push((*f).clone());
        }
        assert_eq!(got, vec![vec![0., 0., 0.], vec![0.1, 0.2, 0.3], vec![0., 0., 0.]]);
        // the repeats and the bad line were never sent
        assert!(
            tokio::time::timeout(Duration::from_millis(300), rx.recv())
                .await
                .is_err()
        );
        let config = std::fs::read_to_string(dir.path().join("cava-3.conf")).unwrap();
        assert!(config.contains("bars = 3\n"));
        let pid = std::fs::read_to_string(dir.path().join("pid")).unwrap();
        let pid = pid.trim().to_owned();
        assert!(alive(&pid));
        // the panel closes: the listener goes, and cava with it
        drop(rx);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("run ends")
            .unwrap();
        for _ in 0..50 {
            if !alive(&pid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!alive(&pid), "cava still runs");
    });
}

#[test]
fn a_missing_cava_is_not_retried_in_a_tight_loop() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let task = tokio::spawn(run_with(
            dir.path().join("no-such-cava").into_os_string(),
            dir.path().join("c.conf"),
            3,
            tx,
        ));
        // it waits (2 s) after the failed start instead of spinning
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!task.is_finished());
        drop(rx);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("ends as soon as nobody listens")
            .unwrap();
    });
}

#[test]
fn the_config_goes_nowhere_others_can_write() {
    let path = config_path(Some("/run/user/1000".into()), 32);
    assert_eq!(
        path,
        Some(PathBuf::from("/run/user/1000/hecate-shell/cava-32.conf"))
    );
    assert_eq!(config_path(None, 32), None);
}
