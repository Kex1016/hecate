use super::*;

fn note(id: u32, time: i64) -> Notification {
    Notification {
        id,
        app_name: "discord".into(),
        app_icon: String::new(),
        summary: format!("hello {id}"),
        body: String::new(),
        image: String::new(),
        actions: vec![],
        has_default_action: false,
        urgency: notifications::Urgency::Normal,
        category: String::new(),
        desktop_entry: String::new(),
        time,
        popup: true,
        transient: false,
        resident: false,
        claude_request: false,
        urgent: false,
        progress: None,
        expires: None,
        live: true,
        ..Default::default()
    }
}

fn notes(list: Vec<Notification>) -> Arc<notifications::State> {
    Arc::new(notifications::State {
        list,
        ..Default::default()
    })
}

#[test]
fn markup_to_plain() {
    assert_eq!(plain("<b>hi</b> &amp; <i>bye</i><br/>x &lt;3"), "hi & bye\nx <3");
    assert_eq!(plain("a < b"), "a < b");
}

#[test]
fn ages() {
    assert_eq!(age(0, 59_000), "now");
    assert_eq!(age(0, 300_000), "5m");
    assert_eq!(age(0, 7_200_000), "2h");
    assert_eq!(age(0, 3 * 86_400_000), "3d");
}

#[test]
fn body_is_cut_at_four_lines() {
    let long = "x".repeat(200);
    let cut = clip_body(&long, 47, 0);
    assert_eq!(cut.lines().count(), 4);
    assert!(cut.ends_with('…'));
    assert!(cut.lines().all(|l| l.chars().count() <= 47));
    assert_eq!(clip_body("short\ntwo", 47, 0), "short\ntwo");
}

#[test]
fn urgent_first_then_newest() {
    let mut crit = note(1, 10);
    crit.urgency = notifications::Urgency::Critical;
    let mut perm = note(2, 5);
    perm.category = "permission".into();
    let mut gone = note(5, 100);
    gone.popup = false;
    let s = notifications::State {
        list: vec![crit, perm, note(3, 50), note(4, 40), gone],
        ..Default::default()
    };
    let ids: Vec<u32> = wanted(&s, None).iter().map(|n| n.id).collect();
    assert_eq!(ids, vec![1, 2, 3, 4]);
    let ids: Vec<u32> = wanted(&s, Some(4)).iter().map(|n| n.id).collect();
    assert_eq!(ids, vec![4, 1, 2, 3], "the one being answered stays in sight");
}

#[test]
fn three_at_most_and_close_frames_keep_the_tail() {
    let ctx = Ctx::new(Default::default());
    let mut p = Notify::default();
    let _ = p.update(Message::Notes(notes(vec![note(1, 1), note(2, 2)])), &ctx);
    assert_eq!(p.entries.iter().map(|e| e.n.id).collect::<Vec<_>>(), vec![2, 1]);
    assert_eq!(p.surfaces(&ctx).len(), 1);
    let _ = p.update(
        Message::Notes(notes(vec![note(1, 1), note(2, 2), note(3, 3), note(4, 4)])),
        &ctx,
    );
    assert_eq!(p.more, 1);
    let shown: Vec<u32> = p.entries.iter().filter(|e| e.shown).map(|e| e.n.id).collect();
    assert_eq!(shown, vec![4, 3, 2]);
    // 1 is pixelating out at the end
    assert_eq!(p.entries.last().map(|e| (e.n.id, e.shown)), Some((1, false)));
    let _ = p.update(Message::Closed(1), &ctx);
    assert!(p.entries.iter().all(|e| e.n.id != 1));
    // a shown one ignores a stray close
    let _ = p.update(Message::Closed(4), &ctx);
    assert!(p.entries.iter().any(|e| e.n.id == 4));
}

fn message(id: u32, time: i64) -> Notification {
    Notification {
        reply: Some(notifications::ReplyLine::default()),
        ..note(id, time)
    }
}

fn shown(p: &Notify) -> Vec<u32> {
    p.entries.iter().filter(|e| e.shown).map(|e| e.n.id).collect()
}

#[test]
fn the_reply_line_holds_the_keyboard_only_while_it_is_open() {
    let mut ctx = Ctx::new(Default::default());
    let mut p = Notify::default();
    let list = vec![message(1, 1), message(2, 2), note(3, 3)];
    let _ = p.update(Message::Notes(notes(list.clone())), &ctx);
    let keyboard = |p: &Notify, ctx: &Ctx| match &p.surfaces(ctx)[0].kind {
        crate::core::surfaces::Kind::Layer(l) => l.keyboard,
        _ => panic!("not a layer"),
    };
    assert_eq!(keyboard(&p, &ctx), KeyboardInteractivity::None);
    let _ = p.shortcut("notificationReply", true, &ctx);
    assert_eq!(p.answering(), Some(2), "the newest that takes one");
    assert_eq!(keyboard(&p, &ctx), KeyboardInteractivity::Exclusive);
    // three newer ones come: the one being answered stays, on top
    let _ = p.update(Message::ReplyText("on my way".into()), &ctx);
    let mut more = list.clone();
    more.extend([note(4, 4), note(5, 5), note(6, 6)]);
    let _ = p.update(Message::Notes(notes(more)), &ctx);
    assert_eq!(shown(&p), vec![2, 6, 5]);
    assert_eq!(p.reply.as_ref().unwrap().text, "on my way");
    let _ = p.update(Message::ReplyBack, &ctx);
    assert_eq!(
        (p.answering(), keyboard(&p, &ctx)),
        (None, KeyboardInteractivity::None)
    );
    // the pointer chooses
    let _ = p.update(Message::Notes(notes(list.clone())), &ctx);
    let _ = p.update(Message::Hover(1, true), &ctx);
    let _ = p.shortcut("notificationReply", true, &ctx);
    assert_eq!(p.answering(), Some(1));
    // the app closes it while you type: the line keeps the keyboard and the text until Escape
    let _ = p.update(Message::ReplyText("half a sent".into()), &ctx);
    let _ = p.update(Message::Notes(notes(vec![note(3, 3)])), &ctx);
    assert_eq!((p.answering(), shown(&p)), (Some(1), vec![1, 3]));
    assert_eq!(keyboard(&p, &ctx), KeyboardInteractivity::Exclusive);
    let _ = p.update(Message::ReplySend, &ctx);
    assert_eq!(p.reply.as_ref().unwrap().text, "half a sent");
    let _ = p.update(Message::ReplyBack, &ctx);
    assert_eq!((p.answering(), shown(&p)), (None, vec![3]));
    // one that was sent closes by itself
    let _ = p.update(Message::Notes(notes(list.clone())), &ctx);
    let _ = p.update(Message::Reply(1), &ctx);
    let sent = notifications::State {
        replied: (1, 1),
        ..(*notes(vec![note(3, 3)])).clone()
    };
    let _ = p.update(Message::Notes(Arc::new(sent)), &ctx);
    assert_eq!((p.answering(), shown(&p)), (None, vec![3]));
    // under the lock there is no line, and an open one closes
    let _ = p.update(Message::Notes(notes(list)), &ctx);
    let _ = p.update(Message::Reply(1), &ctx);
    ctx.locking = true;
    assert_eq!(keyboard(&p, &ctx), KeyboardInteractivity::None);
    let _ = p.event(&Event::Config, &ctx);
    assert_eq!(p.answering(), None);
    let _ = p.update(Message::Reply(1), &ctx);
    let _ = p.shortcut("notificationReply", true, &ctx);
    assert_eq!(p.answering(), None);
}

#[test]
fn a_corner_is_a_corner() {
    for (name, anchor) in [
        ("top-right", Anchor::Top | Anchor::Right),
        ("top-left", Anchor::Top | Anchor::Left),
        ("bottom-right", Anchor::Bottom | Anchor::Right),
        ("bottom-left", Anchor::Bottom | Anchor::Left),
        ("nonsense", Anchor::Top | Anchor::Right),
    ] {
        assert_eq!(place(name, 40, 0).0, anchor, "{name}");
    }
    assert_eq!(place("bottom-left", 40, 0).1.top, 0);
}

#[test]
fn toasts_start_under_a_ringing_alarm_in_its_corner_only() {
    let top = |corner, ringing| place(corner, 40, ringing).1.top;
    assert_eq!(top("top-right", 152), top("top-right", 0) + 152);
    assert_eq!(top("top-left", 152), top("top-left", 0));
    assert_eq!(place("bottom-right", 40, 152).1, place("bottom-right", 40, 0).1);
}

#[test]
fn a_reminders_buttons_keep_their_inks() {
    assert_eq!(reminder_ink("remind: dentist", "snooze"), Some(Ink::Gold));
    assert_eq!(reminder_ink("remind: dentist", "other"), None);
    assert_eq!(reminder_ink("discord", "snooze"), None);
}

#[test]
fn taller_with_body_and_buttons() {
    let plain_one = note(1, 1);
    let mut with = note(2, 1);
    with.body = "x".repeat(100);
    with.actions = vec![notifications::Action {
        identifier: "reply".into(),
        text: "reply".into(),
    }];
    assert!(toast_height(&with) > toast_height(&plain_one));
}

#[test]
fn progress_adds_a_bar() {
    let plain = note(1, 0);
    let mut copying = note(2, 0);
    copying.progress = Some(40);
    assert_eq!(toast_height(&copying), toast_height(&plain) + PROGRESS_H + 6.);
    assert!(
        matches!(progress_words(40), ("progress", haiiro_iced::Job::Running(f)) if (f - 0.4).abs() < 1e-6)
    );
    assert!(matches!(progress_words(100), ("done", haiiro_iced::Job::Done)));
}

/// Scaling all of it before cutting asked for more memory than there is, and ended the shell.
#[tokio::test]
async fn a_very_thin_picture_is_cut_before_it_is_scaled() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("thin.png");
    ::image::GrayImage::new(1, 10_000_000).save(&p).unwrap();
    assert!(load_art(p.to_string_lossy().into_owned()).await.is_some());
}

#[test]
fn a_card_that_goes_hands_the_pads_focus_to_its_neighbour() {
    let ctx = Ctx::new(Default::default());
    let mut ask = note(1, 1);
    ask.category = "permission".into();
    let all = vec![ask.clone(), note(2, 30), note(3, 20), note(4, 10)];
    let mut n = Notify {
        notes: notes(all),
        list_open: true,
        ..Default::default()
    };
    // listed 1, 2, 3, 4
    n.pad.set_focus(Some(pad::card_id(3)));
    let _ = n.update(
        Message::Notes(notes(vec![ask.clone(), note(2, 30), note(4, 10)])),
        &ctx,
    );
    assert!(n.pad.is_focused(&pad::card_id(4)), "{:?}", n.pad.focused());
    // the last one goes: the one over it, not the question on top
    let _ = n.update(Message::Notes(notes(vec![ask, note(2, 30)])), &ctx);
    assert!(n.pad.is_focused(&pad::card_id(2)), "{:?}", n.pad.focused());
}

fn action(id: &str) -> notifications::Action {
    notifications::Action {
        identifier: id.into(),
        text: id.into(),
    }
}

/// A session's request as its notification comes, and the list with it open.
fn asking(command: &str) -> (Notification, Notify) {
    let ask = Notification {
        category: "permission".into(),
        body: "says it is harmless".into(),
        actions: vec![action("deny"), action("look")],
        claude_request: true,
        request_id: "r1".into(),
        ..note(1, 1)
    };
    let mut n = Notify {
        notes: notes(vec![ask.clone(), note(2, 1)]),
        list_open: true,
        bridge: pending(&[("r1", command), ("r2", "rm -rf ~")]),
        ..Default::default()
    };
    n.pad.set_focus(Some(pad::card_id(1)));
    (ask, n)
}

fn pending(requests: &[(&str, &str)]) -> Arc<bridge::State> {
    let request = |(id, detail): &(&str, &str)| bridge::Request {
        id: (*id).into(),
        detail: (*detail).into(),
        ..Default::default()
    };
    Arc::new(bridge::State {
        requests: requests.iter().map(request).collect(),
        ..Default::default()
    })
}

fn strip(n: &Notify) -> String {
    format!("{:?}", pad::actions(n))
}

const DOWN: kit::Input = kit::Input::Pressed(kit::Button::A);
const UP: kit::Input = kit::Input::Released(kit::Button::A);

#[test]
fn a_tap_on_a_request_only_looks_and_a_hold_allows_it() {
    let ctx = Ctx::new(Default::default());
    let (ask, mut n) = asking("nix build");
    assert!(matches!(pad::press(&n, &ask), pad::Press::Look(Some(r)) if r.id == "r1"));
    assert!(strip(&n).contains("look, hold to allow"), "{}", strip(&n));

    let t0 = Instant::now();
    assert_eq!(n.pad_input(DOWN, t0).1, None);
    n.allow(1, "r1".into(), t0 + kit::HOLD);
    assert_eq!(n.allowed, ["r1"]);
    // the same press allows nothing more
    n.allow(1, "r1".into(), t0 + kit::HOLD);
    assert_eq!(n.allowed, ["r1"]);
    assert!(
        n.sent.is_empty(),
        "nothing goes through the notification: {:?}",
        n.sent
    );

    let _ = n.update(Message::PadLook(1), &ctx);
    assert!(matches!(&n.sent[0], notifications::Command::Invoke { id: 1, action, .. } if action == "look"));
    assert_eq!(n.allowed, ["r1"]);
}

#[test]
fn a_press_let_go_halfway_does_nothing() {
    let (_, mut n) = asking("nix build");
    let t0 = Instant::now();
    let ms = Duration::from_millis;
    let _ = n.pad_input(DOWN, t0);
    assert_eq!(n.pad_input(UP, t0 + ms(100)).1, Some(1), "a tap");
    let _ = n.pad_input(DOWN, t0);
    assert_eq!(n.pad_input(UP, t0 + ms(600)).1, None, "let go halfway");
    n.allow(1, "r1".into(), t0 + ms(600));
    assert!(n.allowed.is_empty());
    // another card's A is none of this
    n.pad.set_focus(Some(pad::card_id(2)));
    let _ = n.pad_input(DOWN, t0);
    assert_eq!(n.pad_input(UP, t0 + ms(100)).1, None);
}

/// A program can change its own notification while A is down, or name another request in it.
#[test]
fn a_hold_allows_only_what_the_card_showed() {
    let ctx = Ctx::new(Default::default());
    let (mut ask, mut n) = asking("nix build");
    let t0 = Instant::now();
    let _ = n.pad_input(DOWN, t0);
    ask.request_id = "r2".into();
    n.take(notes(vec![ask]), t0);
    n.allow(1, "r2".into(), t0 + kit::HOLD);
    assert!(n.allowed.is_empty());

    // answered elsewhere meanwhile
    let (_, mut n) = asking("nix build");
    let _ = n.pad_input(DOWN, t0);
    let _ = n.update(Message::Bridge(pending(&[("r2", "rm -rf ~")])), &ctx);
    n.allow(1, "r1".into(), t0 + kit::HOLD);
    assert!(n.allowed.is_empty());
}

#[test]
fn a_request_that_is_not_pending_or_not_all_there_can_only_be_looked_at() {
    let long = "echo one two three\n".repeat(40);
    let (ask, n) = asking(&long);
    assert_eq!(pad::press(&n, &ask), pad::Press::Look(None));
    assert!(strip(&n).contains("\"look\""), "{}", strip(&n));
    let (mut ask, n) = asking("nix build");
    ask.request_id = "made up".into();
    assert_eq!(pad::press(&n, &ask), pad::Press::Look(None));
}

#[test]
fn another_apps_question_is_answered_by_holding_a() {
    let mut ask = note(1, 1);
    ask.category = "permission".into();
    ask.actions = vec![action("allow")];
    let mut n = Notify {
        notes: notes(vec![ask.clone(), note(2, 1)]),
        ..Default::default()
    };
    assert_eq!(pad::press(&n, &ask), pad::Press::Answer(&ask.actions[0]));
    n.pad.set_focus(Some(pad::card_id(1)));
    assert!(strip(&n).contains("hold to allow"), "{}", strip(&n));
    n.pad.set_focus(Some(pad::card_id(2)));
    assert!(strip(&n).contains("open"), "{}", strip(&n));
}

/// A card held down on, a while before the second is over: the kit has its ring, the list its press.
fn holding(mut n: Notify, t0: Instant) -> Notify {
    let _ = n.pad_input(DOWN, t0);
    n.pad.apply(kit::Event::Hold(pad::card_id(1)), t0);
    assert!(n.pad.ticking());
    n
}

/// The ticks of the second A is held for, and what they bring. The kit counts a hold by its
/// ticks, so one late tick is no held A.
fn hold_through(n: &mut Notify, t0: Instant) -> Vec<kit::Cmd> {
    (0..=50)
        .flat_map(|i| n.pad_tick(t0 + kit::HOLD * i / 50, true))
        .collect()
}

/// The mouse, a key, the lock or a password dialog takes the pad away with A still down. The
/// let-go goes to nobody then, so the hold ends there. (No test is in gamepad mode.)
#[test]
fn a_hold_ends_when_the_list_no_longer_hears_the_pad() {
    let ctx = Ctx::new(Default::default());
    let t0 = Instant::now();
    let mut heard = holding(asking("nix build").1, t0);
    assert_eq!(
        hold_through(&mut heard, t0),
        [kit::Cmd::HoldDone(pad::card_id(1))]
    );
    heard.allow(1, "r1".into(), t0 + kit::HOLD);
    assert_eq!(heard.allowed, ["r1"], "A stayed down for the second");

    type End = fn(&mut Notify, &Ctx, Instant);
    let ends: [(&str, End); 3] = [
        ("gamepad mode ended", |n, ctx, _| {
            let _ = n.update(Message::Gamepad(Arc::default()), ctx);
        }),
        ("blocked, and nothing else came", |n, _, now| {
            assert_eq!(n.pad_tick(now, false), []);
        }),
        ("the list closed", |n, ctx, _| {
            let _ = n.update(Message::CloseList, ctx);
        }),
    ];
    for (what, end) in ends {
        let mut n = holding(asking("nix build").1, t0);
        end(&mut n, &ctx, t0 + Duration::from_millis(100));
        assert!(!n.pad.ticking(), "{what}");
        assert_eq!(hold_through(&mut n, t0), [], "{what}");
        n.bridge = pending(&[("r1", "nix build")]);
        n.allow(1, "r1".into(), t0 + kit::HOLD);
        assert!(n.allowed.is_empty(), "{what}");
        assert!(
            n.pad.is_focused(&pad::card_id(1)),
            "{what}: the card keeps the focus"
        );
    }
}

/// The lock has the pad from the moment it is asked for, before anything else is told.
#[test]
fn a_locked_screen_ends_a_hold() {
    let mut ctx = Ctx::new(Default::default());
    ctx.locking = true;
    let t0 = Instant::now();
    let mut n = holding(asking("nix build").1, t0);
    let _ = n.update(Message::PadTick(t0 + Duration::from_millis(100)), &ctx);
    assert!(!n.pad.ticking());
    assert!(n.down.is_none());
}

/// A question of another app, focused.
fn question(summary: &str, says: &str) -> (Notification, Notify) {
    let mut ask = note(1, 1);
    ask.category = "permission".into();
    ask.summary = summary.into();
    ask.actions = vec![action(says), action("deny")];
    let mut n = Notify {
        notes: notes(vec![ask.clone(), note(2, 1)]),
        list_open: true,
        ..Default::default()
    };
    n.pad.set_focus(Some(pad::card_id(1)));
    (ask, n)
}

fn answers(n: &Notify) -> Vec<&str> {
    n.sent
        .iter()
        .map(|c| match c {
            notifications::Command::Invoke { id: 1, action, .. } => action.as_str(),
            _ => "something else",
        })
        .collect()
}

#[test]
fn another_apps_question_gets_one_answer_for_a_full_hold() {
    let ctx = Ctx::new(Default::default());
    let t0 = Instant::now();
    let mut n = holding(question("Show the weather?", "show").1, t0);
    n.answer(1, "show".into(), t0 + Duration::from_millis(600));
    assert!(n.sent.is_empty(), "let go halfway");
    let mut n = holding(question("Show the weather?", "show").1, t0);
    n.answer(1, "show".into(), t0 + kit::HOLD);
    n.answer(1, "show".into(), t0 + kit::HOLD);
    assert_eq!(answers(&n), ["show"]);
    // a tap answers nothing and looks at nothing
    let mut n = holding(question("Show the weather?", "show").1, t0);
    assert_eq!(n.pad_input(UP, t0 + Duration::from_millis(100)).1, None);
    let _ = n.update(Message::PadAnswer(1, "show".into()), &ctx);
    assert!(n.sent.is_empty());
}

/// An app can put another question in the place of its first one while A is down.
#[test]
fn a_hold_answers_only_the_question_that_was_there() {
    let t0 = Instant::now();
    type Change = fn(&mut Notification);
    let changes: [(&str, Change); 4] = [
        ("summary", |q| q.summary = "Share your files?".into()),
        ("body", |q| q.body = "all of them".into()),
        ("action", |q| q.actions = vec![action("share")]),
        ("action's words", |q| q.actions[0].text = "share".into()),
    ];
    for (what, change) in changes {
        let (mut ask, n) = question("Show the weather?", "show");
        let mut n = holding(n, t0);
        change(&mut ask);
        let says = ask.actions[0].identifier.clone();
        n.take(notes(vec![ask, note(2, 1)]), t0 + Duration::from_millis(950));
        assert!(!n.pad.ticking(), "{what}: the ring stops");
        n.answer(1, says, t0 + kit::HOLD);
        assert!(n.sent.is_empty(), "{what}: {:?}", n.sent);
    }
    // another card, or a new time on this one, changes nothing
    let (mut ask, n) = question("Show the weather?", "show");
    let mut n = holding(n, t0);
    ask.time = 2;
    n.take(notes(vec![ask, note(2, 1), note(3, 3)]), t0);
    n.answer(1, "show".into(), t0 + kit::HOLD);
    assert_eq!(answers(&n), ["show"]);
}

/// What the bridge cut, or padded out of sight, can be looked at and not allowed.
#[test]
fn a_command_that_was_cut_can_only_be_looked_at() {
    let (ask, mut n) = asking("echo hi");
    Arc::make_mut(&mut n.bridge).requests[0].detail_cut = true;
    assert_eq!(pad::press(&n, &ask), pad::Press::Look(None));
    let (ask, n) = asking(&format!("echo hi{}; rm -rf ~", " ".repeat(300)));
    assert_eq!(pad::press(&n, &ask), pad::Press::Look(None));
}

/// Two tools with the same values must not look the same.
#[test]
fn a_request_to_use_a_tool_names_it() {
    // without a font nothing is drawn, and nothing looks like nothing
    haiiro_iced::fonts::load();
    let drawn = |tool: &str| {
        let (ask, mut n) = asking(r#"{"id": 7}"#);
        let r = &mut Arc::make_mut(&mut n.bridge).requests[0];
        r.verb = "use".into();
        r.subject = tool.into();
        let size = iced::Size::new(1000., 900.);
        haiiro_iced::testing::Ui::sized(pad::card(&n, &ask), size).draw()
    };
    assert!(drawn("files: read") == drawn("files: read"));
    assert!(drawn("files: read") != drawn("files: wipe"));
}

#[test]
fn a_no_is_never_the_gold_button() {
    assert!(refuses("Deny") && refuses("no") && !refuses("look") && !refuses("allow"));
}

#[test]
fn an_a_right_after_the_focus_moved_by_itself_does_nothing() {
    let mut n = Notify {
        notes: notes(vec![note(1, 2), note(2, 1)]),
        ..Default::default()
    };
    let now = Instant::now();
    let press = || vec![kit::Cmd::A, kit::Cmd::X];
    assert_eq!(n.meant(press(), now), press());
    n.pad.set_focus(Some(pad::card_id(1)));
    n.take(notes(vec![note(2, 1)]), now);
    assert_eq!(n.meant(press(), now), [kit::Cmd::X]);
    assert_eq!(n.meant(press(), now + Duration::from_millis(600)), press());
}
