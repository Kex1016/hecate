//! The engine is told the time, so these neither wait nor depend on today.

use std::sync::Arc;
use std::time::Duration;

use super::alarms::{Alarm, EVERY_DAY, day_word, days_label, in_words};
use super::engine::{Engine, Late, Memory, Out};
use super::reminders::{Lead, Reminder, clean, markup_safe};
use super::*;
use crate::panels::widgets::time::{DAY, HOUR, Local};
use crate::services::apple::calendars::Event;
use crate::services::idle::{Source, holding};

const MIN: Ms = 60_000;

/// A local time on Wednesday 9 December 2026, plus `days`.
fn at(days: i32, hour: i32, minute: i32) -> Ms {
    Local::make(2026, 11, 9 + days, hour, minute)
}

fn alarm(hour: u32, minute: u32, days: u8) -> Alarm {
    Alarm {
        hour,
        minute,
        days,
        label: "wake up".into(),
        ..Alarm::default()
    }
}

fn engine(a: Alarm, set_at: Ms) -> (Engine, u64) {
    let mut e = Engine::default();
    let id = e.save(a, set_at);
    e.memory.checked = set_at;
    (e, id)
}

fn cfg() -> Config {
    Config::default()
}

fn paths_in(dir: &std::path::Path) -> Paths {
    Paths {
        alarms: dir.join("alarms.json"),
        memory: dir.join("schedule.json"),
        accounts: dir.join("calendars.toml"),
        local: dir.join("local.ics"),
        zone: dir.join("localtime"),
    }
}

fn event(title: &str, start: Ms, minutes: i64) -> Event {
    Event {
        uid: title.into(),
        title: title.into(),
        start: calendars::iso_local(start),
        end: calendars::iso_local(start + minutes * MIN),
        account: "icloud".into(),
        calendar: "work".into(),
        ..Event::default()
    }
}

fn all_day(title: &str, day: i32) -> Event {
    let date = |d: i32| {
        let l = Local::at(at(d, 12, 0));
        format!("{:04}-{:02}-{:02}T00:00:00", l.year, l.month + 1, l.day)
    };
    Event {
        start: date(day),
        end: date(day + 1),
        all_day: true,
        ..event(title, at(day, 0, 0), 0)
    }
}

fn reminded(out: &[Out]) -> Vec<&str> {
    out.iter()
        .filter_map(|o| match o {
            Out::Remind(r) => Some(r.title.as_str()),
            _ => None,
        })
        .collect()
}

fn late(out: &[Out]) -> Vec<Late> {
    out.iter()
        .flat_map(|o| match o {
            Out::Late(l) => l.clone(),
            _ => Vec::new(),
        })
        .collect()
}

// ── alarms ──────────────────────────────────────────────────────────────────────────────────

#[test]
fn an_alarm_rings_at_its_time_and_not_before() {
    let (mut e, id) = engine(alarm(7, 0, 0), at(0, 6, 0));
    assert_eq!(e.next_wake(at(0, 6, 0), None, &cfg()), Some(at(0, 7, 0)));
    assert_eq!(e.step(at(0, 6, 59), None, &cfg()), []);
    assert_eq!(e.step(at(0, 7, 0), None, &cfg()), [Out::Rang(id)]);
    assert_eq!(e.memory.ringing.len(), 1);
    // once: it turned itself off
    assert!(!e.alarms[0].on);
    // and looking again doesn't ring it again
    assert_eq!(e.step(at(0, 7, 0) + 500, None, &cfg()), []);
    assert_eq!(e.memory.ringing.len(), 1);
}

#[test]
fn a_time_already_past_when_it_is_set_is_tomorrows() {
    let (mut e, _) = engine(alarm(7, 0, 0), at(0, 7, 5));
    assert_eq!(e.step(at(0, 7, 6), None, &cfg()), []);
    assert_eq!(e.next_wake(at(0, 7, 6), None, &cfg()), Some(at(1, 7, 0)));
}

#[test]
fn repeating_days_are_kept() {
    // Monday to Friday, set on Friday the 11th after it rang
    let (e, _) = engine(alarm(7, 0, 0b0001_1111), at(2, 8, 0));
    assert_eq!(e.next_wake(at(2, 8, 0), None, &cfg()), Some(at(5, 7, 0)));
}

#[test]
fn an_unanswered_alarm_stops_and_is_listed_as_missed() {
    let (mut e, id) = engine(alarm(7, 0, EVERY_DAY), at(0, 6, 0));
    e.step(at(0, 7, 0), None, &cfg());
    assert_eq!(e.next_wake(at(0, 7, 0), None, &cfg()), Some(at(0, 7, 5)));
    assert_eq!(e.step(at(0, 7, 5), None, &cfg()), []);
    assert!(e.memory.ringing.is_empty());
    assert_eq!(e.memory.missed.len(), 1);
    assert_eq!((e.memory.missed[0].id, e.memory.missed[0].at), (id, at(0, 7, 0)));
    assert_eq!(e.next_wake(at(0, 7, 5), None, &cfg()), Some(at(1, 7, 0)));
}

#[test]
fn snooze_rings_again_after_the_set_minutes() {
    let (mut e, id) = engine(alarm(7, 0, 0), at(0, 6, 0));
    e.step(at(0, 7, 0), None, &cfg());
    e.snooze(id, at(0, 7, 0) + 20_000, &cfg());
    assert!(e.memory.ringing.is_empty());
    let again = at(0, 7, 9) + 20_000;
    assert_eq!(e.next_alarm(at(0, 7, 1)), Some((again, "wake up".into())));
    assert_eq!(e.next_wake(at(0, 7, 1), None, &cfg()), Some(again));
    assert_eq!(e.step(again - 1, None, &cfg()), []);
    assert_eq!(e.step(again, None, &cfg()), [Out::Rang(id)]);
    e.stop(id);
    assert!(e.memory.ringing.is_empty() && e.memory.snoozed.is_empty());
    assert_eq!(e.next_wake(at(0, 7, 10), None, &cfg()), None);
}

#[test]
fn turning_a_snoozed_alarm_off_ends_the_snooze() {
    let (mut e, id) = engine(alarm(7, 0, 0), at(0, 6, 0));
    e.step(at(0, 7, 0), None, &cfg());
    e.snooze(id, at(0, 7, 0), &cfg());
    // the once alarm is off already, but it still has a ring to come
    e.toggle(id, at(0, 7, 1));
    assert!(!e.alarms[0].on);
    assert!(e.memory.snoozed.is_empty());
    assert_eq!(e.next_alarm(at(0, 7, 1)), None);
}

#[test]
fn what_was_due_during_a_sleep_is_listed_once_with_the_latest_only() {
    let (mut e, _) = engine(alarm(7, 0, EVERY_DAY), at(0, 22, 0));
    let out = e.step(at(3, 9, 42), None, &cfg());
    assert_eq!(
        late(&out),
        [Late {
            at: at(3, 7, 0),
            what: "wake up".into(),
            from: "alarm".into(),
            all_day: false
        }]
    );
    assert!(!out.iter().any(|o| matches!(o, Out::Rang(_))));
    assert_eq!(e.step(at(3, 9, 43), None, &cfg()), []);
}

#[test]
fn a_clock_set_back_does_not_ring_a_stopped_alarm_again() {
    let (mut e, id) = engine(alarm(7, 0, EVERY_DAY), at(0, 6, 0));
    e.step(at(0, 7, 0), None, &cfg());
    e.stop(id);
    assert_eq!(e.step(at(0, 7, 0) - 2000, None, &cfg()), []);
    assert_eq!(e.step(at(0, 7, 0), None, &cfg()), []);
    // the next day it does
    assert_eq!(e.step(at(1, 7, 0), None, &cfg()), [Out::Rang(id)]);
}

#[test]
fn a_clock_that_was_ahead_and_is_put_right_owes_the_alarm_again() {
    for days in [EVERY_DAY, 0] {
        let (mut e, id) = engine(alarm(7, 0, days), at(0, 22, 0));
        // started with the clock an hour ahead: 07:00 looks missed
        assert_eq!(late(&e.step(at(1, 7, 10), None, &cfg())).len(), 1);
        assert_eq!(e.step(at(1, 6, 10), None, &cfg()), []);
        assert!(e.memory.missed.is_empty(), "days {days}");
        assert!(e.alarms[0].on, "days {days}");
        assert_eq!(e.next_alarm(at(1, 6, 10)).map(|n| n.0), Some(at(1, 7, 0)));
        assert_eq!(e.step(at(1, 7, 0), None, &cfg()), [Out::Rang(id)], "days {days}");
    }
}

#[test]
fn a_clock_behind_for_a_while_does_not_lose_an_alarm_not_yet_due() {
    // set at 22:00 for 20:00 the next day; the clock is then five hours behind for a moment
    let (mut e, id) = engine(alarm(20, 0, 0), at(0, 22, 0));
    e.step(at(0, 17, 0), None, &cfg());
    assert_eq!(e.step(at(0, 22, 5), None, &cfg()), []);
    assert!(e.alarms[0].on && e.memory.missed.is_empty());
    assert_eq!(e.step(at(1, 20, 0), None, &cfg()), [Out::Rang(id)]);
}

#[test]
fn a_clock_behind_for_a_while_does_not_call_an_answered_alarm_missed() {
    for days in [EVERY_DAY, 0] {
        let (mut e, id) = engine(alarm(7, 0, days), at(0, 22, 0));
        e.step(at(1, 7, 0), None, &cfg());
        e.stop(id);
        e.step(at(1, 5, 0), None, &cfg());
        assert_eq!(e.step(at(1, 9, 0), None, &cfg()), [], "days {days}");
        assert!(e.memory.missed.is_empty(), "days {days}");
        assert_eq!(e.alarms[0].on, days != 0, "days {days}");
    }
}

#[test]
fn an_alarm_ringing_when_the_clock_is_put_back_is_not_left_ringing() {
    let (mut e, id) = engine(alarm(7, 0, 0), at(0, 22, 0));
    assert_eq!(e.step(at(1, 7, 0), None, &cfg()), [Out::Rang(id)]);
    e.step(at(1, 6, 0), None, &cfg());
    // the ring limit counts from the time it is now
    e.step(at(1, 6, 30), None, &cfg());
    assert!(e.memory.ringing.is_empty());
    assert_eq!(e.step(at(1, 7, 0), None, &cfg()), [Out::Rang(id)]);
}

#[test]
fn a_snooze_does_not_stretch_when_the_clock_is_put_back() {
    let (mut e, id) = engine(alarm(7, 0, EVERY_DAY), at(0, 22, 0));
    e.step(at(1, 7, 0), None, &cfg());
    e.snooze(id, at(1, 7, 0), &cfg());
    e.step(at(1, 6, 0), None, &cfg());
    assert_eq!(e.memory.snoozed[0].at, at(1, 6, 0) + cfg().alarm_snooze * MIN);
}

#[test]
fn an_alarm_set_while_the_clock_was_far_ahead_still_rings() {
    let (mut e, id) = engine(alarm(7, 0, 0), at(3, 12, 0));
    e.step(at(0, 22, 0), None, &cfg());
    assert_eq!(e.step(at(1, 7, 0), None, &cfg()), [Out::Rang(id)]);
}

#[test]
fn editing_a_ringing_alarm_silences_it_and_sets_the_new_time() {
    let (mut e, id) = engine(alarm(7, 0, EVERY_DAY), at(0, 6, 0));
    e.step(at(0, 7, 0), None, &cfg());
    let mut edited = e.alarms[0].clone();
    edited.minute = 2;
    e.save(edited, at(0, 7, 0) + 30_000);
    assert!(e.memory.ringing.is_empty());
    assert_eq!(e.step(at(0, 7, 2), None, &cfg()), [Out::Rang(id)]);
}

#[test]
fn ids_are_not_reused_while_an_alarm_is_there() {
    let mut e = Engine::default();
    let a = e.save(alarm(9, 0, 0), 0);
    let b = e.save(alarm(8, 0, 0), 0);
    e.delete(a);
    let c = e.save(alarm(7, 0, 0), 0);
    assert!(c != b);
    assert_eq!(e.alarms.iter().map(|a| a.hour).collect::<Vec<_>>(), [7, 8]);
}

#[test]
fn days_read_the_way_the_board_writes_them() {
    assert_eq!(days_label(0), "once");
    assert_eq!(days_label(EVERY_DAY), "every day");
    assert_eq!(days_label(0b0001_1111), "mo to fr");
    assert_eq!(days_label(0b0000_0101), "mo we");
    assert_eq!(days_label(0b0110_0000), "sa su");
    assert_eq!(in_words(at(0, 8, 28), at(0, 13, 45)), "in 5 h 17 min");
    assert_eq!(in_words(at(0, 8, 0), at(0, 8, 0) + 1), "in 1 min");
    assert_eq!(day_word(at(1, 7, 0), at(0, 23, 0)), "tomorrow");
    assert_eq!(day_word(at(0, 23, 0), at(0, 1, 0)), "today");
}

// ── the window ──────────────────────────────────────────────────────────────────────────────

/// The quick panel is at the same corner and shows the alarm itself.
#[test]
fn the_ringing_window_stays_away_while_the_quick_panel_is_open() {
    use crate::core::panel::{Ctx, Panel};
    let ctx = Ctx::new(Default::default());
    let mut target = Target::default();
    let ringing = State {
        ringing: vec![super::engine::Ring {
            id: 1,
            ..Default::default()
        }],
        ..State::default()
    };
    let _ = target.update(super::window::Message::State(Arc::new(ringing)), &ctx);
    assert_eq!(target.surfaces(&ctx).len(), 1);
    face::quick_panel(true);
    assert!(target.surfaces(&ctx).is_empty());
    assert_eq!(face::ringing_height(), 0);
    face::quick_panel(false);
    assert_eq!(target.surfaces(&ctx).len(), 1);

    // over a fullscreen window the panel opens underneath, unseen: the alarm stays above
    let mut ctx = Ctx::new(Default::default());
    ctx.compositor = fullscreen_window();
    let _ = target.event(&crate::core::panel::Event::Outputs, &ctx);
    face::quick_panel(true);
    assert_eq!(target.surfaces(&ctx).len(), 1);
    // so the popups keep their room under it
    let shown = face::Face {
        ringing: 152,
        ..face::face()
    };
    assert_eq!(shown.height(), 152);
    let covered = face::Face {
        fullscreen: false,
        ..shown
    };
    assert_eq!(covered.height(), 0);
    face::quick_panel(false);
    let _ = target.event(&crate::core::panel::Event::Outputs, &Ctx::new(Default::default()));
    assert!(!face::face().fullscreen);
}

/// A compositor with a fullscreen window on the focused screen.
fn fullscreen_window() -> crate::ipc::compositor::State {
    use serde_json::json;
    crate::ipc::compositor::State {
        focused_output: Some("DP-1".into()),
        workspaces: vec![
            serde_json::from_value(json!({
                "id": 1, "idx": 1, "name": null, "output": "DP-1", "is_urgent": false,
                "is_active": true, "is_focused": true, "active_window_id": 1, "window_ids": [1],
            }))
            .unwrap(),
        ],
        windows: vec![
            serde_json::from_value(json!({
                "id": 1, "title": "t", "app_id": "game", "pid": null, "workspace_id": 1,
                "is_focused": true, "is_floating": false, "is_urgent": false,
                "layout": {
                    "window_size": [1, 1], "tile_size": [0.0, 0.0], "pos_in_scrolling_layout": null,
                    "tile_pos_in_workspace_view": null, "window_offset_in_tile": [0.0, 0.0],
                },
                "output": "DP-1", "geometry": { "x": 0, "y": 0, "width": 1, "height": 1 },
                "stacking": 0, "is_maximized": false, "is_fullscreen": true, "is_minimized": false,
                "always_on_top": false, "always_on_bottom": false, "omnipresent": false, "is_x11": false,
            }))
            .unwrap(),
        ],
        ..Default::default()
    }
}

// ── sound ───────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_shared_screen_is_as_quiet_as_do_not_disturb() {
    use crate::services::notifications::State as Server;
    let seen = Server {
        screen_seen: true,
        ..Server::default()
    };
    let dnd = Server {
        silent: true,
        ..Server::default()
    };
    assert!(hushed(false, Some(&seen)));
    assert!(hushed(false, Some(&dnd)));
    assert!(hushed(true, None));
    assert!(!hushed(false, Some(&Server::default())));
    assert!(!hushed(false, None));
}

#[test]
fn a_reminder_is_heard_only_where_its_notification_would_be() {
    use crate::services::notifications::rules::{AppRule, FOREVER, Rules, key};
    let mut rules = Rules::new(&crate::config::Config::default());
    let app = "remind: Work";
    assert!(heard(&rules, app, false, 0));
    assert!(!heard(&rules, app, true, 0));
    let own = |rules: &mut Rules, rule| rules.apps.insert(key(app), rule);
    for rule in [
        AppRule {
            sound: Some(false),
            ..AppRule::default()
        },
        AppRule {
            popups: Some(false),
            ..AppRule::default()
        },
        AppRule {
            muted: Some(FOREVER),
            ..AppRule::default()
        },
    ] {
        own(&mut rules, rule);
        assert!(!heard(&rules, app, false, 0));
    }
    own(
        &mut rules,
        AppRule {
            through: Some(true),
            ..AppRule::default()
        },
    );
    assert!(heard(&rules, app, true, 0));
}

// ── reminders ───────────────────────────────────────────────────────────────────────────────

fn step(e: &mut Engine, now: Ms, events: &[Event], cfg: &Config) -> Vec<Out> {
    e.step(now, Some(events), cfg)
}

fn watching(since: Ms) -> Engine {
    Engine {
        memory: Memory {
            seen: since,
            checked: since,
            ..Memory::default()
        },
        ..Engine::default()
    }
}

#[test]
fn a_clock_that_was_ahead_and_is_put_right_owes_the_reminder_again() {
    let events = [event("stand-up", at(0, 8, 30), 15)];
    let mut e = watching(at(0, 7, 0));
    assert_eq!(late(&step(&mut e, at(0, 8, 40), &events, &cfg())).len(), 1);
    assert_eq!(step(&mut e, at(0, 8, 0), &events, &cfg()), []);
    let out = step(&mut e, at(0, 8, 20), &events, &cfg());
    assert!(matches!(out[..], [Out::Remind(_)]), "{out:?}");
}

#[test]
fn a_clock_behind_for_a_while_does_not_call_a_given_reminder_missed() {
    let events = [event("stand-up", at(0, 8, 30), 15)];
    let mut e = watching(at(0, 7, 0));
    step(&mut e, at(0, 8, 20), &events, &cfg());
    assert_eq!(step(&mut e, at(0, 6, 0), &events, &cfg()), []);
    assert_eq!(step(&mut e, at(0, 9, 0), &events, &cfg()), []);
}

#[test]
fn a_small_step_back_does_not_give_a_reminder_twice() {
    let events = [event("stand-up", at(0, 8, 30), 15)];
    let mut e = watching(at(0, 7, 0));
    assert!(!step(&mut e, at(0, 8, 20), &events, &cfg()).is_empty());
    assert_eq!(step(&mut e, at(0, 8, 20) - 2000, &events, &cfg()), []);
    assert_eq!(step(&mut e, at(0, 8, 20), &events, &cfg()), []);
}

#[test]
fn a_reminder_comes_the_lead_time_before_and_once() {
    let events = [event("stand-up", at(0, 8, 30), 15)];
    let mut e = watching(at(0, 7, 0));
    assert_eq!(
        e.next_wake(at(0, 7, 0), Some(&events), &cfg()),
        Some(at(0, 8, 20))
    );
    assert_eq!(step(&mut e, at(0, 8, 19), &events, &cfg()), []);
    let out = step(&mut e, at(0, 8, 20), &events, &cfg());
    assert_eq!(reminded(&out), ["stand-up"]);
    assert_eq!(step(&mut e, at(0, 8, 25), &events, &cfg()), []);
    assert_eq!(e.next_wake(at(0, 8, 25), Some(&events), &cfg()), None);
}

#[test]
fn each_calendar_has_its_own_lead_and_none_leaves_the_events_alarms() {
    let mut cfg = cfg();
    cfg.calendar_leads.insert("icloud: work".into(), "none".into());
    let mut ev = event("review", at(0, 14, 0), 60);
    assert_eq!(
        watching(0).next_wake(at(0, 7, 0), Some(&[ev.clone()]), &cfg),
        None
    );
    ev.alarms = vec![60, 5];
    let events = [ev];
    let mut e = watching(at(0, 7, 0));
    assert_eq!(e.next_wake(at(0, 7, 0), Some(&events), &cfg), Some(at(0, 13, 0)));
    assert_eq!(reminded(&step(&mut e, at(0, 13, 0), &events, &cfg)), ["review"]);
    assert_eq!(reminded(&step(&mut e, at(0, 13, 55), &events, &cfg)), ["review"]);
    cfg.event_alarms = false;
    assert_eq!(watching(0).next_wake(at(0, 7, 0), Some(&events), &cfg), None);
}

#[test]
fn all_day_events_remind_at_their_hour() {
    let events = [all_day("birthday", 1)];
    let e = watching(at(0, 7, 0));
    assert_eq!(e.next_wake(at(0, 7, 0), Some(&events), &cfg()), Some(at(1, 9, 0)));
    let mut later = cfg();
    later.all_day_at = "18:30".into();
    assert_eq!(
        e.next_wake(at(0, 7, 0), Some(&events), &later),
        Some(at(1, 18, 30))
    );
    // still worth saying in the afternoon of the day itself
    let mut e = watching(at(0, 7, 0));
    assert_eq!(
        reminded(&step(&mut e, at(1, 15, 0), &events, &cfg())),
        ["birthday"]
    );
}

#[test]
fn an_event_added_inside_its_lead_time_is_reminded_of_at_once() {
    let events = [event("call", at(0, 10, 0), 30)];
    let mut e = watching(at(0, 9, 57));
    assert_eq!(reminded(&step(&mut e, at(0, 9, 58), &events, &cfg())), ["call"]);
}

#[test]
fn events_that_ran_while_asleep_are_listed_and_older_ones_are_left_alone() {
    let events = [
        event("long ago", at(-3, 10, 0), 30),
        event("stand-up", at(1, 8, 30), 15),
    ];
    let mut e = watching(at(0, 23, 10));
    let out = step(&mut e, at(1, 9, 42), &events, &cfg());
    assert_eq!(reminded(&out), [""; 0]);
    let l = late(&out);
    assert_eq!(l.len(), 1);
    assert_eq!(
        (l[0].what.as_str(), l[0].at, l[0].from.as_str()),
        ("stand-up", at(1, 8, 30), "work")
    );
    assert_eq!(step(&mut e, at(1, 9, 43), &events, &cfg()), []);
}

#[test]
fn a_first_run_owes_nothing_from_the_past() {
    let events = [event("earlier", at(0, 8, 0), 30)];
    let mut e = Engine::default();
    assert_eq!(step(&mut e, at(0, 9, 0), &events, &cfg()), []);
}

#[test]
fn calendars_not_read_yet_leave_the_sleep_unaccounted_for() {
    let events = [event("stand-up", at(1, 8, 30), 15)];
    let mut e = watching(at(0, 23, 10));
    assert_eq!(e.step(at(1, 9, 42), None, &cfg()), []);
    assert_eq!(late(&step(&mut e, at(1, 9, 43), &events, &cfg())).len(), 1);
}

#[test]
fn reminders_switched_off_say_nothing_later() {
    let events = [event("stand-up", at(0, 8, 30), 15)];
    let mut off = cfg();
    off.reminders = false;
    let mut e = watching(at(0, 7, 0));
    assert_eq!(step(&mut e, at(0, 9, 0), &events, &off), []);
    assert_eq!(e.next_wake(at(0, 7, 0), Some(&events), &off), None);
    assert_eq!(step(&mut e, at(0, 9, 1), &events, &cfg()), []);
}

#[test]
fn a_snoozed_reminder_comes_back() {
    let events = [event("stand-up", at(0, 8, 30), 15)];
    let mut e = watching(at(0, 7, 0));
    let out = step(&mut e, at(0, 8, 20), &events, &cfg());
    let Some(Out::Remind(r)) = out.into_iter().next() else {
        panic!("no reminder");
    };
    e.snooze_reminder(r, at(0, 8, 21), &cfg());
    assert_eq!(
        e.next_wake(at(0, 8, 21), Some(&events), &cfg()),
        Some(at(0, 8, 26))
    );
    assert_eq!(
        reminded(&step(&mut e, at(0, 8, 26), &events, &cfg())),
        ["stand-up"]
    );
}

#[test]
fn a_moved_event_is_reminded_of_again() {
    let mut e = watching(at(0, 7, 0));
    step(
        &mut e,
        at(0, 8, 20),
        &[event("stand-up", at(0, 8, 30), 15)],
        &cfg(),
    );
    let moved = [event("stand-up", at(0, 11, 0), 15)];
    assert_eq!(
        reminded(&step(&mut e, at(0, 10, 50), &moved, &cfg())),
        ["stand-up"]
    );
}

#[test]
fn old_keys_are_forgotten() {
    let events = [event("stand-up", at(0, 8, 30), 15)];
    let mut e = watching(at(0, 7, 0));
    step(&mut e, at(0, 8, 20), &events, &cfg());
    assert_eq!(e.memory.fired.len(), 1);
    step(&mut e, at(0, 8, 30) + 2 * DAY + HOUR, &[], &cfg());
    assert!(e.memory.fired.is_empty());
}

#[test]
fn a_reminder_reads_like_the_board() {
    let mut ev = event("stand-up", at(0, 8, 30), 15);
    ev.location = "meet.example/standup".into();
    let r = Reminder::of(&ev, at(0, 8, 30), at(0, 8, 20));
    assert_eq!(
        r.body(at(0, 8, 20)),
        "in 10 min, 08:30 to 08:45 · meet.example/standup"
    );
    assert_eq!(r.body(at(0, 8, 30)), "now, 08:30 to 08:45 · meet.example/standup");
    let r = Reminder::of(&all_day("holiday", 1), at(1, 0, 0), at(1, 9, 0));
    assert_eq!(r.body(at(0, 12, 0)), "tomorrow, all day");
}

#[test]
fn calendar_text_is_one_line_short_and_not_markup() {
    assert_eq!(clean("a\nb\u{1b}[31m\tc", 80), "a b [31m c");
    assert_eq!(clean(&"x".repeat(500), 20).chars().count(), 20);
    assert_eq!(
        markup_safe("<a href=\"x\">&</a>"),
        "&lt;a href=\"x\"&gt;&amp;&lt;/a&gt;"
    );
}

#[test]
fn leads_survive_the_config_file() {
    for l in super::reminders::LEADS {
        assert_eq!(Lead::parse(&l.value()), Some(l));
    }
    assert_eq!(Lead::parse("-5"), None);
    assert_eq!(Lead::Minutes(1440).label("09:00"), "1 day before");
    assert_eq!(Lead::OnTheDay.label("07:15"), "on the day, 07:15");
}

// ── the service's own parts ─────────────────────────────────────────────────────────────────

#[test]
fn the_notice_of_a_sleep_keeps_to_four_lines() {
    let list: Vec<Late> = (0..6)
        .map(|i| Late {
            at: at(0, 1 + i, 0),
            what: format!("thing {i}"),
            from: "work".into(),
            all_day: false,
        })
        .collect();
    let note = Note::late(&list, Some((at(-1, 23, 10), at(0, 9, 42))), at(0, 9, 42));
    assert_eq!(note.app, "remind: while it slept");
    assert_eq!(note.summary, "The computer was asleep from 23:10 to 09:42.");
    assert_eq!(
        note.body,
        "3 earlier\n04:00  thing 3 · work\n05:00  thing 4 · work\n06:00  thing 5 · work"
    );
    assert_eq!(Note::late(&list[..1], None, at(0, 9, 0)).app, "remind: missed");
}

#[test]
fn a_file_that_cannot_be_read_is_kept_aside() {
    let dir = std::env::temp_dir().join(format!("hecate-schedule-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("alarms.json");
    std::fs::write(&path, "[{ half").unwrap();
    assert_eq!(load::<Vec<Alarm>>(&path), []);
    assert_eq!(
        std::fs::read_to_string(dir.join("alarms.json.unreadable")).unwrap(),
        "[{ half"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_clock_wakes_at_a_time_of_day() {
    let clock = clock::WallClock::new().unwrap();
    let start = now_ms();
    tokio::time::timeout(Duration::from_secs(20), clock.until(Some(start + 300)))
        .await
        .expect("the timer never fired");
    assert!(now_ms() >= start + 300, "woke early");
    // a time already past fires at once, and the same clock can be set again
    tokio::time::timeout(Duration::from_secs(20), clock.until(Some(start - HOUR)))
        .await
        .expect("a past time never fired");
}

/// The running service against its files: an alarm due this minute rings at start, is stopped
/// by a command, and both are written down.
#[tokio::test]
async fn the_service_rings_what_is_due_and_keeps_it() {
    let dir = std::env::temp_dir().join(format!("hecate-schedule-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let paths = paths_in(&dir);
    let now = now_ms();
    let l = Local::at(now);
    store(
        &paths.alarms,
        &vec![Alarm {
            id: 1,
            ..alarm(l.hour, l.minute, EVERY_DAY)
        }],
    );
    store(
        &paths.memory,
        &Memory {
            checked: now - 2 * MIN,
            ..Memory::default()
        },
    );
    let (tx, mut rx) = tokio::sync::watch::channel(Arc::new(State::default()));
    let (commands, inbox) = tokio::sync::mpsc::unbounded_channel();
    let (_config, config) = tokio::sync::watch::channel(Arc::new(crate::config::Config::default()));
    let task = tokio::spawn(service(paths.clone(), Publisher::new(tx), inbox, config));
    let wait = |rx: &mut tokio::sync::watch::Receiver<Arc<State>>, f: fn(&State) -> bool| {
        let mut rx = rx.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(20), rx.wait_for(|s| f(s)))
                .await
                .expect("the state never came")
                .unwrap();
        }
    };
    wait(&mut rx, |s| s.ringing.len() == 1).await;
    // the computer must not go to sleep over it, nor over its snooze
    assert!(holding(Source::Alarm));
    assert!(load::<Memory>(&paths.memory).rang.contains_key(&1));
    commands.send(Command::Snooze(1)).unwrap();
    wait(&mut rx, |s| s.snoozed.len() == 1).await;
    assert!(holding(Source::Alarm));
    commands.send(Command::Stop(1)).unwrap();
    commands.send(Command::Toggle(1)).unwrap();
    wait(&mut rx, |s| s.snoozed.is_empty()).await;
    assert!(!holding(Source::Alarm));
    wait(&mut rx, |s| s.ready && s.ringing.is_empty()).await;
    let memory: Memory = load(&paths.memory);
    assert!(memory.ringing.is_empty() && memory.snoozed.is_empty());
    drop(commands);
    tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .unwrap()
        .unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

const OWN_PROCESS: &str = "HECATE_SCHEDULE_OWN_PROCESS";

/// For a test of a time zone: changing `TZ` here would change it under every other test. Runs
/// the test `name` again in a process of its own with that zone, and is true in that one.
fn own_process(name: &str, zone: &str) -> bool {
    if std::env::var_os(OWN_PROCESS).is_some() {
        return true;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("services::schedule::tests::{name}"),
            "--test-threads=1",
        ])
        .env(OWN_PROCESS, "1")
        .env("TZ", zone)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
    false
}

/// Central Europe: back an hour at 03:00 on 25 October 2026, so 02:30 comes twice.
const CET: &str = "CET-1CEST,M3.5.0,M10.5.0/3";

#[test]
fn an_alarm_in_the_hour_the_clocks_repeat_rings_once() {
    if !own_process("an_alarm_in_the_hour_the_clocks_repeat_rings_once", CET) {
        return;
    }
    let utc = |s: &str| crate::panels::widgets::sources::parse_iso(s).unwrap();
    let (first, second) = (utc("2026-10-25T00:30:00Z"), utc("2026-10-25T01:30:00Z"));
    let tomorrow = utc("2026-10-26T01:30:00Z");
    let (mut e, id) = engine(alarm(2, 30, EVERY_DAY), first - 12 * HOUR);
    assert_eq!(e.next_alarm(first - HOUR).map(|n| n.0), Some(first));
    assert_eq!(e.step(first, None, &cfg()), [Out::Rang(id)]);
    e.stop(id);
    assert_eq!(e.next_alarm(first + MIN).map(|n| n.0), Some(tomorrow));
    assert_eq!(e.step(second, None, &cfg()), []);
    assert_eq!(e.step(tomorrow, None, &cfg()), [Out::Rang(id)]);
    // one set between the two passes means the second
    let (mut e, id) = engine(alarm(2, 30, 0), second - 20 * MIN);
    assert_eq!(e.next_alarm(second - 20 * MIN).map(|n| n.0), Some(second));
    assert_eq!(e.step(second, None, &cfg()), [Out::Rang(id)]);
}

/// The service sleeps until a time of day, which the zone decides as much as the clock does.
#[tokio::test]
async fn a_new_time_zone_is_heeded_at_once() {
    if !own_process("a_new_time_zone_is_heeded_at_once", "UTC0") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("hecate-schedule-zone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let paths = paths_in(&dir);
    std::fs::write(&paths.zone, "UTC0").unwrap();
    let now = now_ms();
    // a time of day two hours off here, and three seconds off in the zone it moves to
    let soon = Local::at(now + 2 * HOUR);
    let ahead = ((now + 2 * HOUR) / MIN * MIN - now - 3000) / 1000;
    let moved = format!("<+02>-{}:{:02}:{:02}", ahead / 3600, ahead / 60 % 60, ahead % 60);
    store(
        &paths.alarms,
        &vec![Alarm {
            id: 1,
            since: now - HOUR,
            ..alarm(soon.hour, soon.minute, EVERY_DAY)
        }],
    );
    store(
        &paths.memory,
        &Memory {
            checked: now,
            ..Memory::default()
        },
    );
    let (tx, mut rx) = tokio::sync::watch::channel(Arc::new(State::default()));
    let (_commands, inbox) = tokio::sync::mpsc::unbounded_channel();
    let (_config, config) = tokio::sync::watch::channel(Arc::new(crate::config::Config::default()));
    let task = tokio::spawn(service(paths.clone(), Publisher::new(tx), inbox, config));
    tokio::time::timeout(Duration::from_secs(20), rx.wait_for(|s| s.ready))
        .await
        .expect("the service never started")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    // SAFETY: the only test in this process
    unsafe { std::env::set_var("TZ", &moved) };
    let new = paths.zone.with_extension("new");
    std::fs::write(&new, &moved).unwrap();
    std::fs::rename(&new, &paths.zone).unwrap();
    tokio::time::timeout(Duration::from_secs(20), rx.wait_for(|s| !s.ringing.is_empty()))
        .await
        .expect("the new zone was not seen")
        .unwrap();
    task.abort();
    let _ = std::fs::remove_dir_all(dir);
}
