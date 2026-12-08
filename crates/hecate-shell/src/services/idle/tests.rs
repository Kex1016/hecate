use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::services::hub::{Handle, configure};
use crate::services::testing;

#[test]
fn times_come_from_the_config_in_seconds() {
    let mut c = Config::default();
    assert_eq!(
        Times::from_config(&c),
        Times {
            lock: 300,
            screen_off: 600,
            suspend: 10800
        }
    );
    c.hyprland.idle.lock = -5;
    c.hyprland.idle.suspend = i64::MAX;
    let t = Times::from_config(&c);
    assert_eq!(t.lock, 0, "negative is never");
    assert_eq!(
        t.suspend,
        u32::MAX / 1000,
        "milliseconds still fit the protocol's u32"
    );
}

/// Keep-awake from `states.json` at start, toggled, saved with the file's other keys kept;
/// with a headless hecate (`HECATE_TEST_COMPOSITOR`), the idle times pass only while it's off.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn keeps_awake_and_idles() {
    // the global config is shared with the Claude bridge test
    let _env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(bus) = testing::bus() else { return };
    let file = states_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, r#"{"other": {"x": 1}, "idle": {"inhibit": true}}"#).unwrap();

    let mut config = Config::default();
    config.hyprland.idle.lock = 1;
    config.hyprland.idle.screen_off = 2;
    config.hyprland.idle.suspend = 0;
    configure(&Arc::new(config));

    let h = Handle::<Idle>::get();
    let s = h
        .wait_for(Duration::from_secs(5), |s| {
            s.inhibit && s.status != Status::Starting
        })
        .await
        .expect("keep-awake read from states.json");

    if bus.compositor {
        assert_eq!(
            s.times,
            Times {
                lock: 1,
                screen_off: 2,
                suspend: 0
            },
            "{s:?}"
        );
        assert_eq!(s.status, Status::Ready, "{s:?}");
        assert!(s.can_inhibit);
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(
            h.state().idled,
            Idled::default(),
            "keep-awake holds the times off"
        );
    } else {
        eprintln!("no HECATE_TEST_COMPOSITOR: skipping the Wayland half of the idle test");
    }

    h.send(Command::Inhibit(None));
    let s = h
        .wait_for(Duration::from_secs(5), |s| !s.inhibit)
        .await
        .expect("toggled off");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["idle"]["inhibit"], false);
    assert_eq!(saved["other"]["x"], 1, "other keys are kept");
    drop(s);

    if bus.compositor {
        let s = h
            .wait_for(Duration::from_secs(5), |s| s.idled.lock && s.idled.screen_off)
            .await
            .expect("both times pass without keep-awake");
        assert!(!s.idled.suspend, "suspend is 0 = never");
    }
}
