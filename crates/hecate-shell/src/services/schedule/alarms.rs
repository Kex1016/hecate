//! Alarms at a set time: what one is, when it next rings, and how its days read.

use serde::{Deserialize, Serialize};

use crate::panels::widgets::time::{HOUR, Local, Ms};

/// The short names of the days, Monday first.
pub const DAYS: [&str; 7] = ["mo", "tu", "we", "th", "fr", "sa", "su"];
pub const EVERY_DAY: u8 = 0x7f;
/// Labels are typed by the user, but they end up in the bar and in notifications.
pub const MAX_LABEL: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alarm {
    /// 0 while it is being written; the service numbers it.
    pub id: u64,
    pub hour: u32,
    pub minute: u32,
    pub label: String,
    /// The days it repeats on, bit 0 is Monday; 0 rings once and then turns itself off.
    pub days: u8,
    pub on: bool,
    pub sound: String,
    /// When it was last made, changed or turned on: earlier times of day are not owed.
    pub since: Ms,
}

impl Default for Alarm {
    fn default() -> Alarm {
        Alarm {
            id: 0,
            hour: 7,
            minute: 0,
            label: String::new(),
            days: 0,
            on: true,
            sound: "bell".into(),
            since: 0,
        }
    }
}

impl Alarm {
    /// `07:00`.
    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    pub fn rings_on(&self, weekday_from_sunday: u32) -> bool {
        self.days == 0 || self.days & (1 << ((weekday_from_sunday + 6) % 7)) != 0
    }

    /// The first time it rings strictly after `after`, whether it is on or off.
    pub fn next_after(&self, after: Ms) -> Option<Ms> {
        let from = Local::at(after);
        (0..=7).find_map(|d| {
            let at = self.the_one_meant(Local::make(
                from.year,
                from.month as i32,
                from.day as i32 + d,
                self.hour.min(23) as i32,
                self.minute.min(59) as i32,
            ));
            (at > after && self.rings_on(Local::at(at).weekday)).then_some(at)
        })
    }

    /// The clocks going back bring a time of day round twice: the first counts, and the
    /// second only for an alarm set after the first had passed.
    fn the_one_meant(&self, at: Ms) -> Ms {
        let reads = |t: Ms| {
            let l = Local::at(t);
            (l.day, l.hour, l.minute)
        };
        // an hour nearly everywhere; Lord Howe Island moves by half of one
        for step in [HOUR, HOUR / 2] {
            let (first, second) = if reads(at - step) == reads(at) {
                (at - step, at)
            } else if reads(at + step) == reads(at) {
                (at, at + step)
            } else {
                continue;
            };
            return if self.since < first { first } else { second };
        }
        at
    }

    /// The last time it was due in `(after, now]`.
    pub fn last_between(&self, after: Ms, now: Ms) -> Option<Ms> {
        let mut last = None;
        let mut from = after;
        while let Some(at) = self.next_after(from).filter(|at| *at <= now) {
            last = Some(at);
            from = at;
        }
        last
    }
}

/// `every day`, `mo to fr`, `mo we`, or `once`.
pub fn days_label(days: u8) -> String {
    let days = days & EVERY_DAY;
    if days == 0 {
        return "once".into();
    }
    if days == EVERY_DAY {
        return "every day".into();
    }
    let on: Vec<usize> = (0..7).filter(|d| days & (1 << d) != 0).collect();
    let (first, last) = (on[0], on[on.len() - 1]);
    if on.len() > 2 && last - first + 1 == on.len() {
        format!("{} to {}", DAYS[first], DAYS[last])
    } else {
        on.iter().map(|d| DAYS[*d]).collect::<Vec<_>>().join(" ")
    }
}

/// `today`, `tomorrow`, or the weekday of `at` as seen at `now`.
pub fn day_word(at: Ms, now: Ms) -> String {
    let (a, n) = (Local::at(at), Local::at(now));
    let same = |x: &Local, y: &Local| (x.year, x.month, x.day) == (y.year, y.month, y.day);
    if same(&a, &n) {
        "today".into()
    } else if same(&a, &Local::at(n.day_at(1, 12))) {
        "tomorrow".into()
    } else {
        a.weekday_name().into()
    }
}

/// `in 5 h 17 min`, rounded up to the minute so it never says "in 0 min" before it rings.
pub fn in_words(from: Ms, to: Ms) -> String {
    let min = ((to - from).max(0) + 59_999) / 60_000;
    let (d, h, m) = (min / 1440, min / 60 % 24, min % 60);
    match (d, h, m) {
        (0, 0, m) => format!("in {m} min"),
        (0, h, 0) => format!("in {h} h"),
        (0, h, m) => format!("in {h} h {m} min"),
        (d, 0, _) => format!("in {d} d"),
        (d, h, _) => format!("in {d} d {h} h"),
    }
}
