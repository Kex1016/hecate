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
            suspend: 10800,
            locked_screen_off: 30,
            dim: 10,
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
    // the bus first: starting it takes ENV_LOCK itself
    let Some(bus) = testing::bus() else { return };
    let _env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let file = states_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, r#"{"other": {"x": 1}, "idle": {"inhibit": true}}"#).unwrap();

    let mut config = Config::default();
    config.hyprland.idle.lock = 1;
    config.hyprland.idle.screen_off = 2;
    config.hyprland.idle.suspend = 0;
    config.hyprland.idle.locked_screen_off = 1;
    config.power.dim = 0;
    configure(&Arc::new(config.clone()));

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
                suspend: 0,
                locked_screen_off: 1,
                dim: 0,
            },
            "{s:?}"
        );
        assert_eq!(s.status, Status::Ready, "{s:?}");
        assert!(s.can_inhibit);
        let before = services_cpu_ticks();
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let spent = services_cpu_ticks() - before;
        eprintln!("idle: services threads used {spent} CPU ticks in 2.5 s");
        // A spinning read loop is the whole 2.5 s (250 ticks at 100 Hz).
        assert!(spent < 50, "the services idle: {spent} ticks in 2.5 s");
        assert_eq!(
            h.state().idled,
            Idled::default(),
            "keep-awake holds the times off"
        );
    } else {
        eprintln!("no HECATE_TEST_COMPOSITOR: skipping the Wayland half of the idle test");
    }

    // org.freedesktop.ScreenSaver, as Steam and SDL games call it (H0).
    let client = zbus::Connection::session()
        .await
        .expect("a client on the test bus");
    h.wait_for(Duration::from_secs(5), |s| s.screensaver)
        .await
        .expect("the service owns org.freedesktop.ScreenSaver");
    let cookie: u32 = call(&client, "Inhibit", &("Steam", "game running")).await;
    assert_ne!(cookie, 0);
    let active: bool = call(&client, "GetActive", &()).await;
    assert!(!active, "not locked");
    if bus.compositor {
        h.wait_for(Duration::from_secs(5), |s| {
            s.holds
                == vec![Hold::ScreenSaver {
                    app: "Steam".into(),
                    reason: "game running".into(),
                }]
        })
        .await
        .expect("Inhibit is a hold");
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

    if !bus.compositor {
        let () = call(&client, "UnInhibit", &(cookie,)).await;
        return;
    }

    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(
        h.state().idled,
        Idled::default(),
        "the ScreenSaver hold keeps lock and screen-off off"
    );
    let secs: u32 = call(&client, "GetSessionIdleTime", &()).await;
    assert!(secs >= 1, "idle for {secs} s");
    let ms: u64 = client
        .call_method(
            Some(screensaver::IDLE_MONITOR),
            screensaver::IDLE_MONITOR_PATH,
            Some(screensaver::IDLE_MONITOR),
            "GetIdletime",
            &(),
        )
        .await
        .expect("Mutter's GetIdletime")
        .body()
        .deserialize()
        .unwrap();
    assert!(ms >= 1000, "idle for {ms} ms");

    // The caller leaves the bus without UnInhibit: its hold goes with it.
    drop(client);
    let s = h
        .wait_for(Duration::from_secs(5), |s| s.idled.lock && s.idled.screen_off)
        .await
        .expect("both times pass once the caller is gone");
    assert!(s.holds.is_empty(), "{:?}", s.holds);
    assert!(!s.idled.suspend, "suspend is 0 = never");

    // Game Mode holds lock and screen-off, not suspend; the held times count from its end.
    config.hyprland.idle.suspend = 2;
    configure(&Arc::new(config.clone()));
    hold(Source::GameMode, true);
    let s = h
        .wait_for(Duration::from_secs(6), |s| s.idled.suspend)
        .await
        .expect("suspend still follows its timer under Game Mode");
    assert!(!s.idled.lock && !s.idled.screen_off, "{:?}", s.idled);
    assert_eq!(s.holds, vec![Hold::GameMode]);
    hold(Source::GameMode, false);
    let s = h
        .wait_for(Duration::from_secs(5), |s| s.idled.lock)
        .await
        .expect("the lock time counts again after Game Mode");
    assert!(s.holds.is_empty());

    // The screens dim a second before the lock, and the lock ends it.
    config.hyprland.idle.lock = 3;
    config.hyprland.idle.screen_off = 0;
    config.hyprland.idle.suspend = 0;
    config.power.dim = 2;
    configure(&Arc::new(config.clone()));
    let s = h
        .wait_for(Duration::from_secs(5), |s| s.dimmed)
        .await
        .expect("dimmed before the lock");
    assert!(!s.idled.lock);
    wait_layers(1).await;
    set_locked(true);
    h.wait_for(Duration::from_secs(5), |s| !s.dimmed)
        .await
        .expect("the lock ends the dimming");
    wait_layers(0).await;
    set_locked(false);
    config.hyprland.idle.lock = 1;
    config.hyprland.idle.screen_off = 2;
    config.power.dim = 0;

    // Locked: the screens go off after lockedScreenOff even with keep-awake on (an
    // inhibitor behind the lock); a capture holds them on.
    config.hyprland.idle.suspend = 0;
    configure(&Arc::new(config.clone()));
    h.send(Command::Inhibit(Some(true)));
    set_locked(true);
    let s = h
        .wait_for(Duration::from_secs(5), |s| s.locked && s.idled.locked_screen_off)
        .await
        .expect("lockedScreenOff passes while locked, whatever inhibits idle");
    assert!(!s.idled.lock, "keep-awake still holds the ordinary times");
    let client = zbus::Connection::session().await.unwrap();
    let active: bool = call(&client, "GetActive", &()).await;
    assert!(active, "ScreenSaver says locked");
    hold(Source::Capture, true);
    h.wait_for(Duration::from_secs(5), |s| !s.idled.locked_screen_off)
        .await
        .expect("a capture holds the locked screen on");
    tokio::time::sleep(Duration::from_millis(2000)).await;
    assert!(!h.state().idled.locked_screen_off);
    hold(Source::Capture, false);
    set_locked(false);
    let s = h.wait_for(Duration::from_secs(5), |s| !s.locked).await.unwrap();
    assert!(!s.idled.locked_screen_off, "only while locked");
    h.send(Command::Inhibit(Some(false)));
}

/// The dimming surfaces the test's compositor shows. Its socket is beside `$WAYLAND_DISPLAY`.
fn dim_layers() -> std::io::Result<usize> {
    use std::io::{BufRead, BufReader, Error, Write};
    let wayland = std::env::var_os("WAYLAND_DISPLAY").ok_or_else(|| Error::other("no display"))?;
    let run = std::path::Path::new(&wayland).parent().unwrap();
    let socket = std::fs::read_dir(run)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "sock"))
        .ok_or_else(|| Error::other("no hecate socket"))?;
    let mut stream = std::os::unix::net::UnixStream::connect(socket)?;
    let mut line = serde_json::to_string(&hecate_ipc::Request::Layers)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    if !answer.contains("\"ok\"") {
        return Err(Error::other(answer));
    }
    Ok(answer.matches(dim::NAMESPACE).count())
}

/// Wait until the compositor shows `n` dimming surfaces.
async fn wait_layers(n: usize) {
    let mut last = dim_layers();
    for _ in 0..50 {
        if matches!(last, Ok(l) if l == n) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        last = dim_layers();
    }
    panic!("wanted {n} dimming surfaces, got {last:?}");
}

async fn call<B, R>(conn: &zbus::Connection, method: &str, body: &B) -> R
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: for<'d> serde::Deserialize<'d> + zbus::zvariant::Type,
{
    conn.call_method(
        Some(screensaver::SCREENSAVER),
        screensaver::PATHS[0],
        Some(screensaver::SCREENSAVER),
        method,
        body,
    )
    .await
    .unwrap_or_else(|e| panic!("{method}: {e}"))
    .body()
    .deserialize()
    .unwrap()
}

/// CPU ticks (user + system) of the services runtime's threads so far.
fn services_cpu_ticks() -> u64 {
    let mut total = 0;
    for task in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        let comm = std::fs::read_to_string(task.path().join("comm")).unwrap_or_default();
        if comm.trim() != "hecate-services" {
            continue;
        }
        let stat = std::fs::read_to_string(task.path().join("stat")).unwrap_or_default();
        let Some((_, rest)) = stat.rsplit_once(") ") else {
            continue;
        };
        let fields: Vec<&str> = rest.split_whitespace().collect();
        let n = |i: usize| fields.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        total += n(11) + n(12);
    }
    total
}
