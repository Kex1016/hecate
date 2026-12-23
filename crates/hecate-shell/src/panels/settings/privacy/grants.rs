//! What apps were allowed, as the portal's permission store and Crossroads keep it, and how it is
//! taken back. The store is the truth: a permission is forgotten only once it is gone from there.
//!
//! A remembered screen share or remote control is two records: the store entry the portal
//! frontend keeps (its data holds Crossroads' restore token) and what Crossroads remembers under
//! that token. Forgetting drops both. A "remember while it runs" choice has no store entry, only
//! the token.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;
use zbus::zvariant::{OwnedValue, Value};

use crate::panels::settings::shortcuts;

/// The tables the portals write an app's permissions to. `desktop-used-apps` (the app chooser's
/// history) and `documents` are not permissions.
pub const TABLES: &[&str] = &[
    "background",
    "devices",
    "location",
    "notifications",
    "screenshot",
    "wallpaper",
    "screencast",
    "remote-desktop",
    "input-capture",
    "inhibit",
    "gamemode",
    "usb",
];

pub const STORE: &str = "org.freedesktop.impl.portal.PermissionStore";
const STORE_PATH: &str = "/org/freedesktop/impl/portal/PermissionStore";
pub const CROSSROADS: &str = "org.freedesktop.impl.portal.desktop.hecate";
const CROSSROADS_PATH: &str = "/moe/haiiro/hecate/Crossroads";
const CASTS: &str = "moe.haiiro.hecate.ScreenCasts1";
const SHORTCUTS: &str = "moe.haiiro.hecate.Shortcuts1";
/// The vendor of Crossroads' `restore_data`.
const VENDOR: &str = "hecate";

/// One entry of the store.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub table: &'static str,
    pub id: String,
    /// Each app in it, with what it was answered.
    pub apps: BTreeMap<String, Vec<String>>,
    /// Crossroads' restore token, when the entry is one of its remembered choices.
    pub token: Option<String>,
}

/// What Crossroads remembers under a restore token.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Remembered {
    pub token: String,
    pub app_id: String,
    #[serde(default)]
    pub app_name: String,
    /// The names of what was shared.
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub persist_mode: u32,
    /// When it was given, in seconds since the epoch. An older Crossroads doesn't say.
    #[serde(default)]
    pub created: Option<u64>,
    #[serde(default)]
    pub grant: Option<Grant>,
}

/// What more than looking a token allows.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Grant {
    /// `desktop` (remote control) or `capture` (input capture).
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub keyboard: bool,
    #[serde(default)]
    pub pointer: bool,
    #[serde(default)]
    pub touch: bool,
    #[serde(default)]
    pub clipboard: bool,
}

/// Where to ask: the bus and the two names on it.
#[derive(Debug, Clone)]
pub struct At {
    pub conn: zbus::Connection,
    pub store: String,
    pub crossroads: String,
}

impl At {
    /// The session's own services.
    pub async fn session() -> Result<At, String> {
        let conn = crate::services::hub::bus::session()
            .await
            .map_err(|e| e.to_string())?;
        Ok(At {
            conn,
            store: STORE.into(),
            crossroads: CROSSROADS.into(),
        })
    }
}

/// Everything that is held.
#[derive(Debug, Clone, Default)]
pub struct Known {
    pub entries: Vec<Entry>,
    pub remembered: Vec<Remembered>,
    pub shortcuts: Vec<shortcuts::App>,
    /// Crossroads couldn't be asked, so what only it keeps is missing.
    pub partial: Option<String>,
}

/// Something that can be taken back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A remembered share or remote control, by its restore token.
    Token(String),
    /// One app's answer in a store entry.
    Perm {
        table: &'static str,
        id: String,
        app: String,
    },
    /// The global shortcuts of an app.
    Shortcuts(String),
}

impl Known {
    /// Whether what `target` names is still held.
    pub fn holds(&self, target: &Target) -> bool {
        match target {
            Target::Token(t) => {
                self.remembered.iter().any(|r| r.token == *t)
                    || self.entries.iter().any(|e| e.token.as_ref() == Some(t))
            }
            Target::Perm { table, id, app } => self
                .entries
                .iter()
                .any(|e| e.table == *table && e.id == *id && e.apps.contains_key(app)),
            Target::Shortcuts(app) => self.shortcuts.iter().any(|a| a.app_id == *app),
        }
    }
}

/// Crossroads' token in an entry's data: `("hecate", 1, <token>)`, in as many variants as the
/// way here wrapped it.
fn token(mut data: &Value<'_>) -> Option<String> {
    while let Value::Value(inner) = data {
        data = inner;
    }
    let Value::Structure(s) = data else {
        return None;
    };
    match s.fields() {
        [Value::Str(vendor), Value::U32(_), Value::Value(token)] if vendor.as_str() == VENDOR => {
            match &**token {
                Value::Str(t) => Some(t.to_string()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The store's answer for something that isn't there.
fn gone(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::MethodError(name, ..) if name.as_str().ends_with(".NotFound"))
}

async fn store<B>(at: &At, method: &str, body: &B) -> zbus::Result<zbus::Message>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    at.conn
        .call_method(Some(at.store.as_str()), STORE_PATH, Some(STORE), method, body)
        .await
}

async fn crossroads<B, R>(at: &At, iface: &str, method: &str, body: &B) -> Result<R, String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    let reply = at
        .conn
        .call_method(
            Some(at.crossroads.as_str()),
            CROSSROADS_PATH,
            Some(iface),
            method,
            body,
        )
        .await
        .map_err(|e| match e {
            zbus::Error::MethodError(name, ..) if name.as_str().ends_with("ServiceUnknown") => {
                "Crossroads isn't running".to_owned()
            }
            e => e.to_string(),
        })?;
    reply.body().deserialize::<R>().map_err(|e| e.to_string())
}

async fn entries(at: &At) -> Result<Vec<Entry>, String> {
    let mut all = Vec::new();
    for &table in TABLES {
        let ids: Vec<String> = store(at, "List", &(table,))
            .await
            .and_then(|r| r.body().deserialize())
            .map_err(|e| e.to_string())?;
        for id in ids {
            let found = store(at, "Lookup", &(table, id.as_str())).await.and_then(|r| {
                r.body()
                    .deserialize::<(HashMap<String, Vec<String>>, OwnedValue)>()
            });
            let (apps, data) = match found {
                Ok(found) => found,
                // taken back while we were reading
                Err(e) if gone(&e) => continue,
                Err(e) => return Err(e.to_string()),
            };
            all.push(Entry {
                table,
                id,
                apps: apps.into_iter().collect(),
                token: token(&data),
            });
        }
    }
    Ok(all)
}

async fn json<R: for<'d> Deserialize<'d>>(at: &At, iface: &str, method: &str) -> Result<R, String> {
    let text: String = crossroads(at, iface, method, &()).await?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Read all of it. A store that can't be read is an error, never an empty answer.
pub async fn read(at: &At) -> Result<Known, String> {
    let entries = entries(at).await?;
    let mut known = Known {
        entries,
        ..Known::default()
    };
    match json(at, CASTS, "Remembered").await {
        Ok(r) => known.remembered = r,
        Err(e) => known.partial = Some(e),
    }
    match json(at, SHORTCUTS, "List").await {
        Ok(s) => known.shortcuts = s,
        Err(e) => known.partial = Some(e),
    }
    Ok(known)
}

/// The store's `Changed` signals.
pub async fn changed(at: &At) -> Result<zbus::MessageStream, String> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(STORE)
        .and_then(|r| r.member("Changed"))
        .map_err(|e| e.to_string())?
        .build();
    zbus::MessageStream::for_match_rule(rule, &at.conn, Some(8))
        .await
        .map_err(|e| e.to_string())
}

/// One app's answer out of an entry; the entry goes with its last app.
async fn remove(at: &At, table: &str, id: &str, app: &str) -> Result<(), String> {
    let found = store(at, "Lookup", &(table, id)).await.and_then(|r| {
        r.body()
            .deserialize::<(HashMap<String, Vec<String>>, OwnedValue)>()
    });
    let apps = match found {
        Ok((apps, _)) => apps,
        Err(e) if gone(&e) => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    if !apps.contains_key(app) {
        return Ok(());
    }
    let done = if apps.len() > 1 {
        store(at, "DeletePermission", &(table, id, app)).await
    } else {
        store(at, "Delete", &(table, id)).await
    };
    match done {
        Err(e) if !gone(&e) => Err(e.to_string()),
        _ => Ok(()),
    }
}

async fn forget_one(at: &At, target: &Target) -> Result<(), String> {
    match target {
        Target::Token(token) => {
            // the store first: if it can't be asked, Crossroads keeps the token, and the choice
            // stays listed as the whole thing it still is
            for e in entries(at).await? {
                if e.token.as_ref() != Some(token) {
                    continue;
                }
                match store(at, "Delete", &(e.table, e.id.as_str())).await {
                    Err(err) if !gone(&err) => return Err(err.to_string()),
                    _ => {}
                }
            }
            // false: it was forgotten already
            let _: bool = crossroads(at, CASTS, "Forget", &(token.as_str(),)).await?;
            Ok(())
        }
        Target::Perm { table, id, app } => remove(at, table, id, app).await,
        Target::Shortcuts(app) => crossroads(at, SHORTCUTS, "Forget", &(app.as_str(),)).await,
    }
}

/// Take these back. Every one is tried; the first failure is returned.
pub async fn forget(at: &At, targets: &[Target]) -> Result<(), String> {
    let mut first = Ok(());
    for target in targets {
        let done = forget_one(at, target).await;
        first = first.and(done);
    }
    first
}

#[cfg(test)]
pub(super) mod tests;
