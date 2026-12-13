//! What a settings page shows right now: its rows as resolved values (a toggle is on or off, a
//! number has its words), built from [`super::model`]'s data, the config, hecate's settings,
//! the displays and the calendar accounts.

use haiiro_iced::Ink;
use serde_json::{Value, json};

use super::calendars as cal;
use super::model::{self, Act, Body, Fb, Info, Item, Kind, Num, Page, Row, Src, Values, When};
use super::{Form, FormKind, Settings};
use crate::config::schema::ScreenRecord;
use crate::services::recorder;

/// What a row writes when it changes.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    None,
    /// A dotted key of the shell's config.
    Cfg(String),
    /// A path in hecate's settings.
    Hecate(String),
    Alias(String),
    NewAlias,
    /// `race` (false) or `class` (true).
    Profile(bool),
    Monitor,
    /// The mode of a display.
    Mode(String),
    /// The position of a display.
    Position(String),
    Act(Act),
    CalEdit(String),
    CalRemove(String),
    CalShown(String, String),
    CalField(Field),
    CalStart(FormKind),
    CalSubmit,
    CalCancel,
    CalTarget,
    /// Settings › gamepad: a bind's action (its key in `gamepad.binds`).
    PadBind(String),
    /// The remap buttons: one per bind, then "new".
    PadRemap,
    /// A pick of `gamepad.menu` or `gamepad.square`, by position.
    PadList(&'static str, usize),
    PadMenuAdd,
    /// `gamepad.games` or `gamepad.ignore`, comma-separated.
    PadCsv(&'static str),
    /// Settings › gamepad › buttons: learn this button (its name) from the next press.
    PadLearn(String),
    /// Forget the pad's own button map.
    PadMapReset,
    /// Settings › shortcuts: a program's (app id, shortcut id): change, unbind.
    Shortcut(String, String),
    /// Settings › shortcuts: forget what a program was given.
    ShortcutForget(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Url,
    User,
    Password,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Btn {
    pub label: String,
    pub ink: Ink,
    pub enabled: bool,
}

pub fn btn(label: &str, ink: Ink) -> Btn {
    Btn {
        label: label.to_owned(),
        ink,
        enabled: true,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    Toggle {
        on: bool,
        on_text: String,
        off_text: String,
    },
    Segments {
        labels: Vec<String>,
        selected: usize,
    },
    /// `‹ value ›` stepped by [`Setting::step`].
    Spin {
        text: String,
    },
    /// Two spins side by side (a display's position).
    Pair {
        a: String,
        b: String,
    },
    Text {
        value: String,
        placeholder: String,
        columns: usize,
        secret: bool,
        clear: bool,
    },
    Buttons {
        lead: Option<(String, Ink)>,
        buttons: Vec<Btn>,
    },
    Info {
        text: String,
    },
    Chip {
        on: bool,
        text: String,
    },
}

/// One row of a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub id: String,
    pub name: String,
    /// The name in colours (an account's kind), when it has them.
    pub name_segs: Vec<(String, Ink)>,
    pub desc: String,
    pub desc_ink: Ink,
    pub enabled: bool,
    pub ctl: Control,
    pub op: Op,
    /// The stepping of a [`Control::Spin`]: (from, to, step), in the units of the spin.
    pub range: Option<(f64, f64, f64)>,
    /// What each segment writes.
    pub values: Vec<Value>,
    pub num: Option<Num>,
    pub fallback: Value,
}

impl Setting {
    pub(super) fn new(id: String, name: &str, ctl: Control, op: Op) -> Setting {
        Setting {
            id,
            name: name.to_owned(),
            name_segs: Vec::new(),
            desc: String::new(),
            desc_ink: Ink::Subtle,
            enabled: true,
            ctl,
            op,
            range: None,
            values: Vec::new(),
            num: None,
            fallback: Value::Null,
        }
    }

    /// Whether ↑ ↓ stop on it: a control to work, and not switched off.
    pub fn focusable(&self) -> bool {
        self.enabled && !matches!(self.ctl, Control::Info { .. })
    }

    /// Text fields are typed into.
    pub fn is_text(&self) -> bool {
        matches!(self.ctl, Control::Text { .. })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Section(String),
    Note {
        text: String,
        ink: Ink,
        code: bool,
    },
    Setting(Box<Setting>),
    /// A row of buttons that are not part of the ↑ ↓ walk (mouse only, as in the QML).
    Actions(Vec<(Btn, Op)>),
}

pub type Column = Vec<Entry>;

/// `1000` for `1000.0`, `0.25` for `0.25`: the way JS prints a number.
pub fn fmt_num(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r.fract() == 0.0 {
        format!("{}", r as i64)
    } else {
        let s = format!("{r:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// A number as the JSON value the config keeps: whole numbers are integers.
pub fn json_num(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

impl Settings {
    /// A row is on unless one of its conditions fails.
    pub fn holds(&self, when: &[When]) -> bool {
        when.iter().all(|w| match *w {
            When::On(k) => truthy(&self.get(k)),
            When::Off(k) => !truthy(&self.get(k)),
            When::Is(k, s) => self.get(k).as_str() == Some(s),
            When::Not(k, s) => self.get(k).as_str() != Some(s),
            When::Cakeos => self.cakeos_installed,
            When::AppleId => !self.apple_id().is_empty(),
        })
    }

    /// The Apple ID: its own setting, else the first iCloud calendar's.
    pub fn apple_id(&self) -> String {
        let own = self.get("apple.appleId");
        match own.as_str() {
            Some(s) if !s.is_empty() => s.to_owned(),
            _ => self
                .accounts
                .iter()
                .find(|a| a.kind == "icloud")
                .map(|a| a.user.clone())
                .unwrap_or_default(),
        }
    }

    fn num_setting(&self, id: String, row: &Row, n: Num, current: &Value, op: Op, fb: Value) -> Setting {
        let shown = current.as_f64().unwrap_or(0.0) / n.divisor;
        let text = if !n.zero.is_empty() && (shown - n.from).abs() < 1e-9 {
            n.zero.to_owned()
        } else {
            format!("{}{}", fmt_num(shown), n.suffix)
        };
        let mut s = Setting::new(id, row.name, Control::Spin { text }, op);
        s.range = Some((n.from, n.to, n.step));
        s.num = Some(n);
        s.fallback = fb;
        s
    }

    /// One fixed row of the model, resolved.
    fn row_setting(&self, row: &Row, index: usize) -> Setting {
        let (current, op, fb) = match row.src {
            Src::Config(key) => (self.get(key), Op::Cfg(key.to_owned()), Value::Null),
            Src::Hecate(key, fb) => (
                self.hecate.value(key, &fb.value()),
                Op::Hecate(key.to_owned()),
                fb.value(),
            ),
            Src::Own => (Value::Null, Op::None, Value::Null),
        };
        let id = match row.src {
            Src::Config(k) => format!("cfg:{k}"),
            Src::Hecate(k, _) => format!("hecate:{k}"),
            Src::Own => format!("own:{}:{index}", row.name),
        };
        let mut s = match row.kind {
            Kind::Toggle { on, off, inverted } => {
                let checked = truthy(&current) != inverted;
                Setting::new(
                    id,
                    row.name,
                    Control::Toggle {
                        on: checked,
                        on_text: on.to_owned(),
                        off_text: off.to_owned(),
                    },
                    op,
                )
            }
            Kind::Choice { values, labels } => {
                let mut s = Setting::new(
                    id,
                    row.name,
                    Control::Segments {
                        labels: labels.iter().map(|l| (*l).to_owned()).collect(),
                        selected: values.index(&current),
                    },
                    op,
                );
                s.values = (0..values.len()).filter_map(|i| values.get(i)).collect();
                s
            }
            Kind::Number(n) => self.num_setting(id, row, n, &current, op, fb),
            Kind::Text {
                placeholder,
                columns,
                secret,
            } => {
                let placeholder = if row.src == Src::Config("profile.displayName") {
                    self.info.username.clone()
                } else if row.src == Src::Config("apple.appleId") {
                    let own = self.apple_id();
                    if own.is_empty() {
                        placeholder.to_owned()
                    } else {
                        own
                    }
                } else if row.src == Src::Config("screenRecord.savePath") {
                    tilde(&hecate_memento_model::default_recordings_dir())
                } else if row.src == Src::Config("screenRecord.clipsPath") {
                    tilde(&hecate_memento_model::default_clips_dir())
                } else {
                    placeholder.to_owned()
                };
                Setting::new(
                    id,
                    row.name,
                    Control::Text {
                        value: current.as_str().unwrap_or_default().to_owned(),
                        placeholder,
                        columns,
                        secret,
                        clear: false,
                    },
                    op,
                )
            }
            Kind::Buttons { buttons, act } => {
                let mut b: Vec<Btn> = buttons.iter().map(|(l, i)| btn(l, *i)).collect();
                if act == Act::Updater {
                    let behind = self.behind();
                    if behind > 0
                        && let Some(first) = b.first_mut()
                    {
                        first.label = "open updater".into();
                        first.ink = Ink::C3;
                    }
                }
                Setting::new(
                    id,
                    row.name,
                    Control::Buttons {
                        lead: None,
                        buttons: b,
                    },
                    Op::Act(act),
                )
            }
            Kind::Info(what) => Setting::new(
                id,
                row.name,
                Control::Info {
                    text: self.info_text(what),
                },
                Op::None,
            ),
            // the page expands these itself
            Kind::Aliases | Kind::NewAlias | Kind::Profile { .. } | Kind::WidgetsMonitor => {
                Setting::new(id, row.name, Control::Info { text: String::new() }, Op::None)
            }
        };
        s.desc = row.desc.to_owned();
        if row.src == Src::Config("screenRecord.quality") {
            s.desc = self.recording_rate();
        }
        if matches!(
            row.kind,
            Kind::Buttons {
                act: Act::AppleSignIn,
                ..
            }
        ) {
            // the description follows the Photos and Drive state, which this shell can't see
        }
        if matches!(
            row.kind,
            Kind::Buttons {
                act: Act::Updater,
                ..
            }
        ) {
            s.desc = if !self.cakeos_installed {
                "No system updater here.".into()
            } else if self.behind() > 0 {
                format!("{} new changes upstream.", self.behind())
            } else {
                "Up to date.".into()
            };
        }
        s.enabled = self.holds(row.when);
        s
    }

    /// How many commits CakeOS is behind upstream.
    pub fn behind(&self) -> i64 {
        self.cakeos
            .as_ref()
            .and_then(|s| s.get("behind"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    }

    pub fn info_text(&self, what: Info) -> String {
        let i = &self.info;
        let c = self.cakeos.as_ref();
        let s = |k: &str| {
            c.and_then(|c| c.get(k))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match what {
            Info::Host => i.hostname.clone(),
            Info::Os => i.distro.clone(),
            Info::Kernel => i.kernel.clone(),
            Info::Cpu => i.cpu.clone(),
            Info::Gpu => i.gpu.clone(),
            Info::Memory => i.memory.clone(),
            Info::Packages => i.packages.clone(),
            Info::Installed => i.install_age.clone(),
            Info::Branch => s("branch"),
            Info::Revision => s("installed").chars().take(7).collect(),
            Info::ReplayMemory => {
                let cfg = self.screen_record();
                let (w, h) = self.largest_screen();
                let now = recorder::options::replay_estimate(&cfg, w, h);
                let mut longest = cfg.clone();
                longest.replay.seconds = i64::from(hecate_memento_model::REPLAY_MAX);
                let most = recorder::options::replay_estimate(&longest, w, h);
                format!(
                    "about {} at this length, codec and quality · 10 min would be {}",
                    hecate_memento_model::human_bytes(now),
                    hecate_memento_model::human_bytes(most)
                )
            }
        }
    }

    /// Settings › recording as the page has it now, edits included.
    pub fn screen_record(&self) -> ScreenRecord {
        let mut v = self.get("screenRecord");
        for key in [
            "container",
            "codec",
            "quality",
            "frameRate",
            "pointer",
            "systemAudio",
            "microphone",
            "replay.enable",
            "replay.seconds",
        ] {
            let full = format!("screenRecord.{key}");
            let now = self.get(&full);
            if now.is_null() {
                continue;
            }
            let mut at = &mut v;
            let parts: Vec<&str> = key.split('.').collect();
            for part in &parts[..parts.len() - 1] {
                at = &mut at[*part];
            }
            at[parts[parts.len() - 1]] = now;
        }
        serde_json::from_value(v).unwrap_or_default()
    }

    /// The biggest screen in pixels, which the estimate assumes (1920×1080 before hecate answers).
    fn largest_screen(&self) -> (u32, u32) {
        self.displays
            .iter()
            .filter_map(|d| {
                let mode = d.current.as_deref()?;
                let (w, rest) = mode.split_once('x')?;
                let h = rest.split('@').next()?;
                Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
            })
            .max_by_key(|(w, h)| u64::from(*w) * u64::from(*h))
            .unwrap_or((1920, 1080))
    }

    /// "about 18 Mbit/s at 2560×1440 @ 60", for the quality row.
    fn recording_rate(&self) -> String {
        let cfg = self.screen_record();
        let (w, h) = self.largest_screen();
        let o = recorder::options::options(
            &cfg,
            hecate_memento_model::Mode::Record,
            &recorder::Request::output(""),
        );
        let kbps = hecate_memento_model::video_kbps(o.codec, o.quality, w, h, o.fps);
        let rate = if kbps >= 1000 {
            format!("{} Mbit/s", (f64::from(kbps) / 1000.0).round())
        } else {
            format!("{kbps} kbit/s")
        };
        format!("About {rate} at {w}×{h} @ {}.", o.fps)
    }

    fn column(&self, items: &[Item]) -> Column {
        let mut out = Column::new();
        let mut skip = false;
        for (index, item) in items.iter().enumerate() {
            if let Item::Section(t) = *item {
                // CakeOS's own section only shows on a CakeOS install.
                skip = t == model::CAKEOS_SECTION && !self.cakeos_installed;
            }
            if skip {
                continue;
            }
            match *item {
                Item::Section(t) => out.push(Entry::Section(t.to_owned())),
                Item::Note { text, narrator } => out.push(Entry::Note {
                    text: text.to_owned(),
                    ink: if narrator { Ink::Rose } else { Ink::Text },
                    code: !narrator,
                }),
                Item::Row(row) => match row.kind {
                    Kind::Aliases => {
                        let aliases = self.aliases();
                        for (name, app) in aliases {
                            let mut s = Setting::new(
                                format!("alias:{name}"),
                                &name,
                                Control::Buttons {
                                    lead: None,
                                    buttons: vec![btn("remove", Ink::C2)],
                                },
                                Op::Alias(name.clone()),
                            );
                            s.desc = format!("opens {app}");
                            out.push(Entry::Setting(Box::new(s)));
                        }
                    }
                    Kind::NewAlias => {
                        let mut s = Setting::new(
                            "own:new-alias".into(),
                            row.name,
                            Control::Text {
                                value: String::new(),
                                placeholder: "files = yazi".into(),
                                columns: 24,
                                secret: false,
                                clear: true,
                            },
                            Op::NewAlias,
                        );
                        s.desc = row.desc.to_owned();
                        out.push(Entry::Setting(Box::new(s)));
                    }
                    Kind::Profile { class } => {
                        let v = if class { &self.klass } else { &self.race };
                        let mut s = Setting::new(
                            format!("own:profile:{class}"),
                            row.name,
                            Control::Text {
                                value: v.clone(),
                                placeholder: String::new(),
                                columns: 24,
                                secret: false,
                                clear: false,
                            },
                            Op::Profile(class),
                        );
                        s.desc = row.desc.to_owned();
                        out.push(Entry::Setting(Box::new(s)));
                    }
                    Kind::WidgetsMonitor => {
                        let names = self.monitor_names();
                        let shown = self.monitor_shown();
                        let index = names.iter().position(|n| *n == shown).unwrap_or(0);
                        let mut s = Setting::new(
                            "own:monitor".into(),
                            row.name,
                            Control::Spin {
                                text: if shown.is_empty() { "none".into() } else { shown },
                            },
                            Op::Monitor,
                        );
                        s.range = Some((0.0, names.len().saturating_sub(1) as f64, 1.0));
                        s.fallback = json!(index);
                        s.desc = row.desc.to_owned();
                        s.enabled = self.holds(row.when);
                        out.push(Entry::Setting(Box::new(s)));
                    }
                    _ => out.push(Entry::Setting(Box::new(self.row_setting(&row, index)))),
                },
            }
        }
        out
    }

    /// The columns of a page as it is now.
    pub fn columns_of(&self, page: &Page) -> Vec<Column> {
        match page.body {
            Body::Columns(cols) => cols.iter().map(|c| self.column(c)).collect(),
            Body::Displays => self.display_columns(),
            Body::Calendars => self.calendar_columns(),
            Body::Gamepad => self.gamepad_columns(),
            Body::Shortcuts => self.shortcut_columns(),
        }
    }

    fn display_columns(&self) -> Vec<Column> {
        if self.displays.is_empty() {
            return vec![vec![
                Entry::Section("displays".into()),
                Entry::Note {
                    text: "No displays reported by hecate.".into(),
                    ink: Ink::Text,
                    code: true,
                },
            ]];
        }
        self.displays
            .iter()
            .map(|d| {
                let base = format!("outputs.{}", d.name);
                let mut col = vec![Entry::Section(d.title())];
                // mode: the first is the largest and fastest, so → goes down the list
                let edited = self
                    .hecate
                    .edits
                    .get(&format!("{base}.mode"))
                    .and_then(Value::as_str);
                let current = edited.map(str::to_owned).or_else(|| d.current.clone());
                let index = d
                    .modes
                    .iter()
                    .position(|m| Some(&m.value) == current.as_ref())
                    .unwrap_or(0);
                let mut mode = Setting::new(
                    format!("mode:{}", d.name),
                    "mode",
                    Control::Spin {
                        text: d.modes.get(index).map_or("default".into(), |m| m.label.clone()),
                    },
                    Op::Mode(d.name.clone()),
                );
                mode.range = Some((0.0, d.modes.len().saturating_sub(1) as f64, 1.0));
                mode.fallback = json!(index);
                col.push(Entry::Setting(Box::new(mode)));

                let scale_row = Row {
                    name: "scale",
                    desc: "",
                    src: Src::Hecate("", Fb::Float(d.scale)),
                    kind: Kind::Number(Num::new(0.5, 3.0).step(0.25).unit("×")),
                    when: &[],
                };
                let path = format!("{base}.scale");
                let cur = self.hecate.value(&path, &json!(d.scale));
                let mut s = self.num_setting(
                    format!("hecate:{path}"),
                    &scale_row,
                    Num::new(0.5, 3.0).step(0.25).unit("×"),
                    &cur,
                    Op::Hecate(path),
                    json!(d.scale),
                );
                s.desc = String::new();
                col.push(Entry::Setting(Box::new(s)));

                let path = format!("{base}.transform");
                let cur = self.hecate.value(&path, &json!(d.transform));
                let vals = Values::Str(&["normal", "90", "180", "270"]);
                let mut rot = Setting::new(
                    format!("hecate:{path}"),
                    "rotation",
                    Control::Segments {
                        labels: ["0°", "90°", "180°", "270°"].map(str::to_owned).to_vec(),
                        selected: vals.index(&cur),
                    },
                    Op::Hecate(path),
                );
                rot.values = (0..4).filter_map(|i| vals.get(i)).collect();
                col.push(Entry::Setting(Box::new(rot)));

                let path = format!("{base}.adaptive_sync");
                let cur = self.hecate.value(&path, &json!("off"));
                let vals = Values::Str(&["off", "on", "fullscreen"]);
                let mut vrr = Setting::new(
                    format!("hecate:{path}"),
                    "variable refresh",
                    Control::Segments {
                        labels: ["off", "on", "fullscreen"].map(str::to_owned).to_vec(),
                        selected: vals.index(&cur),
                    },
                    Op::Hecate(path),
                );
                vrr.desc = "fullscreen: only while a fullscreen window is up.".into();
                vrr.values = (0..3).filter_map(|i| vals.get(i)).collect();
                col.push(Entry::Setting(Box::new(vrr)));

                let path = format!("{base}.position");
                let cur = self.hecate.value(&path, &json!([d.x, d.y]));
                let (x, y) = (
                    cur.get(0).and_then(Value::as_i64).unwrap_or(0),
                    cur.get(1).and_then(Value::as_i64).unwrap_or(0),
                );
                let mut pos = Setting::new(
                    format!("pos:{}", d.name),
                    "position",
                    Control::Pair {
                        a: format!("x {x}"),
                        b: format!("y {y}"),
                    },
                    Op::Position(d.name.clone()),
                );
                pos.desc = "Logical pixels, top left of the screen.".into();
                pos.range = Some((-16384.0, 16384.0, 10.0));
                pos.fallback = json!([x, y]);
                col.push(Entry::Setting(Box::new(pos)));
                col
            })
            .collect()
    }

    fn calendar_status_line(&self, a: &cal::Account) -> (String, Ink) {
        let s = cal::status_of(&self.cal_status, &a.id);
        if s.state == "checking" {
            return ("checking…".into(), Ink::Muted);
        }
        if s.state == "error" {
            return ("failed".into(), Ink::Love);
        }
        if a.kind == "ics" {
            let t = if a.refresh >= 1440 {
                "daily".to_owned()
            } else {
                format!("every {}m", a.refresh)
            };
            return (t, Ink::Muted);
        }
        if !s.synced.is_empty() {
            return (format!("synced {}", cal::when(&s.synced)), Ink::Foam);
        }
        if !s.checked.is_empty() {
            return (format!("signed in {}", cal::when(&s.checked)), Ink::Foam);
        }
        (String::new(), Ink::Muted)
    }

    fn account_description(&self, a: &cal::Account) -> String {
        let s = cal::status_of(&self.cal_status, &a.id);
        if s.state == "error" {
            return s.message;
        }
        match a.kind.as_str() {
            "icloud" => "CalDAV at caldav.icloud.com. Signs in with an app-specific password from your Apple account page; it lives in the keyring, never in the toml.".into(),
            "caldav" => format!("CalDAV at {}. The password lives in the keyring.", cal::host_name(&a.url)),
            _ => "A read-only subscription URL.".into(),
        }
    }

    fn calendar_columns(&self) -> Vec<Column> {
        let mut left: Column = vec![Entry::Section("accounts".into())];
        for a in &self.accounts {
            let kind_ink = match a.kind.as_str() {
                "icloud" => Ink::Gold,
                "ics" => Ink::Pine,
                _ => Ink::Iris,
            };
            let who = if a.kind == "ics" {
                a.name.clone()
            } else {
                cal::masked(&a.user)
            };
            let (line, line_ink) = self.calendar_status_line(a);
            let mut buttons = Vec::new();
            if a.kind != "ics" {
                buttons.push(btn("edit", Ink::Text));
            }
            buttons.push(btn("remove", Ink::Text));
            let mut s = Setting::new(
                format!("account:{}", a.id),
                &format!("{} {who}", a.kind),
                Control::Buttons {
                    lead: Some((line, line_ink)),
                    buttons,
                },
                Op::CalEdit(a.id.clone()),
            );
            s.name_segs = vec![(a.kind.clone(), kind_ink), (format!(" {who}"), Ink::Text)];
            s.desc = self.account_description(a);
            left.push(Entry::Setting(Box::new(s)));
        }
        if self.accounts.is_empty() {
            left.push(Entry::Note {
                text: "No calendars yet. The month on the dashboard is blank, waiting.".into(),
                ink: Ink::Rose,
                code: false,
            });
        }
        match &self.form {
            None => left.push(Entry::Actions(vec![
                (btn("add icloud", Ink::C3), Op::CalStart(FormKind::Icloud)),
                (btn("add caldav", Ink::C1), Op::CalStart(FormKind::Caldav)),
                (btn("add .ics url", Ink::C1), Op::CalStart(FormKind::Ics)),
            ])),
            Some(f) => self.calendar_form(f, &mut left),
        }
        left.push(Entry::Section("sync".into()));
        let every = Row {
            name: "every",
            desc: "",
            src: Src::Config("calendars.syncInterval"),
            kind: Kind::Number(Num::new(5.0, 240.0).step(5.0).unit("m")),
            when: &[],
        };
        left.push(Entry::Setting(Box::new(self.row_setting(&every, 0))));
        let targets = cal::new_event_targets(&self.accounts);
        let want = self.get("calendars.newEventsTo");
        let index = targets
            .iter()
            .position(|t| Some(t.as_str()) == want.as_str())
            .unwrap_or(0);
        let ctl = if targets.len() <= 3 {
            Control::Segments {
                labels: targets.clone(),
                selected: index,
            }
        } else {
            Control::Spin {
                text: targets.get(index).cloned().unwrap_or_else(|| "local".into()),
            }
        };
        let mut t = Setting::new("own:new-events".into(), "new events go to", ctl, Op::CalTarget);
        t.desc = "Events you add from the dashboard are written back to that calendar.".into();
        t.values = targets.iter().map(|t| json!(t)).collect();
        t.range = Some((0.0, targets.len().saturating_sub(1) as f64, 1.0));
        t.fallback = json!(index);
        left.push(Entry::Setting(Box::new(t)));

        let mut right: Column = Vec::new();
        for a in self.accounts.iter().filter(|a| a.kind != "ics") {
            right.push(Entry::Section(format!("{} calendars", a.name)));
            for c in &a.calendars {
                let mut s = Setting::new(
                    format!("calendar:{}:{}", a.id, c.href),
                    &c.name,
                    Control::Chip {
                        on: c.shown,
                        text: if c.shown { "shown".into() } else { "hidden".into() },
                    },
                    Op::CalShown(a.id.clone(), c.href.clone()),
                );
                s.name_segs = vec![
                    ("■".into(), cal::calendar_ink(&c.color)),
                    (format!(" {}", c.name), Ink::Text),
                ];
                s.desc = if c.reminders() {
                    if a.kind == "icloud" {
                        "A reminders list. The current iCloud Reminders are not reachable over CalDAV, so it may stay empty; it could feed the todo widget instead.".into()
                    } else {
                        "A tasks list. It could feed the todo widget instead.".into()
                    }
                } else if !c.writable {
                    "Read only: shared with you, or a subscription.".into()
                } else {
                    String::new()
                };
                right.push(Entry::Setting(Box::new(s)));
            }
        }
        right.push(Entry::Section("where events show".into()));
        right.push(Entry::Note {
            text: "dashboard calendar, quick panel calendar, countdown widget, the desktop clock's narration line, and a toast 10 minutes before.".into(),
            ink: Ink::Text,
            code: true,
        });
        vec![left, right]
    }

    fn calendar_form(&self, f: &Form, col: &mut Column) {
        let title = if !f.editing.is_empty() {
            "sign in again"
        } else {
            match f.kind {
                FormKind::Icloud => "add icloud",
                FormKind::Caldav => "add caldav",
                FormKind::Ics => "add .ics url",
            }
        };
        col.push(Entry::Section(title.into()));
        if f.kind == FormKind::Icloud {
            col.push(Entry::Note {
                text: "Make an app-specific password at account.apple.com › Sign-In and Security › App-Specific Passwords. Your Apple ID password will not work here, and the app-specific one goes to the keyring.".into(),
                ink: Ink::Text,
                code: true,
            });
        }
        let field = |id: &str,
                     name: &str,
                     field: Field,
                     value: &str,
                     placeholder: &str,
                     columns: usize,
                     secret: bool| {
            let mut s = Setting::new(
                format!("form:{id}"),
                name,
                Control::Text {
                    value: value.to_owned(),
                    placeholder: placeholder.to_owned(),
                    columns,
                    secret,
                    clear: false,
                },
                Op::CalField(field),
            );
            s.enabled = !f.busy;
            Entry::Setting(Box::new(s))
        };
        match f.kind {
            FormKind::Ics => {
                col.push(field(
                    "name",
                    "name",
                    Field::Name,
                    &f.name,
                    "public holidays",
                    24,
                    false,
                ));
                col.push(field(
                    "url",
                    "url",
                    Field::Url,
                    &f.url,
                    "https://… or webcal://…",
                    32,
                    false,
                ));
            }
            FormKind::Caldav => {
                col.push(field(
                    "url",
                    "server",
                    Field::Url,
                    &f.url,
                    "https://dav.example.com/",
                    32,
                    false,
                ));
                col.push(field("user", "user", Field::User, &f.user, "", 28, false));
                col.push(field(
                    "password",
                    "password",
                    Field::Password,
                    &f.password,
                    "",
                    22,
                    true,
                ));
            }
            FormKind::Icloud => {
                col.push(field(
                    "user",
                    "apple id",
                    Field::User,
                    &f.user,
                    "you@icloud.com",
                    28,
                    false,
                ));
                col.push(field(
                    "password",
                    "app-specific password",
                    Field::Password,
                    &f.password,
                    "xxxx-xxxx-xxxx-xxxx",
                    22,
                    true,
                ));
            }
        }
        if f.busy || !f.error.is_empty() {
            col.push(Entry::Note {
                text: if f.busy {
                    "Asking the server…".into()
                } else {
                    f.error.clone()
                },
                ink: if f.busy { Ink::Muted } else { Ink::Love },
                code: true,
            });
        }
        let ready = !f.busy && (f.kind == FormKind::Icloud || !f.url.is_empty());
        let mut go = btn(
            if f.kind == FormKind::Ics {
                "subscribe"
            } else {
                "sign in"
            },
            Ink::C3,
        );
        go.enabled = ready;
        col.push(Entry::Actions(vec![
            (go, Op::CalSubmit),
            (btn("cancel", Ink::C1), Op::CalCancel),
        ]));
    }
}

/// The settings of a page in ↑ ↓ order: the left column first, then the right.
pub fn walk(columns: &[Column]) -> Vec<&Setting> {
    columns
        .iter()
        .flatten()
        .filter_map(|e| match e {
            Entry::Setting(s) => Some(&**s),
            _ => None,
        })
        .collect()
}

#[allow(dead_code)]
pub fn describe(page: &Page) -> usize {
    model::rows_of(page).len()
}

/// A path with the home folder written as `~`.
fn tilde(path: &std::path::Path) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let text = path.display().to_string();
    match text.strip_prefix(&home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
        _ => text,
    }
}
