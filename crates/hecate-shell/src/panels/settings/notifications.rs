//! Settings › notifications (board Notifications): do not disturb and its hours, the popups, and
//! a rule for each app that differs from the one for any app. The page draws itself, since its
//! right half is a table ([`super::slot`]); what the keys and the mouse do is one [`Act`] on one
//! [`Stop`], which [`changes`] turns into config keys. The section is the shell's
//! `notifications` config; what it means is in [`rules`].

use std::sync::Arc;

use haiiro_iced::iced;
use haiiro_iced::tokens::CH;
use haiiro_iced::{Ink, InkButton, Toggle, body, caption, deco, draw, label, scroll, segmented, spin};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Column, Row, Space, container, row, stack};
use iced::{Alignment, Element, Length, Padding, Subscription, Task};
use serde_json::{Map, Value, json};

use super::PAGE_SCROLL;
use super::model::{Body, Group, Page};
use super::slot::{Keyed, Slot, SlotId};
use super::view::PAGE_CURSOR;
use super::{Settings, Zone};
use crate::config::Config;
use crate::config::schema::section;
use crate::core::panel::Ctx;
use crate::panels::widgets::time::now_ms;
use crate::services::notifications::rules::{self, AppRule, FOREVER, OnLock, Rules, SOUNDS};
use crate::services::notifications::{self as server, Notifications as Server, Seen};
use crate::services::{self, Handle};

section! {
    pub struct Notifications {
        /// Milliseconds a popup stays.
        timeout: i64 = 5000,
        /// Hold popups back while a window fills the focused screen.
        silent_in_fullscreen: bool = true,
        /// And while the screen is shared or recorded.
        silent_while_shared: bool = true,
        /// Do not disturb by the clock.
        quiet: Quiet = Quiet::default(),
        through: Through = Through::default(),
        /// What was held back: `wait` in the quick panel, or pop up `after`.
        held: String = "wait".to_owned(),
        /// `top-right`, `top-left`, `bottom-right` or `bottom-left`.
        corner: String = "top-right".to_owned(),
        /// The rule for any app.
        popups: bool = true,
        sound: Sound = Sound::default(),
        /// The apps that differ, by their names in small letters: `popups`, `sound`,
        /// `soundName`, `lock` (as `lock.notifications`), `through`, `reply` and `muted` (until
        /// then in milliseconds, 0 for good). What is left out follows the rule for any app.
        apps: Map<String, Value> = Map::new(),
    }
}

section! {
    pub struct Quiet {
        enable: bool = false,
        from: String = "22:00".to_owned(),
        to: String = "07:00".to_owned(),
        /// The days it starts on, 1 for Monday.
        days: Vec<i64> = (1..=7).collect(),
    }
}

section! {
    /// What comes through do not disturb.
    pub struct Through {
        urgent: bool = true,
        alarms: bool = true,
        calls: bool = false,
    }
}

section! {
    pub struct Sound {
        enable: bool = false,
        /// A name of the freedesktop sound theme.
        name: String = "message-new-instant".to_owned(),
    }
}

pub const PAGE: Page = Page {
    id: "notifications",
    group: Group::Shell,
    keywords: "popups toasts sound lock screen mute do not disturb schedule quiet reply apps",
    note: "the quick panel's switch is the same do not disturb",
    body: Body::Slot(SlotId::Notifications),
    hidden: false,
};

const CORNERS: [(&str, &str); 4] = [
    ("top-right", "top right"),
    ("top-left", "top left"),
    ("bottom-right", "bottom right"),
    ("bottom-left", "bottom left"),
];
const DAY: i32 = 24 * 60;
/// The step of the hours of quiet, in minutes.
const QUARTER: i32 = 15;
/// Seconds a popup may stay.
const STAY: std::ops::RangeInclusive<i64> = 1..=30;
const HOUR_MS: i64 = 3_600_000;

/// A row of the table and how many show at once; the rest scroll.
const ROW_H: f32 = 24.;
const ROWS: usize = 10;
const LIST: &str = "settings-notifications-apps";
/// A row's height: with larger text the name has a line of its own, or two letters of it are
/// left beside the columns.
fn row_h() -> f32 {
    if haiiro_iced::access::scale() > 1. {
        ROW_H * 2. - 4.
    } else {
        ROW_H
    }
}
/// Widths of the table's columns after the name.
const COLS: [f32; 4] = [64., 56., 96., 96.];

/// What the keys are on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Stop {
    #[default]
    Dnd,
    From,
    To,
    Days,
    Fullscreen,
    Shared,
    Through,
    Held,
    Corner,
    Stay,
    Lock,
    SoundName,
    Sound,
    /// A row of the table: the app is [`State::app`].
    App,
    /// A row of the box under it.
    Its(Field),
}

/// A rule's part, for one app or (`popups`, `sound`, `lock`) for any other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Popups,
    Sound,
    Lock,
    Through,
    Reply,
    Mute,
}

/// What is done to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// One of the words next to each other.
    Pick(usize),
    /// One way or the other: -1 or 1.
    Step(i32),
    /// The other way round: the nth of a row of ticks.
    Tick(usize),
    Press(usize),
}

const LEFT: [Stop; 13] = [
    Stop::Dnd,
    Stop::From,
    Stop::To,
    Stop::Days,
    Stop::Fullscreen,
    Stop::Shared,
    Stop::Through,
    Stop::Held,
    Stop::Corner,
    Stop::Stay,
    Stop::Lock,
    Stop::SoundName,
    Stop::Sound,
];

/// The app of the first row: every app without a rule of its own.
const ANY: &str = "";

#[derive(Default)]
pub struct State {
    at: Stop,
    /// The row of the table, by [`rules::key`].
    app: String,
    /// Which cell of the table's row, day, chip or button.
    sub: usize,
    notes: Arc<server::State>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Notes(Arc<server::State>),
    /// The words about now move on.
    Tick,
    /// The mouse did it.
    Do(Stop, Act),
    Row(String),
    /// A tick in the table.
    Cell(String, usize),
}

/// The rules as the page shows them: the config and what was just written over it.
fn rules_of(settings: &Settings) -> Rules {
    let mut n = json!({});
    for key in [
        "timeout",
        "silentInFullscreen",
        "silentWhileShared",
        "held",
        "corner",
        "popups",
        "apps",
    ] {
        n[key] = settings.get(&format!("notifications.{key}"));
    }
    for (part, keys) in [
        ("quiet", &["enable", "from", "to", "days"][..]),
        ("through", &["urgent", "alarms", "calls"]),
        ("sound", &["enable", "name"]),
    ] {
        n[part] = json!({});
        for key in keys {
            n[part][key] = settings.get(&format!("notifications.{part}.{key}"));
        }
    }
    let lock = json!({ "notifications": settings.get("lock.notifications") });
    let config: Config =
        serde_json::from_value(json!({ "notifications": n, "lock": lock })).unwrap_or_default();
    Rules::new(&config)
}

fn seconds(rules: &Rules) -> i64 {
    (rules.timeout / 1000).clamp(*STAY.start(), *STAY.end())
}

fn next_in<'a>(list: &[(&'a str, &'a str)], now: &str, by: i32) -> &'a str {
    let i = list.iter().position(|(v, _)| *v == now).unwrap_or(0) as i32;
    list[(i + by).rem_euclid(list.len() as i32) as usize].0
}

fn words_of<'a>(list: &[(&str, &'a str)], value: &'a str) -> &'a str {
    list.iter()
        .find(|(v, _)| *v == value)
        .map_or(value, |(_, words)| words)
}

/// One step more or less on the lock screen, up to `most`.
fn lock_step(now: OnLock, by: i32, most: OnLock) -> OnLock {
    let i = OnLock::ALL.iter().position(|l| *l == now).unwrap_or(0) as i32;
    let i = (i + by).clamp(0, OnLock::ALL.len() as i32 - 1) as usize;
    OnLock::ALL[i].min(most)
}

/// The config keys an act writes.
fn changes(
    rules: &Rules,
    apps: &Map<String, Value>,
    app: &str,
    stop: Stop,
    act: Act,
    now: i64,
) -> Vec<(String, Value)> {
    let one = |key: &str, v: Value| vec![(key.to_owned(), v)];
    let time =
        |key: &str, at: i32, by: i32| one(key, json!(rules::hhmm((at + by * QUARTER).rem_euclid(DAY))));
    let hours = &rules.hours;
    match (stop, act) {
        (Stop::Dnd, Act::Pick(i)) => one("notifications.quiet.enable", json!(i == 2)),
        (Stop::From, Act::Step(by)) => time("notifications.quiet.from", hours.from, by),
        (Stop::To, Act::Step(by)) => time("notifications.quiet.to", hours.to, by),
        (Stop::Days, Act::Tick(i)) => {
            let days: Vec<usize> = (0..7)
                .filter(|d| hours.days[*d] != (*d == i))
                .map(|d| d + 1)
                .collect();
            one("notifications.quiet.days", json!(days))
        }
        (Stop::Fullscreen, Act::Pick(i)) => one("notifications.silentInFullscreen", json!(i == 1)),
        (Stop::Shared, Act::Pick(i)) => one("notifications.silentWhileShared", json!(i == 1)),
        (Stop::Through, Act::Tick(i)) => {
            let t = &rules.through;
            match i {
                0 => one("notifications.through.urgent", json!(!t.urgent)),
                1 => one("notifications.through.alarms", json!(!t.alarms)),
                _ => one("notifications.through.calls", json!(!t.calls)),
            }
        }
        (Stop::Held, Act::Step(_)) => one(
            "notifications.held",
            json!(if rules.after { "wait" } else { "after" }),
        ),
        (Stop::Corner, Act::Step(by)) => one(
            "notifications.corner",
            json!(next_in(&CORNERS, &rules.corner, by)),
        ),
        (Stop::Stay, Act::Step(by)) => {
            let s = (seconds(rules) + i64::from(by)).clamp(*STAY.start(), *STAY.end());
            one("notifications.timeout", json!(s * 1000))
        }
        (Stop::Lock, Act::Step(by)) => one(
            "lock.notifications",
            json!(lock_step(rules.lock, by, OnLock::Everything).as_str()),
        ),
        (Stop::SoundName, Act::Step(by)) => one(
            "notifications.sound.name",
            json!(next_in(&SOUNDS, &rules.sound_name, by)),
        ),
        (Stop::Sound, Act::Pick(i)) => one("notifications.sound.enable", json!(i == 1)),
        (Stop::Its(field), act) if app == ANY => match (field, act) {
            (Field::Popups, Act::Pick(i)) => one("notifications.popups", json!(i == 1)),
            (Field::Popups, Act::Tick(_)) => one("notifications.popups", json!(!rules.popups)),
            (Field::Sound, Act::Pick(i)) => one("notifications.sound.enable", json!(i == 1)),
            (Field::Sound, Act::Tick(_)) => one("notifications.sound.enable", json!(!rules.sound)),
            (Field::Sound, Act::Step(by)) => {
                let mut out = Vec::new();
                match sound_step(rules.sound.then_some(rules.sound_name.as_str()), by) {
                    Some(name) => {
                        out.extend(one("notifications.sound.name", json!(name)));
                        out.extend(one("notifications.sound.enable", json!(true)));
                    }
                    None => out.extend(one("notifications.sound.enable", json!(false))),
                }
                out
            }
            (Field::Lock, Act::Step(_)) => changes(rules, apps, app, Stop::Lock, act, now),
            _ => Vec::new(),
        },
        (Stop::Its(field), act) => {
            let old = own_rule(apps, app);
            let mut own = old.map(AppRule::read).unwrap_or_default();
            let is = rules.app(app, now);
            match (field, act) {
                (Field::Popups, Act::Pick(i)) => own.popups = Some(i == 1),
                (Field::Popups, Act::Tick(_)) => own.popups = Some(!is.popups),
                (Field::Sound, Act::Tick(_)) => own.sound = Some(!is.sound),
                (Field::Sound, Act::Step(by)) => {
                    match sound_step(is.sound.then_some(is.sound_name.as_str()), by) {
                        Some(name) => {
                            own.sound = Some(true);
                            own.sound_name = Some(name.to_owned());
                        }
                        None => own.sound = Some(false),
                    }
                }
                (Field::Lock, Act::Step(by)) => own.lock = Some(lock_step(is.lock, by, rules.lock)),
                (Field::Through, Act::Pick(i)) => own.through = Some(i == 1),
                (Field::Reply, Act::Pick(i)) => own.reply = Some(i == 1),
                (Field::Mute, Act::Press(_)) if is.muted.is_some() => own.muted = None,
                (Field::Mute, Act::Press(i)) => {
                    own.muted = Some(match i {
                        0 => now + HOUR_MS,
                        1 => rules::tomorrow(now),
                        _ => FOREVER,
                    });
                }
                _ => return Vec::new(),
            }
            one("notifications.apps", with_rule(apps, app, Some(own.write(old))))
        }
        _ => Vec::new(),
    }
}

/// No sound, then the sounds, round.
fn sound_step(now: Option<&str>, by: i32) -> Option<&'static str> {
    let i = now.map_or(0, |n| {
        1 + SOUNDS.iter().position(|(v, _)| *v == n).unwrap_or(0) as i32
    });
    match (i + by).rem_euclid(SOUNDS.len() as i32 + 1) {
        0 => None,
        i => Some(SOUNDS[i as usize - 1].0),
    }
}

fn own_rule<'a>(apps: &'a Map<String, Value>, app: &str) -> Option<&'a Value> {
    apps.iter().find(|(k, _)| rules::key(k) == app).map(|(_, v)| v)
}

/// The apps' rules with this app's changed, or taken out.
fn with_rule(apps: &Map<String, Value>, app: &str, rule: Option<Value>) -> Value {
    let mut out: Map<String, Value> = apps
        .iter()
        .filter(|(k, _)| rules::key(k) != app)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if let Some(rule) = rule.filter(|r| r.as_object().is_none_or(|m| !m.is_empty())) {
        out.insert(app.to_owned(), rule);
    }
    Value::Object(out)
}

/// "until 23:00", with the day when that is not within a day, or "for good".
fn muted_words(until: i64, now: i64) -> String {
    if until == FOREVER {
        "for good".into()
    } else if until - now < 24 * HOUR_MS {
        format!("until {}", rules::clock(until))
    } else {
        format!("for {} days", (until - now) / (24 * HOUR_MS) + 1)
    }
}

/// "14 today · last 21:12".
fn seen_words(seen: &Seen, now: i64) -> String {
    if seen.last == 0 {
        return "nothing from it yet".into();
    }
    if seen.day != server::store::day(now) {
        return format!("last {} ago", crate::panels::notify::age(seen.last, now));
    }
    format!("{} today · last {}", seen.count, rules::clock(seen.last))
}

impl State {
    fn quiet(&self) -> Option<rules::Hush> {
        // the rail asks while the page is closed, when nothing is listened to
        if Handle::<Server>::is_running() {
            return Handle::<Server>::get().state().quiet;
        }
        self.notes.quiet
    }

    fn silent(&self) -> bool {
        self.notes.silent
    }

    /// The table: any other app, then every app that has sent something or has a rule.
    fn apps(&self, rules: &Rules) -> Vec<String> {
        let mut names: Vec<String> = self.notes.apps.keys().chain(rules.apps.keys()).cloned().collect();
        names.sort();
        names.dedup();
        names.insert(0, ANY.to_owned());
        names
    }

    /// The rows of the box under the table.
    fn fields(&self, rules: &Rules) -> Vec<Field> {
        let mut out = vec![Field::Popups, Field::Sound, Field::Lock];
        if self.app != ANY {
            out.push(Field::Through);
            let replies = self.notes.apps.get(&self.app).is_some_and(|s| s.replies);
            if replies || rules.apps.get(&self.app).is_some_and(|r| r.reply.is_some()) {
                out.push(Field::Reply);
            }
            out.push(Field::Mute);
        }
        out
    }

    /// How many places ← → have in the row the keys are on; 0 for a spin.
    fn parts(&self, rules: &Rules, now: i64) -> usize {
        match self.at {
            Stop::Days => 7,
            Stop::Through | Stop::App => 3,
            Stop::Its(Field::Mute) if rules.app(&self.app, now).muted.is_none() => 3,
            Stop::Its(Field::Mute) => 1,
            _ => 0,
        }
    }

    fn picked(&self, rules: &Rules, now: i64) -> Option<(usize, usize)> {
        let is = rules.app(&self.app, now);
        let bool = |on: bool| Some((usize::from(on), 2));
        match self.at {
            Stop::Dnd if rules.hours.enable => Some((2, 3)),
            Stop::Dnd => Some((usize::from(self.silent()), 3)),
            Stop::Fullscreen => bool(rules.in_fullscreen),
            Stop::Shared => bool(rules.while_shared),
            Stop::Sound => bool(rules.sound),
            Stop::Its(Field::Popups) if self.app == ANY => bool(rules.popups),
            Stop::Its(Field::Popups) => bool(is.popups),
            Stop::Its(Field::Through) => bool(is.through),
            Stop::Its(Field::Reply) => bool(is.reply),
            _ => None,
        }
    }

    fn go(&mut self, at: Stop) {
        self.at = at;
        self.sub = 0;
    }

    fn move_by(&mut self, by: i32, rules: &Rules) -> Task<Msg> {
        match self.at {
            Stop::App => {
                let apps = self.apps(rules);
                let i = apps.iter().position(|a| *a == self.app).unwrap_or(0) as i32 + by;
                if i < 0 {
                    self.go(Stop::Sound);
                } else if let Some(app) = apps.get(i as usize) {
                    self.app = app.clone();
                }
                self.follow(rules)
            }
            Stop::Its(field) => {
                let fields = self.fields(rules);
                let i = fields.iter().position(|f| *f == field).unwrap_or(0) as i32 + by;
                if i < 0 {
                    self.go(Stop::App);
                } else if let Some(field) = fields.get(i as usize) {
                    self.go(Stop::Its(*field));
                }
                Task::none()
            }
            at => {
                let skip = |s: &Stop| !rules.hours.enable && matches!(s, Stop::From | Stop::To | Stop::Days);
                let stops: Vec<Stop> = LEFT.into_iter().filter(|s| !skip(s)).collect();
                let i = stops.iter().position(|s| *s == at).unwrap_or(0) as i32 + by;
                if let Some(at) = stops.get(i.max(0) as usize) {
                    self.go(*at);
                    Task::none()
                } else {
                    self.go(Stop::App);
                    self.follow(rules)
                }
            }
        }
    }

    /// Keeps the table's row in sight.
    fn follow(&self, rules: &Rules) -> Task<Msg> {
        let i = self.apps(rules).iter().position(|a| *a == self.app).unwrap_or(0);
        let y = (i as f32 - (ROWS / 2) as f32).max(0.) * row_h();
        iced::widget::operation::scroll_to(
            LIST,
            iced::widget::operation::AbsoluteOffset {
                x: Some(0.),
                y: Some(y),
            },
        )
    }

    fn act(&mut self, settings: &mut Settings, stop: Stop, act: Act, ctx: &Ctx) {
        let rules = rules_of(settings);
        let apps = settings
            .get("notifications.apps")
            .as_object()
            .cloned()
            .unwrap_or_default();
        for (key, value) in changes(&rules, &apps, &self.app, stop, act, now_ms()) {
            settings.write_cfg(&key, value);
        }
        if let (Stop::Dnd, Act::Pick(i @ (0 | 1))) = (stop, act) {
            Handle::<Server>::get().send(server::Command::SetSilent(i == 1));
        }
        // a new sound is heard
        if let (Stop::SoundName | Stop::Its(Field::Sound), Act::Step(_)) = (stop, act) {
            let new = rules_of(settings);
            let (on, name) = match (stop, self.app.as_str()) {
                (Stop::SoundName, _) => (true, new.sound_name),
                (_, ANY) => (new.sound, new.sound_name),
                (_, app) => {
                    let is = new.app(app, now_ms());
                    (is.sound, is.sound_name)
                }
            };
            if on {
                services::sounds::play(&name, &ctx.config);
            }
        }
    }

    /// Space or Enter where the keys are.
    fn press(&mut self, settings: &mut Settings, rules: &Rules, ctx: &Ctx) {
        let (at, sub) = (self.at, self.sub);
        let act = match at {
            Stop::Days | Stop::Through => Act::Tick(sub),
            Stop::Its(Field::Mute) => Act::Press(sub),
            _ => match self.picked(rules, now_ms()) {
                Some((i, n)) => Act::Pick((i + 1) % n),
                None => Act::Step(1),
            },
        };
        self.act(settings, at, act, ctx);
    }

    /// A tick of the table's row: the lock screen's goes round.
    fn cell(&mut self, settings: &mut Settings, rules: &Rules, cell: usize, ctx: &Ctx) {
        let (field, act) = match cell {
            0 => (Field::Popups, Act::Tick(0)),
            1 => (Field::Sound, Act::Tick(0)),
            _ => {
                let (is, most) = if self.app == ANY {
                    (rules.lock, OnLock::Everything)
                } else {
                    (rules.app(&self.app, now_ms()).lock, rules.lock)
                };
                let back = -(OnLock::ALL.len() as i32);
                (Field::Lock, Act::Step(if is >= most { back } else { 1 }))
            }
        };
        self.act(settings, Stop::Its(field), act, ctx);
    }
}

impl State {
    fn press_key(
        &mut self,
        settings: &mut Settings,
        key: &Key,
        mods: keyboard::Modifiers,
        captured: bool,
        ctx: &Ctx,
    ) -> Keyed<Msg> {
        if captured || mods.control() || mods.alt() || mods.logo() {
            return Keyed::Pass;
        }
        let now = now_ms();
        let rules = rules_of(settings);
        let parts = self.parts(&rules, now);
        let on_app = matches!(self.at, Stop::App | Stop::Its(_)) && self.app != ANY;
        let side = match key.as_ref() {
            Key::Named(Named::ArrowDown) | Key::Character("j") => {
                return Keyed::Done(self.move_by(1, &rules));
            }
            Key::Named(Named::ArrowUp) | Key::Character("k") => return Keyed::Done(self.move_by(-1, &rules)),
            Key::Named(Named::ArrowLeft) | Key::Character("h") => -1,
            Key::Named(Named::ArrowRight) | Key::Character("l") => 1,
            Key::Named(Named::Escape) => {
                if let Stop::Its(_) = self.at {
                    self.go(Stop::App);
                    return Keyed::Done(Task::none());
                }
                return Keyed::Back;
            }
            Key::Named(Named::Enter) if self.at == Stop::App => {
                self.go(Stop::Its(Field::Popups));
                return Keyed::Done(Task::none());
            }
            Key::Named(Named::Space) if self.at == Stop::App => {
                self.cell(settings, &rules, self.sub, ctx);
                return Keyed::Done(Task::none());
            }
            Key::Named(Named::Enter | Named::Space) => {
                self.press(settings, &rules, ctx);
                return Keyed::Done(Task::none());
            }
            Key::Character("m") if on_app => {
                self.act(settings, Stop::Its(Field::Mute), Act::Press(2), ctx);
                return Keyed::Done(Task::none());
            }
            Key::Character(c @ ("1" | "2" | "3")) if on_app => {
                let i = c.parse::<usize>().unwrap_or(1) - 1;
                if rules.app(&self.app, now).muted.is_some() {
                    // from one mute to another, not off
                    self.act(settings, Stop::Its(Field::Mute), Act::Press(0), ctx);
                }
                self.act(settings, Stop::Its(Field::Mute), Act::Press(i), ctx);
                return Keyed::Done(Task::none());
            }
            Key::Character("x") if on_app => {
                let apps = settings.get("notifications.apps");
                if let Some(apps) = apps.as_object().filter(|a| own_rule(a, &self.app).is_some()) {
                    let left = with_rule(apps, &self.app, None);
                    settings.write_cfg("notifications.apps", left);
                }
                return Keyed::Done(Task::none());
            }
            _ => return Keyed::Pass,
        };
        // ← →: along the row, and over its edge to the rail or the table
        if parts > 0 || self.picked(&rules, now).is_some() {
            let (i, n) = self.picked(&rules, now).unwrap_or((self.sub, parts));
            let to = i as i32 + side;
            if (0..n as i32).contains(&to) {
                if parts > 0 {
                    self.sub = to as usize;
                } else {
                    self.act(settings, self.at, Act::Pick(to as usize), ctx);
                }
            } else {
                match (self.at, side) {
                    (Stop::Its(_), _) | (Stop::App, 1) => {}
                    (Stop::App, _) => self.go(Stop::Dnd),
                    (_, -1) => return Keyed::Back,
                    _ => {
                        self.go(Stop::App);
                        return Keyed::Done(self.follow(&rules));
                    }
                }
            }
        } else {
            self.act(settings, self.at, Act::Step(side), ctx);
        }
        Keyed::Done(Task::none())
    }
}

/// What [`crate::panels::common::reveal`] looks for, when it has the keys.
fn marked<'a>(on: bool, e: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    if on {
        container(e).id(PAGE_CURSOR).into()
    } else {
        e.into()
    }
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("do not disturb", "do not disturb", "off, on or by the clock"),
        ("do not disturb", "quiet from", "the hours and days of quiet"),
        ("do not disturb", "while a game is fullscreen", ""),
        (
            "do not disturb",
            "while the screen is shared or recorded",
            "nothing pops up into a stream",
        ),
        (
            "do not disturb",
            "still comes through",
            "urgent ones, alarms, calls",
        ),
        (
            "do not disturb",
            "what was held back",
            "waits or pops up when it ends",
        ),
        ("popups", "corner", ""),
        ("popups", "stay for", "seconds a popup stays"),
        (
            "popups",
            "on the lock screen",
            "hidden, a count, app only or everything",
        ),
        ("popups", "sound", ""),
        (
            "apps",
            "apps",
            "popups, sound, lock screen, mute and replies for one app",
        ),
    ];

    fn meta(&self, settings: &Settings) -> Option<String> {
        if let Some(hush) = self.quiet() {
            return Some(match hush.until {
                Some(t) => format!("until {}", rules::clock(t)),
                None => "quiet".into(),
            });
        }
        let hours = rules_of(settings).hours;
        let next = hours.next(now_ms()).map(|t| format!("from {}", rules::clock(t)));
        Some(next.unwrap_or_default())
    }

    fn draws(&self) -> bool {
        true
    }

    fn from_pointer(msg: &Msg) -> bool {
        matches!(msg, Msg::Do(..) | Msg::Row(_) | Msg::Cell(..))
    }

    fn hints(&self) -> &'static [(&'static str, &'static str)] {
        match self.at {
            Stop::App => &[
                ("j k", "row"),
                ("h l", "column"),
                ("space", "tick"),
                ("enter", "its rule"),
                ("m", "mute the app"),
                ("1 2 3", "for how long"),
                ("x", "back to the rule for any app"),
                ("/", "search"),
            ],
            Stop::Its(_) => &[
                ("j k", "row"),
                ("h l", "change"),
                ("m", "mute the app"),
                ("1 2 3", "for how long"),
                ("x", "back to the rule for any app"),
                ("esc", "the apps"),
            ],
            _ => &[
                ("j k", "row"),
                ("h l", "change"),
                ("space", "tick"),
                ("/", "search"),
            ],
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Msg> {
        // a page must not start the server: with the popups switched off another one has the name
        let mut subs = vec![iced::time::every(std::time::Duration::from_secs(20)).map(|_| Msg::Tick)];
        if Handle::<Server>::is_running() {
            subs.push(services::watch::<Server>(ctx).map(Msg::Notes));
        }
        Subscription::batch(subs)
    }

    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<Msg> {
        if Handle::<Server>::is_running() {
            self.notes = Handle::<Server>::get().state();
        }
        Task::none()
    }

    fn update(&mut self, settings: &mut Settings, msg: Msg, ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Notes(s) => {
                self.notes = s;
                return Task::none();
            }
            Msg::Tick => return Task::none(),
            Msg::Do(stop, act) => {
                self.at = stop;
                self.sub = match act {
                    Act::Tick(i) | Act::Press(i) => i,
                    _ => 0,
                };
                self.act(settings, stop, act, ctx);
            }
            Msg::Row(app) => {
                self.app = app;
                self.at = Stop::App;
            }
            Msg::Cell(app, cell) => {
                self.app = app;
                self.at = Stop::App;
                self.sub = cell;
                let rules = rules_of(settings);
                self.cell(settings, &rules, cell, ctx);
            }
        }
        // the page moves its own cursor: nothing keeps the focus a click gave it
        iced::widget::operation::focus(iced::widget::Id::new("settings-notifications-none"))
    }

    fn key(
        &mut self,
        settings: &mut Settings,
        key: &Key,
        mods: keyboard::Modifiers,
        captured: bool,
        ctx: &Ctx,
    ) -> Keyed<Msg> {
        let at = self.at;
        match self.press_key(settings, key, mods, captured, ctx) {
            // the page follows the keys
            Keyed::Done(task) if self.at != at => Keyed::Done(Task::batch([
                task,
                crate::panels::common::reveal(PAGE_SCROLL, PAGE_CURSOR),
            ])),
            other => other,
        }
    }

    fn view<'a>(&'a self, settings: &'a Settings, _ctx: &'a Ctx) -> Element<'a, Msg> {
        let now = now_ms();
        let page = View {
            s: self,
            rules: rules_of(settings),
            now,
            keys: settings.zone == Zone::Page,
        };
        let halves = crate::panels::common::sides(
            vec![
                (page.left().width(Length::FillPortion(1)).into(), 1),
                (page.right().width(Length::FillPortion(1)).into(), 1),
            ],
            32.,
        );
        scroll(halves).id(PAGE_SCROLL).height(Length::Fill).into()
    }
}

/// One drawing of the page.
struct View<'a> {
    s: &'a State,
    rules: Rules,
    now: i64,
    /// The keys are on the page rather than on the rail.
    keys: bool,
}

impl<'a> View<'a> {
    fn on(&self, stop: Stop) -> bool {
        self.keys && self.s.at == stop
    }

    /// A control, with the focus outline while the keys are on it.
    fn focus(&self, stop: Stop, control: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
        ring(self.on(stop), control)
    }

    fn heading(&self, words: &'a str, quiet: String, first: bool) -> Element<'a, Msg> {
        row![
            haiiro_iced::shell::heading(words, first),
            Space::new().width(Length::Fill),
            caption(quiet).ink(Ink::Muted),
        ]
        .align_y(Alignment::Center)
        .into()
    }

    /// A row with a hairline over it.
    fn row(
        &self,
        name: &'a str,
        desc: &'a str,
        stops: &[Stop],
        live: bool,
        controls: Vec<Element<'a, Msg>>,
    ) -> Element<'a, Msg> {
        self.line(name, desc, stops, live, true, controls)
    }

    /// A row: its name left, its controls right, a band while it has the keys.
    fn line(
        &self,
        name: &'a str,
        desc: &'a str,
        stops: &[Stop],
        live: bool,
        ruled: bool,
        controls: Vec<Element<'a, Msg>>,
    ) -> Element<'a, Msg> {
        let on = stops.iter().any(|s| self.on(*s));
        let mut words = Column::new()
            .spacing(2)
            .width(Length::Fill)
            .push(body(name).ink(if live { Ink::Text } else { Ink::Muted }).wrap());
        if !desc.is_empty() {
            words = words.push(caption(desc).ink(Ink::Muted).wrap().width(Length::Fill));
        }
        let controls = Row::with_children(controls)
            .spacing(10)
            .align_y(Alignment::Center);
        let row = deco(crate::panels::common::label_row(words, controls, 12.))
            .width(Length::Fill)
            .padding([7., 8.])
            .under(move |r, b| {
                if on {
                    draw::rect(r, b, Ink::Overlay);
                }
                if ruled {
                    draw::hline(r, b.x, b.y, b.width, Ink::InkHairline);
                }
            });
        marked(on, row)
    }

    fn off_on(&self, stop: Stop, on: bool) -> Element<'a, Msg> {
        let words = segmented(["off", "on"], usize::from(on), move |i| {
            Msg::Do(stop, Act::Pick(i))
        });
        self.focus(stop, words)
    }

    fn step(&self, stop: Stop, words: impl Into<String>, cells: usize) -> Element<'a, Msg> {
        self.focus(stop, spin(words, cells, move |by| Msg::Do(stop, Act::Step(by))))
    }

    fn left(&self) -> Column<'a, Msg> {
        let r = &self.rules;
        let hours = &r.hours;
        let now = match self.s.quiet() {
            Some(hush) => format!("now: quiet {}", hush.until_words()),
            None => match hours.next(self.now) {
                Some(t) => format!("now: popups, quiet at {}", rules::clock(t)),
                None => "now: popups".into(),
            },
        };
        let dnd = if hours.enable {
            2
        } else {
            usize::from(self.s.silent())
        };
        let mut days = Row::new().spacing(2);
        for (i, letter) in ["m", "t", "w", "t", "f", "s", "s"].into_iter().enumerate() {
            let on = hours.days[i];
            let day = deco(body(letter).ink(if on { Ink::Text } else { Ink::Muted }))
                .padding([0., 4.])
                .under(move |r, b| {
                    if on {
                        draw::rect(r, b, Ink::Pine);
                    }
                });
            let day = haiiro_iced::card(i, day).on_press(Msg::Do(Stop::Days, Act::Tick(i)));
            days = days.push(ring(self.on(Stop::Days) && self.s.sub == i, day));
        }
        let through = [
            ("urgent", r.through.urgent),
            ("alarms", r.through.alarms),
            ("calls", r.through.calls),
        ];
        let through = through.into_iter().enumerate().map(|(i, (word, on))| {
            Toggle::new(on)
                .words(word, word)
                .show_focus(self.on(Stop::Through) && self.s.sub == i)
                .on_toggle(move |_| Msg::Do(Stop::Through, Act::Tick(i)))
                .into()
        });
        Column::new()
            .push(self.heading("do not disturb", now, true))
            .push(self.row(
                "do not disturb",
                "",
                &[Stop::Dnd],
                true,
                vec![self.focus(
                    Stop::Dnd,
                    segmented(["off", "on", "by the clock"], dnd, |i| {
                        Msg::Do(Stop::Dnd, Act::Pick(i))
                    }),
                )],
            ))
            .push(self.row(
                "quiet from",
                if hours.enable { "" } else { "used by the clock" },
                &[Stop::From, Stop::To, Stop::Days],
                hours.enable,
                vec![
                    self.step(Stop::From, rules::hhmm(hours.from), 5),
                    body("to").ink(Ink::Subtle).into(),
                    self.step(Stop::To, rules::hhmm(hours.to), 5),
                    days.into(),
                ],
            ))
            .push(self.row(
                "while a game is fullscreen",
                "or anything else that fills the screen",
                &[Stop::Fullscreen],
                true,
                vec![self.off_on(Stop::Fullscreen, r.in_fullscreen)],
            ))
            .push(self.row(
                "while the screen is shared or recorded",
                "nothing pops up into a stream",
                &[Stop::Shared],
                true,
                vec![self.off_on(Stop::Shared, r.while_shared)],
            ))
            .push(self.row(
                "still comes through",
                "",
                &[Stop::Through],
                true,
                through.collect(),
            ))
            .push(self.row(
                "what was held back",
                "no popup, no sound; the bar counts it",
                &[Stop::Held],
                true,
                vec![self.step(
                    Stop::Held,
                    if r.after {
                        "pops up when it ends"
                    } else {
                        "waits in the quick panel"
                    },
                    24,
                )],
            ))
            .push(self.heading("popups", String::new(), false))
            .push(self.row(
                "corner",
                "",
                &[Stop::Corner],
                true,
                vec![self.step(Stop::Corner, words_of(&CORNERS, &r.corner), 12)],
            ))
            .push(self.row(
                "stay for",
                "urgent ones stay until you answer them",
                &[Stop::Stay],
                true,
                vec![self.step(Stop::Stay, format!("{} s", seconds(r)), 4)],
            ))
            .push(self.row(
                "on the lock screen",
                "hidden, a count, app only or everything; an app can show less, never more",
                &[Stop::Lock],
                true,
                vec![self.step(Stop::Lock, r.lock.words(), 10)],
            ))
            .push(self.row(
                "sound",
                "",
                &[Stop::SoundName, Stop::Sound],
                true,
                vec![
                    self.step(Stop::SoundName, words_of(&SOUNDS, &r.sound_name), 5),
                    self.off_on(Stop::Sound, r.sound),
                ],
            ))
    }

    fn right(&self) -> Column<'a, Msg> {
        let apps = self.s.apps(&self.rules);
        let head = |words: &'a str, width: f32| label(words).width(width);
        let head = deco(row![
            // with the name on its own line there is no column to head
            label(if row_h() > ROW_H { "" } else { "app" }).width(Length::Fill),
            head("popups", COLS[0]),
            head("sound", COLS[1]),
            head("on lock", COLS[2]),
            head("muted", COLS[3]),
        ])
        .width(Length::Fill)
        .padding([4., 8.])
        .under(|r, b| draw::hline(r, b.x, b.y + b.height - 1., b.width, Ink::InkHairline));
        let shown = apps.len().min(ROWS) as f32 * row_h();
        let rows = Column::with_children(apps.into_iter().map(|app| self.app(app)));
        // With larger text the rows are the page's own: a list inside it could be taller than
        // the page, and the row with the keys below the edge of both.
        let table: Element<'a, Msg> = if row_h() > ROW_H {
            rows.width(Length::Fill).into()
        } else {
            // the page brings the whole table into view: a row's place is the table's own
            marked(
                self.on(Stop::App),
                scroll(rows.width(Length::Fill)).id(LIST).height(shown),
            )
        };
        let note = "an app appears here after its first notification".to_owned();
        Column::new()
            .push(self.heading("apps", note, true))
            .push(head)
            .push(table)
            .push(Space::new().height(12))
            .push(self.its())
    }

    /// A row of the table.
    fn app(&self, app: String) -> Element<'a, Msg> {
        let r = &self.rules;
        let any = app == ANY;
        let is = r.app(&app, self.now);
        let (popups, sound, lock) = if any {
            (r.popups, r.sound, r.lock)
        } else {
            (is.popups, is.sound, is.lock)
        };
        let muted = if any { None } else { is.muted };
        let selected = self.s.app == app;
        let cell = |i: usize, width: f32, e: Element<'a, Msg>| {
            let on = self.on(Stop::App) && selected && self.s.sub == i;
            container(haiiro_iced::card((&app, i), ring(on, e)).on_press(Msg::Cell(app.clone(), i)))
                .width(width)
        };
        let quiet = muted.is_some();
        let ink = if any || quiet { Ink::Subtle } else { Ink::Text };
        let name = body(if any {
            "any other app".to_owned()
        } else {
            app.clone()
        })
        .ink(ink)
        .truncate()
        .width(Length::Fill);
        let cells = row![
            cell(0, COLS[0], tick(popups)),
            cell(1, COLS[1], tick(sound)),
            cell(2, COLS[2], body(lock.words()).ink(Ink::Subtle).into()),
            caption(muted.map(|t| muted_words(t, self.now)).unwrap_or_default())
                .ink(Ink::Gold)
                .width(COLS[3]),
        ]
        .align_y(Alignment::Center);
        let line: Element<'a, Msg> = if row_h() > ROW_H {
            iced::widget::column![name, row![Space::new().width(Length::Fill), cells]].into()
        } else {
            row![name, cells].align_y(Alignment::Center).into()
        };
        let line = deco(line)
            .width(Length::Fill)
            .height(row_h())
            .padding([3., 8.])
            .under(move |r, b| {
                if selected {
                    draw::rect(r, b, Ink::Overlay);
                }
            });
        marked(
            selected && row_h() > ROW_H && self.on(Stop::App),
            haiiro_iced::card(&app, line).on_press(Msg::Row(app.clone())),
        )
    }

    /// The box under the table: the selected app's rule.
    fn its(&self) -> Element<'a, Msg> {
        let app = &self.s.app;
        let any = app == ANY;
        let r = &self.rules;
        let is = r.app(app, self.now);
        let (popups, sound, name, lock) = if any {
            (r.popups, r.sound, r.sound_name.as_str(), r.lock)
        } else {
            (is.popups, is.sound, is.sound_name.as_str(), is.lock)
        };
        let mut rows = Column::new().width(Length::Fill);
        for (i, field) in self.s.fields(r).into_iter().enumerate() {
            let stop = Stop::Its(field);
            let (words, desc, control): (&str, &str, Vec<Element<'a, Msg>>) = match field {
                Field::Popups => ("popups", "", vec![self.off_on(stop, popups)]),
                Field::Sound => {
                    let name = if sound { words_of(&SOUNDS, name) } else { "none" };
                    ("sound", "", vec![self.step(stop, name, 5)])
                }
                Field::Lock => ("on the lock screen", "", vec![self.step(stop, lock.words(), 10)]),
                Field::Through => (
                    "comes through do not disturb",
                    "",
                    vec![self.off_on(stop, is.through)],
                ),
                Field::Reply => (
                    "answer from the popup",
                    "the app offers a reply line",
                    vec![self.off_on(stop, is.reply)],
                ),
                Field::Mute => {
                    let button = |i: usize, word: &str| {
                        InkButton::new(word)
                            .muted()
                            .show_focus(self.on(stop) && self.s.sub == i)
                            .on_press(Msg::Do(stop, Act::Press(i)))
                            .into()
                    };
                    match is.muted {
                        Some(until) => (
                            "mute it",
                            "",
                            vec![
                                caption(muted_words(until, self.now)).ink(Ink::Gold).into(),
                                button(0, "unmute"),
                            ],
                        ),
                        None => (
                            "mute it",
                            "",
                            vec![
                                button(0, "1 hour"),
                                button(1, "until tomorrow"),
                                button(2, "until I say"),
                            ],
                        ),
                    }
                }
            };
            rows = rows.push(self.line(words, desc, &[stop], true, i > 0, control));
        }
        let seen = if any {
            "the rule for an app with none of its own".to_owned()
        } else {
            let none = Seen::default();
            seen_words(self.s.notes.apps.get(app).unwrap_or(&none), self.now)
        };
        // a hairline box with its name on the line
        let on_line = |e: Element<'a, Msg>| {
            deco(e)
                .padding([0., CH])
                .under(|r, b| draw::rect(r, b, Ink::Surface))
        };
        let name = if any {
            "any other app".to_owned()
        } else {
            app.clone()
        };
        let title = row![
            on_line(body(name).truncate().into()),
            Space::new().width(Length::Fill),
            on_line(caption(seen).ink(Ink::Muted).into()),
        ]
        .align_y(Alignment::Center);
        let content = deco(rows)
            .width(Length::Fill)
            .padding(Padding {
                top: 14.,
                right: 4.,
                bottom: 6.,
                left: 4.,
            })
            .under(|r, b| draw::outline(r, b, 1., Ink::InkHairline));
        stack![
            container(content).padding(Padding::ZERO.top(9)),
            container(title).padding([0., 10.]).width(Length::Fill),
        ]
        .into()
    }
}

/// A box with a check.
fn tick<'a>(on: bool) -> Element<'a, Msg> {
    let mark = caption(if on { "✓" } else { "" }).ink(Ink::Base);
    container(
        deco(container(mark).center_x(16).center_y(16))
            .width(16)
            .height(16)
            .under(move |r, b| {
                if on {
                    draw::rect(r, b, Ink::Gold);
                } else {
                    draw::outline(r, b, 1., Ink::InkMuted);
                }
            }),
    )
    .into()
}

fn ring<'a>(on: bool, e: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    deco(e)
        .over(move |r, b| {
            if on {
                draw::focus_ring(r, b);
            }
        })
        .into()
}

#[cfg(test)]
mod tests;
