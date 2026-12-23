//! Settings › keybinds: every bind, its conflicts, and the editor. Empty until it is built (see [`super::slot`]).

use std::collections::BTreeMap;

use serde_json::Value;

use super::hecate::{segment, split_path};
use super::model::{Body, Group, HECATE_NOTE, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;
use crate::panels::keys::binds::{Combo, Edits};

section! {
    /// The shell's own settings for this page (`keybinds`).
    pub struct Keybinds {}
}

pub const PAGE: Page = Page {
    id: "keybinds",
    group: Group::Hecate,
    keywords: "binds keys chords cheat sheet conflicts",
    note: HECATE_NOTE,
    body: Body::Slot(SlotId::Keybinds),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}

/// The binds among the settings' edits.
pub fn edits_in(all: &BTreeMap<String, Value>) -> Edits {
    all.iter()
        .filter_map(|(path, value)| match &split_path(path)[..] {
            [table, keys] if table == "binds" => {
                Some((Combo::parse(keys), (keys.clone(), value.clone())))
            }
            _ => None,
        })
        .collect()
}

/// `all` with its binds replaced by `edits`.
pub fn put_edits(all: &mut BTreeMap<String, Value>, edits: &Edits) {
    all.retain(|path, _| !matches!(&split_path(path)[..], [table, _] if table == "binds"));
    for (keys, value) in edits.values() {
        all.insert(format!("binds.{}", segment(keys)), value.clone());
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn edits_survive_the_settings_paths() {
        let mut all = BTreeMap::from([
            ("general.gaps".to_owned(), json!(8)),
            ("binds.Mod+Q".to_owned(), json!("none")),
        ]);
        let mut e = edits_in(&all);
        assert_eq!(e[&Combo::parse("mod+q")], ("Mod+Q".into(), json!("none")));
        e.insert(
            Combo::parse("Mod+F9"),
            ("Mod+F9".into(), json!({ "workspace": 3 })),
        );
        put_edits(&mut all, &e);
        assert_eq!(all["binds.Mod+F9"], json!({ "workspace": 3 }));
        assert_eq!((all.len(), edits_in(&all)), (3, e));
    }
}
