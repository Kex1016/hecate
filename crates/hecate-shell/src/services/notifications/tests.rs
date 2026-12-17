use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt;
use zbus::zvariant::{OwnedValue, Value};

use super::store::{CloseReason, Incoming, Outgoing, Store, Urgency, parse};
use super::*;
use crate::services::hub::Handle;
use crate::services::testing;

fn incoming(summary: &str) -> Incoming {
    Incoming {
        app_name: "app".into(),
        summary: summary.into(),
        expire_timeout: -1,
        ..Default::default()
    }
}

#[test]
fn popups_time_out_but_stay_in_the_history() {
    let mut s = Store::new(vec![]);
    let id = s.notify(incoming("hi"), 1000, 5000);
    assert_eq!(id, 1);
    assert!(s.get(id).unwrap().popup);
    assert_eq!(s.unread, 1);
    assert_eq!(s.next_expiry(), Some(6000));
    assert!(s.tick(5999).is_empty());
    assert!(s.get(id).unwrap().popup);
    assert!(s.tick(6000).is_empty());
    let n = s.get(id).unwrap();
    assert!(!n.popup && n.expires.is_none());
    assert_eq!(s.next_expiry(), None);
}

#[test]
fn the_apps_own_timeout_wins_and_zero_never_expires() {
    let mut s = Store::new(vec![]);
    let a = s.notify(
        Incoming {
            expire_timeout: 100,
            ..incoming("a")
        },
        0,
        5000,
    );
    let b = s.notify(
        Incoming {
            expire_timeout: 0,
            ..incoming("b")
        },
        0,
        5000,
    );
    assert_eq!(s.get(a).unwrap().expires, Some(100));
    assert_eq!(s.get(b).unwrap().expires, None);
    assert!(s.get(b).unwrap().popup);
}

#[test]
fn transient_ones_leave_when_they_time_out() {
    let mut s = Store::new(vec![]);
    let id = s.notify(
        Incoming {
            transient: true,
            ..incoming("t")
        },
        0,
        10,
    );
    assert_eq!(s.tick(10), vec![Outgoing::Closed(id, CloseReason::Expired)]);
    assert!(s.list.is_empty());
}

#[test]
fn urgent_ones_never_time_out() {
    let cases = [
        Incoming {
            urgency: Urgency::Critical,
            ..incoming("x")
        },
        Incoming {
            category: "permission".into(),
            ..incoming("x")
        },
        Incoming {
            app_name: "Claude Code".into(),
            ..incoming("Allow Bash?")
        },
    ];
    for c in cases {
        assert!(store::is_urgent(&c), "{c:?}");
        let mut s = Store::new(vec![]);
        let id = s.notify(c, 0, 10);
        assert_eq!(s.get(id).unwrap().expires, None);
        assert!(s.get(id).unwrap().popup);
    }
    assert!(!store::is_urgent(&Incoming {
        app_name: "Claude".into(),
        ..incoming("done")
    }));
}

#[test]
fn do_not_disturb_and_claude_requests_skip_the_popup() {
    let mut s = Store::new(vec![]);
    s.silent = true;
    let a = s.notify(
        Incoming {
            urgency: Urgency::Critical,
            ..incoming("a")
        },
        0,
        10,
    );
    assert!(!s.get(a).unwrap().popup, "nothing gets through do-not-disturb");
    s.silent = false;
    s.popups_inhibited = true;
    let b = s.notify(incoming("b"), 0, 10);
    assert!(!s.get(b).unwrap().popup);
    s.popups_inhibited = false;
    let c = s.notify(
        Incoming {
            claude_request: true,
            ..incoming("c")
        },
        0,
        10,
    );
    assert!(!s.get(c).unwrap().popup);
    assert_eq!(s.unread, 0);
    assert_eq!(s.list.len(), 3);
}

#[test]
fn replacing_keeps_the_id_and_moves_it_last() {
    let mut s = Store::new(vec![]);
    let a = s.notify(incoming("one"), 0, 10);
    let _b = s.notify(incoming("two"), 0, 10);
    let again = s.notify(
        Incoming {
            replaces_id: a,
            ..incoming("one again")
        },
        5,
        10,
    );
    assert_eq!(again, a);
    assert_eq!(s.list.len(), 2);
    assert_eq!(s.list.last().unwrap().summary, "one again");
    // An unknown id gets a new one.
    let c = s.notify(
        Incoming {
            replaces_id: 999,
            ..incoming("c")
        },
        0,
        10,
    );
    assert_eq!(c, 3);
}

#[test]
fn actions_signal_then_discard_unless_resident() {
    let mut s = Store::new(vec![]);
    let acts = vec![
        Action {
            identifier: "default".into(),
            text: "Open".into(),
        },
        Action {
            identifier: "reply".into(),
            text: "Reply".into(),
        },
    ];
    let id = s.notify(
        Incoming {
            actions: acts.clone(),
            ..incoming("a")
        },
        0,
        10,
    );
    let n = s.get(id).unwrap();
    assert!(n.has_default_action);
    assert_eq!(n.actions.len(), 1, "default is not a button");
    assert_eq!(
        s.invoke(id, "reply"),
        vec![
            Outgoing::Action(id, "reply".into()),
            Outgoing::Closed(id, CloseReason::Dismissed)
        ]
    );
    let r = s.notify(
        Incoming {
            actions: acts,
            resident: true,
            ..incoming("r")
        },
        0,
        10,
    );
    assert_eq!(
        s.invoke(r, "default"),
        vec![Outgoing::Action(r, "default".into())]
    );
    assert!(s.get(r).is_some());
    // An unknown action still dismisses.
    assert_eq!(s.invoke(r, "nope"), vec![]);
}

#[test]
fn the_file_round_trips_and_ids_start_above_it() {
    let mut s = Store::new(vec![]);
    s.notify(
        Incoming {
            urgency: Urgency::Critical,
            ..incoming("a")
        },
        1234,
        10,
    );
    let text = s.to_json();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let e = &v[0];
    for k in [
        "notificationId",
        "actions",
        "appIcon",
        "appName",
        "body",
        "image",
        "summary",
        "time",
        "urgency",
    ] {
        assert!(e.get(k).is_some(), "{k} missing in {e}");
    }
    let list = parse(&text);
    assert_eq!(list[0].urgency, Urgency::Critical);
    assert!(!list[0].live && !list[0].popup);
    let mut s = Store::new(list);
    assert_eq!(s.notify(incoming("b"), 0, 10), 2);
    // The QML shell's own files: numbers for urgency, ids with an offset.
    let qml = r#"[{"notificationId":41,"actions":[],"appIcon":"","appName":"x","body":"",
        "image":"","summary":"s","time":1700000000000,"urgency":"2"}]"#;
    let list = parse(qml);
    assert_eq!(list[0].urgency, Urgency::Critical);
    assert_eq!(Store::new(list).notify(incoming("c"), 0, 10), 42);
    assert!(parse("not json").is_empty());
}

#[test]
fn pixels_become_rgba() {
    // 2x1 RGB with a padded stride.
    let data = [1, 2, 3, 4, 5, 6, 0, 0];
    let (w, h, rgba) = store::to_rgba(2, 1, 8, false, 8, 3, &data).unwrap();
    assert_eq!((w, h), (2, 1));
    assert_eq!(rgba, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    assert!(
        store::to_rgba(2, 2, 8, false, 8, 3, &data).is_none(),
        "short data"
    );
    assert!(
        store::to_rgba(1, 1, 4, true, 8, 3, &data).is_none(),
        "alpha/channels mismatch"
    );
}

#[test]
fn groups_put_the_latest_app_first() {
    let mut s = Store::new(vec![]);
    s.notify(
        Incoming {
            app_name: "a".into(),
            ..incoming("1")
        },
        1,
        10,
    );
    s.notify(
        Incoming {
            app_name: "b".into(),
            ..incoming("2")
        },
        2,
        10,
    );
    s.notify(
        Incoming {
            app_name: "a".into(),
            ..incoming("3")
        },
        3,
        10,
    );
    let state = State {
        list: s.list.clone(),
        ..Default::default()
    };
    let g = state.groups();
    assert_eq!(
        g.iter().map(|(a, l)| (*a, l.len())).collect::<Vec<_>>(),
        vec![("a", 2), ("b", 1)]
    );
}

#[test]
fn the_value_hint_is_progress() {
    let mut hints: HashMap<String, OwnedValue> = HashMap::new();
    hints.insert("value".into(), OwnedValue::from(42i32));
    let n = incoming_from_hints(&hints);
    assert_eq!(n.progress, Some(42));
    hints.insert("value".into(), OwnedValue::from(250u32));
    assert_eq!(incoming_from_hints(&hints).progress, Some(100));
    hints.insert("value".into(), OwnedValue::from(-3i32));
    assert_eq!(incoming_from_hints(&hints).progress, Some(0));
    hints.insert("value".into(), Value::from("half").try_into().unwrap());
    assert_eq!(incoming_from_hints(&hints).progress, None);
    assert_eq!(incoming_from_hints(&HashMap::new()).progress, None);
}

fn incoming_from_hints(hints: &HashMap<String, OwnedValue>) -> Incoming {
    super::incoming(
        "app".into(),
        0,
        String::new(),
        "copying".into(),
        String::new(),
        vec![],
        hints,
    )
}

#[test]
fn moving_a_progress_bar_is_not_a_new_unread_one() {
    let mut s = Store::new(vec![]);
    let id = s.notify(
        Incoming {
            progress: Some(10),
            ..incoming("copying")
        },
        0,
        5000,
    );
    assert_eq!(s.unread, 1);
    let again = s.notify(
        Incoming {
            replaces_id: id,
            progress: Some(60),
            ..incoming("copying")
        },
        100,
        5000,
    );
    assert_eq!(again, id);
    assert_eq!(s.unread, 1);
    assert_eq!(s.get(id).unwrap().progress, Some(60));
    // a plain replacement still counts, as before
    s.notify(
        Incoming {
            replaces_id: id,
            ..incoming("copied")
        },
        200,
        5000,
    );
    assert_eq!(s.unread, 2);
}

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Client {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
    fn close_notification(&self, id: u32) -> zbus::Result<()>;
    fn get_capabilities(&self) -> zbus::Result<Vec<String>>;
    fn get_server_information(&self) -> zbus::Result<(String, String, String, String)>;
    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_the_bus() {
    let Some(bus) = testing::bus() else { return };
    let t = Duration::from_secs(5);

    // Someone else has the name first: the server waits in the queue.
    let other = testing::peer(bus, &[BUS_NAME]).await;
    let h = Handle::<Notifications>::get();
    let s = h.wait_for(t, |s| s.ownership == Ownership::Waiting).await;
    assert!(s.is_some(), "queued behind the other owner");
    other.release_name(BUS_NAME).await.unwrap();
    assert!(
        h.wait_for(t, |s| s.ownership == Ownership::Owned).await.is_some(),
        "took over"
    );

    let conn = testing::client(bus).await;
    let c = ClientProxy::new(&conn).await.unwrap();
    assert!(
        c.get_capabilities()
            .await
            .unwrap()
            .contains(&"actions".to_string())
    );
    assert_eq!(c.get_server_information().await.unwrap().3, "1.2");
    let mut closed = c.receive_notification_closed().await.unwrap();
    let mut invoked = c.receive_action_invoked().await.unwrap();

    // A plain one with pixel data and an action.
    let pixels = Value::from(zbus::zvariant::Structure::from((
        1i32,
        1i32,
        4i32,
        true,
        8i32,
        4i32,
        vec![10u8, 20, 30, 40],
    )));
    let mut hints = HashMap::new();
    hints.insert("image-data", pixels);
    hints.insert("urgency", Value::U8(1));
    let id = c
        .notify(
            "app",
            0,
            "icon",
            "Hello",
            "<b>body</b>",
            &["open", "Open"],
            hints,
            60_000,
        )
        .await
        .unwrap();
    let s = h
        .wait_for(t, |s| {
            s.list.iter().any(|n| n.id == id && n.image.ends_with(".png"))
        })
        .await
        .expect("listed with its image");
    let n = s.list.iter().find(|n| n.id == id).unwrap();
    assert!(n.popup && n.live);
    assert_eq!(n.actions[0].identifier, "open");
    assert!(std::path::Path::new(&n.image).exists());
    assert!(testing::wait_file(&store::path()).await, "history written");

    // Invoking the action signals the app and dismisses it.
    h.send(Command::Invoke {
        id,
        action: "open".into(),
        activation_token: None,
    });
    let a = tokio::time::timeout(t, invoked.next()).await.unwrap().unwrap();
    assert_eq!(a.args().unwrap().action_key, "open");
    let cl = tokio::time::timeout(t, closed.next()).await.unwrap().unwrap();
    assert_eq!(*cl.args().unwrap().reason(), CloseReason::Dismissed as u32);
    assert!(
        h.wait_for(t, |s| s.list.iter().all(|n| n.id != id))
            .await
            .is_some()
    );

    // A transient one with a short timeout closes as expired.
    let mut hints = HashMap::new();
    hints.insert("transient", Value::Bool(true));
    let id = c
        .notify("app", 0, "", "Brief", "", &[], hints, 150)
        .await
        .unwrap();
    let cl = tokio::time::timeout(t, closed.next()).await.unwrap().unwrap();
    assert_eq!(
        (cl.args().unwrap().id, cl.args().unwrap().reason),
        (id, CloseReason::Expired as u32)
    );

    // The app closes one itself.
    let id = c
        .notify("app", 0, "", "Gone", "", &[], HashMap::new(), 0)
        .await
        .unwrap();
    assert!(
        h.wait_for(t, |s| s.list.iter().any(|n| n.id == id))
            .await
            .is_some()
    );
    c.close_notification(id).await.unwrap();
    let cl = tokio::time::timeout(t, closed.next()).await.unwrap().unwrap();
    assert_eq!(*cl.args().unwrap().reason(), CloseReason::Closed as u32);

    // Do-not-disturb holds popups off.
    h.send(Command::SetSilent(true));
    assert!(h.wait_for(t, |s| s.silent).await.is_some());
    let id = c
        .notify("app", 0, "", "Quiet", "", &[], HashMap::new(), -1)
        .await
        .unwrap();
    let s = h
        .wait_for(t, |s| s.list.iter().any(|n| n.id == id))
        .await
        .unwrap();
    assert!(!s.list.iter().find(|n| n.id == id).unwrap().popup);

    // Stopping the service gives the name back.
    drop(h);
    let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
    let mut gone = false;
    for _ in 0..50 {
        if !dbus.name_has_owner(BUS_NAME.try_into().unwrap()).await.unwrap() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "name released when the last handle dropped");
    let _ = OwnedValue::from(0u32);
}
