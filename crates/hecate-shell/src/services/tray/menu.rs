//! `com.canonical.dbusmenu`: an item's menu as a tree.

use serde::de::{IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use zbus::zvariant::{Signature, Type, Value};

use super::item::cut;
use crate::services::value::{LeanProps, PropsExt};

pub const IFACE: &str = "com.canonical.dbusmenu";

/// Entries kept of one menu or submenu.
const ENTRIES: usize = 300;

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

/// One layout node on the wire, `(ia{sv}av)`; the children are variants holding nodes.
#[derive(Debug, Clone, Deserialize, Type)]
#[zvariant(signature = "(ia{sv}av)")]
pub struct Node(i32, LeanProps, Vec<Child>);

/// The node in a child's variant, or nothing where it holds something else.
#[derive(Debug, Clone)]
struct Child(Option<Node>);

impl Type for Child {
    const SIGNATURE: &'static Signature = &Signature::Variant;
}

impl<'de> Deserialize<'de> for Child {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Variant;

        impl<'de> Visitor<'de> for Variant {
            type Value = Child;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a variant")
            }

            // a variant comes as its signature, then its value
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Child, A::Error> {
                let signature: Option<String> = seq.next_element()?;
                match signature.as_deref() {
                    Some("(ia{sv}av)") => seq.next_element().map(Child),
                    Some("v") => Ok(seq.next_element()?.unwrap_or(Child(None))),
                    _ => seq.next_element::<IgnoredAny>().map(|_| Child(None)),
                }
            }
        }

        d.deserialize_any(Variant)
    }
}

/// The node and what is under it.
fn node_entry(Node(id, props, children): Node) -> Entry {
    let children = children
        .into_iter()
        .filter_map(|c| c.0)
        .take(ENTRIES)
        .map(node_entry)
        .collect();
    entry(id, &props, children)
}

fn entry(id: i32, props: &LeanProps, children: Vec<Entry>) -> Entry {
    let (label, mnemonic) = strip_mnemonic(&cut(props.str("label").unwrap_or_default()));
    Entry {
        id,
        label,
        mnemonic,
        separator: props.str("type").as_deref() == Some("separator"),
        enabled: props.bool("enabled").unwrap_or(true),
        visible: props.bool("visible").unwrap_or(true),
        icon_name: props.str("icon-name").unwrap_or_default(),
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
    let root = node_entry(root);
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
