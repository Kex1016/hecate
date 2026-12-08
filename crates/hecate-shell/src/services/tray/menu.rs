//! `com.canonical.dbusmenu`: an item's menu as a tree.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use zbus::zvariant::{OwnedValue, Type, Value};

use crate::services::value::{self, Props, PropsExt};

pub const IFACE: &str = "com.canonical.dbusmenu";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Toggle {
    #[default]
    None,
    Checkmark,
    Radio,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub id: i32,
    /// With mnemonics (`_File`) taken out; [`Self::mnemonic`] keeps the letter.
    pub label: String,
    pub mnemonic: Option<char>,
    pub separator: bool,
    pub enabled: bool,
    pub visible: bool,
    pub icon_name: String,
    /// PNG bytes (`icon-data`).
    pub icon_data: Vec<u8>,
    pub toggle: Toggle,
    /// `Some(true)` on, `Some(false)` off, `None` neither/unknown.
    pub toggled: Option<bool>,
    /// Opens a submenu (its entries are in `children`).
    pub submenu: bool,
    pub children: Vec<Entry>,
}

/// One revision of a menu.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Menu {
    pub revision: u32,
    /// The root's children.
    pub entries: Vec<Entry>,
}

/// `_File` -> ("File", Some('F')); `__` is a literal underscore.
pub fn strip_mnemonic(label: &str) -> (String, Option<char>) {
    let mut out = String::with_capacity(label.len());
    let mut mnemonic = None;
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            match chars.next() {
                Some('_') => out.push('_'),
                Some(n) => {
                    if mnemonic.is_none() {
                        mnemonic = Some(n);
                    }
                    out.push(n);
                }
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    (out, mnemonic)
}

fn unwrap<'a>(v: &'a Value<'a>) -> &'a Value<'a> {
    match v {
        Value::Value(b) => unwrap(b),
        v => v,
    }
}

/// One layout node on the wire, `(ia{sv}av)`; the children are variants holding nodes.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct Node(pub i32, pub HashMap<String, OwnedValue>, pub Vec<OwnedValue>);

/// One `(ia{sv}av)` node held in a variant (a child).
pub fn parse_node(v: &Value<'_>) -> Option<Entry> {
    let Value::Structure(s) = unwrap(v) else {
        return None;
    };
    let f = s.fields();
    let id = value::i64(f.first()?)? as i32;
    let props: Props = value::dict(f.get(1)?);
    let children = match f.get(2).map(unwrap) {
        Some(Value::Array(a)) => a.iter().filter_map(parse_node).collect(),
        _ => vec![],
    };
    Some(entry(id, &props, children))
}

/// The root (or any node read straight off the wire).
pub fn node_entry(n: &Node) -> Entry {
    let children = n.2.iter().filter_map(|v| parse_node(v)).collect();
    entry(n.0, &n.1, children)
}

fn entry(id: i32, props: &Props, children: Vec<Entry>) -> Entry {
    let (label, mnemonic) = strip_mnemonic(&props.str("label").unwrap_or_default());
    let icon_data = match props.get("icon-data").map(|v| unwrap(v)) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|b| match b {
                Value::U8(b) => Some(*b),
                _ => None,
            })
            .collect(),
        _ => vec![],
    };
    Entry {
        id,
        label,
        mnemonic,
        separator: props.str("type").as_deref() == Some("separator"),
        enabled: props.bool("enabled").unwrap_or(true),
        visible: props.bool("visible").unwrap_or(true),
        icon_name: props.str("icon-name").unwrap_or_default(),
        icon_data,
        toggle: match props.str("toggle-type").as_deref() {
            Some("checkmark") => Toggle::Checkmark,
            Some("radio") => Toggle::Radio,
            _ => Toggle::None,
        },
        toggled: match props.i64("toggle-state") {
            Some(1) => Some(true),
            Some(0) => Some(false),
            _ => None,
        },
        submenu: props.str("children-display").as_deref() == Some("submenu") || !children.is_empty(),
        children,
    }
}

impl Menu {
    pub fn find(&self, id: i32) -> Option<&Entry> {
        fn find(entries: &[Entry], id: i32) -> Option<&Entry> {
            entries.iter().find_map(|e| {
                if e.id == id {
                    Some(e)
                } else {
                    find(&e.children, id)
                }
            })
        }
        find(&self.entries, id)
    }
}

/// `GetLayout(0, -1, [])`.
pub async fn layout(conn: &zbus::Connection, bus: &str, path: &str) -> zbus::Result<Menu> {
    let props: &[&str] = &[];
    let reply = conn
        .call_method(Some(bus), path, Some(IFACE), "GetLayout", &(0i32, -1i32, props))
        .await?;
    let body = reply.body();
    let (revision, root): (u32, Node) = body.deserialize()?;
    let root = node_entry(&root);
    Ok(Menu {
        revision,
        entries: root.children,
    })
}

/// `AboutToShow(id)`: whether the layout should be fetched again.
pub async fn about_to_show(conn: &zbus::Connection, bus: &str, path: &str, id: i32) -> zbus::Result<bool> {
    conn.call_method(Some(bus), path, Some(IFACE), "AboutToShow", &(id,))
        .await?
        .body()
        .deserialize::<bool>()
}

/// `Event(id, "clicked", 0, timestamp)`.
pub async fn click(conn: &zbus::Connection, bus: &str, path: &str, id: i32) -> zbus::Result<()> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0);
    conn.call_method(
        Some(bus),
        path,
        Some(IFACE),
        "Event",
        &(id, "clicked", Value::I32(0), ts),
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mnemonics() {
        assert_eq!(strip_mnemonic("_File"), ("File".into(), Some('F')));
        assert_eq!(strip_mnemonic("Save __as"), ("Save _as".into(), None));
        assert_eq!(strip_mnemonic("Plain"), ("Plain".into(), None));
    }
}
