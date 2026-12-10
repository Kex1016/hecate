//! Settings › gamepad (plan part 10): on/off, the shell button, binds with remap by pressing,
//! the shell menu's and the square menu's picks, the `games`/`ignore` lists, art dithering,
//! the stick dead zone, rumble, and a live tester showing each pad's buttons and which programs
//! hold it. Mouse and keyboard; it has no pad layout.
//!
//! Remapping listens to the pads through the shell menu's reader ([`menu::evdev`]) and sets
//! [`menu::REMAPPING`] meanwhile, so the chord being pressed doesn't also run. The chord is
//! taken when every button is up again: the buttons that were down together, which must
//! include the shell button. Esc cancels.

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
use crate::panels::gamepad::menu::{self, actions, button::Button, evdev};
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
pub fn chord_key(buttons: &BTreeSet<Button>) -> Option<String> {
    let pair = buttons.contains(&Button::View) && buttons.contains(&Button::Menu);
    let guide = buttons.contains(&Button::Guide);
    if !(pair || guide) {
        return None;
    }
    let extra: BTreeSet<Button> = buttons
        .iter()
        .copied()
        .filter(|b| !matches!(b, Button::View | Button::Menu | Button::Guide))
        .collect();
    Some(menu::button::Binds::key_of(&extra))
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
        let guide = button.as_str() == Some("guide");
        let mut b = Setting::new(
            "pad:button".into(),
            "shell button",
            Control::Segments {
                labels: vec!["view + menu".into(), "guide".into()],
                selected: usize::from(guide),
            },
            Op::Cfg("gamepad.button".into()),
        );
        b.values = vec![json!("view+menu"), json!("guide")];
        b.desc = "Guide stays Steam's unless you take it here (for machines without Steam).".into();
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
        let which = menu::button::Which::parse(button.as_str().unwrap_or(""));
        let opts = bind_choices();
        for (key, action) in &binds {
            let shown = menu::chord_text(key, which, false);
            let mut s = spin(
                format!("pad:bind:{key}"),
                &shown,
                action,
                &opts,
                Op::PadBind(key.clone()),
            );
            if menu::button::chord_of(key).is_none() {
                s.desc = "doesn't start with the shell button: never fires".into();
                s.desc_ink = Ink::Love;
            }
            left.push(Entry::Setting(Box::new(s)));
        }
        let mut buttons: Vec<_> = binds
            .keys()
            .map(|k| btn(&menu::chord_text(k, which, false), Ink::C1))
            .collect();
        buttons.push(btn("new", Ink::C3));
        let mut remap = Setting::new(
            "pad:remap".into(),
            "remap",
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
            (None, None) => "Pick a chord, then press the new one on a pad.".into(),
        };
        if g.listen.is_some() {
            remap.desc_ink = Ink::Gold;
        } else if g.error.is_some() {
            remap.desc_ink = Ink::Love;
        }
        left.push(Entry::Setting(Box::new(remap)));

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
    pub(super) fn pad_press(&mut self, op: &Op, button: usize) -> bool {
        match op {
            Op::PadRemap => {
                let keys: Vec<String> = binds_of(&self.get("gamepad.binds")).into_keys().collect();
                self.pads.error = None;
                self.pads.listen = Some(Listen {
                    key: keys.get(button).cloned(),
                    peak: BTreeSet::new(),
                });
                menu::REMAPPING.store(true, Ordering::Relaxed);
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

    /// Stop listening for a chord.
    pub(super) fn pad_cancel(&mut self) {
        self.pads.listen = None;
        menu::REMAPPING.store(false, Ordering::Relaxed);
    }

    /// Whether the page shows now (the tester and remap listen only then).
    pub(super) fn pad_page_open(&self) -> bool {
        self.open && !self.home && self.page == "gamepad"
    }

    /// Keep G1's holders current while the page shows.
    pub(super) fn pad_holders(&mut self) {
        let want = self.pad_page_open();
        if want != self.pads.holders_on && Handle::<gamepad::Gamepad>::is_running() {
            Handle::<gamepad::Gamepad>::get().send(gamepad::Command::Holders(want));
            self.pads.holders_on = want;
        }
        if !want && self.pads.listen.is_some() {
            self.pad_cancel();
        }
    }

    /// What the pad reader said.
    pub(super) fn pad_input(&mut self, input: evdev::Input, _ctx: &Ctx) -> Task<Message> {
        match input {
            evdev::Input::Pads(nodes) => {
                self.pads.down.retain(|id, _| nodes.iter().any(|n| n.id == *id));
                self.pads.nodes = nodes;
            }
            evdev::Input::Grabbed(_) => {}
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
        match remap(binds_of(&self.get("gamepad.binds")), &l) {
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
pub fn remap(mut binds: BTreeMap<String, String>, l: &Listen) -> Result<BTreeMap<String, String>, String> {
    let Some(new) = chord_key(&l.peak) else {
        return Err("A bind starts with the shell button (View + Menu, or Guide). Try again.".into());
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
            chord_key(&set(&[Button::View, Button::Menu, Button::RB])).as_deref(),
            Some("View+Menu+RB")
        );
        assert_eq!(
            chord_key(&set(&[Button::Guide, Button::LB])).as_deref(),
            Some("View+Menu+LB")
        );
        assert_eq!(chord_key(&set(&[Button::View, Button::RB])), None);
    }

    #[test]
    fn remapping_moves_the_action() {
        let binds = crate::config::Config::default().gamepad.binds;
        let l = Listen {
            key: Some("View+Menu+RB".into()),
            peak: set(&[Button::View, Button::Menu, Button::X]),
        };
        let out = remap(binds.clone(), &l).unwrap();
        assert_eq!(out.get("View+Menu+X").map(String::as_str), Some("screenshot"));
        assert!(!out.contains_key("View+Menu+RB"));
        // a new bind on a chord already bound keeps its action
        let l = Listen {
            key: None,
            peak: set(&[Button::View, Button::Menu, Button::Y]),
        };
        assert_eq!(remap(binds.clone(), &l).unwrap(), binds);
        let l = Listen {
            key: None,
            peak: set(&[Button::A]),
        };
        assert!(remap(binds, &l).is_err());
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
}
