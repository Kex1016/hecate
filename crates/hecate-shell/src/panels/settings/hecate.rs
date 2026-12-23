//! `HecateSettings.qml`: the compositor settings the hecate pages change.
//!
//! Only what you change is kept. The edits live in `~/.config/hecate/shell.json` and are
//! written out as `~/.config/hecate/shell.toml`, which the Home Manager module includes after
//! its own settings, so they win over the Nix config. The shell never writes `border.*`,
//! `animations.*` or `blur.*` (they are haiiro's): an old file carrying them is rewritten
//! without them.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;

use super::source::Nix;

/// Paths the shell never writes.
pub const FORBIDDEN: &[&str] = &["border.", "animations.", "blur."];

pub fn allowed(path: &str) -> bool {
    !FORBIDDEN.iter().any(|p| path.starts_with(p))
}

/// `~/.config/hecate` (`Directories.hecateConfig`); `$HECATE_SHELL_HECATE_DIR` for tests.
pub fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("HECATE_SHELL_HECATE_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config")
        })
        .join("hecate")
}

/// What `hecate msg -j config` reports and the paths edited here (`"general.gaps"` → 8).
#[derive(Debug, Clone, Default)]
pub struct Settings {
    dir: PathBuf,
    pub effective: Value,
    pub edits: BTreeMap<String, Value>,
    pub loaded: bool,
    /// What the Nix config sets, for the marks.
    pub nix: Nix,
}

impl Settings {
    pub fn new(dir: PathBuf) -> Settings {
        Settings {
            dir,
            effective: Value::Null,
            edits: BTreeMap::new(),
            loaded: false,
            nix: Nix::default(),
        }
    }

    pub fn read_nix(&mut self) {
        self.nix = Nix::read(&self.dir);
    }

    pub fn json_path(&self) -> PathBuf {
        self.dir.join("shell.json")
    }

    pub fn toml_path(&self) -> PathBuf {
        self.dir.join("shell.toml")
    }

    /// Reads `shell.json` once. A broken file is no edits; stale frame, motion and blur keys
    /// (from the old settings page) are dropped and the files rewritten without them.
    pub fn load(&mut self) {
        let read = std::fs::read_to_string(self.json_path());
        let missing = read.is_err();
        let all: BTreeMap<String, Value> = read
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let kept: BTreeMap<String, Value> = all
            .iter()
            .filter(|(k, _)| allowed(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let dropped = kept.len() != all.len();
        self.edits = kept;
        self.loaded = true;
        self.read_nix();
        if dropped {
            self.save();
        } else if missing {
            // No edits of ours, but an old shell.toml may still carry frame or motion keys.
            if let Ok(text) = std::fs::read_to_string(self.toml_path())
                && let Some(clean) = strip_forbidden_tables(&text)
            {
                let _ = std::fs::write(self.toml_path(), clean);
            }
        }
    }

    /// The edit for `path`, else hecate's own value, else `fallback`.
    pub fn value(&self, path: &str, fallback: &Value) -> Value {
        if let Some(v) = self.edits.get(path) {
            return v.clone();
        }
        match lookup(&self.effective, path) {
            Some(Value::Null) | None => fallback.clone(),
            Some(v) => v.clone(),
        }
    }

    /// Records an edit and writes the files. False when nothing changed.
    pub fn set(&mut self, path: &str, value: Value) -> bool {
        self.set_first(&[path], value)
    }

    /// Records a change to a value hecate takes from the first of `paths` that is set, writing the
    /// first. What the Nix config says anyway is not kept as a change, so a rebuild decides again.
    pub fn set_first<P: AsRef<str>>(&mut self, paths: &[P], value: Value) -> bool {
        let Some(path) = paths.first().map(AsRef::as_ref) else {
            return false;
        };
        if !self.loaded || !allowed(path) {
            return false;
        }
        if self.nix.says(paths, |p| self.edits.contains_key(p), &value) {
            if self.edits.remove(path).is_none() {
                return false;
            }
            // shown at once, not only when hecate has reloaded
            let now = if self.nix.value(path).is_some() {
                value
            } else {
                Value::Null
            };
            place(&mut self.effective, path, now);
        } else {
            if self.value(path, &Value::Null) == value {
                return false;
            }
            self.edits.insert(path.to_owned(), value);
        }
        self.save();
        true
    }

    /// Drops the changes of these paths, showing the given values (what Nix says) until hecate
    /// has reloaded. False when there were none.
    pub fn give_back(&mut self, values: &[(&str, Value)]) -> bool {
        if !self.loaded {
            return false;
        }
        let mut had = false;
        for (path, value) in values {
            had |= self.edits.remove(*path).is_some();
            place(&mut self.effective, path, value.clone());
        }
        if had {
            self.save();
        }
        had
    }

    /// Keeps several changes that only make sense together: all of them stay even where one is
    /// what hecate has now, and all go once each is what the Nix config says anyway.
    pub fn set_together(&mut self, values: &[(&str, Value)]) -> bool {
        if !self.loaded || !values.iter().all(|(p, _)| allowed(p)) {
            return false;
        }
        let nix = values.iter().all(|(p, v)| self.nix.says(&[p], |_| false, v));
        if nix {
            return self.give_back(values);
        }
        if values.iter().all(|(p, v)| self.value(p, &Value::Null) == *v) {
            return false;
        }
        for (path, value) in values {
            self.edits.insert((*path).to_owned(), value.clone());
        }
        self.save();
        true
    }

    /// Drops an edit, so the Nix config (or hecate's default) applies again.
    pub fn unset(&mut self, path: &str) -> bool {
        if !self.loaded || self.edits.remove(path).is_none() {
            return false;
        }
        self.save();
        true
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(&self.dir);
        let json = serde_json::to_string_pretty(&self.edits).unwrap_or_else(|_| "{}".into());
        if let Err(e) = std::fs::write(self.json_path(), json) {
            tracing::warn!("settings: {}: {e}", self.json_path().display());
        }
        if let Err(e) = std::fs::write(self.toml_path(), to_toml(&self.edits)) {
            tracing::warn!("settings: {}: {e}", self.toml_path().display());
        }
    }
}

/// The parts of a dotted path. A part in double quotes may hold dots (a device's name), with
/// `\"` and `\\` for a quote and a backslash.
pub fn split_path(path: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut chars = path.chars();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted => quoted = false,
            '"' if part.is_empty() => quoted = true,
            '\\' if quoted => part.extend(chars.next()),
            '.' if !quoted => parts.push(std::mem::take(&mut part)),
            c => part.push(c),
        }
    }
    parts.push(part);
    parts
}

/// `name` as one part of a path, quoted when a dot or a quote would split it.
pub fn segment(name: &str) -> String {
    if name.contains(['.', '"']) {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        name.to_owned()
    }
}

/// A dotted path into a JSON value; a part may hold a colon (`input.type:pointer.accel_profile`).
pub fn lookup<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    split_path(path).iter().try_fold(v, |o, k| o.get(k))
}

fn toml_key(k: &str) -> String {
    if !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        k.to_owned()
    } else {
        serde_json::to_string(k).unwrap_or_default()
    }
}

/// Puts `value` at a dotted path, making the tables on the way.
fn place(into: &mut Value, path: &str, value: Value) {
    let mut at = into;
    for part in split_path(path) {
        if !at.is_object() {
            *at = Value::Object(Default::default());
        }
        let Value::Object(table) = at else {
            return;
        };
        at = table.entry(part).or_insert(Value::Null);
    }
    *at = value;
}

/// A value as TOML writes it: a table inline, since `{"a":1}` is not TOML.
fn toml_value(v: &Value) -> String {
    match v {
        Value::Object(table) => {
            let entries: Vec<String> = table
                .iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| format!("{} = {}", toml_key(k), toml_value(v)))
                .collect();
            format!("{{ {} }}", entries.join(", "))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().filter(|v| !v.is_null()).map(toml_value).collect();
            format!("[{}]", items.join(","))
        }
        other => js_json(other),
    }
}

/// JS's `JSON.stringify` writes a whole float as an integer; serde would add `.0`.
fn js_json(v: &Value) -> String {
    match v {
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// `HecateSettings.toToml`: one `[section]` per dotted prefix, `key = value` lines under it.
pub fn to_toml(edits: &BTreeMap<String, Value>) -> String {
    let mut sections: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // TOML has no null
    for (path, v) in edits.iter().filter(|(_, v)| !v.is_null()) {
        let mut parts: Vec<String> = split_path(path).iter().map(|p| toml_key(p)).collect();
        let key = parts.pop().unwrap_or_default();
        sections
            .entry(parts.join("."))
            .or_default()
            .push(format!("{key} = {}", toml_value(v)));
    }
    let mut out =
        String::from("# Written by the shell's hecate settings pages. Edit there, or delete this file.\n");
    for (section, lines) in sections {
        if section.is_empty() {
            out.push('\n');
        } else {
            out.push_str(&format!("\n[{section}]\n"));
        }
        out.push_str(&lines.join("\n"));
        out.push('\n');
    }
    out
}

/// Drops the `border`, `animations` and `blur` tables and keeps the rest as it was; `None`
/// when there were none.
pub fn strip_forbidden_tables(text: &str) -> Option<String> {
    let has = text
        .lines()
        .any(|l| table_name(l).is_some_and(is_forbidden_table));
    if !has {
        return None;
    }
    let mut skip = false;
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| {
            if let Some(name) = table_name(line) {
                skip = is_forbidden_table(name);
            }
            !skip
        })
        .collect();
    Some(kept.join("\n"))
}

fn is_forbidden_table(name: &str) -> bool {
    matches!(name, "border" | "animations" | "blur")
}

/// The first word of a `[table]` or `[[table]]` header line.
fn table_name(line: &str) -> Option<&str> {
    let l = line.trim_start().strip_prefix('[')?;
    let l = l
        .strip_prefix('[')
        .unwrap_or(l)
        .trim_start()
        .trim_start_matches('"');
    let end = l
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(l.len());
    (end > 0).then(|| &l[..end])
}

/// A display as hecate reports it, for the displays page.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    pub name: String,
    pub make: String,
    pub model: String,
    pub modes: Vec<Mode>,
    /// The mode string of the current mode.
    pub current: Option<String>,
    pub scale: f64,
    pub transform: String,
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mode {
    /// What hecate writes for it: `2560x1440@143.912`.
    pub value: String,
    /// `2560×1440 144Hz`.
    pub label: String,
}

impl Display {
    pub fn from_output(o: &hecate_ipc::Output) -> Display {
        let mut seen = std::collections::BTreeSet::new();
        let mut sorted: Vec<&hecate_ipc::Mode> = o.modes.iter().collect();
        // largest and fastest first
        sorted.sort_by(|a, b| {
            (u32::from(b.width) * u32::from(b.height))
                .cmp(&(u32::from(a.width) * u32::from(a.height)))
                .then(b.refresh_rate.cmp(&a.refresh_rate))
        });
        let modes: Vec<Mode> = sorted
            .into_iter()
            .map(|m| Mode {
                value: mode_value(m),
                label: mode_label(m),
            })
            .filter(|m| seen.insert(m.value.clone()))
            .collect();
        let current = o.current_mode.and_then(|i| o.modes.get(i)).map(mode_value);
        let logical = o.logical.as_ref();
        Display {
            name: o.name.clone(),
            make: o.make.clone(),
            model: o.model.clone(),
            modes,
            current,
            scale: logical.map_or(1.0, |l| l.scale),
            transform: logical.map_or_else(|| "normal".into(), |l| l.transform.clone()),
            x: logical.map_or(0, |l| l.x),
            y: logical.map_or(0, |l| l.y),
        }
    }

    /// The title of its column: name, make and model that are not empty.
    pub fn title(&self) -> String {
        [self.name.as_str(), self.make.as_str(), self.model.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// The exact mode string hecate writes for a mode, so it picks that mode again.
pub fn mode_value(m: &hecate_ipc::Mode) -> String {
    format!(
        "{}x{}@{:.3}",
        m.width,
        m.height,
        f64::from(m.refresh_rate) / 1000.0
    )
}

pub fn mode_label(m: &hecate_ipc::Mode) -> String {
    format!(
        "{}×{} {}Hz",
        m.width,
        m.height,
        (f64::from(m.refresh_rate) / 1000.0).round() as i64
    )
}

/// Asks hecate for its config and outputs.
pub async fn fetch() -> (Value, Vec<Display>) {
    use crate::ipc::compositor::request;
    let config = match request(hecate_ipc::Request::Config).await {
        Ok(hecate_ipc::Payload::Value(v)) => v,
        _ => Value::Null,
    };
    let displays = match request(hecate_ipc::Request::Outputs).await {
        Ok(hecate_ipc::Payload::Outputs(map)) => map
            .into_iter()
            .map(|(name, mut o)| {
                if o.name.is_empty() {
                    o.name = name;
                }
                Display::from_output(&o)
            })
            .collect(),
        _ => Vec::new(),
    };
    (config, displays)
}

/// `hecate msg reload`, then the outputs again (a new mode changes what they report).
pub async fn reload() -> (Value, Vec<Display>) {
    let _ = crate::ipc::compositor::request(hecate_ipc::Request::Reload).await;
    crate::panels::common::sleep(std::time::Duration::from_millis(500)).await;
    fetch().await
}

/// [`fetch`] on the services' runtime (the socket needs tokio's reactor).
pub async fn fetch_in_runtime() -> (Value, Vec<Display>) {
    crate::services::hub::runtime()
        .spawn(fetch())
        .await
        .unwrap_or((Value::Null, Vec::new()))
}

/// [`reload`] on the services' runtime.
pub async fn reload_in_runtime() -> (Value, Vec<Display>) {
    crate::services::hub::runtime()
        .spawn(reload())
        .await
        .unwrap_or((Value::Null, Vec::new()))
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn a_quoted_part_keeps_its_dots() {
        for name in ["G Pro", "2.4G Mouse", "a \"b\" \\ c.d"] {
            let path = format!("input.{}.tap", segment(name));
            assert_eq!(split_path(&path), ["input", name, "tap"], "{path}");
        }
        let edits = BTreeMap::from([(format!("input.{}.tap", segment("2.4G Mouse")), Value::Bool(true))]);
        assert!(to_toml(&edits).contains("[input.\"2.4G Mouse\"]\ntap = true"));
    }
}

#[cfg(test)]
mod change_tests {
    use serde_json::json;

    use super::*;

    fn over_nix(nix: &str) -> (Settings, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Settings::new(dir.path().to_owned());
        s.load();
        s.nix = Nix::of(nix);
        (s, dir)
    }

    #[test]
    fn picking_what_nix_says_drops_the_change() {
        let (mut s, _dir) = over_nix("[cursor]\nsize = 24\n");
        s.effective = json!({ "cursor": { "size": 24 } });
        assert!(s.set("cursor.size", json!(48)));
        s.effective = json!({ "cursor": { "size": 48 } });
        assert!(s.set("cursor.size", json!(24)));
        assert!(s.edits.is_empty(), "{:?}", s.edits);
        // and it shows before hecate has reloaded
        assert_eq!(s.value("cursor.size", &json!(0)), json!(24));
        assert!(!s.set("cursor.size", json!(24)));
    }

    #[test]
    fn what_nix_says_for_a_wider_key_is_not_kept_for_a_narrow_one() {
        let (mut s, _dir) = over_nix("[input.\"type:pointer\"]\nleft_handed = true\n");
        let paths = ["input.G Pro.left_handed", "input.type:pointer.left_handed"];
        assert!(!s.set_first(&paths, json!(true)));
        assert!(s.set_first(&paths, json!(false)));
        assert!(s.set_first(&paths, json!(true)));
        assert!(s.edits.is_empty(), "{:?}", s.edits);
        // unless a change of the wider key stands between the row and Nix
        s.set("input.type:pointer.left_handed", json!(false));
        s.set_first(&paths, json!(true));
        assert!(s.edits.contains_key("input.G Pro.left_handed"));
    }

    #[test]
    fn changes_that_belong_together_go_together() {
        let (mut s, _dir) = over_nix("[keyboard]\nlayout = \"us\"\nvariant = \"\"\n");
        let pair = |l: &str, v: &str| [("keyboard.layout", json!(l)), ("keyboard.variant", json!(v))];
        assert!(s.set_together(&pair("us", "dvorak")));
        assert_eq!(s.edits.len(), 2);
        assert!(s.set_together(&pair("us", "")));
        assert!(s.edits.is_empty(), "{:?}", s.edits);
    }

    #[test]
    fn a_table_is_written_as_toml() {
        let edits = BTreeMap::from([(
            "cursor.theme".to_owned(),
            json!({ "name": "haiiro", "sizes": [24, 32], "none": null }),
        )]);
        let text = to_toml(&edits);
        let back: toml::Value = toml::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
        assert_eq!(back["cursor"]["theme"]["sizes"][1].as_integer(), Some(32));
    }
}
