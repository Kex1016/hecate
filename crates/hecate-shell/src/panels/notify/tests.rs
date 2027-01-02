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
