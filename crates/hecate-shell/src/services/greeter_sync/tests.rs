use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch};

use super::*;

/// A stand-in `hecate-greetd` that logs its arguments and answers like `sync --json`.
fn fake(dir: &Path) -> (PathBuf, PathBuf) {
    let bin = dir.join("hecate-greetd");
    let log = dir.join("log");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\nprintf '{{\"shared\": true}}'\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    (bin, log)
}

fn runs(log: &Path) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|l| *l == "sync --json")
        .count()
}

async fn until(rx: &mut watch::Receiver<Arc<State>>, f: impl Fn(&State) -> bool) -> Arc<State> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let v = rx.borrow_and_update().clone();
            if f(&v) {
                return v;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("state")
}

#[test]
fn syncs_at_start_and_after_a_change_once_per_burst() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let (bin, log) = fake(dir.path());
        let conf = dir.path().join("conf");
        std::fs::create_dir_all(&conf).unwrap();
        let config = conf.join("config.json");
        std::fs::write(&config, "{}").unwrap();
        let face = dir.path().join(".face");
        let (tx, mut rx) = watch::channel(Arc::new(State::default()));
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(syncer(
            bin,
            vec![config.clone(), face.clone()],
            Duration::from_millis(300),
            Publisher::new(tx),
            cmd_rx,
        ));
        // start: one sync for both files' first read
        let s = until(&mut rx, |s| s.runs == 1).await;
        assert!(s.available);
        assert_eq!(s.status, serde_json::json!({ "shared": true }));
        assert_eq!(s.error, "");
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(runs(&log), 1);

        // a burst: the share switch and the avatar together, one sync
        std::fs::write(&config, r#"{"greeter": {"share": false}}"#).unwrap();
        std::fs::write(&face, b"png").unwrap();
        until(&mut rx, |s| s.runs == 2).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(runs(&log), 2);

        // an unchanged write is no change
        std::fs::write(&face, b"png").unwrap();
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(runs(&log), 2);

        cmd_tx.send(Command::SyncNow).unwrap();
        until(&mut rx, |s| s.runs == 3).await;
        task.abort();
    });
}

#[test]
fn a_missing_command_does_nothing() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let (tx, mut rx) = watch::channel(Arc::new(State {
            available: true,
            ..State::default()
        }));
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(syncer(
            dir.path().join("nope"),
            vec![dir.path().join("config.json")],
            Duration::from_millis(10),
            Publisher::new(tx),
            cmd_rx,
        ));
        let s = until(&mut rx, |s| !s.available).await;
        assert_eq!(s.runs, 0);
        cmd_tx.send(Command::SyncNow).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(rx.borrow().runs, 0);
        task.abort();
    });
}

#[test]
fn a_failed_sync_says_why() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("hecate-greetd");
        std::fs::write(&bin, "#!/bin/sh\necho 'not set up for you' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (tx, mut rx) = watch::channel(Arc::new(State::default()));
        let (_cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(syncer(
            bin,
            vec![dir.path().join("config.json")],
            Duration::from_millis(10),
            Publisher::new(tx),
            cmd_rx,
        ));
        let s = until(&mut rx, |s| s.runs == 1).await;
        assert_eq!(s.error, "not set up for you");
        task.abort();
    });
}

#[test]
fn watches_what_hecate_greetd_sync_reads() {
    let w = watched();
    let names: Vec<String> = w
        .iter()
        .map(|p| {
            let n = p.components().count();
            p.components()
                .skip(n.saturating_sub(2))
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect();
    assert!(names.contains(&"illogical-impulse/config.json".to_owned()));
    assert!(names.iter().any(|n| n.ends_with("/.face")));
    assert!(names.contains(&"hecate/shell.toml".to_owned()));
    assert!(names.contains(&"hecate/config.toml".to_owned()));
    assert!(names.contains(&"hecate/outputs.toml".to_owned()));
}
