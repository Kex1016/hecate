use super::*;

fn ev(title: &str, start: &str, end: &str) -> Event {
    Event {
        title: title.into(),
        start: start.into(),
        end: end.into(),
        ..Event::default()
    }
}

#[test]
fn events_are_read_sorted_and_bad_ones_dropped() {
    let text = r#"[
        {"title": "b", "start": "2026-11-21T20:00:00+01:00", "end": "2026-11-21T22:00:00+01:00", "allDay": false},
        {"title": "a", "start": "2026-11-20T00:00:00", "end": "2026-11-21T00:00:00", "allDay": true, "accountId": "local"},
        {"title": "no start"},
        7
    ]"#;
    let list = read_events(text);
    assert_eq!(
        list.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert!(list[0].all_day);
    assert_eq!(list[0].account_id, "local");
    assert!(read_events("not json").is_empty());
}

#[test]
fn an_event_without_a_duration_lasts_a_moment_or_a_day() {
    let timed = ev("x", "2026-11-21T20:00:00Z", "");
    assert_eq!(timed.end_ms(), timed.start_ms().unwrap() + 1);
    let mut day = ev("y", "2026-11-21T00:00:00", "2026-11-21T00:00:00");
    day.all_day = true;
    assert_eq!(day.end_ms(), day.start_ms().unwrap() + 86_400_000);
}

#[test]
fn upcoming_skips_what_is_under_way() {
    let list = vec![
        ev("now", "2026-11-21T19:00:00Z", "2026-11-21T21:00:00Z"),
        ev("next", "2026-11-21T22:00:00Z", "2026-11-21T23:00:00Z"),
        ev("later", "2026-11-22T22:00:00Z", "2026-11-22T23:00:00Z"),
    ];
    let at = parse_iso("2026-11-21T20:00:00Z").unwrap();
    let next = upcoming(&list, at, 1);
    assert_eq!(next[0].title, "next");
    let day = between(&list, at, parse_iso("2026-11-22T00:00:00Z").unwrap());
    assert_eq!(day.len(), 2);
}

#[test]
fn next_event_json_is_what_the_countdown_reads() {
    let e = ev("dentist", "2026-11-21T20:00:00Z", "2026-11-21T21:00:00Z");
    let v = next_json(Some(&e));
    for key in [
        "title", "start", "end", "allDay", "account", "calendar", "location", "source",
    ] {
        assert!(v.get(key).is_some(), "{key}");
    }
    assert_eq!(v["source"], "calendar");
    assert_eq!(next_json(None), json!({}));
}

#[test]
fn account_lines_become_status_patches() {
    let (id, patch, err) =
        status_patch(&json!({"account": "a1", "state": "ok", "synced": "2026-12-09T10:00:00Z"})).unwrap();
    assert_eq!(id, "a1");
    assert_eq!(patch["synced"], "2026-12-09T10:00:00Z");
    assert_eq!(patch["checked"], "2026-12-09T10:00:00Z");
    assert!(err.is_none());
    let (_, patch, err) =
        status_patch(&json!({"account": "a2", "state": "error", "message": "401"})).unwrap();
    assert_eq!(patch["state"], "error");
    assert_eq!(err.as_deref(), Some("401"));
    assert!(status_patch(&json!({"ok": true})).is_none());
}

#[test]
fn create_requests_carry_dates_or_offsets() {
    let start = Local::make(2026, 10, 21, 20, 0);
    let timed = create_request(
        &NewEvent {
            title: " dinner ".into(),
            start,
            end: start,
            ..NewEvent::default()
        },
        "local",
    );
    assert_eq!(timed["title"], "dinner");
    assert!(
        timed["start"]
            .as_str()
            .unwrap()
            .starts_with("2026-11-21T20:00:00")
    );
    assert!(timed["end"].as_str().unwrap().starts_with("2026-11-21T21:00:00"));
    assert_eq!(timed["target"], "local");
    let day = create_request(
        &NewEvent {
            title: String::new(),
            start: Local::make(2026, 10, 21, 0, 0),
            end: 0,
            all_day: true,
            calendar: "icloud: home".into(),
            ..NewEvent::default()
        },
        "local",
    );
    assert_eq!(day["title"], "event");
    assert_eq!(day["start"], "2026-11-21");
    assert_eq!(day["end"], "2026-11-22");
    assert_eq!(day["target"], "icloud: home");
}

fn paths(dir: &Path) -> Paths {
    Paths {
        script: crate::scripts::path("apple/dav.py"),
        config: dir.join("calendars.toml"),
        state: dir.join("state/calendars"),
        local: dir.join("local.ics"),
        contacts: dir.join("state/contacts/contacts.json"),
        next: dir.join("state/next-event.json"),
        status: dir.join("state/calendars/status.json"),
    }
}

fn python() -> bool {
    std::process::Command::new("python3").arg("-V").output().is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn create_adds_to_the_local_calendar_and_the_service_writes_the_next_event() {
    if !python() {
        eprintln!("no python3; skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("hecate-calendars-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let p = paths(&dir);
    let start = now_ms() + 3 * 3_600_000;
    let made = create_at(
        &p,
        &NewEvent {
            title: "dentist".into(),
            start,
            end: start + 3_600_000,
            ..NewEvent::default()
        },
        "local",
    )
    .await
    .unwrap();
    assert_eq!(made.title, "dentist");
    assert_eq!(made.calendar, "local");
    assert!(
        std::fs::read_to_string(&p.local)
            .unwrap()
            .contains("SUMMARY:dentist")
    );

    let (tx, mut rx) = tokio::sync::watch::channel(Arc::new(State::default()));
    let (_cmd, commands) = tokio::sync::mpsc::unbounded_channel();
    let (_cfg, config) = tokio::sync::watch::channel(Arc::new(crate::config::Config::default()));
    let task = tokio::spawn(service(
        p.clone(),
        Publisher::new(tx),
        commands,
        config,
        Duration::from_millis(50),
    ));
    let s = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let s = rx.borrow_and_update().clone();
            if s.ready && !s.syncing && !s.last_synced.is_empty() {
                return s;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    task.abort();
    assert_eq!(s.error, "");
    assert_eq!(s.events.len(), 1);
    assert_eq!(s.targets, ["local"]);
    let next: Value = serde_json::from_str(&std::fs::read_to_string(&p.next).unwrap()).unwrap();
    assert_eq!(next["title"], "dentist");
    let _ = std::fs::remove_dir_all(&dir);
}
