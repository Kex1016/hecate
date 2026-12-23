use super::*;

fn rules(notifications: Value, lock: &str) -> (Rules, Map<String, Value>) {
    let config: Config = serde_json::from_value(json!({
        "notifications": notifications,
        "lock": { "notifications": lock },
    }))
    .unwrap();
    (Rules::new(&config), config.notifications.apps)
}

/// What one act writes, as `key=value`.
fn wrote(notifications: Value, app: &str, stop: Stop, act: Act) -> String {
    let (rules, apps) = rules(notifications, "app");
    let out: Vec<String> = changes(&rules, &apps, app, stop, act, 1000)
        .into_iter()
        .map(|(k, v)| format!("{}={v}", k.strip_prefix("notifications.").unwrap_or(&k)))
        .collect();
    out.join(" ")
}

#[test]
fn the_left_half_writes_one_key() {
    let w = |stop, act| wrote(json!({}), "", stop, act);
    assert_eq!(w(Stop::Dnd, Act::Pick(2)), "quiet.enable=true");
    assert_eq!(w(Stop::Dnd, Act::Pick(1)), "quiet.enable=false");
    assert_eq!(w(Stop::From, Act::Step(1)), r#"quiet.from="22:15""#);
    assert_eq!(
        wrote(json!({ "quiet": { "to": "00:00" } }), "", Stop::To, Act::Step(-1)),
        r#"quiet.to="23:45""#
    );
    assert_eq!(w(Stop::Days, Act::Tick(6)), "quiet.days=[1,2,3,4,5,6]");
    assert_eq!(
        wrote(json!({ "quiet": { "days": [2] } }), "", Stop::Days, Act::Tick(0)),
        "quiet.days=[1,2]"
    );
    assert_eq!(w(Stop::Through, Act::Tick(2)), "through.calls=true");
    assert_eq!(w(Stop::Held, Act::Step(-1)), r#"held="after""#);
    assert_eq!(w(Stop::Corner, Act::Step(-1)), r#"corner="bottom-left""#);
    assert_eq!(w(Stop::Stay, Act::Step(1)), "timeout=6000");
    assert_eq!(
        wrote(json!({ "timeout": 200 }), "", Stop::Stay, Act::Step(-1)),
        "timeout=1000"
    );
    assert_eq!(w(Stop::Lock, Act::Step(1)), r#"lock.notifications="all""#);
    assert_eq!(w(Stop::SoundName, Act::Step(1)), r#"sound.name="message""#);
}

#[test]
fn the_first_row_is_the_rule_for_any_app() {
    let w = |field, act| wrote(json!({}), ANY, Stop::Its(field), act);
    assert_eq!(w(Field::Popups, Act::Tick(0)), "popups=false");
    assert_eq!(
        w(Field::Sound, Act::Step(1)),
        r#"sound.name="message-new-instant" sound.enable=true"#
    );
    assert_eq!(w(Field::Lock, Act::Step(-1)), r#"lock.notifications="count""#);
    assert_eq!(w(Field::Mute, Act::Press(0)), "", "not everything at once");
}

#[test]
fn an_app_keeps_only_what_was_set_for_it() {
    let has = json!({ "apps": { "Discord": { "later": true, "sound": true }, "zen": { "popups": false } } });
    let w = |field, act| wrote(has.clone(), "discord", Stop::Its(field), act);
    assert_eq!(
        w(Field::Popups, Act::Pick(0)),
        r#"apps={"discord":{"later":true,"popups":false,"sound":true},"zen":{"popups":false}}"#,
        "its other keys and the other apps stay"
    );
    assert!(w(Field::Mute, Act::Press(0)).contains(r#""muted":3601000"#));
    assert!(w(Field::Mute, Act::Press(2)).contains(r#""muted":0"#));
    // never more than the setting for the lock screen ("app" here)
    assert!(w(Field::Lock, Act::Step(1)).contains(r#""lock":"app""#));
    assert!(w(Field::Lock, Act::Step(-1)).contains(r#""lock":"count""#));
    let muted = json!({ "apps": { "steam": { "muted": 0 } } });
    assert_eq!(
        wrote(muted, "steam", Stop::Its(Field::Mute), Act::Press(0)),
        "apps={}",
        "unmuted, nothing is left of its rule"
    );
}

#[test]
fn the_keys_walk_the_page() {
    let (clock, _) = rules(json!({ "quiet": { "enable": true } }), "app");
    let (plain, _) = rules(json!({ "apps": { "zen": {} } }), "app");
    let mut s = State::default();
    let _ = s.move_by(1, &plain);
    assert_eq!(s.at, Stop::Fullscreen, "the hours are for the clock");
    let _ = s.move_by(-1, &plain);
    let _ = s.move_by(1, &clock);
    assert_eq!(s.at, Stop::From);
    s.go(Stop::Sound);
    let _ = s.move_by(1, &plain);
    assert_eq!((s.at, s.app.as_str()), (Stop::App, ANY));
    let _ = s.move_by(1, &plain);
    let _ = s.move_by(1, &plain);
    assert_eq!(s.app, "zen", "the last one");
    s.go(Stop::Its(Field::Popups));
    for _ in 0..9 {
        let _ = s.move_by(1, &plain);
    }
    assert_eq!(s.at, Stop::Its(Field::Mute));
    while s.app != ANY {
        let _ = s.move_by(-1, &plain);
    }
    assert_eq!(s.at, Stop::App);
    let _ = s.move_by(-1, &plain);
    assert_eq!(s.at, Stop::Sound);
}

#[test]
fn a_reply_is_offered_to_apps_that_take_one() {
    let (rules, _) = rules(json!({}), "app");
    let mut s = State::default();
    assert!(!s.fields(&rules).contains(&Field::Mute), "not for any app");
    s.app = "discord".into();
    assert!(!s.fields(&rules).contains(&Field::Reply));
    let seen = Seen {
        replies: true,
        ..Default::default()
    };
    s.notes = Arc::new(server::State {
        apps: [("discord".to_owned(), seen)].into(),
        ..Default::default()
    });
    assert!(s.fields(&rules).contains(&Field::Reply));
    assert_eq!(s.apps(&rules), [ANY, "discord"]);
}

#[test]
fn words() {
    let at = |d, h, m| crate::panels::widgets::time::Local::make(2026, 11, d, h, m);
    let now = at(23, 21, 30);
    assert_eq!(muted_words(at(23, 23, 0), now), "until 23:00");
    assert_eq!(muted_words(FOREVER, now), "for good");
    let mut seen = Seen {
        last: at(23, 21, 12),
        day: 20261223,
        count: 14,
        replies: false,
    };
    assert_eq!(seen_words(&seen, now), "14 today · last 21:12");
    seen.last = at(21, 9, 0);
    seen.day = 20261221;
    assert_eq!(seen_words(&seen, now), "last 2d ago");
}
