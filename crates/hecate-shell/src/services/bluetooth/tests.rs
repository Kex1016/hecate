use std::time::Duration;

use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedObjectPath;

use super::*;
use crate::services::hub::Handle;
use crate::services::testing;

struct FakeAdapter {
    powered: bool,
    discovering: bool,
}

#[interface(name = "org.bluez.Adapter1")]
impl FakeAdapter {
    #[zbus(property)]
    fn address(&self) -> String {
        "00:11:22:33:44:55".into()
    }
    #[zbus(property)]
    fn alias(&self) -> String {
        "hci0".into()
    }
    #[zbus(property)]
    fn powered(&self) -> bool {
        self.powered
    }
    #[zbus(property)]
    fn set_powered(&mut self, on: bool) {
        self.powered = on;
    }
    #[zbus(property)]
    fn discovering(&self) -> bool {
        self.discovering
    }
    async fn start_discovery(&mut self, #[zbus(signal_emitter)] e: SignalEmitter<'_>) {
        self.discovering = true;
        let _ = self.discovering_changed(&e).await;
    }
    async fn remove_device(
        &self,
        device: OwnedObjectPath,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) {
        let _ = server.remove::<FakeDevice, _>(device.as_str()).await;
    }
}

struct FakeDevice {
    name: String,
    connected: bool,
    paired: bool,
    trusted: bool,
    /// Pair fails like a device that wants a passkey.
    needs_pin: bool,
}

#[interface(name = "org.bluez.Device1")]
impl FakeDevice {
    #[zbus(property)]
    fn adapter(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/org/bluez/hci0").unwrap()
    }
    #[zbus(property)]
    fn address(&self) -> String {
        "AA:BB:CC:DD:EE:FF".into()
    }
    #[zbus(property)]
    fn alias(&self) -> String {
        self.name.clone()
    }
    #[zbus(property)]
    fn icon(&self) -> String {
        "audio-headset".into()
    }
    #[zbus(property)]
    fn connected(&self) -> bool {
        self.connected
    }
    #[zbus(property)]
    fn paired(&self) -> bool {
        self.paired
    }
    #[zbus(property)]
    fn trusted(&self) -> bool {
        self.trusted
    }
    #[zbus(property)]
    fn set_trusted(&mut self, on: bool) {
        self.trusted = on;
    }
    async fn connect(&mut self, #[zbus(signal_emitter)] e: SignalEmitter<'_>) {
        // Blocks only the fake's own connection thread (no tokio here).
        std::thread::sleep(Duration::from_millis(100));
        self.connected = true;
        let _ = self.connected_changed(&e).await;
    }
    async fn pair(&mut self, #[zbus(signal_emitter)] e: SignalEmitter<'_>) -> zbus::fdo::Result<()> {
        if self.needs_pin {
            return Err(zbus::fdo::Error::Failed("Authentication Failed".into()));
        }
        self.paired = true;
        let _ = self.paired_changed(&e).await;
        Ok(())
    }
}

struct FakeBattery;

#[interface(name = "org.bluez.Battery1")]
impl FakeBattery {
    #[zbus(property)]
    fn percentage(&self) -> u8 {
        73
    }
}

#[test]
fn names_that_are_addresses_sort_last() {
    let d = |name: &str, paired: bool| Device {
        path: name.into(),
        name: name.into(),
        paired,
        ..Default::default()
    };
    let s = State {
        devices: vec![
            d("AA-BB-CC-DD-EE-FF", false),
            d("zebra", false),
            d("Apple", false),
            d("mouse", true),
        ],
        ..Default::default()
    };
    let names: Vec<&str> = s.friendly().iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, vec!["mouse", "Apple", "zebra", "AA-BB-CC-DD-EE-FF"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn follows_bluez() {
    let Some(bus) = testing::bus() else { return };
    let t = Duration::from_secs(5);
    let conn = testing::client(bus).await;
    let srv = conn.object_server();
    srv.at("/", zbus::fdo::ObjectManager).await.unwrap();
    srv.at(
        "/org/bluez/hci0",
        FakeAdapter {
            powered: false,
            discovering: false,
        },
    )
    .await
    .unwrap();
    let headset = "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF";
    srv.at(
        headset,
        FakeDevice {
            name: "Headset".into(),
            connected: false,
            paired: true,
            trusted: false,
            needs_pin: false,
        },
    )
    .await
    .unwrap();
    conn.request_name(DEST).await.unwrap();

    let h = Handle::<Bluetooth>::get();
    let s = h
        .wait_for(t, |s| s.available() && s.device(headset).is_some())
        .await
        .expect("adapter and device loaded");
    assert!(!s.enabled());
    assert_eq!(s.paired_not_connected().len(), 1);

    h.send(Command::TogglePower);
    h.send(Command::StartDiscovery);
    // zbus emits PropertiesChanged for a property set over D-Bus.
    assert!(
        h.wait_for(t, |s| s.enabled() && s.adapter().is_some_and(|a| a.discovering))
            .await
            .is_some()
    );

    h.send(Command::Connect(headset.into()));
    assert!(
        h.wait_for(t, |s| s.device(headset).is_some_and(|d| d.busy))
            .await
            .is_some(),
        "busy while connecting"
    );
    let s = h
        .wait_for(t, |s| s.device(headset).is_some_and(|d| d.connected && !d.busy))
        .await
        .expect("connected");
    assert_eq!(s.connected().len(), 1);

    // A battery shows up on the device (and counts as connected).
    srv.at(headset, FakeBattery).await.unwrap();
    let s = h
        .wait_for(t, |s| s.device(headset).is_some_and(|d| d.battery == Some(73)))
        .await
        .expect("battery");
    assert_eq!(s.primary_battery().unwrap().path, headset);

    // A device that needs a PIN: pairing fails with BlueZ's reason.
    let keyboard = "/org/bluez/hci0/dev_11_22_33_44_55_66";
    srv.at(
        keyboard,
        FakeDevice {
            name: "Keyboard".into(),
            connected: false,
            paired: false,
            trusted: false,
            needs_pin: true,
        },
    )
    .await
    .unwrap();
    assert!(h.wait_for(t, |s| s.device(keyboard).is_some()).await.is_some());
    h.send(Command::Pair(keyboard.into()));
    let s = h.wait_for(t, |s| s.error.is_some()).await.expect("pair failed");
    assert!(s.error.as_ref().unwrap().1.contains("Authentication Failed"));
    assert!(!s.device(keyboard).unwrap().busy);

    // Forget removes it.
    h.send(Command::Forget(keyboard.into()));
    assert!(h.wait_for(t, |s| s.device(keyboard).is_none()).await.is_some());
}
