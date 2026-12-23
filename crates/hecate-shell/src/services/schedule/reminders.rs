//! Calendar reminders: when an event is due a notice, and what the notice says.

use super::Config;
use super::alarms::{day_word, in_words};
use crate::panels::widgets::time::{DAY, Local, Ms};
use crate::services::apple::calendars::Event;

pub const MINUTE: Ms = 60_000;
/// How late a timed notice may still be shown as itself once its event has started.
pub const GRACE: Ms = MINUTE;
pub const MAX_TITLE: usize = 120;
pub const MAX_PLACE: usize = 160;

/// How long before an event of a calendar the notice comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead {
    /// Only the event's own alarms.
    None,
    /// On the day it starts, at the all-day time.
    OnTheDay,
    Minutes(i64),
}

/// What the settings page offers.
pub const LEADS: [Lead; 10] = [
    Lead::None,
    Lead::Minutes(0),
    Lead::Minutes(5),
    Lead::Minutes(10),
    Lead::Minutes(15),
    Lead::Minutes(30),
    Lead::Minutes(60),
    Lead::Minutes(120),
    Lead::Minutes(1440),
    Lead::OnTheDay,
];

impl Lead {
    pub fn parse(s: &str) -> Option<Lead> {
        match s.trim() {
            "none" => Some(Lead::None),
            "day" => Some(Lead::OnTheDay),
            n => n
                .parse()
                .ok()
                .filter(|m| (0..=366 * 1440).contains(m))
                .map(Lead::Minutes),
        }
    }

    /// As the config file holds it.
    pub fn value(self) -> String {
        match self {
            Lead::None => "none".into(),
            Lead::OnTheDay => "day".into(),
            Lead::Minutes(m) => m.to_string(),
        }
    }

    pub fn label(self, all_day_at: &str) -> String {
        let (h, m) = time_of_day(all_day_at);
        match self {
            Lead::None => "none".into(),
            Lead::OnTheDay => format!("on the day, {h:02}:{m:02}"),
            Lead::Minutes(0) => "when it starts".into(),
            Lead::Minutes(n) if n % 1440 == 0 => {
                format!("{} day{} before", n / 1440, if n == 1440 { "" } else { "s" })
            }
            Lead::Minutes(n) if n % 60 == 0 => format!("{} h before", n / 60),
            Lead::Minutes(n) => format!("{n} min before"),
        }
    }
}

/// `HH:MM`; anything else is nine in the morning.
pub fn time_of_day(s: &str) -> (u32, u32) {
    s.split_once(':')
        .and_then(|(h, m)| Some((h.trim().parse().ok()?, m.trim().parse().ok()?)))
        .filter(|(h, m)| *h < 24 && *m < 60)
        .unwrap_or((9, 0))
}

/// How the config and the settings page name an event's calendar.
pub fn calendar_key(account: &str, calendar: &str) -> String {
    if account == "local" {
        "local".into()
    } else {
        format!("{account}: {calendar}")
    }
}

pub fn lead_for(cfg: &Config, key: &str) -> Lead {
    cfg.calendar_leads
        .get(key)
        .and_then(|v| Lead::parse(v))
        .unwrap_or(Lead::Minutes(cfg.lead_minutes.clamp(0, 366 * 1440)))
}

/// One event's notice: what it needs to be shown, snoozed or listed as missed.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Reminder {
    /// One per event instance and time it is due.
    pub key: String,
    pub title: String,
    pub calendar: String,
    pub start: Ms,
    pub end: Ms,
    pub all_day: bool,
    pub location: String,
}

impl Reminder {
    pub fn of(e: &Event, start: Ms, due: Ms) -> Reminder {
        Reminder {
            key: format!("{}|{}|{}|{}|{due}", e.account, e.calendar, e.uid, e.start),
            title: clean(&e.title, MAX_TITLE),
            calendar: clean(&e.calendar, MAX_TITLE),
            start,
            end: e.end_ms(),
            all_day: e.all_day,
            location: clean(&e.location, MAX_PLACE),
        }
    }

    /// Until when showing it still helps: the start of a timed event, the end of an all-day
    /// event's first day.
    pub fn over_at(&self) -> Ms {
        if self.all_day {
            Local::at(self.start).day_at(1, 0)
        } else {
            self.start
        }
    }

    /// Whether a notice due at `due` is still worth showing at `now`.
    pub fn still_matters(&self, due: Ms, now: Ms) -> bool {
        now < self.over_at() || (!self.all_day && now - due <= GRACE)
    }

    /// `in 10 min, 08:30 to 08:45 · meet.example/standup`.
    pub fn body(&self, now: Ms) -> String {
        let when = if self.all_day {
            format!("{}, all day", day_word(self.start, now))
        } else {
            let start = Local::at(self.start);
            let mut times = start.hhmm(false);
            if self.end - self.start >= MINUTE {
                times = format!("{times} to {}", Local::at(self.end).hhmm(false));
            }
            let ahead = self.start - now;
            if ahead > 12 * 60 * MINUTE {
                format!("{}, {times}", day_word(self.start, now))
            } else if ahead > 0 {
                format!("{}, {times}", in_words(now, self.start))
            } else if ahead > -GRACE {
                format!("now, {times}")
            } else {
                format!("started, {times}")
            }
        };
        if self.location.is_empty() {
            when
        } else {
            format!("{when} · {}", self.location)
        }
    }
}

/// When `e` owes a notice, earliest first, one per minute at most.
pub fn dues(e: &Event, start: Ms, cfg: &Config) -> Vec<Ms> {
    let day = |start: Ms| {
        let l = Local::at(start);
        let (h, m) = time_of_day(&cfg.all_day_at);
        Local::make(l.year, l.month as i32, l.day as i32, h as i32, m as i32)
    };
    let mut out = Vec::new();
    match lead_for(cfg, &calendar_key(&e.account, &e.calendar)) {
        Lead::None => {}
        Lead::OnTheDay => out.push(day(start)),
        Lead::Minutes(_) if e.all_day => out.push(day(start)),
        Lead::Minutes(m) => out.push(start - m * MINUTE),
    }
    if cfg.event_alarms {
        out.extend(
            e.alarms
                .iter()
                .filter(|m| m.unsigned_abs() <= 366 * 1440)
                .map(|m| start - m * MINUTE),
        );
    }
    out.sort_unstable();
    out.dedup_by_key(|d| *d / MINUTE);
    out
}

/// Text from outside, on one line and no longer than `max` characters.
pub fn clean(s: &str, max: usize) -> String {
    let line: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        line
    } else {
        let mut cut: String = line.chars().take(max - 1).collect();
        cut.push('…');
        cut
    }
}

/// A notification body is markup: the event's text must not become any.
pub fn markup_safe(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// How long a gap between two looks still counts as the same day's notice being late.
pub const LATE_WINDOW: Ms = DAY;
