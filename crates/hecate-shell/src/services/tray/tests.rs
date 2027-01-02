use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Structure, Value};

use super::*;
use crate::services::hub::Handle;
use crate::services::testing;

/// The SNI `ToolTip`: icon name, pixmaps, title, text.
type ToolTip = (String, Vec<(i32, i32, Vec<u8>)>, String, String);

#[derive(Default)]
struct Log(Mutex<Vec<String>>);

impl Log {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

/// Another shell's watcher with one item already registered.
struct OtherWatcher {
    items: Vec<String>,
    hosts: Arc<Log>,
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl OtherWatcher {
    fn register_status_notifier_host(&self, service: &str) {
        self.hosts.0.lock().unwrap().push(service.to_owned());
    }
    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.clone()
    }
}

struct FakeItem {
    log: Arc<Log>,
    status: String,
    /// Takes a click and never answers it.
    stuck: bool,
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl FakeItem {
    async fn activate(&self, x: i32, y: i32) {
        self.log.0.lock().unwrap().push(format!("Activate {x} {y}"));
        if self.stuck {
            std::future::pending::<()>().await;
        }
    }
    fn scroll(&self, delta: i32, orientation: &str) {
        self.log
            .0
            .lock()
            .unwrap()
            .push(format!("Scroll {delta} {orientation}"));
    }
    #[zbus(property)]
    fn id(&self) -> String {
        "fake-app".into()
    }
    #[zbus(property)]
    fn title(&self) -> String {
        "Fake".into()
    }
    #[zbus(property)]
    fn status(&self) -> String {
        self.status.clone()
    }
    #[zbus(property)]
    fn icon_name(&self) -> String {
        "fake-icon".into()
    }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        // 1x1 ARGB: alpha 0x80, red 0x10, green 0x20, blue 0x30.
        vec![(1, 1, vec![0x80, 0x10, 0x20, 0x30])]
    }
    #[zbus(property)]
    fn tool_tip(&self) -> ToolTip {
        (String::new(), vec![], "Tip".into(), "More".into())
    }
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/MenuBar").unwrap()
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

/// An item of an app that answers nothing before `busy` is over.
async fn slow_item(bus: &testing::Bus, busy: Duration) -> zbus::Connection {
    let app = testing::client(bus).await;
    let (conn, mut asked) = (app.clone(), zbus::MessageStream::from(&app));
    let free = tokio::time::Instant::now() + busy;
    tokio::spawn(async move {
        while let Some(Ok(m)) = asked.next().await {
            if m.header().member().is_none_or(|m| m != "GetAll") {
                continue;
            }
            tokio::time::sleep_until(free).await;
            let props = HashMap::from([("Id", Value::from("slow-app"))]);
            let _ = conn.reply(&m.header(), &props).await;
        }
    });
    app
}

struct FakeMenu {
    log: Arc<Log>,
    revision: u32,
}

/// A layout node as an app sends it.
#[derive(serde::Serialize, zbus::zvariant::Type)]
struct Node(i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

fn node(id: i32, props: &[(&str, Value<'static>)], children: Vec<Node>) -> Node {
    let props: HashMap<String, OwnedValue> = props
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                OwnedValue::try_from(v.try_clone().unwrap()).unwrap(),
            )
        })
        .collect();
    let children = children
        .into_iter()
        .map(|c| {
            let s = Structure::from((c.0, c.1, c.2));
            OwnedValue::try_from(Value::from(s)).unwrap()
        })
        .collect();
    Node(id, props, children)
}

#[interface(name = "com.canonical.dbusmenu")]
impl FakeMenu {
    fn get_layout(&self, _parent: i32, _depth: i32, _props: Vec<String>) -> (u32, Node) {
        let label = if self.revision == 1 { "_Quit" } else { "_Quit now" };
        let sub = node(3, &[("label", Value::from("Inner"))], vec![]);
        let children = vec![
            node(1, &[("label", Value::from(label))], vec![]),
            node(2, &[("type", Value::from("separator"))], vec![]),
            node(
                4,
                &[
                    ("label", Value::from("More")),
                    ("children-display", Value::from("submenu")),
                    ("toggle-type", Value::from("checkmark")),
                    ("toggle-state", Value::I32(1)),
                ],
                vec![sub],
            ),
        ];
        (self.revision, node(0, &[], children))
    }
    fn about_to_show(&self, id: i32) -> bool {
        self.log.0.lock().unwrap().push(format!("AboutToShow {id}"));
        false
    }
    fn event(&self, id: i32, event: &str, _data: Value<'_>, _ts: u32) {
        self.log.0.lock().unwrap().push(format!("Event {id} {event}"));
    }
    #[zbus(signal)]
    async fn layout_updated(emitter: &SignalEmitter<'_>, revision: u32, parent: i32) -> zbus::Result<()>;
}

async fn fake_item(bus: &testing::Bus, log: Arc<Log>, stuck: bool) -> zbus::Connection {
    let item = FakeItem {
        log: log.clone(),
        status: "Active".into(),
        stuck,
    };
    // Served from the start: objects added to an open connection may miss the first call.
    zbus::connection::Builder::address(bus.address.as_str())
        .and_then(|b| b.serve_at("/StatusNotifierItem", item))
        .and_then(|b| b.serve_at("/MenuBar", FakeMenu { log, revision: 1 }))
        .unwrap()
        .build()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn hosts_items_and_menus() {
    let Some(bus) = testing::bus() else { return };
    let t = Duration::from_secs(5);
    let log = Arc::new(Log::default());

    // Another shell runs the watcher, with our fake item registered: we are its host.
    let app = fake_item(bus, log.clone(), false).await;
    let app_name = app.unique_name().unwrap().to_string();
    let hosts = Arc::new(Log::default());
    let other = testing::client(bus).await;
    other
        .object_server()
        .at(
            watcher::PATH,
            OtherWatcher {
                items: vec![format!("{app_name}/StatusNotifierItem")],
                hosts: hosts.clone(),
            },
        )
        .await
        .unwrap();
    other.request_name(watcher::NAME).await.unwrap();

    let h = Handle::<Tray>::get();
    let s = h
        .wait_for(t, |s| {
            s.mode == Mode::Host && s.items.iter().any(|i| i.id == "fake-app")
        })
        .await
        .expect("hosted the other watcher's item");
    assert_eq!(hosts.take().len(), 1, "registered as a host");
    let item = &s.items[0];
    assert_eq!(item.title, "Fake");
    assert_eq!(item.tooltip_text(false), "Tip • More");
    assert_eq!(item.icon.pixmaps[0].rgba.as_slice(), &[0x10, 0x20, 0x30, 0x80]);
    assert_eq!(item.menu.as_deref(), Some("/MenuBar"));
    let key = item.key.clone();

    // The other watcher leaves: we take the name and serve the list.
    drop(other);
    assert!(
        h.wait_for(t, |s| s.mode == Mode::Watcher).await.is_some(),
        "took the watcher over"
    );
    // The app registers again with us (items do when the watcher changes hands).
    app.call_method(
        Some(watcher::NAME),
        watcher::PATH,
        Some(watcher::NAME),
        "RegisterStatusNotifierItem",
        &("/StatusNotifierItem",),
    )
    .await
    .unwrap();
    let s = h
        .wait_for(t, |s| s.items.iter().any(|i| i.key == key && i.id == "fake-app"))
        .await
        .expect("registered with our watcher");
    assert_eq!(s.items.len(), 1);

    // Clicks and scrolls go to the app.
    h.send(Command::Activate {
        key: key.clone(),
        x: 10,
        y: 20,
    });
    h.send(Command::Scroll {
        key: key.clone(),
        delta: -1,
        orientation: Orientation::Vertical,
    });

    // Its menu.
    h.send(Command::OpenMenu(key.clone()));
    let s = h
        .wait_for(t, |s| s.menus.get(&key).is_some_and(|m| m.revision == 1))
        .await
        .expect("menu fetched");
    let m = &s.menus[&key];
    assert_eq!(m.entries.len(), 3);
    assert_eq!(
        (m.entries[0].label.as_str(), m.entries[0].mnemonic),
        ("Quit", Some('Q'))
    );
    assert!(m.entries[1].separator);
    let more = m.find(4).unwrap();
    assert!(more.submenu && more.toggle == Toggle::Checkmark && more.toggled == Some(true));
    assert_eq!(more.children[0].label, "Inner");

    // The app changes its menu while it's open.
    let iface = app
        .object_server()
        .interface::<_, FakeMenu>("/MenuBar")
        .await
        .unwrap();
    iface.get_mut().await.revision = 2;
    FakeMenu::layout_updated(iface.signal_emitter(), 2, 0)
        .await
        .unwrap();
    let s = h
        .wait_for(t, |s| s.menus.get(&key).is_some_and(|m| m.revision == 2))
        .await
        .expect("menu followed");
    assert_eq!(s.menus[&key].entries[0].label, "Quit now");
    h.send(Command::MenuClick {
        key: key.clone(),
        id: 1,
    });

    // A status change is picked up from the item's signal.
    let item_iface = app
        .object_server()
        .interface::<_, FakeItem>("/StatusNotifierItem")
        .await
        .unwrap();
    item_iface.get_mut().await.status = "Passive".into();
    FakeItem::new_status(item_iface.signal_emitter(), "Passive")
        .await
        .unwrap();
    let s = h
        .wait_for(t, |s| {
            s.item(&key).is_some_and(|i| i.status == ItemStatus::Passive)
        })
        .await
        .expect("status followed");
    // Passive items are hidden by default; pins put it in the pinned area or the tray.
    let c = TrayConfig::default();
    assert!(s.pinned(&c).is_empty() && s.unpinned(&c).is_empty());
    let c = TrayConfig {
        filter_passive: false,
        ..TrayConfig::default()
    };
    assert_eq!(s.pinned(&c).len(), 1, "invertPinnedItems: unlisted is pinned");
    let c = TrayConfig {
        filter_passive: false,
        pinned_items: vec![serde_json::Value::String("fake-app".into())],
        ..TrayConfig::default()
    };
    assert_eq!(s.unpinned(&c).len(), 1);

    let ok = async {
        loop {
            let calls = log.0.lock().unwrap().clone();
            if calls.contains(&"Activate 10 20".to_string())
                && calls.contains(&"Scroll -1 vertical".to_string())
                && calls.contains(&"AboutToShow 0".to_string())
                && calls.contains(&"Event 1 clicked".to_string())
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    assert!(
        tokio::time::timeout(t, ok).await.is_ok(),
        "calls: {:?}",
        log.0.lock().unwrap()
    );

    // An app that hangs on a click holds up nobody else's item.
    let register = |conn: zbus::Connection, service: String| async move {
        conn.call_method(
            Some(watcher::NAME),
            watcher::PATH,
            Some(watcher::NAME),
            "RegisterStatusNotifierItem",
            &(service,),
        )
        .await
        .unwrap();
    };
    let hung = fake_item(bus, Arc::new(Log::default()), true).await;
    register(hung.clone(), "/StatusNotifierItem".into()).await;
    let hung_key = format!("{}/StatusNotifierItem", hung.unique_name().unwrap());
    assert!(
        h.wait_for(t, |s| s.item(&hung_key).is_some_and(|i| i.id == "fake-app"))
            .await
            .is_some()
    );
    // one that is busy at first and answers after the shell stopped waiting
    let slow = slow_item(bus, Duration::from_millis(5500)).await;
    register(slow.clone(), "/StatusNotifierItem".into()).await;
    log.take();
    h.send(Command::Activate {
        key: hung_key.clone(),
        x: 0,
        y: 0,
    });
    h.send(Command::Activate {
        key: key.clone(),
        x: 1,
        y: 2,
    });
    // nor does one that takes the call for its properties and never answers that
    let mute = testing::client(bus).await;
    let _unanswered = zbus::MessageStream::from(&mute);
    register(mute.clone(), "/StatusNotifierItem".into()).await;
    let late = fake_item(bus, Arc::new(Log::default()), false).await;
    register(late.clone(), "/StatusNotifierItem".into()).await;
    let late_key = format!("{}/StatusNotifierItem", late.unique_name().unwrap());
    assert!(
        h.wait_for(Duration::from_secs(3), |s| {
            s.item(&late_key).is_some_and(|i| i.id == "fake-app")
        })
        .await
        .is_some(),
        "the next app's item is read"
    );
    assert!(log.take().contains(&"Activate 1 2".to_string()));

    // the slow one is asked again
    let slow_key = format!("{}/StatusNotifierItem", slow.unique_name().unwrap());
    assert!(
        h.wait_for(Duration::from_secs(15), |s| {
            s.item(&slow_key).is_some_and(|i| i.id == "slow-app")
        })
        .await
        .is_some(),
        "read once it answers"
    );

    // Names nobody has are not kept.
    for i in 0..5 {
        register(late.clone(), format!("test.Nobody{i}")).await;
    }
    let listed = super::super::dbus::get(
        &late,
        watcher::NAME,
        watcher::PATH,
        watcher::NAME,
        "RegisteredStatusNotifierItems",
    )
    .await
    .unwrap();
    let listed = super::super::value::strs(&listed);
    assert!(listed.iter().all(|i| !i.contains("Nobody")), "{listed:?}");
    // its hanging call would keep a dropped one open
    hung.close().await.unwrap();
    drop((mute, _unanswered, late));
    slow.close().await.unwrap();

    // The app quits: its item goes.
    drop(item_iface);
    drop(iface);
    drop(app);
    assert!(
        h.wait_for(t, |s| s.items.is_empty() && s.menus.is_empty())
            .await
            .is_some()
    );
}

/// Nobody asks an item that left.
#[tokio::test(flavor = "multi_thread")]
async fn an_item_that_left_is_not_asked_again() {
    let Some(bus) = testing::bus() else { return };
    let conn = testing::client(bus).await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let known = Known::new(&conn, "test.Gone/Item", "test.Gone", "/Item", ":9.9".into(), &tx);
    drop(tx);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!known.reader.is_finished(), "it waits to ask again");
    drop(known);
    let ended = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
    assert!(matches!(ended, Ok(None)), "the reader is gone");
}

/// The product was taken in 32 bits: 65536 x 65536 came out as nothing, and drawing it read past
/// the end.
#[test]
fn a_pixmap_without_its_pixels_is_refused() {
    use super::item::argb_to_rgba;
    for (w, h) in [
        (65536, 65536),
        (i32::MAX, i32::MAX),
        (32768, 32768),
        (1, 1),
        (0, 1),
        (-1, -1),
    ] {
        assert!(argb_to_rgba(w, h, &[]).is_none(), "{w}x{h}");
    }
    assert_eq!(*argb_to_rgba(1, 1, &[4, 1, 2, 3]).unwrap().rgba, [1, 2, 3, 4]);
}
