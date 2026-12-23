//! Settings › mouse (and touchpad), and Settings › tablet and touchscreen.
//!
//! The mouse page writes `[input."type:pointer"]`, `[input."type:touchpad"]`, `[gestures]` and,
//! for one device, `[input."<its name>"]`. The tablet page writes each device's screen and
//! calibration. All of it goes to hecate's `shell.toml` ([`super::slot`]).

pub(super) mod devices;
pub(super) mod edit;
mod tablet;

use haiiro_iced::iced::Task;
use serde_json::{Value, json};

use super::Settings;
use super::hecate;
use super::items::{Column, Entry, fmt_num, json_num};
use super::model::{Body, Group, HECATE_NOTE, Page};
use super::slot::{Slot, SlotId, Use};
use crate::config::schema::section;
use crate::core::panel::Ctx;
use devices::{Device, Kind};

pub use tablet::{Tablet, TabletMsg};

section! {
    /// The shell's own settings for these pages (`pointer`).
    pub struct Pointer {}
}

pub const PAGE: Page = Page {
    id: "mouse",
    group: Group::Hecate,
    keywords: "pointer touchpad acceleration scroll tap swipe left handed trackball",
    note: HECATE_NOTE,
    body: Body::Slot(SlotId::Pointer),
    hidden: false,
};

pub const TABLET: Page = Page {
    id: "tablet",
    group: Group::Hecate,
    keywords: "tablet touchscreen stylus pen mapping calibration",
    note: HECATE_NOTE,
    body: Body::Slot(SlotId::Tablet),
    hidden: false,
};

/// Why `on` stays on: nothing would be left to point with, or the keys would go too.
const ONLY_POINTER: &str = "The only thing here that moves the pointer.";
const TYPES_TOO: &str = "It types too, so switching it off would stop its keys.";

const MICE: &str = "type:pointer";
const PADS: &str = "type:touchpad";

const SPEED: &str = "pointer_speed";
const FINGERS: &str = "gestures.workspace_swipe_fingers";
const DISTANCE: &str = "gestures.workspace_swipe_distance";
const INVERT: &str = "gestures.workspace_swipe_invert";

/// One setting of a libinput device.
struct Field {
    key: &'static str,
    name: &'static str,
    desc: &'static str,
    kind: FieldKind,
}

enum FieldKind {
    /// On or off, with libinput's usual default.
    Switch(bool),
    /// (what is written, label); the first is the default.
    Choice(&'static [(&'static str, &'static str)]),
    /// -1 to 1.
    Speed,
    /// A multiple of what the device says.
    Factor,
}

const fn field(key: &'static str, name: &'static str, desc: &'static str, kind: FieldKind) -> Field {
    Field {
        key,
        name,
        desc,
        kind,
    }
}

const ENABLED: Field = field("enabled", "on", "", FieldKind::Switch(true));
const ACCEL: Field = field(
    "accel_profile",
    "acceleration",
    "",
    FieldKind::Choice(&[("adaptive", "adaptive"), ("flat", "flat")]),
);
const POINTER_SPEED: Field = field(SPEED, "speed", "-1 is slowest, 1 fastest.", FieldKind::Speed);
const SCROLL: Field = field("scroll_factor", "scroll speed", "", FieldKind::Factor);
const NATURAL: Field = field(
    "natural_scroll",
    "natural scrolling",
    "Content follows your fingers, as on a phone.",
    FieldKind::Switch(false),
);
const LEFT: Field = field(
    "left_handed",
    "left handed",
    "Swaps the left and right buttons.",
    FieldKind::Switch(false),
);
const MIDDLE: Field = field(
    "middle_emulation",
    "middle click with both",
    "Left and right together make a middle click.",
    FieldKind::Switch(false),
);

const MOUSE: [Field; 6] = [ACCEL, POINTER_SPEED, SCROLL, NATURAL, LEFT, MIDDLE];

const TOUCHPAD: [Field; 12] = [
    ENABLED,
    field("tap", "tap to click", "", FieldKind::Switch(false)),
    field(
        "tap_and_drag",
        "tap and drag",
        "Tap, then hold and move to drag.",
        FieldKind::Switch(true),
    ),
    field(
        "drag_lock",
        "drag lock",
        "Lifting for a moment doesn't drop what you drag.",
        FieldKind::Switch(false),
    ),
    field(
        "click_method",
        "right click by",
        "Pressing a corner, or with two fingers.",
        FieldKind::Choice(&[
            ("button_areas", "corner"),
            ("clickfinger", "fingers"),
            ("none", "off"),
        ]),
    ),
    field(
        "scroll_method",
        "scroll with",
        "",
        FieldKind::Choice(&[("two_finger", "two fingers"), ("edge", "edge"), ("none", "off")]),
    ),
    SCROLL,
    NATURAL,
    field(
        "disable_while_typing",
        "off while typing",
        "",
        FieldKind::Switch(true),
    ),
    ACCEL,
    POINTER_SPEED,
    LEFT,
];

/// The rows a device of its own kind can change for itself.
const ONE_MOUSE: [Field; 6] = [ENABLED, ACCEL, POINTER_SPEED, SCROLL, NATURAL, LEFT];

fn one_device(kind: Kind) -> Vec<&'static Field> {
    if kind == Kind::Touchpad {
        TOUCHPAD.iter().collect()
    } else {
        ONE_MOUSE.iter().collect()
    }
}

/// Whose settings a row changes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Scope {
    Mice,
    Touchpads,
    One(Device),
}

impl Scope {
    /// The `[input]` section it writes.
    fn section(&self) -> String {
        match self {
            Scope::Mice => MICE.into(),
            Scope::Touchpads => PADS.into(),
            Scope::One(d) => hecate::segment(&d.name),
        }
    }

    fn path(&self, key: &str) -> String {
        format!("input.{}.{key}", self.section())
    }

    /// Where its value comes from, first set wins: as `Config::input_for` merges them.
    fn chain(&self, key: &str) -> Vec<String> {
        let kind = match self {
            Scope::Mice | Scope::Touchpads => None,
            Scope::One(d) => Some(if d.kind == Kind::Touchpad { PADS } else { MICE }),
        };
        std::iter::once(self.path(key))
            .chain(kind.map(|k| format!("input.{k}.{key}")))
            .chain(std::iter::once(format!("input.*.{key}")))
            .collect()
    }

    fn value(&self, settings: &Settings, f: &Field) -> Value {
        let fallback = match f.kind {
            FieldKind::Switch(on) => json!(on),
            FieldKind::Choice(all) => json!(all[0].0),
            FieldKind::Speed => json!(0),
            FieldKind::Factor => json!(1),
        };
        edit::first(settings, &self.chain(f.key), fallback)
    }

    fn name(&self) -> &'static str {
        match self {
            Scope::Mice => "pointer",
            Scope::Touchpads => "touchpad",
            Scope::One(_) => "device",
        }
    }

    /// The row of one field. `keep_on` says why `on` cannot be switched off here.
    fn row(&self, settings: &Settings, f: &Field, keep_on: Option<&str>) -> Entry {
        let id = format!("mouse:{}:{}", self.name(), f.key);
        let key = format!("{}:{}", self.name(), f.key);
        let value = self.value(settings, f);
        let mut s = match f.kind {
            FieldKind::Switch(_) => edit::toggle(&id, f.name, &key, value == json!(true)),
            FieldKind::Choice(all) => {
                let labels: Vec<&str> = all.iter().map(|(_, l)| *l).collect();
                let at = all.iter().position(|(v, _)| value == json!(v)).unwrap_or(0);
                edit::segments(&id, f.name, &key, &labels, at)
            }
            FieldKind::Speed => edit::spin(&id, f.name, &key, fmt_num(value.as_f64().unwrap_or(0.0))),
            FieldKind::Factor => {
                let times = format!("×{}", fmt_num(value.as_f64().unwrap_or(1.0)));
                edit::spin(&id, f.name, &key, times)
            }
        };
        s.desc = f.desc.to_owned();
        if f.key == "enabled"
            && value == json!(true)
            && let Some(why) = keep_on
        {
            s.enabled = false;
            s.desc = why.into();
        }
        edit::row(settings, s, &self.chain(f.key))
    }

    fn rows(&self, settings: &Settings, fields: &[&Field], keep_on: Option<&str>, out: &mut Column) {
        for f in fields {
            out.push(self.row(settings, f, keep_on));
        }
        let prefix = self.path("");
        if settings.hecate.edits.keys().any(|k| k.starts_with(&prefix)) {
            out.push(edit::reset_row(
                &format!("mouse:reset:{}", self.name()),
                &format!("reset:{}", self.name()),
            ));
        }
    }
}

#[derive(Default)]
pub struct State {
    devices: Vec<Device>,
    /// The device whose own settings are shown, by name.
    selected: String,
    reload: edit::Reload,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Reload(edit::Msg),
}

impl State {
    fn pointers(&self) -> impl Iterator<Item = &Device> {
        self.devices
            .iter()
            .filter(|d| matches!(d.kind, Kind::Mouse | Kind::Touchpad))
    }

    fn selected(&self) -> Option<&Device> {
        self.pointers()
            .find(|d| d.name == self.selected)
            .or_else(|| self.pointers().next())
    }

    fn has_touchpad(&self, settings: &Settings) -> bool {
        self.devices.iter().any(|d| d.kind == Kind::Touchpad)
            || settings
                .hecate
                .edits
                .keys()
                .any(|k| k.starts_with("input.type:touchpad."))
    }

    /// Whether no other plugged-in pointer is on, besides those `which` covers.
    fn alone(&self, settings: &Settings, which: impl Fn(&Device) -> bool) -> bool {
        !self
            .pointers()
            .filter(|d| !which(d))
            .any(|d| Scope::One(d.clone()).value(settings, &ENABLED) == json!(true))
    }

    fn scope(&self, name: &str) -> Option<Scope> {
        match name {
            "pointer" => Some(Scope::Mice),
            "touchpad" => Some(Scope::Touchpads),
            "device" => self.selected().cloned().map(Scope::One),
            _ => None,
        }
    }

    fn put(&mut self, settings: &mut Settings, path: &str, value: Value) -> Task<Msg> {
        let changed = settings.hecate.set(path, value);
        self.reload.after(changed).map(Msg::Reload)
    }

    fn device_rows(&self, settings: &Settings) -> Column {
        let Some(device) = self.selected() else {
            return Vec::new();
        };
        let mut out = vec![Entry::Section("one device".into())];
        let s = edit::spin("mouse:which", "device", "which", device.name.clone());
        out.push(Entry::Setting(Box::new(edit::described(
            s,
            "What you change here is for this device only.",
        ))));
        let scope = Scope::One(device.clone());
        let keep_on = if device.keyboard {
            Some(TYPES_TOO)
        } else {
            self.alone(settings, |d| d == device).then_some(ONLY_POINTER)
        };
        scope.rows(settings, &one_device(device.kind), keep_on, &mut out);
        out
    }

    fn swipe_rows(&self, settings: &Settings) -> Column {
        let edited = |p: &str| settings.hecate.edits.contains_key(p);
        let mut out = vec![Entry::Section("swipes".into())];
        let fingers = edit::first(settings, &[FINGERS.into()], json!(3))
            .as_u64()
            .unwrap_or(3);
        let (labels, values) = finger_choices(fingers);
        let at = values.iter().position(|v| *v == fingers).unwrap_or(0);
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let s = edit::segments(
            "mouse:swipe:fingers",
            "workspace swipe",
            "swipe:fingers",
            &labels,
            at,
        );
        let s = edit::described(s, "Fingers of a sideways swipe that switches workspaces.");
        out.push(edit::row(settings, s, &edit::one(FINGERS)));
        let distance = edit::first(settings, &[DISTANCE.into()], json!(200))
            .as_f64()
            .unwrap_or(200.0);
        let s = edit::spin(
            "mouse:swipe:distance",
            "swipe length",
            "swipe:distance",
            fmt_num(distance),
        );
        let s = edit::described(s, "How far the fingers travel before it switches.");
        out.push(edit::row(settings, s, &edit::one(DISTANCE)));
        let invert = edit::first(settings, &[INVERT.into()], json!(false)) == json!(true);
        let s = edit::toggle(
            "mouse:swipe:invert",
            "swipe right for next",
            "swipe:invert",
            invert,
        );
        out.push(edit::row(settings, s, &edit::one(INVERT)));
        if [FINGERS, DISTANCE, INVERT].iter().any(|p| edited(p)) {
            out.push(edit::reset_row("mouse:reset:swipe", "reset:swipe"));
        }
        out
    }
}

/// off, 3, 4 and 5 fingers; a count the config has that is none of these stays.
fn finger_choices(current: u64) -> (Vec<String>, Vec<u64>) {
    let mut values = vec![0, 3, 4, 5];
    if !values.contains(&current) {
        values.push(current);
    }
    let labels = values
        .iter()
        .map(|v| if *v == 0 { "off".into() } else { v.to_string() })
        .collect();
    (labels, values)
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("mouse", "acceleration", "Adaptive or flat."),
        ("mouse", "speed", ""),
        ("mouse", "scroll speed", ""),
        ("mouse", "natural scrolling", ""),
        ("mouse", "left handed", ""),
        ("mouse", "middle click with both", ""),
        ("touchpad", "tap to click", ""),
        ("touchpad", "tap and drag", ""),
        ("touchpad", "drag lock", ""),
        ("touchpad", "right click by", "Corner or two fingers."),
        ("touchpad", "scroll with", "Two fingers or the edge."),
        ("touchpad", "off while typing", ""),
        ("swipes", "workspace swipe", "Fingers that switch workspaces."),
        ("one device", "device", "Settings for one mouse or touchpad."),
    ];

    fn columns(&self, settings: &Settings) -> Vec<Column> {
        let mut mouse = vec![Entry::Section("mouse".into())];
        Scope::Mice.rows(settings, &MOUSE.iter().collect::<Vec<_>>(), None, &mut mouse);
        let devices = self.device_rows(settings);
        if !self.has_touchpad(settings) {
            return vec![mouse, devices];
        }
        mouse.extend(devices);
        let mut pad = vec![Entry::Section("touchpad".into())];
        let types = self
            .devices
            .iter()
            .any(|d| d.kind == Kind::Touchpad && d.keyboard);
        let keep_on = if types {
            Some(TYPES_TOO)
        } else {
            self.alone(settings, |d| d.kind == Kind::Touchpad)
                .then_some(ONLY_POINTER)
        };
        Scope::Touchpads.rows(settings, &TOUCHPAD.iter().collect::<Vec<_>>(), keep_on, &mut pad);
        pad.extend(self.swipe_rows(settings));
        vec![mouse, pad]
    }

    fn used(&mut self, settings: &mut Settings, key: &str, what: Use, _ctx: &Ctx) -> Task<Msg> {
        if let ("which", Use::Step(dir, _)) = (key, &what) {
            let names: Vec<String> = self.pointers().map(|d| d.name.clone()).collect();
            let at = self
                .selected()
                .and_then(|d| names.iter().position(|n| *n == d.name))
                .unwrap_or(0);
            if let Some(n) = names.get(edit::step(at, *dir, names.len())) {
                self.selected = n.clone();
            }
            return Task::none();
        }
        if let Some(path) = edit::changed_at(key) {
            let changed = edit::drop_edits(settings, |p| p == path);
            return self.reload.after(changed).map(Msg::Reload);
        }
        let Some((scope, key)) = key.split_once(':') else {
            return Task::none();
        };
        match (scope, key, what) {
            ("reset", "swipe", Use::Press(_)) => {
                let changed = edit::drop_edits(settings, |p| [FINGERS, DISTANCE, INVERT].contains(&p));
                self.reload.after(changed).map(Msg::Reload)
            }
            ("reset", scope, Use::Press(_)) => {
                let Some(prefix) = self.scope(scope).map(|s| s.path("")) else {
                    return Task::none();
                };
                let changed = edit::drop_edits(settings, |p| p.starts_with(&prefix));
                self.reload.after(changed).map(Msg::Reload)
            }
            ("swipe", "fingers", Use::Pick(i)) => {
                let now = edit::first(settings, &[FINGERS.into()], json!(3))
                    .as_u64()
                    .unwrap_or(3);
                match finger_choices(now).1.get(i) {
                    Some(v) => self.put(settings, FINGERS, json!(v)),
                    None => Task::none(),
                }
            }
            ("swipe", "distance", Use::Step(dir, _)) => {
                let now = edit::first(settings, &[DISTANCE.into()], json!(200))
                    .as_f64()
                    .unwrap_or(200.0);
                let next = (now + f64::from(dir) * 25.0).clamp(50.0, 800.0);
                self.put(settings, DISTANCE, json_num(next))
            }
            ("swipe", "invert", Use::Toggle(on)) => self.put(settings, INVERT, json!(on)),
            (scope, key, what) => {
                let Some(scope) = self.scope(scope) else {
                    return Task::none();
                };
                let fields: Vec<&Field> = match &scope {
                    Scope::Mice => MOUSE.iter().collect(),
                    Scope::Touchpads => TOUCHPAD.iter().collect(),
                    Scope::One(d) => one_device(d.kind),
                };
                let Some(f) = fields.iter().find(|f| f.key == key) else {
                    return Task::none();
                };
                let value = match (&f.kind, what) {
                    (FieldKind::Switch(_), Use::Toggle(on)) => json!(on),
                    (FieldKind::Choice(all), Use::Pick(i)) => match all.get(i) {
                        Some((v, _)) => json!(v),
                        None => return Task::none(),
                    },
                    (FieldKind::Speed, Use::Step(dir, _)) => {
                        let now = scope.value(settings, f).as_f64().unwrap_or(0.0);
                        let next = (now + f64::from(dir) * 0.1).clamp(-1.0, 1.0);
                        json_num((next * 10.0).round() / 10.0)
                    }
                    (FieldKind::Factor, Use::Step(dir, _)) => {
                        let now = scope.value(settings, f).as_f64().unwrap_or(1.0);
                        json_num((now + f64::from(dir) * 0.25).clamp(0.25, 4.0))
                    }
                    _ => return Task::none(),
                };
                let changed = settings.hecate.set_first(&scope.chain(f.key), value);
                self.reload.after(changed).map(Msg::Reload)
            }
        }
    }

    fn update(&mut self, settings: &mut Settings, msg: Msg, _ctx: &Ctx) -> Task<Msg> {
        let Msg::Reload(m) = msg;
        self.reload.update(settings, m).map(Msg::Reload)
    }

    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<Msg> {
        self.devices = devices::list(&devices::root());
        Task::none()
    }
}

#[cfg(test)]
mod tests;
