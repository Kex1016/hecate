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

struct Daemon {
    on_battery: bool,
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
    #[zbus(signal)]
    async fn device_added(emitter: &SignalEmitter<'_>, path: OwnedObjectPath) -> zbus::Result<()>;
}

struct Dev {
    kind: u32,
    power_supply: bool,
    percentage: f64,
    state: u32,
    model: String,
}

#[interface(name = "org.freedesktop.UPower.Device")]
impl Dev {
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
        },
    )
    .await
    .unwrap();
    srv.at(
        PATH,
        Daemon {
            on_battery: true,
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

    // A pad shows up.
    srv.at(
        pad,
        Dev {
            kind: 12,
            power_supply: false,
            percentage: 80.0,
            state: 2,
            model: "Pad".into(),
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

    // The daemon goes away.
    conn.release_name(DEST).await.unwrap();
    assert!(
        h.wait_for(t, |s| matches!(s.status, Status::Unavailable(_))
            && s.display.is_none())
            .await
            .is_some()
    );
}
