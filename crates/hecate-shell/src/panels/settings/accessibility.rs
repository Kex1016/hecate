//! Settings › accessibility: the screen zoom, colour filters and key helpers hecate does itself
//! (`accessibility` in its config), and the shell's text size and contrast.
//!
//! The zoom has keys of its own, which change what is on screen and not the config, so its two
//! rows show what hecate says is live. A change here goes to the config and to the live zoom.

use haiiro_iced::Ink;
use haiiro_iced::iced::{Subscription, Task, futures};
use serde_json::json;

use super::Settings;
use super::items::{Column, Control, Entry, Op, Setting};
use super::model::{
    Body, Fb, Group, Item, Num, Page, choice, hchoice, hchoice_l, hnumber, htoggle, note, section as heading,
    toggle,
};
use super::slot::{Slot, SlotId, Use};
use super::source::Mark;
use crate::config::schema::section;
use crate::core::panel::Ctx;
use crate::ipc::compositor::request;

section! {
    /// The shell's own settings for this page (`accessibility`).
    pub struct Accessibility {
        /// `normal`, `large` or `larger`: the shell's and its apps' text at 16, 24 or 32 pixels.
        text_size: String = "normal".to_owned(),
        /// Brighter muted text, solid lines, no dither behind text.
        stronger_contrast: bool = false,
    }
}

pub const PAGE: Page = Page {
    id: "accessibility",
    group: Group::Hecate,
    keywords: "zoom magnifier sticky slow bounce mouse keys colour blind filter protanopia deuteranopia tritanopia grey inverted contrast",
    note: "saved to ~/.config/hecate/",
    body: Body::Slot(SlotId::Accessibility),
    hidden: false,
};

const ENABLE: &str = "accessibility.zoom.enable";
const LEVEL: &str = "accessibility.zoom.level";
const FILTER: &str = "accessibility.color_filter.kind";
const STRENGTH: &str = "accessibility.color_filter.strength";
const SLOW: &str = "accessibility.slow_keys.enable";
const SLOW_MS: &str = "accessibility.slow_keys.delay_ms";
const BOUNCE: &str = "accessibility.bounce_keys.enable";
const BOUNCE_MS: &str = "accessibility.bounce_keys.delay_ms";
const MOUSE: &str = "accessibility.mouse_keys.enable";
const SPEED: &str = "accessibility.mouse_keys.speed";

const LEVELS: std::ops::RangeInclusive<f64> = 1.5..=8.;
const DEFAULT_LEVEL: f64 = 2.;
const FILTERS: &[&str] = &[
    "none",
    "protanopia",
    "deuteranopia",
    "tritanopia",
    "grey",
    "inverted",
];
const SPEEDS: &[&str] = &["slow", "normal", "fast"];
const DELAY: Num = Num::new(50., 2000.).step(50.).unit(" ms");

const COLUMNS: [&[Item]; 2] = [
    &[
        heading("seeing"),
        htoggle("screen zoom", ENABLE, false)
            .desc("The whole screen, larger. The key works anywhere, the lock screen included."),
        hnumber("zoom", LEVEL, Fb::Float(DEFAULT_LEVEL), Num::new(1.5, 8.))
            .desc("Or Mod+Alt and the scroll wheel. From 1.5x to 8x."),
        hchoice_l(
            "the view follows",
            "accessibility.zoom.follow",
            "pointer_and_typing",
            &["pointer", "pointer_and_typing"],
            &["the pointer", "the pointer and what you type"],
        )
        .desc("It moves when the pointer nears its edge. Typing brings the caret into view."),
        hchoice("colour filter", FILTER, "none", FILTERS)
            .desc("For protanopia, deuteranopia or tritanopia, or the screen in grey, or inverted."),
        hnumber(
            "filter strength",
            STRENGTH,
            Fb::Float(1.),
            Num::new(10., 100.).step(10.).div(0.01).unit("%"),
        ),
        choice(
            "larger text",
            "accessibility.textSize",
            &["normal", "large", "larger"],
        )
        .desc("The shell and its apps. 16, 24 or 32 pixels."),
        toggle("stronger contrast", "accessibility.strongerContrast")
            .desc("Brighter muted text, solid lines, no dither behind text."),
        toggle("reduced motion", "motion.reduced").desc("Transitions cut, the blobs stand still."),
    ],
    &[
        heading("typing"),
        htoggle("sticky keys", "accessibility.sticky_keys.enable", false).desc(
            "Shift, Ctrl, Alt and Mod stay down for the next key. Twice locks one. The bar shows which.",
        ),
        htoggle("slow keys", SLOW, false).desc("A key counts once it has been held a while."),
        hnumber("hold a key for", SLOW_MS, Fb::Int(300), DELAY),
        htoggle("bounce keys", BOUNCE, false).desc("The same key again right away is dropped."),
        hnumber("drop a repeat within", BOUNCE_MS, Fb::Int(300), DELAY),
        heading("pointing"),
        htoggle("mouse keys", MOUSE, false).desc("The number pad moves the pointer and clicks."),
        hchoice("pointer speed", SPEED, "normal", SPEEDS),
        heading("before login"),
        note(
            "All of it works on the login and lock screens. The login screen has its own short list, in its bottom left corner.",
        ),
        note("Everything here is off until you turn it on. No hidden key turns it on for you."),
    ],
];

const COUNT: usize = {
    let mut count = 0;
    let mut c = 0;
    while c < COLUMNS.len() {
        let mut i = 0;
        while i < COLUMNS[c].len() {
            if let Item::Row(_) = COLUMNS[c][i] {
                count += 1;
            }
            i += 1;
        }
        c += 1;
    }
    count
};

/// The rows of [`COLUMNS`] for the search.
const ENTRIES: [(&str, &str, &str); COUNT] = {
    let mut out = [("", "", ""); COUNT];
    let mut at = 0;
    let mut under = "";
    let mut c = 0;
    while c < COLUMNS.len() {
        let mut i = 0;
        while i < COLUMNS[c].len() {
            match COLUMNS[c][i] {
                Item::Section(name) => under = name,
                Item::Row(row) => {
                    out[at] = (under, row.name, row.desc);
                    at += 1;
                }
                Item::Note { .. } => {}
            }
            i += 1;
        }
        c += 1;
    }
    out
};

/// What `x` asks of a changed row: `back:<key>`.
const BACK: &str = "back:";

/// A row that is only of use while another one is on.
fn needed(settings: &Settings, key: &str) -> bool {
    let on = |key| settings.hecate.value(key, &json!(false)) == json!(true);
    match key {
        STRENGTH => settings.hecate.value(FILTER, &json!("none")) != json!("none"),
        SLOW_MS => on(SLOW),
        BOUNCE_MS => on(BOUNCE),
        SPEED => on(MOUSE),
        _ => true,
    }
}

/// The values of a choice too long for segments, stepped through.
fn spun(key: &str) -> Option<(&'static [&'static str], &'static str)> {
    match key {
        FILTER => Some((FILTERS, "none")),
        SPEED => Some((SPEEDS, "normal")),
        _ => None,
    }
}

/// The keys of the zoom's actions, as hecate has them bound.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keys {
    toggle: Option<String>,
    zoom_in: Option<String>,
    zoom_out: Option<String>,
}

impl Keys {
    fn of(binds: &[hecate_ipc::Bind]) -> Keys {
        let first = |action: &str| {
            let does = |b: &&hecate_ipc::Bind| {
                b.action.as_str().or_else(|| b.action["action"].as_str()) == Some(action)
                    && !b.key.contains("Wheel")
            };
            let key = &binds.iter().find(does)?.key;
            Some(match key.rsplit_once('+') {
                Some((mods, "equal")) => format!("{mods}+="),
                Some((mods, "minus")) => format!("{mods}+-"),
                _ => key.clone(),
            })
        };
        Keys {
            toggle: first("toggle_zoom"),
            zoom_in: first("zoom_in"),
            zoom_out: first("zoom_out"),
        }
    }
}

#[derive(Default)]
pub struct State {
    keys: Keys,
    /// How far in the screen is, as hecate says. None when it isn't zoomed.
    live: Option<f64>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Keys(Keys),
    Live(Option<f64>),
    Done,
}

impl State {
    fn level(&self, settings: &Settings) -> f64 {
        let kept = settings.hecate.value(LEVEL, &json!(DEFAULT_LEVEL));
        self.live
            .or(kept.as_f64())
            .unwrap_or(DEFAULT_LEVEL)
            .clamp(*LEVELS.start(), *LEVELS.end())
    }

    fn adjust(&self, settings: &Settings, set: &mut Setting) {
        let Op::Hecate(key) = set.op.clone() else {
            return;
        };
        let hecate = &settings.hecate;
        set.mark = hecate.nix.mark(&key, hecate.edits.get(&key));
        set.enabled = needed(settings, &key) && set.mark != Some(Mark::NixOnly);
        if set.mark == Some(Mark::Yours) {
            set.reset = Some(Op::Slot(format!("{BACK}{key}")));
        }
        if set.mark == Some(Mark::NixOnly) {
            set.option = Some(hecate.nix.only_option().to_owned());
        }
        match key.as_str() {
            ENABLE => {
                if let Control::Toggle { on, .. } = &mut set.ctl {
                    *on = self.live.is_some();
                }
                set.keys = self.keys.toggle.iter().cloned().collect();
            }
            LEVEL => {
                let text = format!("{}x", super::items::fmt_num(self.level(settings)));
                set.ctl = Control::Spin { text };
                set.keys = self
                    .keys
                    .zoom_in
                    .iter()
                    .chain(&self.keys.zoom_out)
                    .cloned()
                    .collect();
            }
            _ => match spun(&key) {
                Some((_, fallback)) => {
                    let now = settings.hecate.value(&key, &json!(fallback));
                    let text = now.as_str().unwrap_or(fallback).to_owned();
                    set.ctl = Control::Spin { text };
                }
                None => return,
            },
        }
        set.op = Op::Slot(key);
    }
}

/// Zoom to `level`, or not at all.
fn go(level: Option<f64>) -> Task<Msg> {
    let action = json!({ "zoom_to": level.unwrap_or(1.) });
    Task::perform(
        async move {
            let ask = hecate_ipc::Request::Action { action, target: None };
            let asked = crate::services::hub::runtime().spawn(request(ask)).await;
            if let Ok(Err(e)) = asked {
                tracing::warn!("settings: zoom: {e}");
            }
        },
        |()| Msg::Done,
    )
}

impl State {
    /// Takes a change back to what the Nix config sets, the live zoom with it.
    fn back(&mut self, settings: &mut Settings, key: &str) -> Task<Msg> {
        let nix = settings.hecate.nix.value(key).cloned();
        if !settings.hecate.unset(key) {
            return Task::none();
        }
        let level = match (key, self.live) {
            (ENABLE, _) if nix != Some(json!(true)) => None,
            (ENABLE, _) => Some(self.level(settings)),
            (LEVEL, Some(_)) => nix.and_then(|v| v.as_f64()),
            _ => return Task::none(),
        };
        self.live = level.map(|l| l.clamp(*LEVELS.start(), *LEVELS.end()));
        go(self.live)
    }
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &ENTRIES;

    fn columns(&self, settings: &Settings) -> Vec<Column> {
        let mut columns: Vec<Column> = COLUMNS.iter().map(|c| settings.column(c)).collect();
        for entry in columns.iter_mut().flatten() {
            match entry {
                Entry::Setting(set) => self.adjust(settings, set),
                Entry::Note { ink, code, .. } => (*ink, *code) = (Ink::Muted, false),
                _ => {}
            }
        }
        columns
    }

    fn meta(&self, _settings: &Settings) -> Option<String> {
        Some(Self::ENTRIES.len().to_string())
    }

    fn used(&mut self, settings: &mut Settings, key: &str, what: Use, _ctx: &Ctx) -> Task<Msg> {
        if let Some(key) = key.strip_prefix(BACK) {
            return self.back(settings, key);
        }
        match (key, what) {
            (ENABLE, Use::Toggle(on)) => {
                let level = self.level(settings);
                self.live = on.then_some(level);
                settings.hecate.set(ENABLE, json!(on));
                go(self.live)
            }
            (LEVEL, Use::Step(by, _)) => {
                let level =
                    (self.level(settings) + 0.5 * f64::from(by)).clamp(*LEVELS.start(), *LEVELS.end());
                settings.hecate.set(LEVEL, super::items::json_num(level));
                if self.live.is_none() {
                    return Task::none();
                }
                self.live = Some(level);
                go(self.live)
            }
            (key, Use::Step(by, _)) => {
                if let Some((values, fallback)) = spun(key) {
                    let now = settings.hecate.value(key, &json!(fallback));
                    let at = values.iter().position(|v| now == json!(v)).unwrap_or(0);
                    let next = at.saturating_add_signed(by as isize).min(values.len() - 1);
                    settings.hecate.set(key, json!(values[next]));
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn update(&mut self, _settings: &mut Settings, msg: Msg, _ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Keys(keys) => self.keys = keys,
            Msg::Live(live) => self.live = live,
            Msg::Done => {}
        }
        Task::none()
    }

    fn shown(&mut self, _settings: &mut Settings, ctx: &Ctx) -> Task<Msg> {
        self.live = live(ctx);
        Task::perform(
            async {
                let binds = crate::services::hub::runtime()
                    .spawn(request(hecate_ipc::Request::Binds))
                    .await;
                match binds {
                    Ok(Ok(hecate_ipc::Payload::Binds(binds))) => Keys::of(&binds),
                    _ => Keys::default(),
                }
            },
            Msg::Keys,
        )
    }

    /// A new subscription whenever the zoom changed, which says so once.
    fn subscription(&self, ctx: &Ctx) -> Subscription<Msg> {
        let now = live(ctx).map(f64::to_bits);
        Subscription::run_with(("accessibility-zoom", now), |(_, now)| {
            futures::stream::iter([Msg::Live(now.map(f64::from_bits))])
        })
    }
}

fn live(ctx: &Ctx) -> Option<f64> {
    let now = &ctx.compositor.accessibility;
    now.zoomed.then_some(now.zoom_level)
}

#[cfg(test)]
#[path = "accessibility/tests.rs"]
mod tests;
