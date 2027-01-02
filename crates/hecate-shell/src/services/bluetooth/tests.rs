use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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
    discoverable: bool,
    discoverable_timeout: u32,
}

/// BlueZ's default, and nothing in the shell turns it off.
const PAIRABLE: bool = true;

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
    fn pairable(&self) -> bool {
        PAIRABLE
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
    #[zbus(property)]
    fn discoverable(&self) -> bool {
        self.discoverable
    }
    #[zbus(property)]
    fn set_discoverable(&mut self, on: bool) {
        self.discoverable = on;
    }
    #[zbus(property)]
    fn discoverable_timeout(&self) -> u32 {
        self.discoverable_timeout
    }
    #[zbus(property)]
    fn set_discoverable_timeout(&mut self, secs: u32) {
        self.discoverable_timeout = secs;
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

/// The agent the shell registered: (its bus name, path, capability), and whether it asked to
/// be the default.
static AGENT: Mutex<Option<(String, String, String, bool)>> = Mutex::new(None);

struct FakeAgentManager;

#[interface(name = "org.bluez.AgentManager1")]
impl FakeAgentManager {
    fn register_agent(
        &self,
        agent: OwnedObjectPath,
        capability: String,
        #[zbus(header)] h: zbus::message::Header<'_>,
    ) {
        let sender = h.sender().unwrap().to_string();
        *AGENT.lock().unwrap() = Some((sender, agent.to_string(), capability, false));
    }
    fn request_default_agent(&self, _agent: OwnedObjectPath) {
        if let Some(a) = AGENT.lock().unwrap().as_mut() {
            a.3 = true;
        }
    }
}

/// Ask the registered agent, as bluetoothd does.
async fn ask_agent<R>(
    conn: &zbus::Connection,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> zbus::Result<R>
where
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d> + for<'d> serde::Deserialize<'d> + zbus::zvariant::Type,
{
    let name = AGENT
        .lock()
        .unwrap()
        .as_ref()
        .map(|a| a.0.clone())
        .expect("an agent");
    conn.call_method(
        Some(name.as_str()),
        agent::PATH,
        Some("org.bluez.Agent1"),
        method,
        body,
    )
    .await?
    .body()
    .deserialize::<R>()
}

struct FakeDevice {
    name: String,
    connected: bool,
    paired: AtomicBool,
    trusted: bool,
    /// Pair fails like a device that wants a passkey (with no agent), or asks the agent for
    /// one (123456).
    needs_pin: bool,
    /// Pair asks the agent to compare 482913.
    confirm: bool,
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
    fn set_alias(&mut self, name: String) {
        self.name = name;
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
        self.paired.load(Ordering::SeqCst)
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
    // shared, or nothing else of the device answers meanwhile
    async fn pair(
        &self,
        #[zbus(signal_emitter)] e: SignalEmitter<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(header)] h: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<()> {
        let me = OwnedObjectPath::from(h.path().unwrap().to_owned());
        let has_agent = AGENT.lock().unwrap().is_some();
        if self.needs_pin && !has_agent {
            return Err(zbus::fdo::Error::Failed("Authentication Failed".into()));
        }
        if self.needs_pin {
            match ask_agent::<u32>(conn, "RequestPasskey", &(me,)).await {
                Ok(123_456) => {}
                _ => return Err(zbus::fdo::Error::Failed("Authentication Rejected".into())),
            }
        } else if self.confirm
            && ask_agent::<()>(conn, "RequestConfirmation", &(me, 482_913u32))
                .await
                .is_err()
        {
            return Err(zbus::fdo::Error::Failed("Authentication Rejected".into()));
        }
        self.paired.store(true, Ordering::SeqCst);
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
    srv.at("/org/bluez", FakeAgentManager).await.unwrap();
    srv.at(
        "/org/bluez/hci0",
        FakeAdapter {
            powered: false,
            discovering: false,
            discoverable: false,
            discoverable_timeout: 0,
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
            paired: true.into(),
            trusted: false,
            needs_pin: false,
            confirm: false,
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

    // The shell is BlueZ's default agent, with every pairing method open.
    let s = h
        .wait_for(t, |s| s.agent.is_ok())
        .await
        .expect("agent registered");
    assert!(s.pairing.is_none());
    let (_, path, capability, default) = AGENT.lock().unwrap().clone().unwrap();
    assert_eq!(
        (path.as_str(), capability.as_str(), default),
        (agent::PATH, "KeyboardDisplay", true)
    );

    // A keyboard with a passkey: the dialog's question, then the code typed.
    let keyboard = "/org/bluez/hci0/dev_11_22_33_44_55_66";
    srv.at(
        keyboard,
        FakeDevice {
            name: "Keyboard".into(),
            connected: false,
            paired: false.into(),
            trusted: false,
            needs_pin: true,
            confirm: false,
        },
    )
    .await
    .unwrap();
    assert!(h.wait_for(t, |s| s.device(keyboard).is_some()).await.is_some());
    h.send(Command::Pair(keyboard.into()));
    let s = h
        .wait_for(t, |s| s.pairing.as_ref().is_some_and(|q| q.ask == Ask::Passkey))
        .await
        .expect("asked for the passkey");
    let q = s.pairing.clone().unwrap();
    assert!(q.ours && q.name == "Keyboard" && q.device == keyboard);
    // a stale serial and a code that isn't one answer nothing
    h.send(Command::PairingReply {
        serial: q.serial + 1,
        reply: Reply::Code("123456".into()),
    });
    h.send(Command::PairingReply {
        serial: q.serial,
        reply: Reply::Code("12x".into()),
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        h.state().pairing.as_ref().map(|q| q.serial),
        Some(q.serial),
        "still asking"
    );
    h.send(Command::PairingReply {
        serial: q.serial,
        reply: Reply::Code("123456".into()),
    });
    let s = h
        .wait_for(t, |s| {
            s.device(keyboard).is_some_and(|d| d.paired && !d.busy) && s.pairing.is_none()
        })
        .await
        .expect("paired with the passkey");
    assert!(s.error.is_none(), "{:?}", s.error);

    // A pad that compares numbers, and the user says no.
    let pad = "/org/bluez/hci0/dev_22_33_44_55_66_77";
    srv.at(
        pad,
        FakeDevice {
            name: "DualSense".into(),
            connected: false,
            paired: false.into(),
            trusted: false,
            needs_pin: false,
            confirm: true,
        },
    )
    .await
    .unwrap();
    assert!(h.wait_for(t, |s| s.device(pad).is_some()).await.is_some());
    h.send(Command::Pair(pad.into()));
    let s = h
        .wait_for(t, |s| {
            s.pairing
                .as_ref()
                .is_some_and(|q| q.ask == Ask::Confirm { passkey: 482_913 })
        })
        .await
        .expect("asked to compare");
    // a Connect that fails meanwhile is not the end of the pairing
    h.send(Command::Disconnect(pad.into()));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        h.state().pairing.as_ref().map(|q| q.serial),
        s.pairing.as_ref().map(|q| q.serial),
        "still asking"
    );
    h.send(Command::PairingReply {
        serial: s.pairing.as_ref().unwrap().serial,
        reply: Reply::Reject,
    });
    let s = h
        .wait_for(t, |s| {
            s.error
                .as_ref()
                .is_some_and(|e| e.1.contains("Authentication Rejected"))
        })
        .await
        .expect("pair refused");
    assert!(!s.device(pad).unwrap().paired && s.pairing.is_none());

    // A pairing the device starts while the computer is hidden: refused without a dialog.
    assert!(h.state().adapter().is_some_and(|a| a.pairable && !a.discoverable));
    let body = (OwnedObjectPath::try_from(pad).unwrap(),);
    let asked = ask_agent::<()>(&conn, "RequestAuthorization", &body);
    let r = tokio::time::timeout(t, asked).await.expect("refused at once");
    assert!(r.unwrap_err().to_string().contains("org.bluez.Error.Rejected"));
    assert!(h.state().pairing.is_none());

    // Nobody but bluetoothd may ask.
    let stranger = testing::client(bus).await;
    let name = AGENT.lock().unwrap().as_ref().unwrap().0.clone();
    let r = stranger
        .call_method(
            Some(name.as_str()),
            agent::PATH,
            Some("org.bluez.Agent1"),
            "AuthorizeService",
            &(
                OwnedObjectPath::try_from(headset).unwrap(),
                "0000110b-0000-1000-8000-00805f9b34fb",
            ),
        )
        .await;
    assert!(r.unwrap_err().to_string().contains("org.bluez.Error.Rejected"));
    assert!(h.state().pairing.is_none());

    // A paired device's service, from bluetoothd: asked, allowed.
    let asking = {
        let conn = conn.clone();
        tokio::spawn(async move {
            ask_agent::<()>(
                &conn,
                "AuthorizeService",
                &(
                    OwnedObjectPath::try_from(headset).unwrap(),
                    "00001105-0000-1000-8000-00805f9b34fb",
                ),
            )
            .await
        })
    };
    let s = h
        .wait_for(t, |s| {
            s.pairing
                .as_ref()
                .is_some_and(|q| matches!(q.ask, Ask::Service { .. }))
        })
        .await
        .expect("asked about the service");
    let q = s.pairing.clone().unwrap();
    assert_eq!(
        q.ask,
        Ask::Service {
            uuid: "00001105-0000-1000-8000-00805f9b34fb".into(),
            name: "send files".into()
        }
    );
    assert!(!q.ours);
    h.send(Command::PairingReply {
        serial: q.serial,
        reply: Reply::Accept,
    });
    asking.await.unwrap().expect("allowed");

    // bluetoothd cancels a question it asked: it goes.
    let asking = {
        let conn = conn.clone();
        tokio::spawn(async move {
            ask_agent::<()>(
                &conn,
                "AuthorizeService",
                &(
                    OwnedObjectPath::try_from(headset).unwrap(),
                    "0000111e-0000-1000-8000-00805f9b34fb",
                ),
            )
            .await
        })
    };
    assert!(h.wait_for(t, |s| s.pairing.is_some()).await.is_some());
    ask_agent::<()>(&conn, "Cancel", &()).await.unwrap();
    assert!(
        asking
            .await
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("org.bluez.Error.Canceled")
    );
    assert!(h.wait_for(t, |s| s.pairing.is_none()).await.is_some());

    // Nobody answering is a no.
    agent::set_timeout(Duration::from_millis(300));
    let r = ask_agent::<()>(
        &conn,
        "AuthorizeService",
        &(
            OwnedObjectPath::try_from(headset).unwrap(),
            "0000111e-0000-1000-8000-00805f9b34fb",
        ),
    )
    .await;
    assert!(r.unwrap_err().to_string().contains("org.bluez.Error.Rejected"));
    agent::set_timeout(agent::TIMEOUT);

    // Rename, block, visible to others.
    h.send(Command::SetDiscoverable(true));
    h.send(Command::Rename(keyboard.into(), "K2".into()));
    let s = h
        .wait_for(t, |s| {
            s.adapter()
                .is_some_and(|a| a.discoverable && a.discoverable_timeout == DISCOVERABLE_SECS)
        })
        .await
        .expect("discoverable for 3 minutes");
    assert!(s.error.as_ref().is_none_or(|e| e.0 == pad), "{:?}", s.error);
    assert!(
        h.wait_for(t, |s| s.device(keyboard).is_some_and(|d| d.name == "K2"))
            .await
            .is_some()
    );

    // Forget removes it.
    h.send(Command::Forget(keyboard.into()));
    assert!(h.wait_for(t, |s| s.device(keyboard).is_none()).await.is_some());
}
