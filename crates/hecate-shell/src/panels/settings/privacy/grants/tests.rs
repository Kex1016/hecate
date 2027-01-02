//! The store and Crossroads stood in for on the test bus, each under its connection's own name so
//! tests run side by side.

use std::sync::{Arc, Mutex};

use super::*;
use crate::services::testing;

type Perms = HashMap<String, Vec<String>>;

#[derive(Default)]
pub struct Data {
    pub entries: BTreeMap<(String, String), (Perms, OwnedValue)>,
    /// Answer every call with an error.
    pub broken: bool,
    /// Say yes to a delete and keep the entry.
    pub sticky: bool,
}

#[derive(Clone, Default)]
pub struct Store(pub Arc<Mutex<Data>>);

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.portal.Error")]
pub enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotFound(String),
    Failed(String),
}

impl Store {
    fn data(&self) -> Result<std::sync::MutexGuard<'_, Data>, Error> {
        let d = self.0.lock().unwrap();
        if d.broken {
            return Err(Error::Failed("the database is broken".into()));
        }
        Ok(d)
    }

    pub fn put(&self, table: &str, id: &str, apps: &[(&str, &[&str])], data: OwnedValue) {
        let apps = apps
            .iter()
            .map(|(a, p)| (a.to_string(), p.iter().map(|s| s.to_string()).collect()))
            .collect();
        self.0
            .lock()
            .unwrap()
            .entries
            .insert((table.into(), id.into()), (apps, data));
    }

    pub fn has(&self, table: &str, id: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .entries
            .contains_key(&(table.into(), id.into()))
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.PermissionStore")]
impl Store {
    fn list(&self, table: &str) -> Result<Vec<String>, Error> {
        Ok(self
            .data()?
            .entries
            .keys()
            .filter(|(t, _)| t == table)
            .map(|(_, id)| id.clone())
            .collect())
    }

    fn lookup(&self, table: &str, id: &str) -> Result<(Perms, OwnedValue), Error> {
        self.data()?
            .entries
            .get(&(table.into(), id.into()))
            .map(|(p, d)| (p.clone(), d.try_clone().unwrap()))
            .ok_or_else(|| Error::NotFound(format!("No entry for {id}")))
    }

    fn delete(&self, table: &str, id: &str) -> Result<(), Error> {
        let mut d = self.data()?;
        let key = (table.to_owned(), id.to_owned());
        if !d.entries.contains_key(&key) {
            return Err(Error::NotFound(format!("No entry for {id}")));
        }
        if !d.sticky {
            d.entries.remove(&key);
        }
        Ok(())
    }

    fn delete_permission(&self, table: &str, id: &str, app: &str) -> Result<(), Error> {
        let mut d = self.data()?;
        let sticky = d.sticky;
        let entry = d
            .entries
            .get_mut(&(table.into(), id.into()))
            .ok_or_else(|| Error::NotFound(format!("No entry for {id}")))?;
        if !sticky {
            entry.0.remove(app);
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct Casts(pub Arc<Mutex<Vec<serde_json::Value>>>);

#[zbus::interface(name = "moe.haiiro.hecate.ScreenCasts1")]
impl Casts {
    fn remembered(&self) -> String {
        serde_json::Value::Array(self.0.lock().unwrap().clone()).to_string()
    }

    fn forget(&self, token: &str) -> bool {
        let mut all = self.0.lock().unwrap();
        let before = all.len();
        all.retain(|e| e["token"] != token);
        all.len() != before
    }
}

#[derive(Clone, Default)]
pub struct Keys(pub Arc<Mutex<Vec<serde_json::Value>>>);

#[zbus::interface(name = "moe.haiiro.hecate.Shortcuts1")]
impl Keys {
    fn list(&self) -> String {
        serde_json::Value::Array(self.0.lock().unwrap().clone()).to_string()
    }

    fn forget(&self, app_id: &str) {
        self.0.lock().unwrap().retain(|e| e["app_id"] != app_id);
    }
}

pub struct Fakes {
    pub at: At,
    pub store: Store,
    pub casts: Casts,
    pub keys: Keys,
    _peers: (zbus::Connection, zbus::Connection),
}

/// The three stand-ins and a client, or `None` without a `dbus-daemon`.
pub async fn fakes() -> Option<Fakes> {
    let bus = testing::bus()?;
    let (store, casts, keys) = (Store::default(), Casts::default(), Keys::default());
    // Served from the start: objects added to an open connection may miss the first call.
    let peer = || zbus::connection::Builder::address(bus.address.as_str()).unwrap();
    let a = peer().serve_at(STORE_PATH, store.clone()).unwrap();
    let a = a.build().await.unwrap();
    let b = peer()
        .serve_at(CROSSROADS_PATH, casts.clone())
        .and_then(|b| b.serve_at(CROSSROADS_PATH, keys.clone()))
        .unwrap();
    let b = b.build().await.unwrap();
    let at = At {
        conn: testing::client(bus).await,
        store: a.unique_name().unwrap().to_string(),
        crossroads: b.unique_name().unwrap().to_string(),
    };
    Some(Fakes {
        at,
        store,
        casts,
        keys,
        _peers: (a, b),
    })
}

/// `data` as the portal frontend writes a remembered choice: `restore_data` `(suv)`.
pub fn restore(vendor: &str, token: &str) -> OwnedValue {
    let data = Value::from((vendor, 1u32, Value::from(token)));
    OwnedValue::try_from(Value::Value(Box::new(data))).unwrap()
}

pub fn none() -> OwnedValue {
    OwnedValue::try_from(Value::from(0u8)).unwrap()
}

pub fn share(token: &str, app: &str) -> serde_json::Value {
    serde_json::json!({
        "token": token, "app_id": app, "app_name": app, "sources": ["DP-1"],
        "persist_mode": 2, "created": 1_764_700_000u64, "last_used": 1_764_700_000u64,
        "grant": null,
    })
}

fn filled(f: &Fakes) {
    f.store.put(
        "screencast",
        "f-1",
        &[("discord", &["yes"])],
        restore("hecate", "tok-1"),
    );
    f.store.put(
        "screencast",
        "f-2",
        &[("obs", &["yes"])],
        restore("GNOME", "tok-x"),
    );
    f.store.put(
        "devices",
        "camera",
        &[("zen", &["yes"]), ("obs", &["no"])],
        none(),
    );
    f.store
        .put("background", "background", &[("discord", &["yes"])], none());
    f.casts.0.lock().unwrap().push(share("tok-1", "discord"));
    f.keys.0.lock().unwrap().push(serde_json::json!({
        "app_id": "discord", "app_name": "Discord", "shortcuts": [{"id": "ptt"}],
    }));
}

#[tokio::test]
async fn reads_what_the_store_and_crossroads_hold() {
    let Some(f) = fakes().await else { return };
    filled(&f);
    let known = read(&f.at).await.unwrap();
    assert_eq!(known.partial, None);
    let entry = |id: &str| known.entries.iter().find(|e| e.id == id).unwrap().clone();
    assert_eq!(entry("f-1").token.as_deref(), Some("tok-1"));
    assert_eq!(entry("f-1").table, "screencast");
    // another desktop's restore data is not one of ours
    assert_eq!(entry("f-2").token, None);
    assert_eq!(entry("camera").apps["obs"], ["no"]);
    assert_eq!(known.remembered[0].sources, ["DP-1"]);
    assert_eq!(known.remembered[0].created, Some(1_764_700_000));
    assert_eq!(known.shortcuts[0].shortcuts.len(), 1);
}

#[tokio::test]
async fn an_older_crossroads_says_no_date() {
    let Some(f) = fakes().await else { return };
    let mut old = share("tok-1", "discord");
    old.as_object_mut().unwrap().remove("created");
    f.casts.0.lock().unwrap().push(old);
    let known = read(&f.at).await.unwrap();
    assert_eq!(known.remembered[0].created, None);
}

#[tokio::test]
async fn a_forgotten_share_is_gone_from_the_store_and_from_crossroads() {
    let Some(f) = fakes().await else { return };
    filled(&f);
    let target = Target::Token("tok-1".into());
    assert!(read(&f.at).await.unwrap().holds(&target));
    forget(&f.at, std::slice::from_ref(&target)).await.unwrap();
    assert!(!f.store.has("screencast", "f-1"));
    assert!(f.casts.0.lock().unwrap().is_empty());
    assert!(f.store.has("screencast", "f-2"), "another app's stays");
    assert!(!read(&f.at).await.unwrap().holds(&target));
}

#[tokio::test]
async fn forgetting_one_app_keeps_the_others_in_the_entry() {
    let Some(f) = fakes().await else { return };
    filled(&f);
    let zen = Target::Perm {
        table: "devices",
        id: "camera".into(),
        app: "zen".into(),
    };
    forget(&f.at, std::slice::from_ref(&zen)).await.unwrap();
    let known = read(&f.at).await.unwrap();
    assert!(!known.holds(&zen));
    let camera = known.entries.iter().find(|e| e.id == "camera").unwrap();
    assert_eq!(camera.apps.keys().collect::<Vec<_>>(), ["obs"]);
    // the last app takes the entry with it
    let obs = Target::Perm {
        table: "devices",
        id: "camera".into(),
        app: "obs".into(),
    };
    forget(&f.at, &[obs]).await.unwrap();
    assert!(!f.store.has("devices", "camera"));
}

#[tokio::test]
async fn forgetting_shortcuts_asks_crossroads() {
    let Some(f) = fakes().await else { return };
    filled(&f);
    let keys = Target::Shortcuts("discord".into());
    assert!(read(&f.at).await.unwrap().holds(&keys));
    forget(&f.at, std::slice::from_ref(&keys)).await.unwrap();
    assert!(!read(&f.at).await.unwrap().holds(&keys));
}

#[tokio::test]
async fn what_is_already_gone_counts_as_forgotten() {
    let Some(f) = fakes().await else { return };
    let gone = [
        Target::Token("nothing".into()),
        Target::Perm {
            table: "background",
            id: "background".into(),
            app: "discord".into(),
        },
    ];
    forget(&f.at, &gone).await.unwrap();
}

#[tokio::test]
async fn a_store_that_fails_is_an_error_and_not_an_empty_list() {
    let Some(f) = fakes().await else { return };
    filled(&f);
    f.store.0.lock().unwrap().broken = true;
    let e = read(&f.at).await.unwrap_err();
    assert!(e.contains("broken"), "{e}");
    let target = Target::Token("tok-1".into());
    let e = forget(&f.at, &[target]).await.unwrap_err();
    assert!(e.contains("broken"), "{e}");
    // Crossroads keeps the token: the share is not half forgotten and shown as gone
    assert_eq!(f.casts.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_store_that_keeps_the_entry_still_holds_it() {
    let Some(f) = fakes().await else { return };
    filled(&f);
    f.store.0.lock().unwrap().sticky = true;
    let target = Target::Token("tok-1".into());
    forget(&f.at, std::slice::from_ref(&target)).await.unwrap();
    assert!(read(&f.at).await.unwrap().holds(&target));
}

#[tokio::test]
async fn without_crossroads_the_store_is_still_read() {
    let Some(mut f) = fakes().await else { return };
    filled(&f);
    f.at.crossroads = "moe.haiiro.hecate.NotThere".into();
    let known = read(&f.at).await.unwrap();
    assert!(known.partial.is_some());
    assert_eq!(known.entries.len(), 4);
    assert!(known.remembered.is_empty());
}

/// Against the real `xdg-permission-store`, when `HECATE_TEST_PERMISSION_STORE` names its file.
#[tokio::test]
async fn the_real_store_forgets() {
    let (Some(bus), Ok(program)) = (testing::bus(), std::env::var("HECATE_TEST_PERMISSION_STORE")) else {
        eprintln!("no HECATE_TEST_PERMISSION_STORE: skipping the real store");
        return;
    };
    let data = tempfile::tempdir().unwrap();
    let mut child = tokio::process::Command::new(program)
        .env("XDG_DATA_HOME", data.path())
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let conn = testing::client(bus).await;
    let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
    for _ in 0..100 {
        if dbus.name_has_owner(STORE.try_into().unwrap()).await.unwrap() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let at = At {
        conn: conn.clone(),
        store: STORE.into(),
        crossroads: "moe.haiiro.hecate.NotThere".into(),
    };
    let set = async |table: &str, id: &str, app: &str, data: &OwnedValue| {
        let perms = HashMap::from([(app, vec!["yes"])]);
        conn.call_method(
            Some(STORE),
            STORE_PATH,
            Some(STORE),
            "Set",
            &(table, true, id, perms, &**data),
        )
        .await
        .unwrap();
    };
    set("screencast", "f-1", "discord", &restore("hecate", "tok-1")).await;
    set("devices", "camera", "zen", &none()).await;
    let known = read(&at).await.unwrap();
    assert_eq!(
        known
            .entries
            .iter()
            .find(|e| e.id == "f-1")
            .unwrap()
            .token
            .as_deref(),
        Some("tok-1")
    );
    let targets = [
        Target::Token("tok-1".into()),
        Target::Perm {
            table: "devices",
            id: "camera".into(),
            app: "zen".into(),
        },
    ];
    // Crossroads isn't there: that is said, and the store's part is done all the same
    assert!(forget(&at, &targets).await.is_err());
    let known = read(&at).await.unwrap();
    assert!(targets.iter().all(|t| !known.holds(t)), "{:?}", known.entries);
    child.kill().await.unwrap();
}
