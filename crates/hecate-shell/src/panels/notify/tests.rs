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
    let ids: Vec<u32> = wanted(&s, false).iter().map(|n| n.id).collect();
    assert_eq!(ids, vec![1, 2, 3, 4]);
    assert!(wanted(&s, true).is_empty());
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

#[test]
fn do_not_disturb_holds_them_back() {
    let ctx = Ctx::new(Default::default());
    let mut p = Notify::default();
    let s = notifications::State {
        list: vec![note(1, 1)],
        silent: true,
        ..Default::default()
    };
    let _ = p.update(Message::Notes(Arc::new(s)), &ctx);
    assert!(p.entries.is_empty());
    assert!(p.surfaces(&ctx).is_empty());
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
