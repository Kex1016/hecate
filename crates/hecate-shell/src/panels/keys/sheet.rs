//! The cheat sheet's lines, from the same rows as the keybinds page: one line per action with
//! its shortest keys, actions that belong together (the four arrows, next and previous) on one
//! line, and the keyboard's own media keys left out.

use std::collections::BTreeSet;

use serde_json::Value;

use super::binds::{Bound, Combo, Edits, Layers, Row, What, name_of, pretty};
use super::names::Group;

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub keys: String,
    pub name: String,
    pub yours: bool,
    /// Everything a search may find it by: all of its keys too.
    hay: String,
}

impl Line {
    fn new(keys: String, name: &str, yours: bool, all: &[&Row]) -> Line {
        let sets: Vec<String> = all
            .iter()
            .flat_map(|r| r.sets.iter().map(|s| format!("{} {}", pretty(&s.keys), r.name)))
            .collect();
        Line {
            hay: format!("{keys} {name} {}", sets.join(" ")).to_lowercase(),
            keys,
            name: name.to_owned(),
            yours,
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        query
            .to_lowercase()
            .split_whitespace()
            .all(|w| self.hay.contains(w))
    }
}

/// Actions on one line: what they are together, and each one's bind.
struct Family {
    name: &'static str,
    members: &'static [&'static str],
    /// On the arrow keys, one each (left, right, up, down).
    arrows: bool,
}

const fn arrows(name: &'static str, members: &'static [&'static str]) -> Family {
    Family {
        name,
        members,
        arrows: true,
    }
}

const fn pair(name: &'static str, members: &'static [&'static str]) -> Family {
    Family {
        name,
        members,
        arrows: false,
    }
}

const FAMILIES: &[Family] = &[
    arrows(
        "focus that way",
        &[
            r#"{"focus_direction":"left"}"#,
            r#"{"focus_direction":"right"}"#,
            r#"{"focus_direction":"up"}"#,
            r#"{"focus_direction":"down"}"#,
        ],
    ),
    arrows(
        "snap to a half",
        &[r#"{"snap_to_edge":"left"}"#, r#"{"snap_to_edge":"right"}"#],
    ),
    arrows(
        "focus that screen",
        &[
            r#"{"focus_output":"left"}"#,
            r#"{"focus_output":"right"}"#,
            r#"{"focus_output":"up"}"#,
            r#"{"focus_output":"down"}"#,
        ],
    ),
    arrows(
        "move to that screen",
        &[
            r#"{"move_to_output":"left"}"#,
            r#"{"move_to_output":"right"}"#,
            r#"{"move_to_output":"up"}"#,
            r#"{"move_to_output":"down"}"#,
        ],
    ),
    pair(
        "narrower, wider",
        &[
            r#"{"resize_relative":{"width":"-10%"}}"#,
            r#"{"resize_relative":{"width":"10%"}}"#,
        ],
    ),
    pair(
        "lower, taller",
        &[
            r#"{"resize_relative":{"height":"-10%"}}"#,
            r#"{"resize_relative":{"height":"10%"}}"#,
        ],
    ),
    pair(
        "next, previous",
        &[r#"{"workspace":"next"}"#, r#"{"workspace":"prev"}"#],
    ),
    pair(
        "take the window along",
        &[
            r#"{"move_to_workspace":"next"}"#,
            r#"{"move_to_workspace":"prev"}"#,
        ],
    ),
    pair(
        "move it to another screen",
        &[
            r#"{"move_workspace_to_output":"next"}"#,
            r#"{"move_workspace_to_output":"prev"}"#,
        ],
    ),
    pair(
        "next, previous track",
        &[
            r#"{"spawn":["playerctl","next"]}"#,
            r#"{"spawn":["playerctl","previous"]}"#,
        ],
    ),
];

const ARROWS: [&str; 4] = ["Left", "Right", "Up", "Down"];

/// The longest a line's keys may be.
const WIDEST: usize = 21;

/// Keys printed on the keyboard for just this, and the wheel's, say nothing here.
fn worth(b: &Bound) -> bool {
    !b.keys.contains("XF86") && b.beaten_by.is_none()
}

/// `Mod+Ctrl+Left` → (`Mod+Ctrl+`, `Left`).
fn split(keys: &str) -> (&str, &str) {
    keys.rfind('+').map_or(("", keys), |i| keys.split_at(i + 1))
}

/// The sets worth showing, the shortest first.
fn short(r: &Row) -> Vec<&Bound> {
    let mut sets: Vec<&Bound> = r.sets.iter().filter(|b| worth(b)).collect();
    sets.sort_by_key(|b| (b.keys.contains("Wheel"), pretty(&b.keys).len(), b.keys.clone()));
    sets
}

impl Family {
    /// The family's keys, when its actions have keys that go together.
    fn keys(&self, rows: &[&Row]) -> Option<String> {
        if self.arrows {
            let mods = rows[0].sets.iter().find_map(|b| {
                let (mods, key) = split(&b.keys);
                (key == ARROWS[0]).then_some(mods)
            })?;
            let all = rows.iter().zip(ARROWS).all(|(r, arrow)| {
                r.sets
                    .iter()
                    .any(|b| worth(b) && b.combo == Combo::parse(&format!("{mods}{arrow}")))
            });
            return all.then(|| {
                let keys = if rows.len() == 4 { "arrows" } else { "left right" };
                format!("{mods}{keys}")
            });
        }
        let firsts: Vec<String> = rows
            .iter()
            .map(|r| short(r).first().map(|b| pretty(&b.keys)))
            .collect::<Option<_>>()?;
        let (mods, key) = split(&firsts[0]);
        let (other, second) = split(&firsts[1]);
        Some(if mods == other {
            format!("{mods}{key}, {second}")
        } else {
            firsts.join(", ")
        })
    }
}

/// One action's line.
fn single(r: &Row) -> Option<Line> {
    if !r.run.is_empty() {
        let keys = r.keys();
        // its heading and its keys say the rest
        let name = if r.name.starts_with("go") {
            "go to workspace"
        } else {
            "take the window there"
        };
        return Some(Line::new(keys, name, r.yours(), &[r]));
    }
    if r.held {
        // a modifier held alone: both sides are the same key to a person
        let mods = r.sets.first()?.keys.starts_with("Super_");
        let keys = if mods {
            "hold Mod"
        } else {
            r.sets.first()?.keys.as_str()
        };
        return Some(Line::new(keys.to_owned(), &r.name, r.yours(), &[r]));
    }
    let sets = short(r);
    let mut keys = pretty(&sets.first()?.keys);
    for b in &sets[1..] {
        let more = format!("{keys}, {}", pretty(&b.keys));
        if more.chars().count() <= WIDEST {
            keys = more;
        }
    }
    Some(Line::new(keys, &r.name, r.yours(), &[r]))
}

/// The sheet: each group that has lines, in the page's order.
pub fn sections(layers: &Layers) -> Vec<(Group, Vec<Line>)> {
    let rows = layers.rows(&Edits::new(), &BTreeSet::new());
    let mut lines: Vec<(Group, Line)> = Vec::new();
    let mut done: BTreeSet<&What> = BTreeSet::new();
    let families: Vec<(&Family, Vec<&Row>, String)> = FAMILIES
        .iter()
        .filter_map(|f| {
            let members: Vec<&Row> = f
                .members
                .iter()
                .map(|json| {
                    let value: Value = serde_json::from_str(json).ok()?;
                    let what = What::of(&value);
                    rows.iter().find(|r| r.what == what)
                })
                .collect::<Option<_>>()?;
            let keys = f.keys(&members)?;
            Some((f, members, keys))
        })
        .collect();
    for r in &rows {
        if done.contains(&r.what) {
            continue;
        }
        let family = families
            .iter()
            .find(|(_, members, _)| members.iter().any(|m| m.what == r.what));
        if let Some((f, members, keys)) = family {
            done.extend(members.iter().map(|m| &m.what));
            let yours = members.iter().any(|m| m.yours());
            lines.push((r.group, Line::new(keys.clone(), f.name, yours, members)));
        } else if let Some(line) = single(r) {
            lines.push((r.group, line));
        }
    }
    let mut mouse: Vec<(String, String)> = Vec::new();
    for (keys, value) in &layers.mouse {
        // a drag of the frame itself needs no keys to remember
        let name = name_of(&without_context(value));
        if keys.contains('+') && !mouse.iter().any(|(_, n)| *n == name) {
            mouse.push((pretty(keys), name));
        }
    }
    lines.extend(mouse.into_iter().map(|(keys, name)| {
        (
            Group::Windows,
            Line::new(keys, &format!("{name} the window"), false, &[]),
        )
    }));
    Group::ALL
        .into_iter()
        .filter_map(|g| {
            let own: Vec<Line> = lines
                .iter()
                .filter(|(group, _)| *group == g)
                .map(|(_, l)| l.clone())
                .collect();
            (!own.is_empty()).then_some((g, own))
        })
        .collect()
}

fn without_context(value: &Value) -> Value {
    match value.get("action") {
        Some(action) => action.clone(),
        None => value.clone(),
    }
}
