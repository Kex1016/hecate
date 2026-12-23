//! What is due, worked out from a time the caller gives: no clock, no timer, no bus. The
//! service asks [`Engine::step`] what to do now and [`Engine::next_wake`] how long to sleep.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::Config;
use super::alarms::Alarm;
use super::reminders::{GRACE, LATE_WINDOW, MINUTE, Reminder, dues};
use crate::panels::widgets::time::{DAY, Ms};
use crate::services::apple::calendars::Event;

/// An alarm that is ringing, or waiting out a snooze.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ring {
    pub id: u64,
    pub label: String,
    pub hour: u32,
    pub minute: u32,
    pub sound: String,
    /// Ringing: since when. Snoozed: when it rings again.
    pub at: Ms,
}

impl Ring {
    fn of(a: &Alarm, at: Ms) -> Ring {
        Ring {
            id: a.id,
            label: a.label.clone(),
            hour: a.hour,
            minute: a.minute,
            sound: a.sound.clone(),
            at,
        }
    }

    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }
}

/// An alarm nobody answered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Missed {
    pub id: u64,
    pub label: String,
    pub at: Ms,
}

/// A snoozed reminder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Later {
    pub at: Ms,
    pub reminder: Reminder,
}

/// One row of "what was due while it slept".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Late {
    pub at: Ms,
    pub what: String,
    /// `alarm`, or the calendar's name.
    pub from: String,
    pub all_day: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// An alarm began to ring.
    Rang(u64),
    Remind(Reminder),
    /// Everything that went by unseen, oldest first.
    Late(Vec<Late>),
}

/// What has to outlive the shell (`schedule.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    /// Alarms have been looked at up to here.
    pub checked: Ms,
    /// Reminders have been looked at up to here.
    pub seen: Ms,
    /// Oldest first.
    pub ringing: Vec<Ring>,
    pub snoozed: Vec<Ring>,
    pub missed: Vec<Missed>,
    /// Reminders already given, by key, each with when it stops mattering.
    pub fired: BTreeMap<String, Ms>,
    pub later: Vec<Later>,
    /// The last time of day each alarm has answered for.
    pub rang: BTreeMap<u64, Ms>,
    /// Alarms whose `rang` is ahead of a clock that went back: owed again if they come due on
    /// time, and never listed as missed for it.
    pub again: BTreeSet<u64>,
    /// The same for reminders: the ones `fired` held.
    pub given: BTreeMap<String, Ms>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Engine {
    pub alarms: Vec<Alarm>,
    pub memory: Memory,
}

fn ring_for(cfg: &Config) -> Ms {
    cfg.ring_minutes.clamp(1, 60) * MINUTE
}

fn alarm_snooze(cfg: &Config) -> Ms {
    cfg.alarm_snooze.clamp(1, 120) * MINUTE
}

fn reminder_snooze(cfg: &Config) -> Ms {
    cfg.reminder_snooze.clamp(1, 120) * MINUTE
}

const KEEP_MISSED: usize = 5;

/// A clock that steps back further than this was wrong and is being put right.
const STEP_BACK: Ms = 30_000;

impl Engine {
    /// Everything that has come due by `now`. `events` is `None` while the calendars have not
    /// been read, so nothing in them is taken as dealt with.
    pub fn step(&mut self, now: Ms, events: Option<&[Event]>, cfg: &Config) -> Vec<Out> {
        let mut out = Vec::new();
        let mut late = Vec::new();
        self.unwind(now, cfg);
        self.step_alarms(now, cfg, &mut out, &mut late);
        if !cfg.reminders {
            self.memory.seen = now;
            self.memory.later.clear();
        } else if let Some(events) = events {
            self.step_reminders(now, events, cfg, &mut out, &mut late);
        }
        if !late.is_empty() {
            late.sort_by_key(|l| l.at);
            out.push(Out::Late(late));
        }
        out
    }

    /// The clock has gone back. That may be a fast one being put right, so what is ahead again
    /// is owed again; or a slow one that will jump forward, so what was answered is remembered.
    /// Either way nothing waits longer than it was asked to. (Reminders are seen to in
    /// [`Engine::step_reminders`], which has the events.)
    fn unwind(&mut self, now: Ms, cfg: &Config) {
        let m = &mut self.memory;
        let ahead = now + STEP_BACK;
        for a in &mut self.alarms {
            if m.rang.get(&a.id).is_some_and(|&at| at > ahead) && m.again.insert(a.id) {
                // switched off by ringing: a change by hand would have cleared the note
                a.on |= a.days == 0;
            }
        }
        m.missed.retain(|x| x.at <= ahead);
        for r in &mut m.ringing {
            r.at = if r.at > ahead { now } else { r.at };
        }
        let snooze = alarm_snooze(cfg);
        for s in &mut m.snoozed {
            s.at = if s.at > ahead + snooze { now + snooze } else { s.at };
        }
        let snooze = reminder_snooze(cfg);
        for l in &mut m.later {
            l.at = if l.at > ahead + snooze { now + snooze } else { l.at };
        }
    }

    fn step_alarms(&mut self, now: Ms, cfg: &Config, out: &mut Vec<Out>, late: &mut Vec<Late>) {
        let m = &mut self.memory;
        // a clock set back brings the times again
        let checked = m.checked.min(now);
        let mut rings = Vec::new();

        // rung out
        let limit = ring_for(cfg);
        let (over, still): (Vec<Ring>, Vec<Ring>) = m.ringing.drain(..).partition(|r| now - r.at >= limit);
        m.ringing = still;
        for r in over {
            m.missed.push(Missed {
                id: r.id,
                label: r.label,
                at: r.at,
            });
        }

        for a in &mut self.alarms {
            if !a.on {
                continue;
            }
            // times from before it was set are not owed; one "set" in the future was set by a
            // clock that has since gone back, and says nothing
            let since = if a.since > now + STEP_BACK { 0 } else { a.since };
            let from = checked.max(since).max(now - LATE_WINDOW);
            let Some(at) = a.last_between(from, now) else {
                continue;
            };
            let again = m.again.remove(&a.id);
            if m.rang.get(&a.id) == Some(&at) {
                if !again {
                    continue;
                }
                if now - at > GRACE {
                    a.on &= a.days != 0;
                    continue;
                }
            }
            m.rang.insert(a.id, at);
            if a.days == 0 {
                a.on = false;
            }
            rings.push((Ring::of(a, now), at));
        }

        let (due, waiting): (Vec<Ring>, Vec<Ring>) = m.snoozed.drain(..).partition(|s| s.at <= now);
        m.snoozed = waiting;
        for s in due {
            let at = s.at;
            rings.push((Ring { at: now, ..s }, at));
        }

        for (ring, due) in rings {
            // its time has come again, whatever became of the last one
            m.ringing.retain(|r| r.id != ring.id);
            m.snoozed.retain(|r| r.id != ring.id);
            if now - due <= GRACE {
                out.push(Out::Rang(ring.id));
                m.ringing.push(ring);
            } else {
                late.push(Late {
                    at: due,
                    what: ring.label.clone(),
                    from: "alarm".into(),
                    all_day: false,
                });
                m.missed.push(Missed {
                    id: ring.id,
                    label: ring.label,
                    at: due,
                });
            }
        }

        m.missed.retain(|x| now - x.at < DAY);
        let extra = m.missed.len().saturating_sub(KEEP_MISSED);
        m.missed.drain(..extra);
        m.checked = now;
    }

    fn step_reminders(
        &mut self,
        now: Ms,
        events: &[Event],
        cfg: &Config,
        out: &mut Vec<Out>,
        late: &mut Vec<Late>,
    ) {
        let m = &mut self.memory;
        let seen = if m.seen == 0 { now } else { m.seen.min(now) };

        let (due, waiting): (Vec<Later>, Vec<Later>) = m.later.drain(..).partition(|l| l.at <= now);
        m.later = waiting;
        for l in due {
            if now - l.at <= GRACE || now < l.reminder.over_at() {
                out.push(Out::Remind(l.reminder));
            } else {
                late.push(late_reminder(&l.reminder));
            }
        }

        for e in events {
            let Some(start) = e.start_ms() else { continue };
            let all = dues(e, start, cfg);
            // one "given" before its time was given by a clock that ran ahead
            for d in all.iter().filter(|d| **d > now + STEP_BACK) {
                if let Some((key, until)) = m.fired.remove_entry(&Reminder::of(e, start, *d).key) {
                    m.given.insert(key, until);
                }
            }
            let overdue: Vec<Ms> = all
                .into_iter()
                .take_while(|d| *d <= now)
                .filter(|d| !m.fired.contains_key(&Reminder::of(e, start, *d).key))
                .collect();
            let Some(&latest) = overdue.last() else { continue };
            let reminder = Reminder::of(e, start, latest);
            if reminder.still_matters(latest, now) {
                out.push(Out::Remind(reminder.clone()));
            } else if latest > seen && now - latest < LATE_WINDOW {
                if !m.given.contains_key(&reminder.key) {
                    late.push(late_reminder(&reminder));
                }
            } else {
                continue;
            }
            // several that came due together are one notice
            let until = reminder.over_at().max(now);
            for d in overdue {
                m.fired.insert(Reminder::of(e, start, d).key, until);
            }
        }

        m.fired.retain(|_, until| now - *until < 2 * DAY);
        m.given.retain(|_, until| now - *until < 2 * DAY);
        m.seen = now;
    }

    /// The next moment anything is due, always after `now` (call it after [`Engine::step`]).
    pub fn next_wake(&self, now: Ms, events: Option<&[Event]>, cfg: &Config) -> Option<Ms> {
        let m = &self.memory;
        let alarms = self
            .alarms
            .iter()
            .filter(|a| a.on)
            .filter_map(|a| a.next_after(now));
        let snoozed = m.snoozed.iter().map(|s| s.at);
        let ringing = m.ringing.iter().map(|r| r.at + ring_for(cfg));
        let mut next = alarms.chain(snoozed).chain(ringing).filter(|t| *t > now).min();
        if cfg.reminders {
            let later = m.later.iter().map(|l| l.at).filter(|t| *t > now);
            let events = events.unwrap_or_default().iter().filter_map(|e| {
                let start = e.start_ms()?;
                dues(e, start, cfg)
                    .into_iter()
                    .find(|d| *d > now && !m.fired.contains_key(&Reminder::of(e, start, *d).key))
            });
            next = later.chain(events).chain(next).min();
        }
        next
    }

    /// The next alarm to ring, snoozes included: `(when, label)`.
    pub fn next_alarm(&self, now: Ms) -> Option<(Ms, String)> {
        let set = self
            .alarms
            .iter()
            .filter(|a| a.on)
            .filter_map(|a| Some((a.next_after(now)?, a.label.clone())));
        let snoozed = self.memory.snoozed.iter().map(|s| (s.at, s.label.clone()));
        set.chain(snoozed).min_by_key(|(at, _)| *at)
    }

    /// Adds `alarm`, or replaces the one with its id. Returns the id.
    pub fn save(&mut self, mut alarm: Alarm, now: Ms) -> u64 {
        alarm.since = now;
        if alarm.id == 0 {
            let used: BTreeSet<u64> = self.alarms.iter().map(|a| a.id).collect();
            alarm.id = used.last().copied().unwrap_or(0) + 1;
        }
        let id = alarm.id;
        self.quiet(id);
        match self.alarms.iter_mut().find(|a| a.id == id) {
            Some(a) => *a = alarm,
            None => self.alarms.push(alarm),
        }
        self.alarms.sort_by_key(|a| (a.hour, a.minute, a.id));
        id
    }

    pub fn toggle(&mut self, id: u64, now: Ms) {
        let Some(a) = self.alarms.iter_mut().find(|a| a.id == id) else {
            return;
        };
        // one that is snoozed still counts as on: turning it "off" ends the snooze
        let snoozed = self.memory.snoozed.iter().any(|s| s.id == id);
        a.on = !(a.on || snoozed);
        a.since = now;
        self.quiet(id);
    }

    pub fn delete(&mut self, id: u64) {
        self.alarms.retain(|a| a.id != id);
        self.memory.missed.retain(|x| x.id != id);
        self.quiet(id);
    }

    /// Stops whatever `id` is doing now or was about to do again.
    fn quiet(&mut self, id: u64) {
        self.memory.ringing.retain(|r| r.id != id);
        self.memory.snoozed.retain(|r| r.id != id);
        self.memory.rang.remove(&id);
        self.memory.again.remove(&id);
    }

    pub fn snooze(&mut self, id: u64, now: Ms, cfg: &Config) {
        let Some(at) = self.memory.ringing.iter().position(|r| r.id == id) else {
            return;
        };
        let ring = self.memory.ringing.remove(at);
        self.memory.snoozed.push(Ring {
            at: now + alarm_snooze(cfg),
            ..ring
        });
    }

    pub fn stop(&mut self, id: u64) {
        self.memory.ringing.retain(|r| r.id != id);
    }

    pub fn snooze_reminder(&mut self, reminder: Reminder, now: Ms, cfg: &Config) {
        self.memory.later.retain(|l| l.reminder.key != reminder.key);
        self.memory.later.push(Later {
            at: now + reminder_snooze(cfg),
            reminder,
        });
    }
}

fn late_reminder(r: &Reminder) -> Late {
    Late {
        at: r.start,
        what: r.title.clone(),
        from: r.calendar.clone(),
        all_day: r.all_day,
    }
}
