use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt;
use zbus::fdo::RequestNameFlags;
use zbus::zvariant::{OwnedValue, Value};

use super::rules::{FOREVER, Hours, OnLock, Switch, Why};
use super::store::{CloseReason, Incoming, Outgoing, Store, Urgency, parse};
use super::*;
use crate::panels::widgets::time::Local;
use crate::services::hub::Handle;
use crate::services::testing;

fn incoming(summary: &str) -> Incoming {
    Incoming {
        app_name: "app".into(),
        summary: summary.into(),
        expire_timeout: -1,
        ..Default::default()
    }
}

#[test]
fn popups_time_out_but_stay_in_the_history() {
    let mut s = Store::new(vec![]);
    let id = s.notify(incoming("hi"), 1000);
    assert_eq!(id, 1);
    assert!(s.get(id).unwrap().popup);
    assert_eq!(s.unread(), 1);
    assert_eq!(s.next_expiry(), Some(6000));
    assert!(s.tick(5999).is_empty());
    assert!(s.get(id).unwrap().popup);
    assert!(s.tick(6000).is_empty());
    let n = s.get(id).unwrap();
    assert!(!n.popup && n.expires.is_none());
    assert_eq!(s.next_expiry(), None);
}

#[test]
fn the_apps_own_timeout_wins_and_zero_never_expires() {
    let mut s = Store::new(vec![]);
    let a = s.notify(
        Incoming {
            expire_timeout: 100,
            ..incoming("a")
        },
        0,
    );
    let b = s.notify(
        Incoming {
            expire_timeout: 0,
            ..incoming("b")
        },
        0,
    );
    assert_eq!(s.get(a).unwrap().expires, Some(100));
    assert_eq!(s.get(b).unwrap().expires, None);
    assert!(s.get(b).unwrap().popup);
}

#[test]
fn transient_ones_leave_when_they_time_out() {
    let mut s = Store::new(vec![]);
    s.rules.timeout = 10;
    let id = s.notify(
        Incoming {
            transient: true,
            ..incoming("t")
        },
        0,
    );
    assert_eq!(s.tick(10), vec![Outgoing::Closed(id, CloseReason::Expired)]);
    assert!(s.list.is_empty());
}

#[test]
fn urgent_ones_never_time_out() {
    let cases = [
        Incoming {
            urgency: Urgency::Critical,
            ..incoming("x")
        },
        Incoming {
            category: "permission".into(),
            ..incoming("x")
        },
        Incoming {
            app_name: "Claude Code".into(),
            ..incoming("Allow Bash?")
        },
    ];
    for c in cases {
        assert!(store::is_urgent(&c), "{c:?}");
        let mut s = Store::new(vec![]);
        let id = s.notify(c, 0);
        assert_eq!(s.get(id).unwrap().expires, None);
        assert!(s.get(id).unwrap().popup);
    }
    assert!(!store::is_urgent(&Incoming {
        app_name: "Claude".into(),
        ..incoming("done")
    }));
}

/// A local time on Wednesday 23 December 2026, plus days.
fn at(day: i32, h: i32, m: i32) -> i64 {
    crate::panels::widgets::time::Local::make(2026, 11, 23 + day, h, m)
}

fn from(app: &str, summary: &str) -> Incoming {
    Incoming {
        app_name: app.into(),
        ..incoming(summary)
    }
}

/// The rules of a config with these `notifications` keys.
fn rules(notifications: serde_json::Value) -> Rules {
    let config = serde_json::from_value(serde_json::json!({ "notifications": notifications }));
    Rules::new(&config.unwrap())
}

fn with(notifications: serde_json::Value) -> Store {
    let mut s = Store::new(vec![]);
    s.rules = rules(notifications);
    s
}

fn popups(s: &Store) -> Vec<&str> {
    s.popups().map(|n| n.summary.as_str()).collect()
}

#[test]
fn requests_and_the_quick_panel_skip_the_popup() {
    let mut s = Store::new(vec![]);
    s.popups_inhibited = true;
    let b = s.notify(incoming("b"), 0);
    assert!(!s.get(b).unwrap().popup && !s.get(b).unwrap().held);
    s.popups_inhibited = false;
    let c = s.notify(
        Incoming {
            claude_request: true,
            ..incoming("c")
        },
        0,
    );
    assert!(!s.get(c).unwrap().popup);
    assert_eq!(s.unread(), 0);
    assert_eq!(s.list.len(), 2);
}

#[test]
fn quiet_holds_popups_back_and_says_how_many() {
    let mut s = Store::new(vec![]);
    s.notify(incoming("before"), 0);
    s.set_silent(true, 0);
    assert!(popups(&s).is_empty(), "what was up goes down");
    s.notify(from("discord", "hello"), 0);
    let urgent = Incoming {
        urgency: Urgency::Critical,
        ..incoming("disk full")
    };
    s.notify(urgent.clone(), 0);
    assert_eq!(popups(&s), ["disk full"], "urgent ones come through");
    assert_eq!(s.list.iter().filter(|n| n.held).count(), 2);
    assert_eq!(s.unread(), 3);
    s.set_silent(false, 0);
    assert!(s.list.iter().all(|n| !n.held));
    assert_eq!(popups(&s), ["disk full"], "the rest waits in the quick panel");

    let mut s = with(serde_json::json!({
        "through": { "urgent": false, "alarms": false, "calls": true },
        "held": "after",
        "apps": { "Pager": { "through": true } },
    }));
    s.set_silent(true, 0);
    s.notify(urgent, 0);
    let of = |category: &str| Incoming {
        category: category.into(),
        ..incoming(category)
    };
    s.notify(of("alarm.ringing"), 0);
    s.notify(of("call.incoming"), 0);
    s.notify(of("callous"), 0);
    s.notify(from("pager", "wake up"), 0);
    assert_eq!(popups(&s), ["call.incoming", "wake up"]);
    s.set_silent(false, 0);
    assert_eq!(popups(&s).len(), 5, "held ones pop up after");
}

#[test]
fn what_is_read_during_the_quiet_does_not_pop_up_after() {
    let mut s = with(serde_json::json!({ "held": "after" }));
    s.set_silent(true, 0);
    s.notify(incoming("a"), 0);
    s.mark_all_read();
    s.set_silent(false, 0);
    assert!(popups(&s).is_empty());
}

#[test]
fn a_shared_screen_or_a_game_is_quiet_until_it_ends_or_you_end_it() {
    let mut s = Store::new(vec![]);
    s.notify(incoming("private"), 0);
    s.situation(false, true, false, 0);
    assert_eq!(s.hush(0).unwrap().why, Why::Shared);
    assert!(popups(&s).is_empty());
    assert!(s.dnd(0).is_none(), "the switch stays as it was");
    s.end_quiet(0);
    assert!(s.hush(0).is_none());
    // still shared: it stays ended, until something new begins
    s.situation(false, true, false, 0);
    assert!(s.hush(0).is_none());
    s.situation(true, true, false, 0);
    assert!(s.hush(0).is_some());
    s.situation(false, false, false, 0);
    s.situation(true, false, false, 0);
    assert_eq!(s.hush(0).unwrap().why, Why::Fullscreen);
    s.set_rules(
        rules(serde_json::json!({ "silentInFullscreen": false, "silentWhileShared": false })),
        0,
    );
    s.situation(true, true, false, 0);
    assert!(s.hush(0).is_none());
}

#[test]
fn an_apps_rule_changes_the_one_for_any_app() {
    let mut s = with(serde_json::json!({
        "sound": { "enable": true, "name": "bell" },
        "apps": {
            "spotify": { "popups": false },
            "steam": { "muted": 0 },
            "slack": { "muted": 1000, "soundName": "complete" },
            "mail": { "sound": false, "reply": false },
        },
    }));
    s.notify(from("Discord", "a"), 0);
    assert_eq!(s.take_ring().as_deref(), Some("bell"));
    assert_eq!(s.take_ring(), None, "once");
    s.notify(from("Spotify", "next song"), 0);
    assert_eq!(popups(&s), ["a"]);
    assert_eq!(s.unread(), 2, "listed and counted, without a popup");
    s.take_ring();
    s.notify(from("Steam", "sale"), 0);
    assert_eq!((s.unread(), s.take_ring()), (2, None), "muted: only in the list");
    s.notify(from("Slack", "during"), 999);
    assert_eq!(popups(&s), ["a"]);
    s.notify(from("Slack", "after"), 1000);
    assert_eq!(popups(&s), ["a", "after"], "the hour is over");
    assert_eq!(s.take_ring().as_deref(), Some("complete"));
    let id = s.notify(
        Incoming {
            reply: Some(ReplyLine::default()),
            ..from("Mail", "hi")
        },
        1000,
    );
    assert_eq!(s.take_ring(), None);
    assert!(s.get(id).unwrap().reply.is_none());
    assert!(s.kept.apps["mail"].replies, "the page still offers the choice");
}

#[test]
fn an_app_never_shows_more_on_the_lock_screen_than_the_setting() {
    for global in OnLock::ALL {
        for own in OnLock::ALL {
            let config = serde_json::from_value(serde_json::json!({
                "lock": { "notifications": global.as_str() },
                "notifications": { "apps": { "a": { "lock": own.as_str() } } },
            }));
            let r = Rules::new(&config.unwrap());
            assert_eq!(r.app("a", 0).lock, global.min(own));
            assert_eq!(r.app("b", 0).lock, global);
        }
    }
    assert_eq!(
        OnLock::parse("everything!"),
        OnLock::Hidden,
        "an unknown word hides"
    );
}

#[test]
fn the_lock_screen_says_no_more_than_each_rule() {
    let lines = |global: &str, apps: serde_json::Value| {
        let config = serde_json::from_value(serde_json::json!({
            "lock": { "notifications": global },
            "notifications": { "apps": apps },
        }));
        let mut s = Store::new(vec![]);
        s.rules = Rules::new(&config.unwrap());
        s.notify(from("Mail", "old"), 0);
        s.mark_all_read();
        for (app, summary) in [("Discord", "mira"), ("Calendar", "dentist"), ("Discord", "ada")] {
            let n = Incoming {
                body: "<b>secret</b>\nwords".into(),
                ..from(app, summary)
            };
            s.notify(n, 0);
        }
        let state = State {
            list: s.list.clone(),
            ..Default::default()
        };
        let out = state.on_lock(&s.rules, 0);
        let words: Vec<String> = out.lines.iter().map(|(a, b)| format!("{a}|{b}")).collect();
        (words.join("; "), out.more)
    };
    let none = serde_json::json!({});
    let app = |level: &str| serde_json::json!({ "discord": { "lock": level } });
    assert_eq!(lines("none", none.clone()), (String::new(), 0));
    assert_eq!(lines("none", app("all")), (String::new(), 0));
    assert_eq!(lines("count", app("all")), (String::new(), 3));
    assert_eq!(lines("app", app("all")), ("discord|2; calendar|1".into(), 0));
    assert_eq!(lines("app", app("none")), ("calendar|1".into(), 0));
    assert_eq!(
        lines("all", none),
        (
            "mira|secret words; dentist|secret words; ada|secret words".into(),
            0
        )
    );
    assert_eq!(lines("all", app("count")), ("dentist|secret words".into(), 2));
    let muted = serde_json::json!({ "discord": { "muted": 0 } });
    assert_eq!(lines("all", muted), ("dentist|secret words".into(), 0));
}

#[test]
fn off_the_clock_it_stays_as_it_is() {
    let clock = |enable: bool| {
        rules(serde_json::json!({
            "quiet": { "enable": enable, "from": "22:00", "to": "07:00" },
        }))
    };
    let night = at(0, 23, 0);
    let mut s = Store::new(vec![]);
    s.set_rules(clock(true), night);
    assert!(s.dnd(night).is_some());
    // the page picks "on": the config and the command come in either order
    let mut other = s.clone();
    s.set_rules(clock(false), night);
    s.set_silent(true, night);
    other.set_silent(true, night);
    other.set_rules(clock(false), night);
    assert_eq!(s.dnd(at(1, 12, 0)).unwrap().why, Why::On);
    assert_eq!(other.dnd(at(1, 12, 0)), s.dnd(at(1, 12, 0)));
    // and "off"
    let mut s = Store::new(vec![]);
    s.set_rules(clock(true), night);
    s.set_silent(false, night);
    s.set_rules(clock(false), night);
    assert!(s.dnd(night).is_none());
}

#[test]
fn a_rule_keeps_the_keys_it_does_not_know() {
    let old = serde_json::json!({ "later": 1, "sound": true });
    let mut rule = rules::AppRule::read(&old);
    rule.sound = None;
    rule.muted = Some(FOREVER);
    assert_eq!(
        rule.write(Some(&old)),
        serde_json::json!({ "later": 1, "muted": 0 })
    );
}

#[test]
fn hours_run_over_midnight_on_the_day_they_start() {
    // 23 December 2026 is a Wednesday
    let h = |days: &[i64]| {
        Hours::new(&crate::panels::settings::notifications::Quiet {
            enable: true,
            from: "22:00".into(),
            to: "07:00".into(),
            days: days.to_vec(),
            ..Default::default()
        })
    };
    let wed = h(&[3]);
    assert!(!wed.quiet(at(0, 21, 59)));
    assert!(wed.quiet(at(0, 22, 0)));
    assert!(wed.quiet(at(1, 6, 59)), "Thursday morning belongs to Wednesday");
    assert!(!wed.quiet(at(1, 7, 0)));
    assert!(!wed.quiet(at(1, 23, 0)));
    assert!(!wed.quiet(at(0, 3, 0)), "that was Tuesday's");
    assert_eq!(wed.next(at(0, 12, 0)), Some(at(0, 22, 0)));
    assert_eq!(wed.next(at(0, 23, 0)), Some(at(1, 7, 0)));
    assert_eq!(wed.next(at(1, 8, 0)), Some(at(7, 22, 0)), "a week on");
    assert_eq!(h(&[]).next(at(0, 12, 0)), None);
    // nonsense in the file: days out of range are none, a broken time is the default
    let odd = Hours::new(&crate::panels::settings::notifications::Quiet {
        enable: true,
        from: "25:99".into(),
        to: "7".into(),
        days: vec![0, 8, -1, i64::MAX, 3],
        ..Default::default()
    });
    assert_eq!(odd, wed);
}

#[test]
fn the_switch_holds_until_the_hours_change() {
    let mut s = with(serde_json::json!({
        "quiet": { "enable": true, "from": "22:00", "to": "07:00", "days": [1, 2, 3, 4, 5, 6, 7] },
    }));
    assert_eq!(s.next_quiet(at(0, 12, 0)), Some(at(0, 22, 0)));
    assert!(s.dnd(at(0, 12, 0)).is_none());
    s.tick(at(0, 22, 0));
    s.notify(incoming("late"), at(0, 23, 0));
    assert!(popups(&s).is_empty());
    let hush = s.hush(at(0, 23, 0)).unwrap();
    assert_eq!((hush.why, hush.until), (Why::Clock, Some(at(1, 7, 0))));
    // ended by hand: awake for tonight, quiet again tomorrow
    s.end_quiet(at(0, 23, 30));
    assert!(s.dnd(at(1, 3, 0)).is_none());
    assert_eq!(s.next_quiet(at(1, 3, 0)), Some(at(1, 7, 0)));
    assert!(s.dnd(at(1, 22, 0)).is_some());
    // on by hand in the afternoon: until the evening, when the hours take over
    let mut w = Switch::default();
    w.set(true, &s.rules.hours, at(0, 15, 0));
    assert_eq!(w.hush(&s.rules.hours, at(0, 16, 0)).unwrap().why, Why::On);
    assert_eq!(w.hush(&s.rules.hours, at(0, 22, 0)).unwrap().why, Why::Clock);
    assert!(w.hush(&s.rules.hours, at(1, 8, 0)).is_none());
}

#[test]
fn tomorrow_is_never_a_moment_away() {
    assert_eq!(rules::tomorrow(at(0, 21, 0)), at(1, 7, 0));
    assert_eq!(rules::tomorrow(at(0, 1, 0)), at(0, 7, 0));
    assert_eq!(rules::tomorrow(at(0, 6, 0)), at(1, 7, 0));
}

#[test]
fn what_a_recording_says_at_its_end_pops_up() {
    let mut s = Store::new(vec![]);
    s.situation(false, false, true, 0);
    s.notify(incoming("during"), 0);
    assert!(popups(&s).is_empty());
    // the recorder is done, the panel hasn't heard
    s.recorded = true;
    s.notify(incoming("recording saved"), 0);
    assert_eq!(popups(&s), vec!["recording saved"]);
    s.situation(false, false, false, 0);
    assert_eq!(popups(&s), vec!["recording saved"]);
    // the next one is quiet again, and somebody else's view of the screen always is
    s.situation(false, false, true, 0);
    s.notify(incoming("during the next"), 0);
    assert!(popups(&s).is_empty());
    s.situation(false, true, true, 0);
    s.recorded = true;
    s.notify(incoming("while shared too"), 0);
    assert!(popups(&s).is_empty());
}

#[test]
fn a_reply_keeps_its_popup_and_answers_the_notification() {
    let mut s = Store::new(vec![]);
    let msg = |summary: &str, replaces_id| Incoming {
        reply: Some(ReplyLine::default()),
        replaces_id,
        ..incoming(summary)
    };
    let id = s.notify(msg("hi", 0), 0);
    s.pin(id, true, 0);
    assert_eq!(s.next_expiry(), None);
    s.tick(1_000_000);
    s.set_silent(true, 0);
    assert_eq!(popups(&s), ["hi"], "neither time nor quiet takes it away");
    s.notify(msg("hi again", id), 5);
    assert_eq!(popups(&s), ["hi again"], "nor does a second message");
    s.set_silent(false, 0);
    s.pin(id, false, 10);
    assert_eq!(s.next_expiry(), Some(10 + s.rules.timeout));
    assert_eq!(s.replied(id), vec![Outgoing::Closed(id, CloseReason::Dismissed)]);
    assert_eq!(s.replied(id), vec![]);
}

#[test]
fn apps_are_counted_by_day_and_only_so_many_are_kept() {
    let mut s = Store::new(vec![]);
    s.notify(from("Discord", "a"), at(0, 9, 0));
    s.notify(from("discord", "b"), at(0, 21, 12));
    assert_eq!(s.kept.apps["discord"].count, 2);
    assert_eq!(s.kept.apps["discord"].last, at(0, 21, 12));
    s.notify(from("discord", "c"), at(1, 0, 1));
    assert_eq!(s.kept.apps["discord"].count, 1);
    for i in 0..300 {
        s.notify(from(&format!("app {i}"), "x"), at(2, 0, 0) + i);
    }
    assert_eq!(s.kept.apps.len(), 100);
    assert!(!s.kept.apps.contains_key("discord"));
}

/// The reply line stays open over a replacement, and an answer goes out under the old id.
#[test]
fn another_program_cannot_take_over_what_waits_for_an_answer() {
    let from = |sender: &str, replaces_id: u32, summary: &str| Incoming {
        replaces_id,
        sender: sender.into(),
        ..incoming(summary)
    };
    let question = |sender: &str, replaces_id: u32, label: &str| Incoming {
        actions: vec![Action {
            identifier: "allow".into(),
            text: label.into(),
        }],
        ..from(sender, replaces_id, label)
    };
    let mut s = Store::new(vec![]);
    let asked = s.notify(question(":1.1", 0, "Allow"), 0);
    let other = s.notify(question(":1.2", asked, "later"), 1);
    assert_ne!(other, asked, "listed as a new one");
    assert_eq!(s.get(asked).unwrap().summary, "Allow");
    // the app itself may
    assert_eq!(s.notify(question(":1.1", asked, "Allow it"), 2), asked);

    // a reply is being typed
    let chat = s.notify(from(":1.1", 0, "Ada"), 3);
    s.pin(chat, true, 3);
    assert_ne!(s.notify(from(":1.2", chat, "Ada"), 4), chat);
    assert!(s.get(chat).unwrap().pinned);
    s.pin(chat, false, 5);

    // nothing waits: a script run again replaces what its last run showed
    assert_eq!(s.notify(from(":1.3", chat, "step 2"), 6), chat);
    assert_eq!(s.get(chat).unwrap().summary, "step 2");
}

#[test]
fn a_transient_one_never_stays_in_the_history() {
    let brief = |expire_timeout: i32| Incoming {
        transient: true,
        expire_timeout,
        ..incoming("brief")
    };
    // no popup: popups are held off
    let mut s = Store::new(vec![]);
    s.popups_inhibited = true;
    s.notify(brief(-1), 0);
    assert!(s.to_json() == "[]", "{}", s.to_json());
    // no popup, and do-not-disturb won't show it later
    let mut s = Store::new(vec![]);
    s.set_silent(true, 0);
    s.rules.after = false;
    s.notify(brief(-1), 0);
    assert_eq!(s.to_json(), "[]");
    // a popup without a timeout, closed by hand
    let mut s = Store::new(vec![]);
    let id = s.notify(brief(0), 0);
    assert!(s.get(id).unwrap().popup);
    s.timeout(id);
    s.tick(1);
    assert!(s.get(id).is_none());
    let id = s.notify(brief(0), 2);
    assert!(s.get(id).unwrap().popup);
    s.timeout_all();
    s.tick(3);
    assert!(s.get(id).is_none());
}

#[test]
fn what_an_app_sends_is_cut_to_a_card() {
    let long = "ä".repeat(100_000);
    let actions = (0..40).flat_map(|i| [format!("a{i}"), long.clone()]).collect();
    let hints = HashMap::from([(
        "category".to_owned(),
        Value::from(long.as_str()).try_into().unwrap(),
    )]);
    let n = super::incoming(
        long.clone(),
        0,
        long.clone(),
        long.clone(),
        long.clone(),
        actions,
        &hints,
    );
    assert_eq!(n.summary.chars().count(), SUMMARY + 1);
    assert_eq!(n.body.chars().count(), BODY + 1);
    assert_eq!(n.app_name.chars().count(), NAME + 1);
    assert_eq!((n.app_icon.as_str(), n.category.as_str()), ("", ""));
    assert_eq!(n.actions.len(), ACTIONS);
    assert_eq!(n.actions[7].text.chars().count(), LABEL + 1);
}

#[test]
fn replacing_keeps_the_id_and_moves_it_last() {
    let mut s = Store::new(vec![]);
    let a = s.notify(incoming("one"), 0);
    let _b = s.notify(incoming("two"), 0);
    let again = s.notify(
        Incoming {
            replaces_id: a,
            ..incoming("one again")
        },
        5,
    );
    assert_eq!(again, a);
    assert_eq!(s.list.len(), 2);
    assert_eq!(s.list.last().unwrap().summary, "one again");
    // An unknown id gets a new one.
    let c = s.notify(
        Incoming {
            replaces_id: 999,
            ..incoming("c")
        },
        0,
    );
    assert_eq!(c, 3);
}

#[test]
fn actions_signal_then_discard_unless_resident() {
    let mut s = Store::new(vec![]);
    let acts = vec![
        Action {
            identifier: "default".into(),
            text: "Open".into(),
        },
        Action {
            identifier: "reply".into(),
            text: "Reply".into(),
        },
    ];
    let id = s.notify(
        Incoming {
            actions: acts.clone(),
            ..incoming("a")
        },
        0,
    );
    let n = s.get(id).unwrap();
    assert!(n.has_default_action);
    assert_eq!(n.actions.len(), 1, "default is not a button");
    assert_eq!(
        s.invoke(id, "reply"),
        vec![
            Outgoing::Action(id, "reply".into()),
            Outgoing::Closed(id, CloseReason::Dismissed)
        ]
    );
    let r = s.notify(
        Incoming {
            actions: acts,
            resident: true,
            ..incoming("r")
        },
        0,
    );
    assert_eq!(
        s.invoke(r, "default"),
        vec![Outgoing::Action(r, "default".into())]
    );
    assert!(s.get(r).is_some());
    // An unknown action still dismisses.
    assert_eq!(s.invoke(r, "nope"), vec![]);
}

#[test]
fn a_long_history_loses_its_oldest() {
    let saved = |id| Notification {
        id,
        ..Default::default()
    };
    let s = Store::new((1..=510).map(saved).collect());
    let ids: Vec<u32> = s.list.iter().map(|n| n.id).collect();
    assert_eq!(ids, (11..=510).collect::<Vec<_>>());
}

#[test]
fn the_file_round_trips_and_ids_start_above_it() {
    let mut s = Store::new(vec![]);
    s.notify(
        Incoming {
            urgency: Urgency::Critical,
            ..incoming("a")
        },
        1234,
    );
    let text = s.to_json();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let e = &v[0];
    for k in [
        "notificationId",
        "actions",
        "appIcon",
        "appName",
        "body",
        "image",
        "summary",
        "time",
        "urgency",
    ] {
        assert!(e.get(k).is_some(), "{k} missing in {e}");
    }
    let list = parse(&text);
    assert_eq!(list[0].urgency, Urgency::Critical);
    assert!(!list[0].live && !list[0].popup);
    let mut s = Store::new(list);
    assert_eq!(s.notify(incoming("b"), 0), 2);
    // The QML shell's own files: numbers for urgency, ids with an offset.
    let qml = r#"[{"notificationId":41,"actions":[],"appIcon":"","appName":"x","body":"",
        "image":"","summary":"s","time":1700000000000,"urgency":"2"}]"#;
    let list = parse(qml);
    assert_eq!(list[0].urgency, Urgency::Critical);
    assert_eq!(Store::new(list).notify(incoming("c"), 0), 42);
    assert!(parse("not json").is_empty());
}

#[test]
fn pixels_become_rgba() {
    // 2x1 RGB with a padded stride.
    let data = [1, 2, 3, 4, 5, 6, 0, 0];
    let (w, h, rgba) = store::to_rgba(2, 1, 8, false, 8, 3, &data).unwrap();
    assert_eq!((w, h), (2, 1));
    assert_eq!(rgba, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    assert!(
        store::to_rgba(2, 2, 8, false, 8, 3, &data).is_none(),
        "short data"
    );
    assert!(
        store::to_rgba(1, 1, 4, true, 8, 3, &data).is_none(),
        "alpha/channels mismatch"
    );
    assert!(
        store::to_rgba(4, 2, -1, false, 8, 3, &data).is_none(),
        "rows that run backwards"
    );
}

#[test]
fn groups_put_the_latest_app_first() {
    let mut s = Store::new(vec![]);
    s.notify(
        Incoming {
            app_name: "a".into(),
            ..incoming("1")
        },
        1,
    );
    s.notify(
        Incoming {
            app_name: "b".into(),
            ..incoming("2")
        },
        2,
    );
    s.notify(
        Incoming {
            app_name: "a".into(),
            ..incoming("3")
        },
        3,
    );
    let state = State {
        list: s.list.clone(),
        ..Default::default()
    };
    let g = state.groups();
    assert_eq!(
        g.iter().map(|(a, l)| (*a, l.len())).collect::<Vec<_>>(),
        vec![("a", 2), ("b", 1)]
    );
}

#[test]
fn the_value_hint_is_progress() {
    let mut hints: HashMap<String, OwnedValue> = HashMap::new();
    hints.insert("value".into(), OwnedValue::from(42i32));
    let n = incoming_from_hints(&hints);
    assert_eq!(n.progress, Some(42));
    hints.insert("value".into(), OwnedValue::from(250u32));
    assert_eq!(incoming_from_hints(&hints).progress, Some(100));
    hints.insert("value".into(), OwnedValue::from(-3i32));
    assert_eq!(incoming_from_hints(&hints).progress, Some(0));
    hints.insert("value".into(), Value::from("half").try_into().unwrap());
    assert_eq!(incoming_from_hints(&hints).progress, None);
    assert_eq!(incoming_from_hints(&HashMap::new()).progress, None);
}

fn incoming_from_hints(hints: &HashMap<String, OwnedValue>) -> Incoming {
    super::incoming(
        "app".into(),
        0,
        String::new(),
        "copying".into(),
        String::new(),
        vec![],
        hints,
    )
}

/// The pad's list finds the request itself by this, in the session service.
#[test]
fn a_sessions_request_keeps_its_id() {
    let hints = HashMap::from([(
        "x-hecate-claude-request".to_owned(),
        OwnedValue::try_from(Value::from("r1")).unwrap(),
    )]);
    let mut s = Store::new(vec![]);
    let id = s.notify(incoming_from_hints(&hints), 0);
    let n = s.get(id).unwrap();
    assert!(n.claude_request && n.request_id == "r1");
}

#[test]
fn a_progress_bar_counts_once_when_it_is_done() {
    let mut s = with(serde_json::json!({ "sound": { "enable": true } }));
    let step = |replaces_id, progress| Incoming {
        replaces_id,
        progress,
        ..incoming("copying")
    };
    let id = s.notify(step(0, Some(10)), 0);
    assert_eq!((s.unread(), s.take_ring()), (0, None), "it only began");
    assert_eq!(popups(&s), ["copying"]);
    s.notify(incoming("other"), 50);
    s.take_ring();
    assert!(s.is_step(&step(id, Some(60))));
    assert_eq!(s.notify(step(id, Some(60)), 100), id);
    assert_eq!(s.unread(), 1, "only the other one");
    let n = s.get(id).unwrap();
    assert_eq!((n.progress, n.time), (Some(60), 0));
    assert_eq!(s.list[0].id, id, "it stays in its place");
    s.timeout(id);
    s.notify(step(id, Some(70)), 200);
    assert_eq!(popups(&s), ["other"], "a toast you closed stays closed");
    // done, by a plain message or by a full bar
    let mut full = s.clone();
    for (s, done) in [(&mut s, None), (&mut full, Some(100))] {
        assert!(!s.is_step(&step(id, done)));
        s.notify(step(id, done), 300);
        assert_eq!(s.unread(), 2);
        assert_eq!(popups(s), ["other", "copying"]);
        assert!(s.take_ring().is_some());
        assert_eq!(s.get(id).unwrap().time, 300);
        assert_eq!(s.kept.apps["app"].count, 3);
    }
}

#[test]
fn a_replacement_of_an_unread_one_counts_once() {
    let mut s = with(serde_json::json!({ "sound": { "enable": true } }));
    let id = s.notify(incoming("1 new message"), 0);
    s.take_ring();
    s.notify(
        Incoming {
            replaces_id: id,
            ..incoming("2 new messages")
        },
        10,
    );
    assert_eq!((s.unread(), s.take_ring()), (1, None));
}

#[test]
fn pictures_nobody_has_are_found() {
    let dir = std::env::temp_dir().join(format!("hecate-images-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["1-1.png", "2-1.png", "notes.txt"] {
        std::fs::write(dir.join(f), "x").unwrap();
    }
    let kept = Notification {
        image: dir.join("1-1.png").to_string_lossy().into_owned(),
        ..Default::default()
    };
    assert_eq!(store::stray_images(&dir, &[kept]), [dir.join("2-1.png")]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Client {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
    fn close_notification(&self, id: u32) -> zbus::Result<()>;
    fn get_capabilities(&self) -> zbus::Result<Vec<String>>;
    fn get_server_information(&self) -> zbus::Result<(String, String, String, String)>;
    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;
    #[zbus(signal)]
    fn notification_replied(&self, id: u32, text: String) -> zbus::Result<()>;
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_the_bus() {
    let Some(bus) = testing::bus() else { return };
    let t = Duration::from_secs(5);

    // Someone else has the name first: the server waits in the queue.
    let other = testing::peer(bus, &[BUS_NAME]).await;
    let h = Handle::<Notifications>::get();
    let s = h.wait_for(t, |s| s.ownership == Ownership::Waiting).await;
    assert!(s.is_some(), "queued behind the other owner");
    other.release_name(BUS_NAME).await.unwrap();
    assert!(
        h.wait_for(t, |s| s.ownership == Ownership::Owned).await.is_some(),
        "took over"
    );

    let conn = testing::client(bus).await;
    // and keeps it: whoever has the name reads every notification and can answer it
    let taken = conn
        .request_name_with_flags(
            BUS_NAME,
            RequestNameFlags::ReplaceExisting | RequestNameFlags::DoNotQueue,
        )
        .await;
    assert!(
        matches!(taken, Err(zbus::Error::NameTaken)),
        "another program took the name: {taken:?}"
    );
    let c = ClientProxy::new(&conn).await.unwrap();
    assert!(
        c.get_capabilities()
            .await
            .unwrap()
            .contains(&"actions".to_string())
    );
    assert_eq!(c.get_server_information().await.unwrap().3, "1.2");
    let mut closed = c.receive_notification_closed().await.unwrap();
    let mut invoked = c.receive_action_invoked().await.unwrap();

    // A plain one with pixel data and an action.
    let pixels = Value::from(zbus::zvariant::Structure::from((
        1i32,
        1i32,
        4i32,
        true,
        8i32,
        4i32,
        vec![10u8, 20, 30, 40],
    )));
    let mut hints = HashMap::new();
    hints.insert("image-data", pixels);
    hints.insert("urgency", Value::U8(1));
    let id = c
        .notify(
            "app",
            0,
            "icon",
            "Hello",
            "<b>body</b>",
            &["open", "Open"],
            hints,
            60_000,
        )
        .await
        .unwrap();
    let s = h
        .wait_for(t, |s| {
            s.list.iter().any(|n| n.id == id && n.image.ends_with(".png"))
        })
        .await
        .expect("listed with its image");
    let n = s.list.iter().find(|n| n.id == id).unwrap();
    assert!(n.popup && n.live);
    assert_eq!(n.actions[0].identifier, "open");
    assert!(std::path::Path::new(&n.image).exists());
    assert!(testing::wait_file(&store::path()).await, "history written");
    let picture = n.image.clone();

    // Invoking the action signals the app and dismisses it.
    h.send(Command::Invoke {
        id,
        action: "open".into(),
        activation_token: None,
    });
    let a = tokio::time::timeout(t, invoked.next()).await.unwrap().unwrap();
    assert_eq!(a.args().unwrap().action_key, "open");
    let cl = tokio::time::timeout(t, closed.next()).await.unwrap().unwrap();
    assert_eq!(*cl.args().unwrap().reason(), CloseReason::Dismissed as u32);
    assert!(
        h.wait_for(t, |s| s.list.iter().all(|n| n.id != id))
            .await
            .is_some()
    );

    let mut there = true;
    for _ in 0..50 {
        there = std::path::Path::new(&picture).exists();
        if !there {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!there, "its picture goes with it");

    // A reply reaches the app that asked for one, and nobody else.
    let mut replied = c.receive_notification_replied().await.unwrap();
    let ask = |c: ClientProxy<'static>| async move {
        let hints = HashMap::from([("x-kde-reply-placeholder-text", Value::from("write back"))]);
        c.notify("app", 0, "", "Ada", "there?", &[REPLY, "Reply"], hints, 60_000)
            .await
            .unwrap()
    };
    let id = ask(c.clone()).await;
    let s = h
        .wait_for(t, |s| s.list.iter().any(|n| n.id == id))
        .await
        .unwrap();
    let n = s.list.iter().find(|n| n.id == id).unwrap();
    assert_eq!(n.reply.as_ref().unwrap().placeholder, "write back");
    assert!(n.actions.is_empty(), "the reply line is no button of the app's");
    h.send(Command::Reply {
        id,
        text: "   ".into(),
    });
    h.send(Command::Reply {
        id,
        text: "yes".into(),
    });
    let r = tokio::time::timeout(t, replied.next()).await.unwrap().unwrap();
    assert_eq!(
        (r.args().unwrap().id, r.args().unwrap().text.as_str()),
        (id, "yes")
    );
    assert_eq!(
        r.message().header().destination().map(|d| d.to_string()),
        conn.unique_name().map(|n| n.to_string())
    );
    let cl = tokio::time::timeout(t, closed.next()).await.unwrap().unwrap();
    assert_eq!(cl.args().unwrap().id, id);

    // The app is gone: the reply stays, and the shell says so.
    let gone = testing::client(bus).await;
    let id = ask(ClientProxy::new(&gone).await.unwrap()).await;
    h.send(Command::Pin(id, true));
    gone.close().await.unwrap();
    // the bus takes a moment to let go of its name
    let mut lost = false;
    for _ in 0..50 {
        h.send(Command::Reply {
            id,
            text: "hello?".into(),
        });
        let s = h
            .wait_for(Duration::from_millis(200), |s| s.undelivered.contains(&id))
            .await;
        if let Some(s) = s {
            assert!(s.popups().any(|n| n.id == id));
            lost = true;
            break;
        }
    }
    assert!(lost, "a lost reply is reported");
    h.send(Command::Discard(vec![id]));
    let cl = tokio::time::timeout(t, closed.next()).await.unwrap().unwrap();
    assert_eq!(cl.args().unwrap().id, id);

    // A transient one with a short timeout closes as expired.
    let mut hints = HashMap::new();
    hints.insert("transient", Value::Bool(true));
    let id = c
        .notify("app", 0, "", "Brief", "", &[], hints, 150)
        .await
        .unwrap();
    let cl = tokio::time::timeout(t, closed.next()).await.unwrap().unwrap();
    assert_eq!(
        (cl.args().unwrap().id, cl.args().unwrap().reason),
        (id, CloseReason::Expired as u32)
    );

    // A picture that is still being written doesn't land on what replaced its notification.
    let id = c
        .notify("app", 0, "", "Track 0", "", &[], HashMap::new(), 60_000)
        .await
        .unwrap();
    let side = 3000i32;
    let noise: Vec<u8> = (0..side * side * 3)
        .map(|i| (i.wrapping_mul(1_103_515_245) >> 13) as u8)
        .collect();
    let cover = zbus::zvariant::Structure::from((side, side, side * 3, false, 8i32, 3i32, noise));
    let first = {
        let c = c.clone();
        tokio::spawn(async move {
            let hints = HashMap::from([("image-data", Value::from(cover))]);
            c.notify("app", id, "", "Track 1", "", &[], hints, 60_000).await
        })
    };
    let title = |s: &State, title: &str| s.list.iter().any(|n| n.id == id && n.summary == title);
    assert!(
        h.wait_for(Duration::from_secs(30), |s| title(s, "Track 1"))
            .await
            .is_some()
    );
    c.notify("app", id, "", "Track 2", "", &[], HashMap::new(), 60_000)
        .await
        .unwrap();
    first.await.unwrap().unwrap();
    let s = h.wait_for(t, |s| title(s, "Track 2")).await.unwrap();
    let n = s.list.iter().find(|n| n.id == id).unwrap();
    assert_eq!(n.image, "");
    c.close_notification(id).await.unwrap();
    let cl = tokio::time::timeout(t, closed.next()).await.unwrap().unwrap();
    assert_eq!(cl.args().unwrap().id, id);

    // The app closes one itself.
    let id = c
        .notify("app", 0, "", "Gone", "", &[], HashMap::new(), 0)
        .await
        .unwrap();
    assert!(
        h.wait_for(t, |s| s.list.iter().any(|n| n.id == id))
            .await
            .is_some()
    );
    c.close_notification(id).await.unwrap();
    let cl = tokio::time::timeout(t, closed.next()).await.unwrap().unwrap();
    assert_eq!(*cl.args().unwrap().reason(), CloseReason::Closed as u32);

    // Do-not-disturb holds popups off.
    h.send(Command::SetSilent(true));
    assert!(h.wait_for(t, |s| s.silent).await.is_some());
    let id = c
        .notify("app", 0, "", "Quiet", "", &[], HashMap::new(), -1)
        .await
        .unwrap();
    let s = h
        .wait_for(t, |s| s.list.iter().any(|n| n.id == id))
        .await
        .unwrap();
    let n = s.list.iter().find(|n| n.id == id).unwrap();
    assert!(!n.popup && n.held);
    assert!(
        testing::wait_file(&store::kept_path()).await,
        "the switch is kept"
    );

    // A flood leaves the newest 500, and what still waits for an answer.
    let ask = HashMap::from([("category", Value::from("permission"))]);
    let ask = c
        .notify("app", 0, "", "Allow?", "", &["allow", "Allow"], ask, 0)
        .await
        .unwrap();
    let mut last = 0;
    for i in 0..510 {
        last = c
            .notify("loop", 0, "", &format!("step {i}"), "", &[], HashMap::new(), -1)
            .await
            .unwrap();
    }
    let s = h
        .wait_for(t, |s| s.list.last().is_some_and(|n| n.id == last))
        .await
        .unwrap();
    assert!(s.list.iter().any(|n| n.id == ask), "the question stays");
    assert!(
        !s.list.iter().any(|n| n.id == id),
        "the one from before the flood goes"
    );
    assert_eq!(s.list.iter().filter(|n| n.id != ask).count(), 500);
    let mut told = false;
    while let Ok(Some(cl)) = tokio::time::timeout(Duration::from_millis(500), closed.next()).await {
        told |= cl.args().unwrap().id == id;
    }
    assert!(told, "its app hears that it is gone");

    // Stopping the service gives the name back.
    drop(h);
    let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
    let mut gone = false;
    for _ in 0..50 {
        if !dbus.name_has_owner(BUS_NAME.try_into().unwrap()).await.unwrap() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "name released when the last handle dropped");
    let _ = OwnedValue::from(0u32);
}

const OWN_PROCESS: &str = "HECATE_NOTIFICATIONS_OWN_PROCESS";

/// The timer sleeps until a time of day, which the zone decides as much as the clock does. Run
/// in a process of its own: changing `TZ` here would change it under every other test.
#[test]
fn quiet_hours_follow_a_new_time_zone() {
    if std::env::var_os(OWN_PROCESS).is_some() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let zone = dir.path().join("localtime");
    std::fs::write(&zone, "UTC0").unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "services::notifications::tests::quiet_hours_follow_a_new_time_zone_child",
            "--test-threads=1",
        ])
        .env(OWN_PROCESS, "1")
        .env("TZ", "UTC0")
        .env("HECATE_SHELL_LOCALTIME", &zone)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
}

/// Does nothing unless [`quiet_hours_follow_a_new_time_zone`] started it.
#[tokio::test(flavor = "multi_thread")]
async fn quiet_hours_follow_a_new_time_zone_child() {
    if std::env::var_os(OWN_PROCESS).is_none() || testing::bus().is_none() {
        return;
    }
    let zone = PathBuf::from(std::env::var_os("HECATE_SHELL_LOCALTIME").unwrap());
    // quiet for an hour, two hours from now: not yet here, but half way through it two and a
    // half hours further east
    let hhmm = |t: i64| {
        let t = Local::at(t);
        format!("{:02}:{:02}", t.hour, t.minute)
    };
    let mut config = crate::config::Config::default();
    config.notifications.quiet.enable = true;
    config.notifications.quiet.from = hhmm(now_ms() + 2 * 3_600_000);
    config.notifications.quiet.to = hhmm(now_ms() + 3 * 3_600_000);

    let (tx, mut state) = tokio::sync::watch::channel(Arc::new(State::default()));
    let (_commands, inbox) = tokio::sync::mpsc::unbounded_channel();
    let (_config, config) = tokio::sync::watch::channel(Arc::new(config));
    let mut io = Io::<Notifications> {
        state: Publisher::new(tx),
        commands: inbox,
        config,
    };
    let task = tokio::spawn(async move { serve(&mut io).await });
    let t = Duration::from_secs(20);
    tokio::time::timeout(t, state.wait_for(|s| s.status == Status::Ready))
        .await
        .expect("the service never started")
        .unwrap();
    assert!(!state.borrow().silent);
    tokio::time::sleep(Duration::from_millis(500)).await;

    // SAFETY: the only test in this process
    unsafe { std::env::set_var("TZ", "<+02>-2:30") };
    let new = zone.with_extension("new");
    std::fs::write(&new, "<+02>-2:30").unwrap();
    std::fs::rename(&new, &zone).unwrap();
    tokio::time::timeout(t, state.wait_for(|s| s.silent))
        .await
        .expect("the new zone was not seen")
        .unwrap();
    task.abort();
}
