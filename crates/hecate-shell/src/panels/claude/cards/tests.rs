//! `appleLogic.test.mjs`, ported, and the panel's flow.

use serde_json::json;

use iced::keyboard::key::Code;

use super::logic::*;
use super::*;
use crate::panels::widgets::time::Local;

fn now() -> Ms {
    // fri 20 nov 2026, 12:00
    Local::make(2026, 10, 20, 12, 0)
}

fn cals() -> Vec<Cal> {
    calendar_list(&["local".into(), "iCloud: home".into(), "iCloud: work".into()])
}

#[test]
fn calendar_list_splits_account_and_name() {
    let c: Vec<(String, String, String)> = cals().into_iter().map(|c| (c.id, c.account, c.name)).collect();
    assert_eq!(
        c,
        [
            ("local".into(), "".into(), "local".into()),
            ("iCloud: home".into(), "iCloud".into(), "home".into()),
            ("iCloud: work".into(), "iCloud".into(), "work".into())
        ]
    );
}

#[test]
fn intent_routes() {
    assert_eq!(intent("dinner with kuro sat 8"), Some(Kind::Event));
    assert_eq!(intent("lunch tomorrow at 1"), Some(Kind::Event));
    assert_eq!(intent("meeting 14:30 with mio"), Some(Kind::Event));
    assert_eq!(intent("coffee 9am"), Some(Kind::Event));
    assert_eq!(intent("when am I free this week"), Some(Kind::Free));
    assert_eq!(intent("am i busy tonight"), Some(Kind::Free));
    assert_eq!(intent("play something for focus"), Some(Kind::Queue));
    assert_eq!(intent("put on some jazz"), Some(Kind::Queue));
    assert_eq!(intent("a playlist for running"), Some(Kind::Queue));
    assert_eq!(intent("why does this fail"), None);
    assert_eq!(intent("what is a monad"), None);
    assert_eq!(intent("dinner ideas"), None);
    assert_eq!(intent(""), None);
}

#[test]
fn extract_json_finds_the_first_object() {
    assert_eq!(
        extract_json("Sure!\n```json\n{\"a\": {\"b\": \"}\"}}\n```"),
        Some(json!({"a": {"b": "}"}}))
    );
    assert_eq!(extract_json("here {\"a\":1} done"), Some(json!({"a": 1})));
    assert_eq!(extract_json("no json"), None);
    assert_eq!(extract_json("{\"a\":"), None);
}

#[test]
fn normalize_event_card_lines_defaults_and_calendar_pick() {
    let raw = json!({ "title": "dinner with Kuro", "start": "2026-11-21T20:00", "end": "", "calendar": "iCloud: home", "invite": ["Kuro"] });
    let p = normalize_event(Some(&raw), now(), &cals(), "local").unwrap();
    assert_eq!(p.end, "2026-11-21T21:00");
    assert_eq!(p.calendar, "iCloud: home");
    assert_eq!(
        event_card_lines(&p),
        [
            "dinner with Kuro",
            "sat 21 nov · 20:00–21:00",
            "iCloud: home · with Kuro"
        ]
    );
    assert!(!p.past);
    // an unknown calendar falls back to the default, then the first
    let x = |start: &str, default: &str| {
        normalize_event(
            Some(&json!({"title": "x", "start": start, "calendar": "nope"})),
            now(),
            &cals(),
            default,
        )
    };
    assert_eq!(
        x("2026-11-21T20:00", "iCloud: work").unwrap().calendar,
        "iCloud: work"
    );
    assert_eq!(x("2026-11-21T20:00", "").unwrap().calendar, "local");
    assert!(x("2026-11-19T20:00", "").unwrap().past);
    assert!(
        normalize_event(
            Some(&json!({"title": "", "start": "2026-11-21T20:00"})),
            now(),
            &cals(),
            ""
        )
        .is_err()
    );
    assert!(normalize_event(Some(&json!({"title": "x", "start": "soon"})), now(), &cals(), "").is_err());
    assert!(normalize_event(Some(&json!([])), now(), &cals(), "").is_err());
}

#[test]
fn all_day_events() {
    let raw = json!({ "title": "trip", "start": "2026-11-22", "allDay": true });
    let p = normalize_event(Some(&raw), now(), &cals(), "").unwrap();
    assert_eq!(p.start, "2026-11-22");
    assert_eq!(p.end, "2026-11-23");
    assert_eq!(event_card_lines(&p)[1], "sun 22 nov · all day");
}

#[test]
fn create_payload_gives_times_and_notes() {
    let raw = json!({ "title": "dinner", "start": "2026-11-21T20:00", "invite": ["Kuro"], "calendar": "iCloud: home" });
    let p = create_payload(&normalize_event(Some(&raw), now(), &cals(), "").unwrap());
    assert_eq!(Local::at(p.start).hour, 20);
    assert_eq!(p.notes, "with Kuro");
    assert_eq!(p.calendar, "iCloud: home");
}

#[test]
fn apply_edit_moves_the_end_with_the_start() {
    let raw = json!({ "title": "dinner", "start": "2026-11-21T20:00", "end": "2026-11-21T22:00" });
    let ev = normalize_event(Some(&raw), now(), &cals(), "").unwrap();
    assert_eq!(
        apply_edit(&ev, "start", "2026-11-21T23:00").unwrap().end,
        "2026-11-22T00:00"
    );
    assert!(apply_edit(&ev, "end", "2026-11-21T19:00").is_none());
    assert!(apply_edit(&ev, "start", "tomorrow").is_none());
    assert_eq!(
        apply_edit(&ev, "invite", "Kuro, Mio").unwrap().invite,
        ["Kuro", "Mio"]
    );
}

fn raw_events() -> Vec<calendars::Event> {
    let e =
        |title: &str, start: &str, end: &str, all_day: bool, calendar: &str, notes: &str| calendars::Event {
            title: title.into(),
            start: start.into(),
            end: end.into(),
            all_day,
            calendar: calendar.into(),
            account: "iCloud".into(),
            notes: notes.into(),
            ..calendars::Event::default()
        };
    vec![
        e(
            "server night",
            "2026-11-21T20:00:00+01:00",
            "2026-11-21T23:00:00+01:00",
            false,
            "friends",
            "bring the spare switch",
        ),
        e(
            "work thing",
            "2026-11-23T10:00:00",
            "2026-11-23T11:00:00",
            false,
            "work",
            "secret agenda",
        ),
        e(
            "ancient",
            "2026-01-01T10:00:00",
            "2026-01-01T11:00:00",
            false,
            "home",
            "",
        ),
        e(
            "trip",
            "2026-11-22T00:00:00",
            "2026-11-23T00:00:00",
            true,
            "home",
            "",
        ),
    ]
}

#[test]
fn free_time_sends_titles_and_times_only() {
    let evs = event_list(&raw_events());
    let ctx = free_context(&evs, now());
    assert_eq!(ctx.events.len(), 3);
    assert!(
        ctx.summary
            .starts_with("reading iCloud: home, iCloud: friends, iCloud: work · 3 events"),
        "{}",
        ctx.summary
    );
    let p = free_prompt("when am I free this week", &ctx, now());
    assert!(p.contains("server night"));
    assert!(!p.contains("secret agenda") && !p.contains("spare switch"));
    assert!(!p.contains("ancient"));
}

#[test]
fn note_summary_prompt_and_cleanup() {
    let ev = &event_list(&raw_events())[1];
    assert_eq!(ev.title, "server night");
    assert_eq!(note_summary(ev), "reading invite");
    assert!(note_prompt(ev).contains("spare switch"));
    assert!(!note_has_content(&event_list(&raw_events())[0]));
    assert_eq!(clean_note("**Bring** the switch."), "Bring the switch.");
    assert_eq!(clean_note("NOTHING"), "");
    assert!(clean_note(&"x".repeat(400)).chars().count() <= 280);
}

fn lib() -> Vec<cider::LibTrack> {
    let t = |id: &str, title: &str, artist: &str, seconds| cider::LibTrack {
        id: id.into(),
        kind: "songs".into(),
        title: title.into(),
        artist: artist.into(),
        album: String::new(),
        seconds,
    };
    library_context(&[
        t("1", "Green", "Hiroshi Yoshimura", 300),
        t("2", "Mbira", "Midori Takada", 600),
    ])
}

#[test]
fn the_queue_only_keeps_library_tracks() {
    let raw = json!({ "name": "focus", "tracks": [{"id": "2"}, {"id": "9", "title": "Made up", "artist": "Nobody"}, {"title": "green", "artist": "hiroshi yoshimura"}, {"id": "2"}] });
    let q = normalize_queue(Some(&raw), &lib()).unwrap();
    assert_eq!(
        q.tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["2", "1"]
    );
    assert_eq!(q.dropped, 1);
    assert_eq!(q.seconds, 900);
    assert_eq!(duration(6720), "1h 52m");
    assert!(normalize_queue(Some(&json!({"tracks": [{"id": "x"}]})), &lib()).is_err());
    assert!(queue_prompt("focus", &lib()).contains("1 | Green | Hiroshi Yoshimura"));
}

// ── the panel ────────────────────────────────────────────────────────────────────────────

/// Held by every test that turns the `?` route on or off: it is one switch for the process.
fn switch() -> std::sync::MutexGuard<'static, ()> {
    static SWITCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SWITCH.lock().unwrap_or_else(|e| e.into_inner())
}

fn ctx() -> Ctx {
    let mut c = crate::config::Config::default();
    c.claude.enable = true;
    Ctx::new(Arc::new(c))
}

#[test]
fn an_event_card_waits_for_the_press_then_proposes_and_edits() {
    let _switch = switch();
    let ctx = ctx();
    let mut p = AppleCards::default();
    let _ = p.event(&Event::Enabled(true), &ctx);
    let _ = p.update(Message::Show(Kind::Event, "dinner with kuro sat 8".into()), &ctx);
    assert_eq!(p.phase, Phase::Pending);
    assert_eq!(p.note(), "nothing sent yet");
    assert!(!p.surfaces(&ctx).is_empty());
    press(&mut p, Message::Ask, &ctx);
    assert_eq!(p.phase, Phase::Thinking);
    // an answer for an older card is dropped
    let _ = p.update(Message::Answer(p.run - 1, Ok("{}".into())), &ctx);
    assert_eq!(p.phase, Phase::Thinking);
    let reply = r#"{"title": "dinner with Kuro", "start": "2099-11-21T20:00", "end": "2099-11-21T22:00", "allDay": false, "calendar": "local", "location": "", "invite": ["Kuro"]}"#;
    let _ = p.update(Message::Answer(p.run, Ok(reply.into())), &ctx);
    assert_eq!(p.phase, Phase::Proposed);
    assert_eq!(p.proposal.as_ref().unwrap().title, "dinner with Kuro");
    let _ = p.update(Message::Edit(true), &ctx);
    assert_eq!(p.phase, Phase::Editing);
    let _ = p.update(Message::Field(0, "dinner".into()), &ctx);
    assert_eq!(p.proposal.as_ref().unwrap().title, "dinner");
    let _ = p.update(Message::Field(2, "1999-01-01T00:00".into()), &ctx);
    assert!(p.invalid[2]);
    let _ = p.update(
        Message::Key(
            Key::Named(Named::Escape),
            false,
            Physical::Code(Code::Escape),
            false,
        ),
        &ctx,
    );
    assert_eq!(p.phase, Phase::Proposed);
    let _ = p.update(Message::No, &ctx);
    assert!(!p.open());
}

#[test]
fn errors_say_what_to_do() {
    let _switch = switch();
    let ctx = ctx();
    let mut p = AppleCards::default();
    let _ = p.event(&Event::Enabled(true), &ctx);
    let _ = p.update(Message::Show(Kind::Free, "when am I free".into()), &ctx);
    press(&mut p, Message::Ask, &ctx);
    let _ = p.update(Message::Answer(p.run, Err("not authenticated".into())), &ctx);
    assert_eq!(p.phase, Phase::Error);
    assert!(p.message.contains("not logged in"));
}

#[test]
fn a_queue_without_a_library_says_why() {
    let ctx = ctx();
    let mut p = AppleCards {
        enabled: true,
        mode: Some(Kind::Queue),
        request: "play something".into(),
        ..AppleCards::default()
    };
    let _ = p.ask();
    assert_eq!(p.phase, Phase::Error);
    assert_eq!(p.message, "cider is not running");
    let _ = ctx;
}

#[test]
fn the_note_comes_up_once_ten_minutes_before() {
    let _switch = switch();
    let ctx = ctx();
    let mut p = AppleCards::default();
    let _ = p.event(&Event::Enabled(true), &ctx);
    let soon = calendars::iso_local(now_ms() + 5 * 60_000);
    let end = calendars::iso_local(now_ms() + 65 * 60_000);
    let state = calendars::State {
        ready: true,
        events: Arc::new(vec![calendars::Event {
            title: "standup".into(),
            start: soon,
            end,
            calendar: "work".into(),
            notes: "bring the numbers".into(),
            ..calendars::Event::default()
        }]),
        ..calendars::State::default()
    };
    let _ = p.update(Message::Cal(Arc::new(state)), &ctx);
    assert_eq!(p.mode, Some(Kind::Note));
    assert!(p.label().starts_with("notify: in "));
    assert_eq!(p.hints(), [("enter", "note")]);
    let _ = p.update(Message::Close, &ctx);
    let _ = p.update(Message::Tick, &ctx);
    assert!(!p.open(), "each event comes up once");
}

#[test]
fn the_note_leaves_an_event_to_its_reminder_unless_the_invite_has_text() {
    let in_five = |title: &str, notes: &str| calendars::Event {
        title: title.into(),
        start: calendars::iso_local(now_ms() + 5 * 60_000),
        end: calendars::iso_local(now_ms() + 65 * 60_000),
        notes: notes.into(),
        ..calendars::Event::default()
    };
    let comes = |notes: &str, reminders: bool, scheduler: bool| {
        let mut c = crate::config::Config::default();
        c.schedule.reminders = reminders;
        let ctx = Ctx::new(Arc::new(c));
        let state = calendars::State {
            ready: true,
            events: Arc::new(vec![in_five("standup", notes)]),
            ..calendars::State::default()
        };
        let mut p = AppleCards {
            cal: Arc::new(state),
            ..AppleCards::default()
        };
        let _ = p.note_upcoming(&ctx, scheduler);
        p.open()
    };
    assert!(!comes("", true, true), "the reminder is the notice");
    assert!(!comes("  \n ", true, true), "blank text is nothing to read");
    assert!(comes("bring the numbers", true, true), "the invite can be read");
    assert!(comes("", false, true), "reminders are off");
    assert!(comes("", true, false), "the scheduler is switched off");
}

#[test]
fn route_takes_only_card_words_and_only_when_on() {
    let _switch = switch();
    ON.store(false, Ordering::Relaxed);
    assert!(!route("dinner with kuro sat 8"));
    ON.store(true, Ordering::Relaxed);
    assert!(route("dinner with kuro sat 8"));
    assert!(!route("what is a monad"));
    ON.store(false, Ordering::Relaxed);
}

const ENTER: Physical = Physical::Code(Code::Enter);

fn enter(p: &mut AppleCards, ctx: &Ctx) {
    let _ = p.update(Message::Key(Key::Named(Named::Enter), false, ENTER, false), ctx);
}

/// A press on a button of a card that has been up for a while.
fn press(p: &mut AppleCards, message: Message, ctx: &Ctx) {
    p.arm.backdate();
    let _ = p.update(message, ctx);
}

const DINNER: &str =
    r#"{"title": "dinner", "start": "2099-11-21T20:00", "end": "2099-11-21T22:00", "calendar": "local"}"#;

/// The card comes up right after the launcher's Enter, and the proposal whenever the answer is there.
#[test]
fn enter_waits_for_the_card_and_again_for_the_proposal() {
    let _switch = switch();
    let ctx = ctx();
    let mut p = AppleCards::default();
    let _ = p.event(&Event::Enabled(true), &ctx);
    let _ = p.update(Message::Show(Kind::Event, "dinner sat 8".into()), &ctx);
    enter(&mut p, &ctx);
    assert_eq!(p.phase, Phase::Pending, "the launcher's Enter sends nothing");
    p.arm.backdate();
    enter(&mut p, &ctx);
    assert_eq!(p.phase, Phase::Pending, "nor do its repeats");
    let _ = p.update(Message::KeyUp(ENTER), &ctx);
    press(&mut p, Message::Ask, &ctx);
    let _ = p.update(Message::Answer(p.run, Ok(DINNER.into())), &ctx);
    enter(&mut p, &ctx);
    assert_eq!(p.phase, Phase::Proposed, "nobody has read it yet");
    let _ = p.update(Message::Add, &ctx);
    assert_eq!(p.phase, Phase::Proposed, "nor has a click");
    let _ = p.update(Message::KeyUp(ENTER), &ctx);
    p.arm.backdate();
    enter(&mut p, &ctx);
    assert_eq!(p.phase, Phase::Adding, "read, and pressed anew");
}

#[test]
fn a_field_marked_wrong_keeps_the_event_from_being_added() {
    let _switch = switch();
    let ctx = ctx();
    let mut p = AppleCards::default();
    let _ = p.event(&Event::Enabled(true), &ctx);
    let _ = p.update(Message::Show(Kind::Event, "dinner sat 8".into()), &ctx);
    press(&mut p, Message::Ask, &ctx);
    let _ = p.update(Message::Answer(p.run, Ok(DINNER.into())), &ctx);
    let _ = p.update(Message::Edit(true), &ctx);
    let _ = p.update(Message::Field(1, "tomorow 10".into()), &ctx);
    press(&mut p, Message::Add, &ctx);
    assert_eq!(p.phase, Phase::Editing);
    assert!(p.message.contains("start"), "{}", p.message);
}
