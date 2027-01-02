//! Settings › gamepad (plan part 10): on/off, the shell button, binds with remap by pressing,
//! the shell menu's and the square menu's picks, the `games`/`ignore` lists, art dithering,
//! the stick dead zone, rumble, and a live tester showing each pad's buttons and which programs
//! hold it. Mouse and keyboard; it has no pad layout.
//!
//! Remapping listens to the pads through the shell menu's reader ([`menu::evdev`]) and sets
//! [`menu::REMAPPING`] meanwhile, so the chord being pressed doesn't also run. The chord is
//! taken when every button is up again: the buttons that were down together, which must
//! include the shell button. Esc cancels.
//!
//! "buttons" is the pad's own map (`gamepad.controllers`, keyed by the pad's ids), like a
//! game's key binds page: each shell button with the key codes that are it now, and "set",
//! which takes the next key code any pad sends for it. Defaults stay as they are until a
//! button is set; "reset" drops the pad's entry.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use haiiro_iced::Ink;
use iced::Task;
use serde_json::{Value, json};

use super::items::{Column, Control, Entry, Op, Setting, btn};
use super::model::Num;
use super::{Message, Settings};
use crate::core::panel::Ctx;
use crate::panels::gamepad::menu::{self, actions, button::Button, button::Which, evdev, mapping};
use crate::services::{gamepad, hub::Handle};

/// What the action spins offer: "(none)" removes the bind or the pick.
pub const NONE: &str = "(none)";

/// The square menu's cells, in `gamepad.square` order (clockwise from up).
pub const CELLS: [&str; 8] = [
    "up",
    "up right",
    "right",
    "down right",
    "down",
    "down left",
    "left",
    "up left",
];

const DEADZONE: Num = Num::new(0.1, 0.9).step(0.05);

/// The pads as the page sees them: what the reader reports, live.
#[derive(Debug, Clone, Default)]
pub struct Pads {
    pub nodes: Vec<evdev::Node>,
    pub down: BTreeMap<u32, BTreeSet<Button>>,
    pub service: Arc<gamepad::State>,
    /// Remapping: the bind being changed (`None`: a new one) and the buttons down together.
    pub listen: Option<Listen>,
    pub error: Option<String>,
    /// The page asked G1's service to keep `holders` current.
    pub holders_on: bool,
    /// "buttons": the button waiting for its key code.
    pub learn: Option<Button>,
    /// The key just learned, until it is up again.
    pub learned: Option<(u32, u16)>,
}

/// The buttons the "buttons" list offers, in its order.
pub const LEARN: [Button; 22] = [
    Button::Menu,
    Button::View,
    Button::Guide,
    Button::Capture,
    Button::L4,
    Button::L5,
    Button::R4,
    Button::R5,
    Button::A,
    Button::B,
    Button::X,
    Button::Y,
    Button::LB,
    Button::RB,
    Button::LT,
    Button::RT,
    Button::LS,
    Button::RS,
    Button::Up,
    Button::Down,
    Button::Left,
    Button::Right,
];

/// `gamepad.controllers` with `code` learned as `button` for the pad `key`: any other code of
/// that entry that was `button` goes, so a set button moves rather than doubles.
pub fn learn(controllers: &Value, key: &str, code: u16, button: Button) -> Value {
    let mut all = controllers.as_object().cloned().unwrap_or_default();
    let mut entry = all
        .get(key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut buttons = entry
        .get("buttons")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    buttons.retain(|_, v| v.as_str().and_then(Button::parse) != Some(button));
    buttons.insert(mapping::code_name(code), json!(button.name()));
    entry.insert("buttons".into(), Value::Object(buttons));
    all.insert(key.to_owned(), Value::Object(entry));
    Value::Object(all)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listen {
    pub key: Option<String>,
    pub peak: BTreeSet<Button>,
}

fn choices() -> Vec<&'static str> {
    let mut v = vec![NONE];
    v.extend(actions::NAMES.iter().copied().filter(|n| *n != "menu"));
    v
}

fn bind_choices() -> Vec<&'static str> {
    let mut v = vec![NONE];
    v.extend(actions::NAMES.iter().copied());
    v
}

fn spin(id: String, name: &str, value: &str, options: &[&str], op: Op) -> Setting {
    let index = options.iter().position(|o| *o == value).unwrap_or(0);
    let shown = if index == 0 && value != NONE && !value.is_empty() {
        // something hand-written that isn't in the list
        value.to_owned()
    } else {
        options[index].to_owned()
    };
    let mut s = Setting::new(id, name, Control::Spin { text: shown }, op);
    s.range = Some((0.0, options.len().saturating_sub(1) as f64, 1.0));
    s.fallback = json!(index);
    s
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

fn binds_of(v: &Value) -> BTreeMap<String, String> {
    v.as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, a)| a.as_str().map(|a| (k.clone(), a.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

/// A chord written the way `gamepad.binds` keys are: the shell button first.
pub fn chord_key(buttons: &BTreeSet<Button>, which: Which) -> Option<String> {
    let key = buttons.iter().map(|b| b.name()).collect::<Vec<_>>().join("+");
    let extra = menu::button::chord_of(&key, which)?;
    Some(menu::button::Binds::key_of(&extra, which))
}

impl Settings {
    pub(super) fn gamepad_columns(&self) -> Vec<Column> {
        let g = &self.pads;
        let mut left: Column = vec![Entry::Section("gamepad".into())];
        let toggle = |id: &str, name: &str, key: &str, desc: &str| {
            let on = super::items::truthy(&self.get(key));
            let mut s = Setting::new(
                id.into(),
                name,
                Control::Toggle {
                    on,
                    on_text: "on".into(),
                    off_text: "off".into(),
                },
                Op::Cfg(key.into()),
            );
            s.desc = desc.into();
            Entry::Setting(Box::new(s))
        };
        left.push(toggle(
            "pad:enable",
            "gamepad mode",
            "gamepad.enable",
            "A pad press switches the shell into its pad layouts while no game uses the pad.",
        ));
        let button = self.get("gamepad.button");
        let mut labels: Vec<String> = vec!["view + menu".into(), "guide".into(), "capture".into()];
        let mut values = vec![json!("view+menu"), json!("guide"), json!("capture")];
        let selected = match Which::parse(button.as_str().unwrap_or("")) {
            Which::ViewMenu => 0,
            Which::One(Button::Guide) => 1,
            Which::One(Button::Capture) => 2,
            Which::One(b) => {
                // hand-written (a grip): shown as it is
                labels.push(b.name().to_ascii_lowercase());
                values.push(json!(b.name()));
                3
            }
        };
        let mut b = Setting::new(
            "pad:button".into(),
            "shell button",
            Control::Segments { labels, selected },
            Op::Cfg("gamepad.button".into()),
        );
        b.values = values;
        b.desc = "View + Menu is - and + on a Nintendo pad. Guide stays Steam's unless you take it here \
                  (for machines without Steam). A grip (L4, R4, L5, R5) can be written in the config."
            .into();
        left.push(Entry::Setting(Box::new(b)));
        let dz = self.get("gamepad.deadzone").as_f64().unwrap_or(0.35);
        let mut d = Setting::new(
            "pad:deadzone".into(),
            "stick dead zone",
            Control::Spin {
                text: super::items::fmt_num(dz),
            },
            Op::Cfg("gamepad.deadzone".into()),
        );
        d.range = Some((DEADZONE.from, DEADZONE.to, DEADZONE.step));
        d.num = Some(DEADZONE);
        left.push(Entry::Setting(Box::new(d)));
        left.push(toggle(
            "pad:rumble",
            "rumble",
            "gamepad.rumble",
            "A short buzz when a held A finishes.",
        ));
        left.push(toggle(
            "pad:dither",
            "dither the art",
            "gamepad.art.dither",
            "Only the focused cover keeps its colours.",
        ));

        // binds
        left.push(Entry::Section("binds".into()));
        let binds = binds_of(&self.get("gamepad.binds"));
        let which = Which::parse(button.as_str().unwrap_or(""));
        let opts = bind_choices();
        for (key, action) in &binds {
            let shown = menu::chord_text(key, which, menu::Glyphs::default());
            let mut s = spin(
                format!("pad:bind:{key}"),
                &shown,
                action,
                &opts,
                Op::PadBind(key.clone()),
            );
            if menu::button::chord_of(key, which).is_none() {
                s.desc = "doesn't start with the shell button: never fires".into();
                s.desc_ink = Ink::Love;
            }
            left.push(Entry::Setting(Box::new(s)));
        }
        let buttons = vec![btn("new bind", Ink::C3)];
        let mut remap = Setting::new(
            "pad:remap".into(),
            "",
            Control::Buttons { lead: None, buttons },
            Op::PadRemap,
        );
        remap.desc = match (&g.listen, &g.error) {
            (Some(l), _) if l.peak.is_empty() => {
                "Press the new chord on a pad, then let go. Esc cancels.".into()
            }
            (Some(l), _) => format!(
                "{} … let go to keep it",
                l.peak.iter().map(|b| b.name()).collect::<Vec<_>>().join("+")
            ),
            (None, Some(e)) => e.clone(),
            (None, None) => "On a bind: ← → picks its action, enter takes a new chord from a pad.".into(),
        };
        if g.listen.is_some() {
            remap.desc_ink = Ink::Gold;
        } else if g.error.is_some() {
            remap.desc_ink = Ink::Love;
        }
        left.push(Entry::Setting(Box::new(remap)));
        left.extend(self.buttons_section());

        // the lists
        let mut right: Column = vec![Entry::Section("shell menu".into())];
        let opts = choices();
        let picks = strings(&self.get("gamepad.menu"));
        for (i, a) in picks.iter().enumerate() {
            right.push(Entry::Setting(Box::new(spin(
                format!("pad:menu:{i}"),
                &format!("{}", i + 1),
                a,
                &opts,
                Op::PadList("gamepad.menu", i),
            ))));
        }
        let mut add = Setting::new(
            "pad:menu-add".into(),
            "",
            Control::Buttons {
                lead: None,
                buttons: vec![btn("add a row", Ink::C3)],
            },
            Op::PadMenuAdd,
        );
        add.desc = "Over a game, View + Menu opens these, top to bottom.".into();
        right.push(Entry::Setting(Box::new(add)));

        right.push(Entry::Section("square menu".into()));
        let cells = strings(&self.get("gamepad.square"));
        for (i, cell) in CELLS.iter().enumerate() {
            let a = cells.get(i).map(String::as_str).unwrap_or(NONE);
            right.push(Entry::Setting(Box::new(spin(
                format!("pad:square:{i}"),
                cell,
                a,
                &opts,
                Op::PadList("gamepad.square", i),
            ))));
        }

        right.push(Entry::Section("what counts as a game".into()));
        for (key, name, desc) in [
            (
                "gamepad.games",
                "always a game",
                "Programs or app ids, comma-separated.",
            ),
            ("gamepad.ignore", "never a game", "Browsers and input remappers."),
        ] {
            let text = strings(&self.get(key)).join(", ");
            let mut s = Setting::new(
                format!("pad:{key}"),
                name,
                Control::Text {
                    value: text,
                    placeholder: "retroarch, ...".into(),
                    columns: 24,
                    secret: false,
                    clear: false,
                },
                Op::PadCsv(key),
            );
            s.desc = desc.into();
            right.push(Entry::Setting(Box::new(s)));
        }

        // the tester
        let mut tester: Column = vec![Entry::Section("tester".into())];
        let svc = &g.service;
        tester.push(Entry::Note {
            text: format!(
                "mode: {} · owner: {}",
                match svc.mode {
                    gamepad::Mode::Desktop => "desktop",
                    gamepad::Mode::Pad => "gamepad mode",
                    gamepad::Mode::Game => "game",
                },
                match &svc.owner {
                    gamepad::Owner::Free => "free".to_owned(),
                    gamepad::Owner::Game { pid, app_id, .. } => match app_id {
                        Some(a) => format!("game (pid {pid}, steam app {a})"),
                        None => format!("game (pid {pid})"),
                    },
                    gamepad::Owner::Fullscreen { .. } => "fullscreen window".into(),
                }
            ),
            ink: Ink::Text,
            code: true,
        });
        if g.nodes.is_empty() {
            tester.push(Entry::Note {
                text: "No pad connected.".into(),
                ink: Ink::Muted,
                code: false,
            });
        }
        for n in &g.nodes {
            let info = svc.pads.iter().find(|p| p.event_node() == Some(n.path.as_path()));
            let mut head = format!("event{} · {}", n.id, n.name);
            if let Some(p) = info {
                head = format!("player {} · {head} · {:?}", p.player, p.connection).to_lowercase();
            }
            if n.virtual_ {
                head.push_str(" · steam's virtual pad");
            }
            tester.push(Entry::Note {
                text: head,
                ink: Ink::Pine,
                code: true,
            });
            let down = g
                .down
                .get(&n.id)
                .map(|d| d.iter().map(|b| b.name()).collect::<Vec<_>>().join(" "));
            tester.push(Entry::Note {
                text: format!(
                    "pressed: {}",
                    down.filter(|d| !d.is_empty()).unwrap_or_else(|| "nothing".into())
                ),
                ink: Ink::Text,
                code: true,
            });
            let holders: Vec<String> = svc
                .holders
                .iter()
                .filter(|h| h.node == n.path)
                .map(|h| format!("{} ({})", h.name, h.pid))
                .collect();
            tester.push(Entry::Note {
                text: format!(
                    "held by: {}",
                    if holders.is_empty() {
                        "nobody else".into()
                    } else {
                        holders.join(", ")
                    }
                ),
                ink: Ink::Muted,
                code: true,
            });
        }
        right.extend(tester);
        vec![left, right]
    }

    /// "buttons": the pad in use and what each shell button is on it.
    fn buttons_section(&self) -> Column {
        let g = &self.pads;
        let mut out: Column = vec![Entry::Section("buttons".into())];
        let Some(node) = g.nodes.iter().find(|n| !n.virtual_) else {
            out.push(Entry::Note {
                text: "Connect a pad to set its buttons.".into(),
                ink: Ink::Muted,
                code: false,
            });
            return out;
        };
        let map = evdev::map_of(node);
        let key = mapping::key_of(node);
        let own = self.get("gamepad.controllers").get(&key).is_some();
        let mut head = Setting::new(
            "pad:map".into(),
            &format!("{} ({key})", node.name),
            Control::Buttons {
                lead: None,
                buttons: if own {
                    vec![btn("reset", Ink::Love)]
                } else {
                    vec![]
                },
            },
            Op::PadMapReset,
        );
        head.desc = if own {
            "Your own map. Reset goes back to the defaults.".into()
        } else {
            "Defaults. If a button is wrong or missing, set it: press set, then the button.".into()
        };
        out.push(Entry::Setting(Box::new(head)));
        for b in LEARN {
            let codes: Vec<String> = mapping::codes_of(&map, b)
                .into_iter()
                .map(mapping::code_name)
                .collect();
            let label = map.glyphs.label(b);
            let name = if label == b.name() {
                label.to_owned()
            } else {
                format!("{label} ({})", b.name())
            };
            let mut s = Setting::new(
                format!("pad:learn:{}", b.name()),
                &name,
                Control::Buttons {
                    lead: None,
                    buttons: vec![btn("set", Ink::C3)],
                },
                Op::PadLearn(b.name().to_owned()),
            );
            if g.learn == Some(b) {
                s.desc = "Press it on the pad now. Esc cancels.".into();
                s.desc_ink = Ink::Gold;
            } else if codes.is_empty() {
                s.desc = if b.is_direction() || matches!(b, Button::LT | Button::RT) {
                    "from the pad's axes".into()
                } else {
                    "not on this pad yet".into()
                };
                s.desc_ink = Ink::Muted;
            } else {
                s.desc = codes.join(", ");
            }
            out.push(Entry::Setting(Box::new(s)));
        }
        out
    }

    /// ← → on a bind's or a pick's action.
    pub(super) fn pad_step(&mut self, s: &Setting, dir: i32) -> bool {
        let at = s.fallback.as_u64().unwrap_or(0) as i64;
        match &s.op {
            Op::PadBind(key) => {
                let opts = bind_choices();
                let next = (at + i64::from(dir)).clamp(0, opts.len() as i64 - 1) as usize;
                let mut binds = binds_of(&self.get("gamepad.binds"));
                if opts[next] == NONE {
                    binds.remove(key);
                } else {
                    binds.insert(key.clone(), opts[next].to_owned());
                }
                self.write_cfg("gamepad.binds", json!(binds));
                true
            }
            Op::PadList(key, i) => {
                let opts = choices();
                let next = (at + i64::from(dir)).clamp(0, opts.len() as i64 - 1) as usize;
                let list = set_pick(strings(&self.get(key)), key, *i, opts[next]);
                self.write_cfg(key, json!(list));
                true
            }
            _ => false,
        }
    }

    /// A button of the remap row, or "add a row".
    pub(super) fn pad_press(&mut self, op: &Op) -> bool {
        match op {
            Op::PadRemap => {
                self.pad_listen(None);
                true
            }
            Op::PadLearn(name) => {
                self.pad_cancel();
                self.pads.learn = Button::parse(name);
                menu::REMAPPING.store(self.pads.learn.is_some(), Ordering::Relaxed);
                true
            }
            Op::PadMapReset => {
                if let Some(node) = self.pads.nodes.iter().find(|n| !n.virtual_) {
                    let mut all = self
                        .get("gamepad.controllers")
                        .as_object()
                        .cloned()
                        .unwrap_or_default();
                    all.remove(&mapping::key_of(node));
                    self.write_cfg("gamepad.controllers", Value::Object(all));
                }
                true
            }
            Op::PadMenuAdd => {
                let mut list = strings(&self.get("gamepad.menu"));
                let next = actions::NAMES
                    .iter()
                    .find(|n| **n != "menu" && !list.iter().any(|l| l == *n))
                    .unwrap_or(&"screenshot");
                list.push((*next).to_owned());
                self.write_cfg("gamepad.menu", json!(list));
                true
            }
            _ => false,
        }
    }

    /// The `games` or `ignore` field was left.
    pub(super) fn pad_text(&mut self, op: &Op, text: &str) -> bool {
        let Op::PadCsv(key) = op else {
            return false;
        };
        let list: Vec<String> = text
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        self.write_cfg(key, json!(list));
        true
    }

    /// Listen for a chord on a pad: for the bind `key`, or a new one.
    pub(super) fn pad_listen(&mut self, key: Option<String>) {
        self.pads.error = None;
        self.pads.listen = Some(Listen {
            key,
            peak: BTreeSet::new(),
        });
        menu::REMAPPING.store(true, Ordering::Relaxed);
    }

    /// Stop listening for a chord or a button.
    pub(super) fn pad_cancel(&mut self) {
        self.pads.listen = None;
        self.pads.learn = None;
        self.pads.learned = None;
        menu::REMAPPING.store(false, Ordering::Relaxed);
    }

    /// Whether the page shows now (the tester and remap listen only then).
    pub(super) fn pad_page_open(&self) -> bool {
        self.open && !self.home && self.page == "gamepad"
    }

    /// Whether the page reads the pads now: never under the lock, where nobody sees what a press
    /// would set.
    pub(super) fn pad_listens(&self, ctx: &Ctx) -> bool {
        self.pad_page_open() && !ctx.locking
    }

    /// The session is being locked: what waited for a press is given up, so it doesn't go on
    /// waiting after the unlock, and nothing counts as down (its release won't be heard).
    pub(super) fn pad_locked(&mut self) {
        if self.pads.listen.is_some() || self.pads.learn.is_some() || self.pads.learned.is_some() {
            self.pad_cancel();
        }
        self.pads.down.clear();
    }

    /// Keep G1's holders current while the page shows.
    pub(super) fn pad_holders(&mut self) {
        let want = self.pad_page_open();
        if want != self.pads.holders_on && Handle::<gamepad::Gamepad>::is_running() {
            Handle::<gamepad::Gamepad>::get().send(gamepad::Command::Holders(want));
            self.pads.holders_on = want;
        }
        if !want && (self.pads.listen.is_some() || self.pads.learn.is_some() || self.pads.learned.is_some()) {
            self.pad_cancel();
        }
    }

    /// What the pad reader said.
    pub(super) fn pad_input(&mut self, input: evdev::Input, ctx: &Ctx) -> Task<Message> {
        // read before the page stopped listening
        if ctx.locking && !matches!(input, evdev::Input::Pads(_)) {
            self.pad_locked();
            return Task::none();
        }
        match input {
            evdev::Input::Pads(nodes) => {
                self.pads.down.retain(|id, _| nodes.iter().any(|n| n.id == *id));
                // its release never comes
                if self
                    .pads
                    .learned
                    .is_some_and(|(pad, _)| !nodes.iter().any(|n| n.id == pad))
                {
                    self.pads.learned = None;
                    menu::REMAPPING.store(self.pads.listen.is_some(), Ordering::Relaxed);
                }
                self.pads.nodes = nodes;
            }
            evdev::Input::Grabbed(_) => {}
            evdev::Input::Key { pad, code, pressed } => {
                if pressed && let Some(b) = self.pads.learn {
                    self.pads.learn = None;
                    if let Some(node) = self.pads.nodes.iter().find(|n| n.id == pad).cloned() {
                        let all = learn(&self.get("gamepad.controllers"), &mapping::key_of(&node), code, b);
                        self.write_cfg("gamepad.controllers", all);
                    }
                    // Nothing runs on this press: the shell menu keeps ignoring pads until
                    // the key is up again.
                    self.pads.learned = Some((pad, code));
                } else if !pressed && self.pads.learned == Some((pad, code)) {
                    self.pads.learned = None;
                    menu::REMAPPING.store(self.pads.listen.is_some(), Ordering::Relaxed);
                }
            }
            evdev::Input::Event(ev) => {
                let down = self.pads.down.entry(ev.pad).or_default();
                if ev.pressed {
                    down.insert(ev.button);
                } else {
                    down.remove(&ev.button);
                }
                let all_up = self.pads.down.values().all(BTreeSet::is_empty);
                if let Some(l) = &mut self.pads.listen {
                    if ev.pressed {
                        l.peak.insert(ev.button);
                    } else if all_up && !l.peak.is_empty() {
                        let l = l.clone();
                        self.pad_cancel();
                        self.finish_remap(l);
                    }
                }
            }
        }
        Task::none()
    }

    fn finish_remap(&mut self, l: Listen) {
        let which = Which::parse(self.get("gamepad.button").as_str().unwrap_or(""));
        match remap(binds_of(&self.get("gamepad.binds")), &l, which) {
            Ok(binds) => self.write_cfg("gamepad.binds", json!(binds)),
            Err(e) => self.pads.error = Some(e),
        }
    }
}

/// `gamepad.menu` or `gamepad.square` with pick `i` set to `action`. "(none)" takes a menu row
/// out, and leaves a square cell empty so the others keep their places.
pub fn set_pick(mut list: Vec<String>, key: &str, i: usize, action: &str) -> Vec<String> {
    if key == "gamepad.square" {
        list.resize(CELLS.len().max(list.len()), NONE.to_owned());
        list[i] = action.to_owned();
    } else if action == NONE {
        if i < list.len() {
            list.remove(i);
        }
    } else if i < list.len() {
        list[i] = action.to_owned();
    }
    list
}

/// The binds after a remap: the chord pressed takes the old bind's action (a new bind gets
/// "screenshot", or keeps what that chord already did).
pub fn remap(
    mut binds: BTreeMap<String, String>,
    l: &Listen,
    which: Which,
) -> Result<BTreeMap<String, String>, String> {
    let Some(new) = chord_key(&l.peak, which) else {
        return Err(
            "A bind starts with the shell button (View + Menu, or the one you picked). Try again.".into(),
        );
    };
    let action = match &l.key {
        Some(old) => binds.remove(old).unwrap_or_else(|| "screenshot".into()),
        None => binds.get(&new).cloned().unwrap_or_else(|| "screenshot".into()),
    };
    binds.insert(new, action);
    Ok(binds)
}

/// The pads for the page's subscription.
pub fn pads() -> impl futures::Stream<Item = evdev::Input> {
    use futures::SinkExt;
    iced::stream::channel(64, async move |mut out| {
        let mut rx = evdev::subscribe();
        // The shell menu's reader is usually running already and only tells of pads that come and
        // go, so the ones that are there come from here.
        if out.send(evdev::Input::Pads(evdev::pad_nodes())).await.is_err() {
            return;
        }
        loop {
            match rx.recv().await {
                Ok(i) => {
                    if out.send(i).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(b: &[Button]) -> BTreeSet<Button> {
        b.iter().copied().collect()
    }

    #[test]
    fn chords_need_the_shell_button() {
        assert_eq!(
            chord_key(&set(&[Button::View, Button::Menu, Button::RB]), Which::ViewMenu).as_deref(),
            Some("View+Menu+RB")
        );
        assert_eq!(
            chord_key(&set(&[Button::Guide, Button::LB]), Which::ViewMenu).as_deref(),
            Some("View+Menu+LB")
        );
        assert_eq!(
            chord_key(&set(&[Button::View, Button::RB]), Which::ViewMenu),
            None
        );
    }

    #[test]
    fn learning_a_button_moves_it() {
        let cfg = json!({
            "2dc8:6012": { "layout": "plusminus", "buttons": { "BTN_TRIGGER_HAPPY1": "L4", "BTN_C": "Capture" } },
            "057e:2009": { "labels": true }
        });
        let out = learn(&cfg, "2dc8:6012", 0x2c5, Button::L4);
        assert_eq!(
            out["2dc8:6012"],
            json!({ "layout": "plusminus", "buttons": { "BTN_TRIGGER_HAPPY6": "L4", "BTN_C": "Capture" } })
        );
        assert_eq!(out["057e:2009"], cfg["057e:2009"]);
        // a pad with no entry yet, in a config with none
        let out = learn(&Value::Null, "045e:0b12", 0x13b, Button::Menu);
        assert_eq!(
            out,
            json!({ "045e:0b12": { "buttons": { "BTN_START": "Menu" } } })
        );
        // and the shell reads what it wrote
        let c: BTreeMap<String, crate::config::schema::GamepadController> =
            serde_json::from_value(out).unwrap();
        assert_eq!(c["045e:0b12"].buttons["BTN_START"], "Menu");
    }

    #[test]
    fn remapping_moves_the_action() {
        let binds = crate::config::Config::default().gamepad.binds;
        let l = Listen {
            key: Some("View+Menu+RB".into()),
            peak: set(&[Button::View, Button::Menu, Button::X]),
        };
        let out = remap(binds.clone(), &l, Which::ViewMenu).unwrap();
        assert_eq!(out.get("View+Menu+X").map(String::as_str), Some("screenshot"));
        assert!(!out.contains_key("View+Menu+RB"));
        // a new bind on a chord already bound keeps its action
        let l = Listen {
            key: None,
            peak: set(&[Button::View, Button::Menu, Button::Y]),
        };
        assert_eq!(remap(binds.clone(), &l, Which::ViewMenu).unwrap(), binds);
        let l = Listen {
            key: None,
            peak: set(&[Button::A]),
        };
        assert!(remap(binds, &l, Which::ViewMenu).is_err());
    }

    use crate::core::panel::Panel;

    fn listening() -> Settings {
        let mut s = Settings {
            open: true,
            home: false,
            page: "gamepad".into(),
            ..Settings::default()
        };
        s.pads.nodes = vec![evdev::Node {
            id: 3,
            path: "/dev/input/event3".into(),
            name: "Xbox Wireless Controller".into(),
            vendor: 0x045e,
            product: 0x0b13,
            virtual_: false,
        }];
        s
    }

    fn press(s: &mut Settings, ctx: &Ctx, b: Button, pressed: bool) {
        let _ = s.pad_input(
            evdev::Input::Event(menu::button::PadEvent {
                pad: 3,
                button: b,
                pressed,
            }),
            ctx,
        );
    }

    #[test]
    fn nothing_is_bound_under_the_lock() {
        let mut ctx = Ctx::new(std::sync::Arc::new(crate::config::Config::default()));
        let mut s = listening();
        assert!(s.pad_listens(&ctx));
        s.pads.listen = Some(Listen {
            key: None,
            peak: BTreeSet::new(),
        });
        press(&mut s, &ctx, Button::View, true);
        press(&mut s, &ctx, Button::Menu, true);
        ctx.locking = true;
        assert!(!s.pad_listens(&ctx));
        // read before the page stopped listening
        press(&mut s, &ctx, Button::X, true);
        for b in [Button::X, Button::Menu, Button::View] {
            press(&mut s, &ctx, b, false);
        }
        assert!(s.pads.listen.is_none(), "still waiting after the lock");
        assert!(s.pads.down.is_empty());
        assert!(!s.shadow.contains_key("gamepad.binds"), "a bind was written");

        // the same for one button
        s.pads.learn = Some(Button::L4);
        let key = |pressed| evdev::Input::Key {
            pad: 3,
            code: 0x13b,
            pressed,
        };
        let _ = s.pad_input(key(true), &ctx);
        assert!(s.pads.learn.is_none());
        assert!(!s.shadow.contains_key("gamepad.controllers"));

        // no press at all: the compositor's word that it locked is enough
        s.pads.learn = Some(Button::L4);
        let _ = s.event(&crate::core::panel::Event::Outputs, &ctx);
        assert!(s.pads.learn.is_none(), "still waiting after the unlock");
        ctx.locking = false;
        assert!(s.pad_listens(&ctx));
    }

    #[tokio::test]
    async fn the_page_hears_of_pads_that_were_there_before_it() {
        use futures::StreamExt;
        // the shell menu's reader has already told of them
        let _menu = evdev::subscribe();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let first = tokio::time::timeout(std::time::Duration::from_secs(2), Box::pin(pads()).next()).await;
        assert!(matches!(first, Ok(Some(evdev::Input::Pads(_)))), "{first:?}");
    }

    #[test]
    fn picks() {
        let menu: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(set_pick(menu.clone(), "gamepad.menu", 1, NONE), vec!["a", "c"]);
        assert_eq!(
            set_pick(menu.clone(), "gamepad.menu", 0, "x"),
            vec!["x", "b", "c"]
        );
        let sq = set_pick(vec![], "gamepad.square", 3, "media");
        assert_eq!(sq.len(), 8);
        assert_eq!(sq[3], "media");
        assert_eq!(sq[0], NONE);
        // every offered choice but "(none)" is an action the shell knows
        for c in choices().into_iter().chain(bind_choices()).filter(|c| *c != NONE) {
            assert!(actions::parse(c).is_some(), "{c}");
        }
    }

    #[test]
    fn the_page_builds() {
        let mut s = Settings::default();
        s.pads.nodes = vec![evdev::Node {
            id: 3,
            path: "/dev/input/event3".into(),
            name: "Xbox Wireless Controller".into(),
            vendor: 0x045e,
            product: 0x0b13,
            virtual_: false,
        }];
        s.pads.down.insert(3, set(&[Button::A, Button::LB]));
        let cols = s.gamepad_columns();
        assert_eq!(cols.len(), 2);
        let walk = super::super::items::walk(&cols);
        let ids: Vec<&str> = walk.iter().map(|w| w.id.as_str()).collect();
        assert!(ids.contains(&"pad:enable"));
        assert!(ids.contains(&"pad:bind:View+Menu+RB"));
        assert!(ids.contains(&"pad:square:7"));
        assert!(ids.contains(&"pad:remap"));
        let notes: Vec<String> = cols[1]
            .iter()
            .filter_map(|e| match e {
                Entry::Note { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(notes.iter().any(|n| n == "pressed: A LB"), "{notes:?}");
        assert!(super::super::model::page_by_id("gamepad").is_some());
    }

    /// The pads stay deaf to the shell menu while a page waits for a button, so the wait has to end
    /// with the page, however it is closed.
    #[test]
    fn the_shortcut_that_closes_the_page_ends_the_wait() {
        let ctx = Ctx::new(std::sync::Arc::new(crate::config::Config::default()));
        let mut s = listening();
        s.started = true;
        s.pads.listen = Some(Listen {
            key: None,
            peak: BTreeSet::new(),
        });
        let _ = s.shortcut("settingsToggle", true, &ctx);
        assert!(!s.open);
        assert!(s.pads.listen.is_none());
    }

    /// The release of the key just learned never comes from a pad that is gone.
    #[test]
    fn a_pad_that_goes_lets_go_of_the_key_it_taught() {
        let ctx = Ctx::new(std::sync::Arc::new(crate::config::Config::default()));
        let mut s = listening();
        s.pads.learned = Some((3, 0x13b));
        let nodes = s.pads.nodes.clone();
        let _ = s.pad_input(evdev::Input::Pads(nodes), &ctx);
        assert!(s.pads.learned.is_some(), "still there");
        let _ = s.pad_input(evdev::Input::Pads(vec![]), &ctx);
        assert!(s.pads.learned.is_none());
    }
}
