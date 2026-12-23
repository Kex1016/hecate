//! Where a setting's value comes from, and the mark that says so.
//!
//! The Nix config writes hecate's `config.toml` into the store. It includes the shell's
//! `shell.toml`, so what you change on the settings pages wins over it. Reading the store files
//! without `shell.toml` says what Nix sets, key by key. A file you wrote yourself is not Nix's.

use std::path::{Path, PathBuf};

use haiiro_iced::iced::Element;
use haiiro_iced::tokens::Role;
use haiiro_iced::{Ink, deco, draw, text};
use serde_json::{Map, Value};

use super::hecate;

pub mod option;
pub use option::Options;

/// How deep `include` is followed, which also ends a cycle.
const DEPTH: u8 = 8;

/// Where a row's value comes from. No mark at all: the Nix config does not set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// The Nix config sets it.
    Nix,
    /// Changed on these pages, away from what the Nix config sets.
    Yours,
    /// Only the Nix config can change it.
    NixOnly,
}

impl Mark {
    pub fn word(self) -> &'static str {
        match self {
            Mark::Nix | Mark::NixOnly => "nix",
            Mark::Yours => "yours",
        }
    }

    fn ink(self) -> Ink {
        match self {
            Mark::Nix | Mark::NixOnly => Ink::Iris,
            Mark::Yours => Ink::Gold,
        }
    }
}

/// The mark itself: the word in a box, dashed when only Nix can change the value.
pub fn badge<'a, M: 'a>(mark: Mark) -> Element<'a, M> {
    let ink = mark.ink();
    deco(text(Role::Caption, mark.word()).ink(ink))
        .padding([0., 4.])
        .under(move |r, b| match mark {
            Mark::NixOnly => draw::dashed(r, b, 1., 3., ink.color()),
            Mark::Nix | Mark::Yours => draw::outline(r, b, 1., ink),
        })
        .into()
}

/// What the Nix config sets for hecate.
#[derive(Debug, Clone, Default)]
pub struct Nix {
    /// Set before `shell.toml` is read, so a change on the pages wins.
    under: Value,
    /// Set after it (`extraConfigFiles`), so it wins over the pages.
    over: Value,
    /// The option that sets `over`.
    extra: String,
}

impl Nix {
    /// Reads the config hecate reads, with `dir` as the directory of `shell.toml`.
    pub fn read(dir: &Path) -> Nix {
        let main = std::env::var_os("HECATE_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("config.toml"));
        Nix {
            extra: option::extra_files(Path::new("/"), &super::user::whoami()),
            ..Nix::read_from(&main, &dir.join("shell.toml"), Path::new("/nix/store"))
        }
    }

    /// What Nix would set if `toml` were its config.
    #[cfg(test)]
    pub(super) fn of(toml: &str) -> Nix {
        Nix {
            under: toml::from_str(toml).unwrap(),
            ..Nix::default()
        }
    }

    /// What Nix would set if `toml` were read after the pages' file.
    #[cfg(test)]
    pub(super) fn after(toml: &str) -> Nix {
        Nix {
            over: toml::from_str(toml).unwrap(),
            extra: "extraConfigFiles".into(),
            ..Nix::default()
        }
    }

    /// The option of every row marked [`Mark::NixOnly`] here.
    pub fn only_option(&self) -> &str {
        &self.extra
    }

    #[cfg(test)]
    pub(super) fn of(toml: &str) -> Nix {
        Nix {
            under: toml::from_str(toml).unwrap(),
            over: Value::Null,
        }
    }

    fn read_from(main: &Path, ours: &Path, store: &Path) -> Nix {
        let mut nix = Nix {
            under: Value::Object(Map::new()),
            over: Value::Object(Map::new()),
            extra: String::new(),
        };
        nix.file(main, ours, store, &mut false, 0);
        nix
    }

    /// Merges `path` and what it includes, in the order hecate does.
    fn file(&mut self, path: &Path, ours: &Path, store: &Path, after_ours: &mut bool, depth: u8) {
        // by its ending, as hecate tells the two apart
        let json = path.extension().is_some_and(|e| e == "json");
        let Some(mut table) = std::fs::read_to_string(path).ok().and_then(|t| {
            if json {
                serde_json::from_str::<Map<String, Value>>(&t).ok()
            } else {
                toml::from_str::<Map<String, Value>>(&t).ok()
            }
        }) else {
            return;
        };
        let includes = table.remove("include");
        if path.canonicalize().is_ok_and(|p| p.starts_with(store)) {
            let layer = if *after_ours {
                &mut self.over
            } else {
                &mut self.under
            };
            // hecate takes a bind whole from the last file that has it, not field by field
            for binds in [
                "binds",
                "shell_binds",
                "mouse_binds",
                "gesture_binds",
                "hot_corners",
            ] {
                if let (Some(Value::Object(theirs)), Some(Value::Object(ours))) =
                    (table.get(binds), layer.get_mut(binds))
                {
                    ours.retain(|key, _| !theirs.contains_key(key));
                }
            }
            merge(layer, Value::Object(table));
        }
        let Some(Value::Array(includes)) = includes else {
            return;
        };
        if depth >= DEPTH {
            return;
        }
        let base = path.parent().unwrap_or(Path::new("."));
        for include in includes.iter().filter_map(Value::as_str) {
            let include = match (include.strip_prefix("~/"), std::env::var_os("HOME")) {
                (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
                _ => base.join(include),
            };
            if include == ours {
                *after_ours = true;
            } else {
                self.file(&include, ours, store, after_ours, depth + 1);
            }
        }
    }

    /// What the Nix config sets for a dotted key (`cursor.size`), if it does.
    pub fn value(&self, key: &str) -> Option<&Value> {
        hecate::lookup(&self.over, key).or_else(|| hecate::lookup(&self.under, key))
    }

    /// Whether `value` is what a row would show from Nix without a change of its own: `paths` are
    /// where hecate looks, first wins, the first being the row's; `changed` says which the pages
    /// keep a change for.
    pub fn says<K: AsRef<str>>(&self, paths: &[K], changed: impl Fn(&str) -> bool, value: &Value) -> bool {
        let Some(own) = paths.first().map(AsRef::as_ref) else {
            return false;
        };
        if hecate::lookup(&self.over, own).is_some() {
            return false;
        }
        for (i, path) in paths.iter().map(AsRef::as_ref).enumerate() {
            if i > 0 && changed(path) {
                return false;
            }
            if let Some(set) = self.value(path) {
                return same(set, value);
            }
        }
        false
    }

    /// The mark for one key, `edit` being what the pages keep for it.
    pub fn mark(&self, key: &str, edit: Option<&Value>) -> Option<Mark> {
        self.mark_first(&[key], edit)
    }

    /// The mark for a value hecate takes from the first of `keys` that is set, the first being the
    /// one the pages write: `edit` is what they keep for it.
    pub fn mark_first<K: AsRef<str>>(&self, keys: &[K], edit: Option<&Value>) -> Option<Mark> {
        let own = keys.first()?.as_ref();
        if hecate::lookup(&self.over, own).is_some() {
            return Some(Mark::NixOnly);
        }
        let set = keys.iter().find_map(|k| self.value(k.as_ref()))?;
        match edit {
            Some(edit) if !same(edit, set) => Some(Mark::Yours),
            _ => Some(Mark::Nix),
        }
    }
}

/// Tables merge key by key, anything else is replaced.
fn merge(into: &mut Value, from: Value) {
    match (into, from) {
        (Value::Object(into), Value::Object(from)) => {
            for (key, value) in from {
                merge(into.entry(key).or_insert(Value::Null), value);
            }
        }
        (into, from) => *into = from,
    }
}

/// Equal, with 1 and 1.0 the same number.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        _ => a == b,
    }
}

#[cfg(test)]
#[path = "source/tests.rs"]
mod tests;
