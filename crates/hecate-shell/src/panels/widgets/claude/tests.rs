use super::*;
use serde_json::json;

#[test]
fn the_brief_file_round_trips_and_clamps() {
    let b = parse_brief(r#"{"enabled":true,"everyMinutes":5,"text":"Hi.","writtenAt":1700000000000}"#);
    assert!(b.scheduled && b.loaded);
    assert_eq!(b.every_minutes, 15, "never faster than every quarter hour");
    assert_eq!(b.next_at(), 1_700_000_000_000 + 15 * 60_000);
    let again = parse_brief(&brief_json(&b));
    assert_eq!(
        (again.text.as_str(), again.written_at, again.scheduled),
        ("Hi.", 1_700_000_000_000, true)
    );
    let none = parse_brief("not json");
    assert!(!none.scheduled && none.every_minutes == 60 && none.next_at() == 0);
}

#[test]
fn the_brief_sends_only_facts_it_has() {
    let repo = |name: &str, changed, ahead, behind| Repo {
        path: String::new(),
        name: name.into(),
        branch: String::new(),
        changed,
        ahead,
        behind,
    };
    let repos = [
        repo("clean", 0, 0, 0),
        repo("dirty", 2, 0, 0),
        repo("push", 0, 1, 0),
    ];
    let updates = Updates::CakeOs {
        installed: String::new(),
        behind: Some(3),
        commits: vec![],
    };
    let l = brief_context(
        "Tuesday 09:00",
        Some(("light rain", 11)),
        Some(("dentist", "Wed 10:00")),
        &repos,
        Some(&updates),
    );
    assert_eq!(
        l,
        [
            "now: Tuesday 09:00",
            "weather: light rain, 11",
            "next event: dentist at Wed 10:00",
            "repo dirty: changed",
            "repo push: ahead",
            "cakeos updates waiting: 3",
        ]
    );
    assert_eq!(brief_context("now", None, None, &[], None), ["now: now"]);
}

#[test]
fn the_digest_keeps_numbered_picks_inside_the_list() {
    let p = parse_picks(
        "2: a person asks\n 5. out of range\n1 - build failed\nnone\nx: no",
        3,
    );
    assert_eq!(p, [(2, "a person asks".into()), (1, "build failed".into())]);
    assert!(parse_picks("none", 3).is_empty());
}

#[test]
fn update_notes_split_a_topic_from_its_sentence() {
    let n = parse_notes(
        "- greetd: Login is faster.\n* a line with no topic\n\nthis topic is far too long to be one: x",
    );
    assert_eq!(n[0], ("greetd".into(), "Login is faster.".into()));
    assert_eq!(n[1], (String::new(), "a line with no topic".into()));
    assert_eq!(n[2].0, "", "a long first part is not a topic");
}

#[test]
fn settings_are_flat_and_never_secret() {
    let flat = flatten(
        &json!({"bar": {"weather": {"enable": true, "city": "Pécs"}, "tokenLimit": 5}, "apiKey": "x", "list": [1], "ai": {"token": "t"}}),
    );
    assert_eq!(flat["bar.weather.enable"], json!(true));
    assert!(!flat.contains_key("list"));
    let sent = settings_list(&flat);
    assert!(sent.contains(&"bar.weather.city = \"Pécs\"".to_owned()));
    assert!(
        sent.iter()
            .all(|l| !l.contains("apiKey") && !l.contains("ai.token"))
    );
}

#[test]
fn a_proposal_needs_a_listed_key_and_the_same_kind_of_value() {
    let flat = flatten(&json!({"bar": {"weather": {"enable": true}, "limit": 5}, "apiKey": "x"}));
    assert_eq!(
        parse_proposal("bar.weather.enable = false", &flat),
        Ok(("bar.weather.enable".into(), json!(false)))
    );
    assert_eq!(
        parse_proposal("bar.limit = 9", &flat),
        Ok(("bar.limit".into(), json!(9)))
    );
    assert_eq!(
        parse_proposal("bar.limit = \"nine\"", &flat),
        Err("claude proposed the wrong kind of value".into())
    );
    assert_eq!(
        parse_proposal("bar.nothing = 1", &flat),
        Err("no setting called bar.nothing".into())
    );
    assert_eq!(
        parse_proposal("apiKey = \"y\"", &flat),
        Err("no setting called apiKey".into()),
        "secrets never change"
    );
    assert_eq!(
        parse_proposal("bar.limit = nine", &flat),
        Err("claude's answer was not a value".into())
    );
    assert_eq!(
        parse_proposal("none: nothing does that", &flat),
        Err("none: nothing does that".into())
    );
    assert_eq!(parse_proposal("", &flat), Err("no setting matched".into()));
}

#[test]
fn a_run_goes_from_running_to_an_answer_or_an_error() {
    let mut r = Run::default();
    r.start();
    assert!(r.running && !r.answered());
    r.finish(Ok("done".into()));
    assert!(r.answered() && r.result == "done");
    r.start();
    assert!(r.result.is_empty());
    r.finish(Err("rate limited".into()));
    assert!(r.done && !r.answered() && r.error == "rate limited");
    r.reset();
    assert!(!r.done);
}

#[test]
fn clipboard_actions_ask_what_the_widget_says() {
    assert!(clip_system("to nix", "en").contains("Nix"));
    assert!(clip_system("translate", "en").contains("'hu'"));
    assert!(clip_system("translate", "de").contains("'de'"));
    assert_eq!(clip_system("other", "en"), "");
}

#[test]
fn only_what_arrived_while_locked_and_was_not_cleared_is_missed() {
    let n = |id, time| Notification {
        id,
        app_name: "app".into(),
        app_icon: String::new(),
        summary: "s".into(),
        body: "a  body".into(),
        image: String::new(),
        actions: vec![],
        has_default_action: false,
        urgency: Default::default(),
        category: String::new(),
        desktop_entry: String::new(),
        time,
        popup: false,
        transient: false,
        resident: false,
        claude_request: false,
        urgent: false,
        progress: None,
        expires: None,
        live: false,
        ..Default::default()
    };
    let list = [n(1, 50), n(2, 150), n(3, 200)];
    let mut s = State::default();
    assert!(s.missed(&list).is_empty(), "never locked");
    let _ = s.update(Msg::Locked(true), true, 100);
    let _ = s.update(Msg::Locked(true), true, 999);
    assert_eq!(
        s.missed(&list).iter().map(|n| n.id).collect::<Vec<_>>(),
        [2, 3],
        "the first lock counts"
    );
    let _ = s.update(Msg::ClearRest(vec![2]), true, 300);
    assert_eq!(s.missed(&list).iter().map(|n| n.id).collect::<Vec<_>>(), [3]);
    assert_eq!(digest_input(&s.missed(&list)), "1|app|s|a body");
}

fn waits(id: &str) -> Arc<bridge::State> {
    Arc::new(bridge::State {
        available: true,
        sessions: vec![bridge::Session {
            id: "s".into(),
            state: "waiting".into(),
            ..Default::default()
        }],
        requests: vec![bridge::Request {
            id: id.into(),
            session_id: "s".into(),
            detail: "rm -rf x".into(),
            ..Default::default()
        }],
        ..Default::default()
    })
}

/// A request that comes up under the pointer, or takes the place of another one.
#[test]
fn the_desk_answers_only_a_request_that_was_up_for_a_moment() {
    let mut s = State::default();
    let allow = |id: &str| Msg::Answer("s".into(), id.into(), true);
    let _ = s.update(Msg::Bridge(waits("one")), true, 0);
    let _ = s.update(allow("one"), true, 0);
    let _ = s.update(Msg::RequestDrawn(s.request_wait.asked), true, 0);
    let _ = s.update(allow("one"), true, 0);
    assert!(s.answered.is_empty(), "{:?}", s.answered);
    s.request_wait.arm.backdate();
    let _ = s.update(Msg::Bridge(waits("one")), true, 0);
    let _ = s.update(allow("one"), true, 0);
    assert_eq!(s.answered.len(), 1, "nothing changed, so the wait is over");
    let _ = s.update(Msg::Bridge(waits("two")), true, 0);
    let _ = s.update(allow("two"), true, 0);
    assert_eq!(s.answered.len(), 1, "another question waits again");
}

/// Two were asked about; a third comes in before the answer, and the first goes.
#[test]
fn the_digest_picks_by_notification_not_by_place() {
    let mut s = State::default();
    s.digest.start();
    s.digest_ids = vec![7, 9];
    let _ = s.update(Msg::Ran(Which::Digest, Ok("2: a person asks".into())), true, 0);
    assert_eq!(s.picks, [(9, "a person asks".into())]);
}

#[test]
fn a_proposal_waits_for_its_reader_and_shows_all_of_itself() {
    let flat = flatten(&json!({"bar": {"city": "x"}}));
    assert!(parse_proposal("bar.city = \"a\\u202eb\"", &flat).is_err());
    let mut s = State {
        flat,
        ..State::default()
    };
    let _ = s.update(Msg::Ran(Which::Settings, Ok("bar.city = \"y\"".into())), true, 0);
    let _ = s.update(Msg::Apply, true, 0);
    assert!(s.proposal.is_some(), "nobody has read it yet");
}
