//! The keybinds as people see them: one row per action with every set of keys it has, worked
//! out from hecate's bind layers and the edits made here. Also every change the editor makes:
//! each takes the edits and returns new ones, so a change can be checked before it is kept.
//!
//! The edits are the shell's own file (`~/.config/hecate/keybinds.toml`) and win over the
//! Nix config, which wins over the shell's set, which wins over hecate's own. An edit of
//! `"none"` takes a lower layer's keys away.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use hecate_ipc::{BindLayers, LayerBind};
use serde_json::{Map, Value};

use super::names::{self, Group};
use crate::panels::portal::chord;

/// The keys of a bind, however they are spelled: the same for `Mod+Q`, `mod+q`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Combo {
    mods: u8,
    key: String,
}

const CTRL: u8 = 1;
const SHIFT: u8 = 1 << 1;
const ALT: u8 = 1 << 2;
const SUPER: u8 = 1 << 3;
const MOD: u8 = 1 << 4;

fn modifier(word: &str) -> Option<u8> {
    Some(match word.to_ascii_lowercase().as_str() {
        "mod" => MOD,
        "super" | "logo" | "win" | "meta" => SUPER,
        "alt" => ALT,
        "ctrl" | "control" => CTRL,
        "shift" => SHIFT,
        _ => return None,
    })
}

impl Combo {
    pub fn parse(keys: &str) -> Combo {
        let mut mods = 0;
        let mut key = String::new();
        for part in keys.split('+').map(str::trim) {
            match modifier(part) {
                Some(m) => mods |= m,
                None => key = part.to_ascii_lowercase(),
            }
        }
        Combo { mods, key }
    }

    /// With `Mod` as the key it stands for: two binds with the same one fight over it.
    fn physical(&self, mod_key: u8) -> Combo {
        let mut c = self.clone();
        if c.mods & MOD != 0 {
            c.mods = (c.mods & !MOD) | mod_key;
        }
        c
    }

    /// Whether these keys type something, so a bind on them would take a letter from every
    /// window (hecate's own rule for apps' shortcuts).
    pub fn types(&self) -> bool {
        self.mods & (CTRL | ALT | SUPER | MOD) == 0 && !stands_alone(&self.key)
    }
}

fn stands_alone(key: &str) -> bool {
    match key {
        "pause" | "print" | "scroll_lock" => true,
        k if k.starts_with("xf86") => true,
        k => chord::stands_alone(&k.to_ascii_uppercase()),
    }
}

/// The keys as they are shown: `Mod+Shift+Q`.
pub fn pretty(keys: &str) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("Prior", "Page_Up"),
        ("Next", "Page_Down"),
        ("XF86AudioRaiseVolume", "volume up key"),
        ("XF86AudioLowerVolume", "volume down key"),
        ("XF86AudioMute", "mute key"),
        ("XF86AudioMicMute", "mic key"),
        ("XF86AudioPlay", "play key"),
        ("XF86AudioPause", "pause key"),
        ("XF86AudioNext", "next key"),
        ("XF86AudioPrev", "previous key"),
        ("XF86MonBrightnessUp", "brighter key"),
        ("XF86MonBrightnessDown", "darker key"),
        ("WheelScrollUp", "wheel up"),
        ("WheelScrollDown", "wheel down"),
        ("WheelScrollLeft", "wheel left"),
        ("WheelScrollRight", "wheel right"),
        ("BTN_LEFT", "drag"),
        ("BTN_RIGHT", "right drag"),
        ("BTN_MIDDLE", "middle drag"),
    ];
    let mut parts: Vec<String> = keys.split('+').map(str::to_owned).collect();
    if let Some(last) = parts.last_mut() {
        if let Some((_, name)) = NAMES.iter().find(|(k, _)| k == last) {
            *last = (*name).to_owned();
        } else if last.chars().count() == 1 {
            *last = last.to_uppercase();
        } else if let Some(rest) = last.strip_prefix("XF86") {
            *last = format!("{rest} key");
        }
    }
    parts.join("+")
}

/// What a bind does, the same however the config writes it: without its flags and
/// description, a program in the Nix store as its name, and a plain `spawn_sh` as a `spawn`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct What(String);

const FLAGS: &[&str] = &[
    "allow_when_locked",
    "allow_when_inhibited",
    "transparent",
    "layout_dependent",
    "repeat",
];
const SLOTS: &[&str] = &["on_press", "on_release", "tap"];

/// The bind that does nothing.
pub fn none() -> Value {
    Value::String("none".into())
}

pub fn is_none(value: &Value) -> bool {
    value == "none"
}

const STORE: &str = "/nix/store/";

/// `/nix/store/<hash>-kitty/bin/kitty` → `kitty`.
fn program(path: &str) -> &str {
    match path.strip_prefix(STORE) {
        Some(rest) => rest.rsplit('/').next().unwrap_or(path),
        None => path,
    }
}

/// A shell command with the programs it names cut the same way.
fn plain_cmd(cmd: &str) -> String {
    let words: Vec<&str> = cmd.split(' ').map(program).collect();
    words.join(" ")
}

/// Without the `null`s hecate writes for fields that aren't set (TOML has none).
fn without_nulls(value: &Value) -> Value {
    match value {
        Value::Object(o) => o
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| (k.clone(), without_nulls(v)))
            .collect::<Map<_, _>>()
            .into(),
        other => other.clone(),
    }
}

fn plain_action(action: &Value) -> Value {
    if let Some(argv) = action.get("spawn").and_then(Value::as_array) {
        let argv = argv.iter().enumerate().map(|(i, a)| match a.as_str() {
            Some(a) if i == 0 => Value::from(program(a)),
            _ => a.clone(),
        });
        return serde_json::json!({ "spawn": argv.collect::<Vec<_>>() });
    }
    if let Some(cmd) = action.get("spawn_sh").and_then(Value::as_str) {
        let cmd = plain_cmd(cmd);
        let special = |c: char| "|&;<>()$`\"'\\*?[]{}#~=\n".contains(c);
        if !cmd.contains(special) && !cmd.trim().is_empty() {
            let argv: Vec<&str> = cmd.split_whitespace().collect();
            return serde_json::json!({ "spawn": argv });
        }
        return serde_json::json!({ "spawn_sh": cmd });
    }
    without_nulls(action)
}

/// The value's one action, when it isn't one that is held.
fn action(value: &Value) -> Option<Value> {
    let Value::Object(o) = value else {
        return Some(value.clone());
    };
    if let Some(a) = o.get("action") {
        return Some(a.clone());
    }
    if o.keys().any(|k| SLOTS.contains(&k.as_str())) {
        return None;
    }
    let only: Map<String, Value> = o
        .iter()
        .filter(|(k, _)| !FLAGS.contains(&k.as_str()) && *k != "description")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Some(Value::Object(only))
}

impl What {
    pub fn of(value: &Value) -> What {
        if let Some(a) = action(value) {
            return What(sorted(&plain_action(&a)));
        }
        let held: BTreeMap<&str, String> = SLOTS
            .iter()
            .filter_map(|s| Some((*s, sorted(&plain_action(value.get(*s).filter(|v| !v.is_null())?)))))
            .collect();
        What(format!("held {held:?}"))
    }
}

/// JSON with its keys in order, whichever map serde uses.
fn sorted(v: &Value) -> String {
    match v {
        Value::Object(o) => {
            let fields: BTreeMap<&String, String> = o.iter().map(|(k, v)| (k, sorted(v))).collect();
            let fields: Vec<String> = fields
                .into_iter()
                .map(|(k, v)| format!("{}:{v}", Value::from(k.as_str())))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        other => other.to_string(),
    }
}

/// The shell shortcut a value runs (`settingsToggle`), pressed or held.
pub fn shortcut(value: &Value) -> Option<String> {
    let act = action(value).or_else(|| value.get("on_press").cloned())?;
    let act = plain_action(&act);
    let argv: Vec<&str> = act
        .get("spawn")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    match argv[..] {
        ["hecate-shell", "msg", "shortcut", "trigger" | "press", name] => Some(name.to_owned()),
        _ => None,
    }
}

/// Words for an action the table doesn't know.
pub fn words(value: &Value) -> String {
    if let Some(name) = shortcut(value) {
        let mut out = String::new();
        for c in name.trim_end_matches("Toggle").chars() {
            if c.is_uppercase() {
                out.push(' ');
            }
            out.extend(c.to_lowercase());
        }
        return out;
    }
    let act = action(value)
        .or_else(|| {
            SLOTS
                .iter()
                .find_map(|s| value.get(*s).filter(|v| !v.is_null()).cloned())
        })
        .unwrap_or_default();
    let act = plain_action(&act);
    if is_terminal(&act) {
        return format!("terminal ({})", act["spawn"][0].as_str().unwrap_or_default());
    }
    match &act {
        Value::String(s) => s.replace('_', " "),
        Value::Object(o) => o
            .iter()
            .map(|(k, v)| match (k.as_str(), v) {
                ("spawn", Value::Array(a)) => {
                    let a: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                    a.join(" ")
                }
                ("spawn_sh", Value::String(s)) => s.clone(),
                (k, Value::String(s)) => format!("{} {s}", k.replace('_', " ")),
                (k, v) => format!("{} {}", k.replace('_', " "), sorted(v)),
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => other.to_string(),
    }
}

/// A `spawn` of nothing but a terminal.
fn is_terminal(act: &Value) -> bool {
    const TERMINALS: &[&str] = &[
        "foot",
        "footclient",
        "kitty",
        "alacritty",
        "ghostty",
        "wezterm",
        "konsole",
        "gnome-terminal",
        "ptyxis",
        "kgx",
        "xterm",
        "hecate-seance",
    ];
    let Some(argv) = act.get("spawn").and_then(Value::as_array) else {
        return false;
    };
    let mut argv = argv.iter().filter_map(Value::as_str);
    argv.next().is_some_and(|p| TERMINALS.contains(&p.rsplit('/').next().unwrap_or(p)))
        // `kitty -e htop` opens htop
        && argv.all(|a| a.starts_with("--") && a != "--")
}

/// What always keeps a set of keys: the way back when something breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    Terminal,
    Settings,
    Session,
}

impl Kept {
    pub const ALL: [Kept; 3] = [Kept::Terminal, Kept::Settings, Kept::Session];

    pub fn of(value: &Value) -> Option<Kept> {
        match shortcut(value).as_deref() {
            Some("settingsToggle") => return Some(Kept::Settings),
            Some("sessionToggle") => return Some(Kept::Session),
            _ => {}
        }
        let act = plain_action(&action(value)?);
        (act == "terminal" || is_terminal(&act)).then_some(Kept::Terminal)
    }

    pub fn word(self) -> &'static str {
        match self {
            Kept::Terminal => "the terminal",
            Kept::Settings => "settings",
            Kept::Session => "the session menu",
        }
    }
}

/// Where a bind comes from, the lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Base,
    Shell,
    /// The Nix config, or a config file written by hand.
    Nix,
    /// Set here.
    Yours,
    /// Asked for by an app.
    App,
}

impl Layer {
    pub fn word(self) -> &'static str {
        match self {
            Layer::Base => "base",
            Layer::Shell => "shell",
            Layer::Nix | Layer::Yours => "yours",
            Layer::App => "app",
        }
    }
}

/// The binds made here: a set of keys as hecate spells it and what it does.
pub type Edits = BTreeMap<Combo, (String, Value)>;

/// One set of keys that does something.
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    pub combo: Combo,
    pub keys: String,
    pub value: Value,
    pub layer: Layer,
    /// Another bind has the same physical keys (`Super+V` next to `Mod+V`) and wins.
    pub beaten_by: Option<String>,
}

/// Why a row needs you.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// Its keys were given to something else here.
    NoKeys { keys: String, by: String },
    /// Something else has its keys and wins.
    Beaten { keys: String, by: String },
    /// Its program isn't there any more.
    Gone(String),
}

/// One action and its keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub what: What,
    pub name: String,
    pub group: Group,
    pub sets: Vec<Bound>,
    /// Its keys without the edits.
    pub defaults: Vec<Bound>,
    pub layer: Layer,
    pub trouble: Option<Trouble>,
    pub kept: Option<Kept>,
    /// It works while its key is held, which can't be read as a combination.
    pub held: bool,
    /// The actions this row stands for, when it is a run of them (workspaces 1 to 10).
    pub run: Vec<What>,
}

impl Row {
    /// Changed here: a set of keys of its own, or one taken away.
    pub fn changed(&self) -> bool {
        let same = |a: &[Bound], b: &[Bound]| {
            a.len() == b.len()
                && a.iter()
                    .all(|x| b.iter().any(|y| x.combo == y.combo && x.layer == y.layer))
        };
        self.layer != Layer::App && !same(&self.sets, &self.defaults)
    }

    /// Yours: set or changed here, or set in the Nix config.
    pub fn yours(&self) -> bool {
        self.layer == Layer::Nix || self.changed()
    }

    /// Its keys in one line.
    pub fn keys(&self) -> String {
        let sets: Vec<String> = self.sets.iter().map(|s| pretty(&s.keys)).collect();
        match (&self.run[..], &sets[..]) {
            ([_, ..], [first, .., last]) => {
                format!("{first} .. {}", last.rsplit('+').next().unwrap_or_default())
            }
            (_, []) => "no keys".into(),
            _ => sets.join(" , "),
        }
    }

    /// Whether every word of `query` is in its name, keys, group or layer.
    pub fn matches(&self, query: &str) -> bool {
        let hay = format!(
            "{} {} {} {}",
            self.name,
            self.keys(),
            self.group.word(),
            self.layer.word()
        )
        .to_lowercase();
        query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
    }
}

/// Who has a set of keys, for "find by key" and the "taken" prompt.
#[derive(Debug, Clone, PartialEq)]
pub struct Holder {
    pub name: String,
    pub keys: String,
    pub layer: Layer,
    /// The keys do this; the others asked for them but lose.
    pub wins: bool,
    pub kept: Option<Kept>,
    pub what: What,
}

#[derive(Debug, Clone)]
struct Entry {
    combo: Combo,
    keys: String,
    value: Value,
}

#[derive(Debug, Clone)]
struct AppKeys {
    combo: Combo,
    keys: String,
    name: String,
    value: Value,
}

/// Whether a program is there: an absolute path, or a name the session finds.
#[derive(Clone)]
struct Exists(Arc<dyn Fn(&str) -> bool + Send + Sync>);

impl Default for Exists {
    fn default() -> Self {
        Exists(Arc::new(|_| true))
    }
}

impl std::fmt::Debug for Exists {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Exists")
    }
}

/// hecate's layers without the edits made here.
#[derive(Debug, Clone, Default)]
pub struct Layers {
    /// What `Mod` stands for.
    mod_key: u8,
    /// Base, shell, Nix.
    lower: Vec<(Layer, Vec<Entry>)>,
    apps: Vec<AppKeys>,
    pub mouse: Vec<(String, Value)>,
    /// The config layer as hecate has it, edits included.
    in_force: BTreeMap<Combo, Value>,
    /// Programs a bind names by path that aren't there.
    gone: BTreeSet<String>,
    exists: Exists,
}

fn entries(binds: &[LayerBind], source: &str) -> Vec<Entry> {
    binds
        .iter()
        .filter(|b| b.source == source)
        .map(|b| Entry {
            combo: Combo::parse(&b.key),
            keys: b.key.clone(),
            value: {
                let mut v = without_nulls(&b.action);
                if let (Some(d), Some(o)) = (&b.description, v.as_object_mut()) {
                    o.insert("description".into(), d.as_str().into());
                }
                v
            },
        })
        .collect()
}

impl Layers {
    /// `now` is hecate's `bind_layers`, `without` the same as if the edits weren't there
    /// (`None` when hecate couldn't say), `app_name` the name of a shortcut's owner.
    pub fn new(
        now: &BindLayers,
        without: Option<&BindLayers>,
        edits: &Edits,
        app_name: impl Fn(&str, &str) -> Option<String>,
        exists: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Layers {
        let config = entries(&now.layers, "config");
        let nix = match without {
            Some(w) => entries(&w.layers, "config"),
            // what we didn't write is the Nix config's
            None => config
                .iter()
                .filter(|e| !edits.contains_key(&e.combo))
                .cloned()
                .collect(),
        };
        let apps = now.layers.iter().filter(|b| b.source == "client").map(|b| {
            let s = &b.action["shortcut"];
            let (owner, id) = (s["owner"].as_str().unwrap_or(""), s["id"].as_str().unwrap_or(""));
            let does = b.description.clone().unwrap_or_else(|| id.to_owned());
            AppKeys {
                combo: Combo::parse(&b.key),
                keys: b.key.clone(),
                name: match app_name(owner, id) {
                    Some(app) => format!("{}: {}", app.to_lowercase(), does.to_lowercase()),
                    None => does.to_lowercase(),
                },
                value: b.action.clone(),
            }
        });
        let gone = now
            .layers
            .iter()
            .filter_map(|b| program_path(&b.action))
            .filter(|p| !exists(p))
            .collect();
        Layers {
            mod_key: modifier(&now.mod_key).unwrap_or(SUPER),
            lower: vec![
                (Layer::Base, entries(&now.layers, "base")),
                (Layer::Shell, entries(&now.layers, "shell")),
                (Layer::Nix, nix),
            ],
            apps: apps.collect(),
            mouse: now
                .mouse
                .iter()
                .filter(|b| b.active)
                .map(|b| (b.key.clone(), b.action.clone()))
                .collect(),
            in_force: config.into_iter().map(|e| (e.combo, e.value)).collect(),
            gone,
            exists: Exists(Arc::new(exists)),
        }
    }

    /// What a bind runs that has no name outside the Nix store. The file the edits go to
    /// outlives updates and can't hold a store path, so such a bind can't be written to it.
    pub fn store_only(&self, value: &Value) -> Option<String> {
        store_only(value, &*self.exists.0)
    }

    /// What the keys do without the edits, `none` included.
    fn under(&self, combo: &Combo) -> Option<(Layer, &Entry)> {
        self.lower.iter().rev().find_map(|(layer, entries)| {
            let e = entries.iter().rev().find(|e| e.combo == *combo)?;
            Some((*layer, e))
        })
    }

    /// Every set of keys that does something, with `edits` on top.
    pub fn bound(&self, edits: &Edits) -> Vec<Bound> {
        let mut all: BTreeMap<Combo, (Layer, String, Value)> = BTreeMap::new();
        for (layer, entries) in &self.lower {
            for e in entries {
                all.insert(e.combo.clone(), (*layer, e.keys.clone(), e.value.clone()));
            }
        }
        for (combo, (keys, value)) in edits {
            all.insert(combo.clone(), (Layer::Yours, keys.clone(), value.clone()));
        }
        let mut bound: Vec<Bound> = all
            .into_iter()
            .filter(|(_, (_, _, value))| !is_none(value))
            .map(|(combo, (layer, keys, value))| Bound {
                combo,
                keys,
                value,
                layer,
                beaten_by: None,
            })
            .collect();
        // hecate goes through them by name and takes the first that fits
        bound.sort_by(|a, b| a.keys.cmp(&b.keys));
        let mut taken: BTreeMap<Combo, String> = BTreeMap::new();
        for b in &mut bound {
            let physical = b.combo.physical(self.mod_key);
            match taken.get(&physical) {
                Some(first) => b.beaten_by = Some(first.clone()),
                None => {
                    taken.insert(physical, name_of(&b.value));
                }
            }
        }
        bound
    }

    /// The list, in the page's order. `open` holds the runs shown one by one.
    pub fn rows(&self, edits: &Edits, open: &BTreeSet<What>) -> Vec<Row> {
        let now = self.bound(edits);
        let before = self.bound(&Edits::new());
        let mut whats: Vec<What> = Vec::new();
        for b in now.iter().chain(&before) {
            let what = What::of(&b.value);
            if !whats.contains(&what) {
                whats.push(what);
            }
        }
        let mut rows: Vec<Row> = whats
            .into_iter()
            .filter(|w| !plumbing(w))
            .map(|what| self.row(what, &now, &before, edits))
            .collect();
        rows.extend(self.apps.iter().map(|a| self.app_row(a, &now)));
        rows.sort_by_cached_key(|r| {
            let place = names::find(&r.what).map_or(usize::MAX, |(i, _)| i);
            (r.group, place, r.name.clone())
        });
        for (first, name) in RUNS {
            fold_run(&mut rows, first, name, open);
        }
        rows
    }

    fn row(&self, what: What, now: &[Bound], before: &[Bound], edits: &Edits) -> Row {
        let own = |all: &[Bound]| -> Vec<Bound> {
            let mut own: Vec<Bound> = all
                .iter()
                .filter(|b| What::of(&b.value) == what)
                .cloned()
                .collect();
            // the keyboard's own media keys after the ones you press
            own.sort_by_key(|b| (b.combo.key.starts_with("xf86"), b.combo.key.starts_with("wheel")));
            own
        };
        let sets = own(now);
        let defaults = own(before);
        let shown = sets.iter().chain(&defaults).max_by_key(|b| b.layer);
        let value = shown.map(|b| b.value.clone()).unwrap_or_default();
        let layer = shown.map_or(Layer::Base, |b| b.layer);
        let table = names::find(&what).map(|(_, n)| n);
        let name = name_of(&value);
        let taken = defaults.iter().find_map(|d| {
            let (_, v) = edits.get(&d.combo).filter(|(_, v)| !is_none(v))?;
            Some(Trouble::NoKeys {
                keys: d.keys.clone(),
                by: name_of(v),
            })
        });
        let beaten = sets.iter().find_map(|s| {
            Some(Trouble::Beaten {
                keys: s.keys.clone(),
                by: s.beaten_by.clone()?,
            })
        });
        let gone = sets
            .iter()
            .find_map(|s| program_path(&s.value).filter(|p| self.gone.contains(p)))
            .map(Trouble::Gone);
        Row {
            group: match table {
                Some(n) => n.group,
                None if Kept::of(&value).is_some() => Group::Session,
                None if layer >= Layer::Nix => Group::Yours,
                None => Group::Shell,
            },
            kept: Kept::of(&value),
            held: action(&value).is_none(),
            trouble: if sets.is_empty() { taken } else { beaten.or(gone) },
            what,
            name,
            sets,
            defaults,
            layer,
            run: Vec::new(),
        }
    }

    fn app_row(&self, app: &AppKeys, now: &[Bound]) -> Row {
        let physical = app.combo.physical(self.mod_key);
        let winner = now.iter().find(|b| b.combo.physical(self.mod_key) == physical);
        let set = Bound {
            combo: app.combo.clone(),
            keys: app.keys.clone(),
            value: app.value.clone(),
            layer: Layer::App,
            beaten_by: winner.map(|w| name_of(&w.value)),
        };
        Row {
            what: What::of(&app.value),
            name: app.name.clone(),
            group: Group::Apps,
            trouble: set.beaten_by.clone().map(|by| Trouble::Beaten {
                keys: app.keys.clone(),
                by,
            }),
            sets: vec![set.clone()],
            defaults: vec![set],
            layer: Layer::App,
            kept: None,
            held: false,
            run: Vec::new(),
        }
    }

    /// Everything that is on these keys, what they do first.
    pub fn holders(&self, edits: &Edits, keys: &str) -> Vec<Holder> {
        let physical = Combo::parse(keys).physical(self.mod_key);
        let on = |c: &Combo| c.physical(self.mod_key) == physical;
        let now = self.bound(edits);
        let mut out: Vec<Holder> = Vec::new();
        let mut add = |keys: &str, value: &Value, layer: Layer, name: String, wins: bool| {
            let what = What::of(value);
            if !out.iter().any(|h| h.what == what) {
                out.push(Holder {
                    name,
                    keys: keys.to_owned(),
                    layer,
                    wins,
                    kept: Kept::of(value),
                    what,
                });
            }
        };
        for b in now.iter().filter(|b| on(&b.combo)) {
            add(
                &b.keys,
                &b.value,
                b.layer,
                name_of(&b.value),
                b.beaten_by.is_none(),
            );
        }
        for a in self.apps.iter().filter(|a| on(&a.combo)) {
            let free = !now.iter().any(|b| on(&b.combo));
            add(&a.keys, &a.value, Layer::App, a.name.clone(), free);
        }
        for (layer, entries) in self.lower.iter().rev() {
            for e in entries.iter().filter(|e| on(&e.combo) && !is_none(&e.value)) {
                add(&e.keys, &e.value, *layer, name_of(&e.value), false);
            }
        }
        out
    }

    /// Put `value` on `keys`. When the layers below do just that already, no edit is needed.
    fn put(&self, edits: &mut Edits, keys: &str, value: Value) {
        let combo = Combo::parse(keys);
        if self
            .under(&combo)
            .is_some_and(|(_, e)| What::of(&e.value) == What::of(&value))
        {
            edits.remove(&combo);
        } else {
            edits.insert(combo, (keys.to_owned(), value));
        }
    }

    /// Bind nothing to `keys`.
    fn free(&self, edits: &mut Edits, keys: &str) {
        let combo = Combo::parse(keys);
        edits.remove(&combo);
        if self.under(&combo).is_some_and(|(_, e)| !is_none(&e.value)) {
            edits.insert(combo, (keys.to_owned(), none()));
        }
    }

    /// Give an action `keys`, in place of `old` or besides what it has. Whatever had them
    /// loses them.
    pub fn give(&self, edits: &Edits, value: &Value, old: Option<&str>, keys: &str) -> Result<Edits, Kept> {
        let mut next = edits.clone();
        if let Some(old) = old
            && Combo::parse(old) != Combo::parse(keys)
        {
            self.free(&mut next, old);
        }
        // the same keys spelled the other way (`Super+V` for `Mod+V`) would still win or lose
        // by name
        let physical = Combo::parse(keys).physical(self.mod_key);
        for b in self.bound(&next) {
            if b.combo != Combo::parse(keys) && b.combo.physical(self.mod_key) == physical {
                self.free(&mut next, &b.keys);
            }
        }
        self.put(&mut next, keys, portable(value));
        self.keeps(edits, next)
    }

    /// Take one set of keys away.
    pub fn take_away(&self, edits: &Edits, keys: &str) -> Result<Edits, Kept> {
        let mut next = edits.clone();
        self.free(&mut next, keys);
        self.keeps(edits, next)
    }

    /// An action's keys as they are without the edits.
    pub fn reset(&self, edits: &Edits, row: &Row) -> Result<Edits, Kept> {
        let mine = |w: &What| *w == row.what || row.run.contains(w);
        let mut next = edits.clone();
        next.retain(|_, (_, v)| !mine(&What::of(v)));
        for d in &row.defaults {
            next.remove(&d.combo);
        }
        self.keeps(edits, next)
    }

    /// What [`Layers::reset`] would take keys from: the default keys that do something else
    /// now.
    pub fn in_the_way(&self, edits: &Edits, row: &Row) -> Option<(String, String)> {
        row.defaults.iter().find_map(|d| {
            let (keys, v) = edits.get(&d.combo).filter(|(_, v)| !is_none(v))?;
            let own = What::of(v) == What::of(&d.value);
            (!own).then(|| (keys.clone(), name_of(v)))
        })
    }

    /// `next`, unless it takes the last keys of something that keeps a set.
    fn keeps(&self, before: &Edits, next: Edits) -> Result<Edits, Kept> {
        let (had, has) = (self.bound(before), self.bound(&next));
        let live = |all: &[Bound], k: Kept| {
            all.iter()
                .filter(|b| b.beaten_by.is_none() && Kept::of(&b.value) == Some(k))
                // keys that start nothing are no way back
                .any(|b| program_path(&b.value).is_none_or(|p| !self.gone.contains(&p)))
        };
        match Kept::ALL.into_iter().find(|k| live(&had, *k) && !live(&has, *k)) {
            Some(lost) => Err(lost),
            None => Ok(next),
        }
    }

    /// Edits hecate doesn't follow, because a config file read after ours sets the
    /// same keys.
    pub fn overruled(&self, edits: &Edits) -> Vec<String> {
        edits
            .iter()
            .filter(|(combo, (_, value))| {
                self.in_force
                    .get(combo)
                    .is_none_or(|v| What::of(v) != What::of(value))
            })
            .map(|(_, (keys, _))| pretty(keys))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.lower.iter().all(|(_, e)| e.is_empty())
    }
}

/// Pieces of the window switcher that its own keys drive.
fn plumbing(what: &What) -> bool {
    what.0.contains("alt-tab-commit")
}

/// The name a bind goes by: the config's own words for it, the table's, else what it runs.
pub fn name_of(value: &Value) -> String {
    if let Some(d) = value.get("description").and_then(Value::as_str) {
        return d.to_lowercase();
    }
    let what = What::of(value);
    if let Some((_, n)) = names::find(&what) {
        return n.name.to_owned();
    }
    // held or pressed, a shortcut of the shell's is the same thing
    if let Some(id) = shortcut(value)
        && let Some((_, n)) = names::find(&What::of(&names::shortcut_value(&id)))
    {
        return n.name.to_owned();
    }
    words(value)
}

/// The absolute path of the program a bind runs.
fn program_path(value: &Value) -> Option<String> {
    let act = action(value).or_else(|| value.get("on_press").cloned())?;
    let argv0 = act.get("spawn")?.get(0)?.as_str()?;
    argv0.starts_with('/').then(|| argv0.to_owned())
}

/// The first thing a bind runs that [`portable`] can't write: a program without a name the
/// session finds, or a store path that isn't the program itself.
fn store_only(value: &Value, exists: &dyn Fn(&str) -> bool) -> Option<String> {
    let o = value.as_object()?;
    let lost = |w: &&str| w.contains(STORE) && !(w.starts_with(STORE) && exists(program(w)));
    let argv = o.get("spawn").and_then(Value::as_array);
    let mut argv = argv.into_iter().flatten().filter_map(Value::as_str);
    let cmd = o.get("spawn_sh").and_then(Value::as_str).unwrap_or_default();
    argv.next()
        .filter(lost)
        .or_else(|| argv.find(|a| a.contains(STORE)))
        .or_else(|| cmd.split(' ').find(lost))
        .map(|w| w.rsplit('/').next().unwrap_or(w).to_owned())
        .or_else(|| {
            ["action", "on_press", "on_release", "tap"]
                .iter()
                .find_map(|slot| store_only(o.get(*slot)?, exists))
        })
}

/// The value as it can be written to a file that outlives an update: a program in the Nix
/// store by its name, which the next generation still has.
fn portable(value: &Value) -> Value {
    fn walk(v: &mut Value) {
        let Some(o) = v.as_object_mut() else {
            return;
        };
        if let Some(argv0) = o.get_mut("spawn").and_then(|s| s.get_mut(0))
            && let Some(p) = argv0.as_str()
        {
            *argv0 = program(p).into();
        }
        for slot in ["action", "on_press", "on_release", "tap"] {
            if let Some(inner) = o.get_mut(slot) {
                walk(inner);
            }
        }
        if let Some(Value::String(cmd)) = o.get_mut("spawn_sh") {
            *cmd = plain_cmd(cmd);
        }
    }
    let mut v = without_nulls(value);
    walk(&mut v);
    v
}

/// Runs of ten actions on the digits, each shown as one row until it is opened.
const RUNS: &[(&str, &str)] = &[
    ("workspace", "go to workspace 1 to 10"),
    ("move_to_workspace", "move the window to workspace"),
];

fn fold_run(rows: &mut Vec<Row>, action: &str, name: &str, open: &BTreeSet<What>) {
    let members: Vec<What> = (1..=10)
        .map(|n| What::of(&serde_json::json!({ action: n })))
        .collect();
    if open.contains(&members[0]) {
        return;
    }
    let at: Vec<usize> = members
        .iter()
        .filter_map(|w| rows.iter().position(|r| r.what == *w))
        .collect();
    let whole = at.len() == members.len()
        && at.iter().enumerate().all(|(n, i)| {
            let (r, first) = (&rows[*i], &rows[at[0]]);
            let digit = ((n + 1) % 10).to_string();
            r.trouble.is_none()
                && r.sets.len() == 1
                && r.sets[0].combo.key == digit
                && r.sets[0].combo.mods == first.sets[0].combo.mods
                && r.layer == first.layer
        });
    if !whole {
        return;
    }
    let run = Row {
        name: name.to_owned(),
        sets: at.iter().flat_map(|i| rows[*i].sets.clone()).collect(),
        defaults: at.iter().flat_map(|i| rows[*i].defaults.clone()).collect(),
        run: members.clone(),
        ..rows[at[0]].clone()
    };
    rows.retain(|r| !members.contains(&r.what));
    rows.insert(at[0].min(rows.len()), run);
}
