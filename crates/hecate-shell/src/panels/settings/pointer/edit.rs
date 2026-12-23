//! What the keyboard, mouse and tablet pages share: rows over hecate's settings, the mark for
//! where a value comes from, and the reload after a change.

use std::time::Duration;

use haiiro_iced::Ink;
use haiiro_iced::iced::Task;
use serde_json::Value;

use super::super::Settings;
use super::super::hecate;
use super::super::items::{self, Control, Entry, Op, Setting};
use super::super::source::Mark;
use crate::panels::common;

/// The pause after the last change before hecate reloads, as the other pages' rows have.
const DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Debug, Clone)]
pub enum Msg {
    Due(u64),
    Loaded(Value, Vec<hecate::Display>),
}

#[derive(Default)]
pub struct Reload {
    generation: u64,
}

impl Reload {
    /// Reloads hecate a moment after the last change.
    pub fn after(&mut self, changed: bool) -> Task<Msg> {
        if !changed {
            return Task::none();
        }
        self.generation += 1;
        let generation = self.generation;
        Task::perform(common::sleep(DEBOUNCE), move |_| Msg::Due(generation))
    }

    pub fn update(&mut self, settings: &mut Settings, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Due(g) if g == self.generation => {
                Task::perform(hecate::reload_in_runtime(), |(c, d)| Msg::Loaded(c, d))
            }
            Msg::Due(_) => Task::none(),
            Msg::Loaded(config, displays) => {
                settings.hecate.effective = config;
                settings.displays = displays;
                Task::none()
            }
        }
    }
}

/// The value at the first of `paths` that has one, else `fallback`.
pub fn first(settings: &Settings, paths: &[String], fallback: Value) -> Value {
    paths
        .iter()
        .map(|p| settings.hecate.value(p, &Value::Null))
        .find(|v| !v.is_null())
        .unwrap_or(fallback)
}

pub fn text(settings: &Settings, path: &str) -> String {
    match settings.hecate.value(path, &Value::Null) {
        Value::String(s) => s,
        _ => String::new(),
    }
}

/// Drops every edit `which` picks.
pub fn drop_edits(settings: &mut Settings, which: impl Fn(&str) -> bool) -> bool {
    let paths: Vec<String> = settings
        .hecate
        .edits
        .keys()
        .filter(|p| which(p))
        .cloned()
        .collect();
    let mut changed = false;
    for p in paths {
        changed |= settings.hecate.unset(&p);
    }
    changed
}

fn setting(id: &str, name: &str, ctl: Control, key: &str) -> Setting {
    Setting::new(id.to_owned(), name, ctl, Op::Slot(key.to_owned()))
}

pub fn toggle(id: &str, name: &str, key: &str, on: bool) -> Setting {
    let ctl = Control::Toggle {
        on,
        on_text: "on".into(),
        off_text: "off".into(),
    };
    setting(id, name, ctl, key)
}

pub fn segments(id: &str, name: &str, key: &str, labels: &[&str], selected: usize) -> Setting {
    let ctl = Control::Segments {
        labels: labels.iter().map(|l| (*l).to_owned()).collect(),
        selected,
    };
    setting(id, name, ctl, key)
}

pub fn spin(id: &str, name: &str, key: &str, text: impl Into<String>) -> Setting {
    setting(id, name, Control::Spin { text: text.into() }, key)
}

pub fn field(id: &str, name: &str, key: &str, value: &str, placeholder: &str, clear: bool) -> Setting {
    let ctl = Control::Text {
        value: value.to_owned(),
        placeholder: placeholder.to_owned(),
        columns: 24,
        secret: false,
        clear,
    };
    setting(id, name, ctl, key)
}

pub fn buttons(id: &str, name: &str, key: &str, labels: &[&str]) -> Setting {
    let ctl = Control::Buttons {
        lead: None,
        buttons: labels.iter().map(|l| items::btn(l, Ink::C1)).collect(),
    };
    setting(id, name, ctl, key)
}

/// A row with the mark for where its value comes from. `paths` are where hecate looks for it,
/// first wins, the first being the one the row writes. A value the row changed itself over Nix's
/// gets `x` (`back:<path>`, see [`changed_at`]), and one only Nix can change is off
/// and names its option.
pub fn row(settings: &Settings, mut s: Setting, paths: &[String]) -> Entry {
    let h = &settings.hecate;
    // the change that counts is one at the first key anything sets
    let at = paths
        .iter()
        .find(|p| h.edits.contains_key(*p) || h.nix.value(p).is_some());
    s.mark = h.nix.mark_first(paths, at.and_then(|p| h.edits.get(p)));
    // its own change over a wider row's is yours, also where the value is Nix's again
    if s.mark == Some(Mark::Nix)
        && h.edits.contains_key(&paths[0])
        && paths[1..].iter().any(|p| h.edits.contains_key(p))
    {
        s.mark = Some(Mark::Yours);
    }
    match (s.mark, at) {
        // a change made on a wider row is that row's to take back
        (Some(Mark::Yours), Some(p)) if *p == paths[0] => {
            s.reset = Some(Op::Slot(format!("back:{p}")));
        }
        (Some(Mark::NixOnly), _) => {
            s.enabled = false;
            s.option = Some(h.nix.only_option().to_owned());
        }
        _ => {}
    }
    Entry::Setting(Box::new(s))
}

/// The path `x` takes back, if `key` is a row's `back:<path>`.
pub fn changed_at(key: &str) -> Option<&str> {
    key.strip_prefix("back:")
}

/// The paths of a row that only one key sets.
pub fn one(path: &str) -> [String; 1] {
    [path.to_owned()]
}

pub fn described(mut s: Setting, desc: impl Into<String>) -> Setting {
    s.desc = desc.into();
    s
}

/// The row that takes a section's changes back.
pub fn reset_row(id: &str, key: &str) -> Entry {
    let s = described(
        buttons(id, "changed here", key, &["back to the config"]),
        "Drops what these rows changed, so your Nix config or hecate's default applies.",
    );
    Entry::Setting(Box::new(s))
}

pub fn note(text: &str, ink: Ink) -> Entry {
    Entry::Note {
        text: text.to_owned(),
        ink,
        code: false,
    }
}

/// `index` moved by `dir`, kept inside a list of `len`.
pub fn step(index: usize, dir: i32, len: usize) -> usize {
    let last = len.saturating_sub(1) as i64;
    (index as i64 + i64::from(dir)).clamp(0, last) as usize
}
