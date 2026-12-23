//! What may pop up, ring and show on the lock screen: the `notifications` section of the config,
//! the rule for any app and what single apps change in it, and the hours of quiet.
//!
//! No clock and no bus in here: every question takes the time it is asked for.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::config::Config;
use crate::panels::settings::notifications::{Quiet, Through};
use crate::panels::widgets::time::Local;

/// Longest name an app is known by.
const NAME: usize = 64;

/// Muted until you say so (`muted` in an app's rule).
pub const FOREVER: i64 = 0;

/// The sounds to choose from, by their names in the freedesktop sound theme, and what the
/// settings call them.
pub const SOUNDS: [(&str, &str); 4] = [
    ("message-new-instant", "pop"),
    ("message", "note"),
    ("bell", "bell"),
    ("complete", "chime"),
];

/// How much the lock screen says, least first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum OnLock {
    #[default]
    Hidden,
    Count,
    App,
    Everything,
}

impl OnLock {
    pub const ALL: [OnLock; 4] = [OnLock::Hidden, OnLock::Count, OnLock::App, OnLock::Everything];

    /// The config's word. One it doesn't know shows nothing.
    pub fn parse(s: &str) -> OnLock {
        match s {
            "count" => OnLock::Count,
            "app" => OnLock::App,
            "all" => OnLock::Everything,
            _ => OnLock::Hidden,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            OnLock::Hidden => "none",
            OnLock::Count => "count",
            OnLock::App => "app",
            OnLock::Everything => "all",
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            OnLock::Hidden => "hidden",
            OnLock::Count => "a count",
            OnLock::App => "app only",
            OnLock::Everything => "everything",
        }
    }
}

/// What one app changes in the rule for any app. `None` follows that rule.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppRule {
    pub popups: Option<bool>,
    pub sound: Option<bool>,
    pub sound_name: Option<String>,
    pub lock: Option<OnLock>,
    /// Comes through do not disturb.
    pub through: Option<bool>,
    /// Whether its popups offer the reply line.
    pub reply: Option<bool>,
    /// Muted until then, ms since the epoch, or [`FOREVER`].
    pub muted: Option<i64>,
}

impl AppRule {
    pub fn read(v: &Value) -> AppRule {
        let b = |k: &str| v.get(k).and_then(Value::as_bool);
        let s = |k: &str| v.get(k).and_then(Value::as_str);
        AppRule {
            popups: b("popups"),
            sound: b("sound"),
            sound_name: s("soundName").map(str::to_owned),
            lock: s("lock").map(OnLock::parse),
            through: b("through"),
            reply: b("reply"),
            muted: v.get("muted").and_then(Value::as_i64),
        }
    }

    /// Writes the rule over `old`, whose other keys stay.
    pub fn write(&self, old: Option<&Value>) -> Value {
        let mut m = old.and_then(Value::as_object).cloned().unwrap_or_default();
        let mut put = |k: &str, v: Option<Value>| match v {
            Some(v) => {
                m.insert(k.to_owned(), v);
            }
            None => {
                m.remove(k);
            }
        };
        put("popups", self.popups.map(Value::from));
        put("sound", self.sound.map(Value::from));
        put("soundName", self.sound_name.clone().map(Value::from));
        put("lock", self.lock.map(|l| Value::from(l.as_str())));
        put("through", self.through.map(Value::from));
        put("reply", self.reply.map(Value::from));
        put("muted", self.muted.map(Value::from));
        Value::Object(m)
    }

    /// Until when it is muted at `now`.
    pub fn muted_at(&self, now: i64) -> Option<i64> {
        self.muted.filter(|&t| t == FOREVER || t > now)
    }
}

/// The rule that holds for one app: its own where it has one, else the one for any app.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub popups: bool,
    pub sound: bool,
    pub sound_name: String,
    pub lock: OnLock,
    pub through: bool,
    pub reply: bool,
    pub muted: Option<i64>,
}

/// The name an app's rule is kept under: what it calls itself, as the toast writes it.
pub fn key(app_name: &str) -> String {
    let name: String = app_name
        .chars()
        .filter(|c| !c.is_control())
        .take(NAME)
        .collect::<String>()
        .trim()
        .to_lowercase();
    if name.is_empty() { "system".into() } else { name }
}

/// The config, read once per change.
#[derive(Debug, Clone, PartialEq)]
pub struct Rules {
    pub popups: bool,
    pub sound: bool,
    pub sound_name: String,
    pub lock: OnLock,
    pub through: Through,
    /// What was held back pops up when the quiet ends, rather than waiting in the quick panel.
    pub after: bool,
    pub in_fullscreen: bool,
    pub while_shared: bool,
    /// Milliseconds a popup stays.
    pub timeout: i64,
    pub corner: String,
    pub hours: Hours,
    pub apps: HashMap<String, AppRule>,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules::new(&Config::default())
    }
}

impl Rules {
    pub fn new(config: &Config) -> Rules {
        let n = &config.notifications;
        Rules {
            popups: n.popups,
            sound: n.sound.enable,
            sound_name: n.sound.name.clone(),
            lock: OnLock::parse(&config.lock.notifications),
            through: n.through.clone(),
            after: n.held == "after",
            in_fullscreen: n.silent_in_fullscreen,
            while_shared: n.silent_while_shared,
            timeout: n.timeout,
            corner: n.corner.clone(),
            hours: Hours::new(&n.quiet),
            apps: read_apps(&n.apps),
        }
    }

    /// The rule for an app, by its [`key`].
    pub fn app(&self, key: &str, now: i64) -> Rule {
        let own = self.apps.get(key).cloned().unwrap_or_default();
        Rule {
            popups: own.popups.unwrap_or(self.popups),
            sound: own.sound.unwrap_or(self.sound),
            muted: own.muted_at(now),
            sound_name: own.sound_name.unwrap_or_else(|| self.sound_name.clone()),
            // an app can show less than the lock screen's own setting, never more
            lock: own.lock.map_or(self.lock, |l| l.min(self.lock)),
            through: own.through.unwrap_or(false),
            reply: own.reply.unwrap_or(true),
        }
    }
}

pub fn read_apps(apps: &Map<String, Value>) -> HashMap<String, AppRule> {
    apps.iter().map(|(k, v)| (key(k), AppRule::read(v))).collect()
}

/// Do not disturb by the clock.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hours {
    pub enable: bool,
    /// Minutes of the day.
    pub from: i32,
    pub to: i32,
    /// Monday first: the days it starts on.
    pub days: [bool; 7],
}

/// `22:00` as minutes of the day.
pub fn minutes(s: &str) -> Option<i32> {
    let (h, m) = s.split_once(':')?;
    let (h, m): (i32, i32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

pub fn hhmm(minutes: i32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// An instant as `hh:mm` on the machine's clock.
pub fn clock(ms: i64) -> String {
    let t = Local::at(ms);
    format!("{:02}:{:02}", t.hour, t.minute)
}

impl Hours {
    pub fn new(q: &Quiet) -> Hours {
        let defaults = Quiet::default();
        let read = |s: &str, fallback: &str| minutes(s).or_else(|| minutes(fallback)).unwrap_or(0);
        let mut days = [false; 7];
        for d in &q.days {
            if let Some(d) = usize::try_from(*d)
                .ok()
                .and_then(|d| days.get_mut(d.wrapping_sub(1)))
            {
                *d = true;
            }
        }
        Hours {
            enable: q.enable,
            from: read(&q.from, &defaults.from),
            to: read(&q.to, &defaults.to),
            days,
        }
    }

    /// Whether it is quiet at `now`. Over midnight, the day it started on counts.
    pub fn quiet(&self, now: i64) -> bool {
        if !self.enable {
            return false;
        }
        let t = Local::at(now);
        let at = (t.hour * 60 + t.minute) as i32;
        let today = (t.weekday as usize + 6) % 7;
        let yesterday = (today + 6) % 7;
        if self.from < self.to {
            self.days[today] && (self.from..self.to).contains(&at)
        } else {
            (self.days[today] && at >= self.from) || (self.days[yesterday] && at < self.to)
        }
    }

    /// When [`Hours::quiet`] next changes.
    pub fn next(&self, now: i64) -> Option<i64> {
        if !self.enable {
            return None;
        }
        let t = Local::at(now);
        let is = self.quiet(now);
        let mut at: Vec<i64> = (0..=8)
            .flat_map(|day| {
                [self.from, self.to]
                    .map(|m| Local::make(t.year, t.month as i32, t.day as i32 + day, m / 60, m % 60))
            })
            .filter(|&ms| ms > now)
            .collect();
        at.sort_unstable();
        at.into_iter().find(|&ms| self.quiet(ms) != is)
    }
}

/// Why nothing pops up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Switched on.
    On,
    Clock,
    Shared,
    Fullscreen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hush {
    pub why: Why,
    /// When it ends by itself, if that is known.
    pub until: Option<i64>,
}

impl Hush {
    /// "until 07:00", or what it waits for.
    pub fn until_words(&self) -> String {
        match (self.why, self.until) {
            (_, Some(t)) => format!("until {}", clock(t)),
            (Why::On | Why::Clock, None) => "until you end it".into(),
            (Why::Shared, None) => "while the screen is shared".into(),
            (Why::Fullscreen, None) => "while something is fullscreen".into(),
        }
    }
}

/// The do-not-disturb switch: on or off, and what was said against the clock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Switch {
    pub on: bool,
    /// By the clock only: quiet or not until then, whatever the hours say.
    pub instead: Option<(bool, i64)>,
}

impl Switch {
    /// Do not disturb at `now`.
    pub fn hush(&self, hours: &Hours, now: i64) -> Option<Hush> {
        if !hours.enable {
            return self.on.then_some(Hush {
                why: Why::On,
                until: None,
            });
        }
        if let Some((quiet, until)) = self.instead.filter(|(_, until)| *until > now) {
            return quiet.then_some(Hush {
                why: Why::On,
                until: (until != i64::MAX).then_some(until),
            });
        }
        hours.quiet(now).then(|| Hush {
            why: Why::Clock,
            until: hours.next(now),
        })
    }

    /// Switches it on or off. By the clock that holds until the hours next change.
    pub fn set(&mut self, on: bool, hours: &Hours, now: i64) {
        if hours.enable {
            self.instead = (hours.quiet(now) != on).then(|| (on, hours.next(now).unwrap_or(i64::MAX)));
        } else {
            self.on = on;
            self.instead = None;
        }
    }

    /// When it next changes by itself.
    pub fn next(&self, hours: &Hours, now: i64) -> Option<i64> {
        match self.instead {
            _ if !hours.enable => None,
            Some((_, until)) if until > now => (until != i64::MAX).then_some(until),
            _ => hours.next(now),
        }
    }
}

/// Seven in the morning, at least four hours from `now`: "until tomorrow".
pub fn tomorrow(now: i64) -> i64 {
    let t = Local::at(now);
    (0..3)
        .map(|day| Local::make(t.year, t.month as i32, t.day as i32 + day, 7, 0))
        .find(|&ms| ms - now >= 4 * 3_600_000)
        .unwrap_or(now)
}
