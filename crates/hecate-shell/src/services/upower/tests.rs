use std::time::Duration;

use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedObjectPath;

use super::alerts::{Alert, Reading, crossed};
use super::*;
use crate::config::schema::Battery;
use crate::services::hub::Handle;
use crate::services::testing;

#[test]
fn alerts_fire_once_on_the_way_in() {
    let c = Battery::default(); // low 20, critical 5, suspend 3, full 101
    let r = |p: f64, charging: bool| Reading {
        percentage: p,
        charging,
        plugged_in: charging,
    };
    assert!(
        crossed(None, &r(4.0, false), &c).is_empty(),
        "first reading fires nothing"
    );
    assert_eq!(
        crossed(Some(&r(21.0, false)), &r(20.0, false), &c),
        vec![Alert::Low]
    );
    assert!(crossed(Some(&r(20.0, false)), &r(19.0, false), &c).is_empty());
    assert_eq!(
        crossed(Some(&r(6.0, false)), &r(3.0, false), &c),
        vec![Alert::Critical, Alert::Suspend]
    );
    assert_eq!(
        crossed(Some(&r(3.0, false)), &r(3.0, true), &c),
        vec![Alert::PluggedIn]
    );
    let full = Battery {
        full: 95,
        ..Battery::default()
    };
    assert_eq!(
        crossed(Some(&r(94.0, true)), &r(95.0, true), &full),
        vec![Alert::Full]
    );
    let no_suspend = Battery {
        automatic_suspend: false,
        ..Battery::default()
    };
    assert_eq!(
        crossed(Some(&r(6.0, false)), &r(3.0, false), &no_suspend),
        vec![Alert::Critical]
    );
}

/// It slept with the screen open when `lock.beforeSleep` said otherwise.
#[tokio::test]
async fn the_empty_battery_sleeps_behind_the_lock() {
    static ASKED: std::sync::Mutex<Vec<(sleep::Verb, bool)>> = std::sync::Mutex::new(Vec::new());
    fn suspend(verb: sleep::Verb, lock_first: bool) {
        ASKED.lock().unwrap().push((verb, lock_first));
    }
    let mut config = Config::default();
    fire(Alert::Suspend, &config, suspend).await;
    config.hyprland.idle.lock = 0;
    config.lock.before_sleep = false;
    fire(Alert::Suspend, &config, suspend).await;
    assert_eq!(
        *ASKED.lock().unwrap(),
        [(sleep::Verb::Suspend, true), (sleep::Verb::Suspend, false)]
    );
}

struct Daemon {
    on_battery: bool,
    lid_closed: bool,
    devices: Vec<OwnedObjectPath>,
}

#[interface(name = "org.freedesktop.UPower")]
impl Daemon {
    fn enumerate_devices(&self) -> Vec<OwnedObjectPath> {
        self.devices.clone()
    }
    fn get_display_device(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/org/freedesktop/UPower/devices/DisplayDevice").unwrap()
    }
    #[zbus(property)]
    fn on_battery(&self) -> bool {
        self.on_battery
    }
    #[zbus(property)]
    fn lid_is_present(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn lid_is_closed(&self) -> bool {
        self.lid_closed
    }
    #[zbus(signal)]
    async fn device_added(emitter: &SignalEmitter<'_>, path: OwnedObjectPath) -> zbus::Result<()>;
}

#[derive(Default)]
struct Dev {
    kind: u32,
    power_supply: bool,
    percentage: f64,
    state: u32,
    model: String,
    /// Has a charge limit, and whether it is on.
    limit: Option<bool>,
    /// The policy refuses.
    refuses: bool,
}

#[interface(name = "org.freedesktop.UPower.Device")]
impl Dev {
    /// Says nothing about the change, as some versions do.
    fn enable_charge_threshold(&mut self, on: bool) -> zbus::fdo::Result<()> {
        if self.refuses {
            return Err(zbus::fdo::Error::AccessDenied("Not authorized".into()));
        }
        self.limit = Some(on);
        Ok(())
    }
    #[zbus(property)]
    fn charge_threshold_supported(&self) -> bool {
        self.limit.is_some()
    }
    #[zbus(property)]
    fn charge_threshold_enabled(&self) -> bool {
        self.limit == Some(true)
    }
    #[zbus(property)]
    fn charge_end_threshold(&self) -> u32 {
        if self.limit.is_some() { 80 } else { u32::MAX }
    }
    #[zbus(property, name = "Type")]
    fn kind(&self) -> u32 {
        self.kind
    }
    #[zbus(property)]
    fn power_supply(&self) -> bool {
        self.power_supply
    }
    #[zbus(property)]
    fn is_present(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn percentage(&self) -> f64 {
        self.percentage
    }
    #[zbus(property)]
    fn state(&self) -> u32 {
        self.state
    }
    #[zbus(property)]
    fn model(&self) -> String {
        self.model.clone()
    }
}

/// power-profiles-daemon.
struct Ppd {
    active: String,
    offered: Vec<&'static str>,
}

#[interface(name = "org.freedesktop.UPower.PowerProfiles")]
impl Ppd {
    #[zbus(property)]
    fn active_profile(&self) -> String {
        self.active.clone()
    }
    #[zbus(property)]
    fn set_active_profile(&mut self, id: String) -> zbus::fdo::Result<()> {
        if !self.offered.contains(&id.as_str()) {
            return Err(zbus::fdo::Error::InvalidArgs(format!("no profile {id}")));
        }
        self.active = id;
        Ok(())
    }
    #[zbus(property)]
    fn performance_degraded(&self) -> String {
        String::new()
    }
    #[zbus(property)]
    fn profiles(&self) -> Vec<std::collections::HashMap<String, Value<'static>>> {
        self.offered
            .iter()
            .map(|p| [("Profile".to_owned(), Value::from(*p))].into())
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn follows_the_daemon() {
    let Some(bus) = testing::bus() else { return };
    let t = Duration::from_secs(5);
    let h = Handle::<UPower>::get();
    // No daemon yet.
    assert!(
        h.wait_for(t, |s| matches!(s.status, Status::Unavailable(_)))
            .await
            .is_some()
    );

    let conn = testing::client(bus).await;
    let srv = conn.object_server();
    let bat = "/org/freedesktop/UPower/devices/battery_BAT0";
    let display = "/org/freedesktop/UPower/devices/DisplayDevice";
    let pad = "/org/freedesktop/UPower/devices/gaming_input_pad";
    srv.at(
        display,
        Dev {
            kind: 2,
            power_supply: true,
            percentage: 50.0,
            state: 2,
            model: String::new(),
            ..Dev::default()
        },
    )
    .await
    .unwrap();
    srv.at(
        bat,
        Dev {
            kind: 2,
            power_supply: true,
            percentage: 50.0,
            state: 2,
            model: "BAT".into(),
            limit: Some(false),
            ..Dev::default()
        },
    )
    .await
    .unwrap();
    srv.at(
        PATH,
        Daemon {
            on_battery: true,
            lid_closed: false,
            devices: vec![OwnedObjectPath::try_from(bat).unwrap()],
        },
    )
    .await
    .unwrap();
    conn.request_name(DEST).await.unwrap();

    let s = h
        .wait_for(t, |s| s.status.is_ready() && s.display.is_some())
        .await
        .expect("loaded when the daemon appeared");
    assert!(s.on_battery);
    assert_eq!(s.battery().unwrap().percentage, 50.0);
    assert_eq!(s.laptop_battery().unwrap().model, "BAT");

    // A change on the display device.
    let iface = srv.interface::<_, Dev>(display).await.unwrap();
    iface.get_mut().await.percentage = 42.0;
    iface
        .get()
        .await
        .percentage_changed(iface.signal_emitter())
        .await
        .unwrap();
    assert!(
        h.wait_for(t, |s| s.battery().is_some_and(|b| b.percentage == 42.0))
            .await
            .is_some()
    );

    // Anyone else saying so changes nothing.
    let other = testing::client(bus).await;
    let me = crate::services::hub::bus::system().await.unwrap();
    let me = me.unique_name().unwrap().to_string();
    for to in [None, Some(me.as_str())] {
        let low = std::collections::HashMap::from([("Percentage", Value::from(1.0))]);
        other
            .emit_signal(
                to,
                display,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &(DEVICE, low, Vec::<&str>::new()),
            )
            .await
            .unwrap();
    }
    assert!(
        h.wait_for(Duration::from_millis(500), |s| {
            s.battery().is_some_and(|b| b.percentage != 42.0)
        })
        .await
        .is_none()
    );

    // A pad shows up.
    srv.at(
        pad,
        Dev {
            kind: 12,
            power_supply: false,
            percentage: 80.0,
            state: 2,
            model: "Pad".into(),
            ..Dev::default()
        },
    )
    .await
    .unwrap();
    let emitter = SignalEmitter::new(&conn, PATH).unwrap();
    Daemon::device_added(&emitter, OwnedObjectPath::try_from(pad).unwrap())
        .await
        .unwrap();
    let s = h
        .wait_for(t, |s| s.peripherals().any(|d| d.kind == Kind::GamingInput))
        .await
        .expect("pad listed");
    assert_eq!(s.peripherals().count(), 1);

    // The lid closes.
    assert!(s.lid_present && !s.lid_closed);
    let daemon = srv.interface::<_, Daemon>(PATH).await.unwrap();
    daemon.get_mut().await.lid_closed = true;
    daemon
        .get()
        .await
        .lid_is_closed_changed(daemon.signal_emitter())
        .await
        .unwrap();
    assert!(h.wait_for(t, |s| s.lid_closed).await.is_some());

    // The charge limit is read back, and a refusal says why and changes nothing.
    let limited = s
        .limitable()
        .map(|d| (d.limit_enabled, d.limit_end))
        .collect::<Vec<_>>();
    assert_eq!(limited, [(false, 80)], "the battery, not the pad");
    h.send(Command::ChargeLimit(true));
    let on = |s: &State| s.limitable().all(|d| d.limit_enabled);
    let s = h.wait_for(t, on).await.expect("the limit is on");
    assert_eq!(s.problem, None);
    let battery = srv.interface::<_, Dev>(bat).await.unwrap();
    battery.get_mut().await.refuses = true;
    h.send(Command::ChargeLimit(false));
    let s = h.wait_for(t, |s| s.problem.is_some()).await.expect("refused");
    assert_eq!(s.problem, Some(Problem::ChargeLimit("Not authorized".into())));
    assert!(on(&s));

    // power-profiles-daemon comes: its own process, under UPower's path.
    assert_eq!(s.profiles, None);
    let ppd = testing::client(bus).await;
    ppd.object_server()
        .at(
            PROFILES_PATH,
            Ppd {
                active: "balanced".into(),
                offered: vec!["power-saver", "balanced"],
            },
        )
        .await
        .unwrap();
    ppd.request_name(PROFILES).await.unwrap();
    let s = h.wait_for(t, |s| s.profiles.is_some()).await.expect("profiles");
    let p = s.profiles.clone().unwrap();
    assert_eq!((p.active.as_str(), p.offered.len()), ("balanced", 2));
    let active = |id: &'static str| move |s: &State| s.profiles.as_ref().is_some_and(|p| p.active == id);
    h.send(Command::SetProfile("power-saver".into()));
    let s = h.wait_for(t, active("power-saver")).await.expect("switched");
    assert_eq!(s.problem, None, "a change that works clears the last problem");
    h.send(Command::SetProfile("performance".into()));
    let s = h.wait_for(t, |s| s.problem.is_some()).await.expect("refused");
    assert_eq!(s.problem, Some(Problem::Profile("no profile performance".into())));
    // Someone else switches.
    let iface = ppd
        .object_server()
        .interface::<_, Ppd>(PROFILES_PATH)
        .await
        .unwrap();
    iface.get_mut().await.active = "balanced".into();
    iface
        .get()
        .await
        .active_profile_changed(iface.signal_emitter())
        .await
        .unwrap();
    assert!(h.wait_for(t, active("balanced")).await.is_some());

    // The daemon goes away; the profiles are not its.
    conn.release_name(DEST).await.unwrap();
    assert!(
        h.wait_for(t, |s| matches!(s.status, Status::Unavailable(_))
            && s.display.is_none()
            && !s.lid_present
            && s.profiles.is_some())
            .await
            .is_some()
    );
    ppd.release_name(PROFILES).await.unwrap();
    assert!(h.wait_for(t, |s| s.profiles.is_none()).await.is_some());
}
