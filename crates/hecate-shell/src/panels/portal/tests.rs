//! The portal dialogs' state: every kind read, keyed and answered, without a surface.

use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced::keyboard::{
    Key, Modifiers,
    key::{Code, Named, NativeCode, Physical},
};
use serde_json::{Value, json};

use super::*;
use crate::config::Config;
use haiiro_iced::iced::Size;
use haiiro_iced::testing::{Ui, held};

fn ctx() -> Ctx {
    let mut c = Ctx::new(Arc::new(Config::default()));
    c.outputs = ["DP-1".to_owned(), "HDMI-A-1".to_owned()].into_iter().collect();
    c
}

const ANY: Physical = Physical::Unidentified(NativeCode::Unidentified);

fn ch(s: &str) -> Message {
    Message::Key(Key::Character(s.into()), Modifiers::empty(), false, ANY, false)
}

fn named(n: Named, m: Modifiers) -> Message {
    Message::Key(Key::Named(n), m, false, ANY, false)
}

/// Press a key and let it go.
fn press(p: &mut Portal, key: Message, c: &Ctx) -> Task<Message> {
    let t = p.update(key, c);
    let _ = p.update(Message::KeyUp(ANY), c);
    t
}

/// Ask, then pretend the dialog has been up long enough to answer.
fn ask(p: &mut Portal, id: &str, q: &Value, c: &Ctx) -> Task<Message> {
    let t = p.portal_ask(id, q, c);
    p.arm.backdate();
    p.seen = true;
    t
}

/// Nothing is typed for long enough that a key answers again.
fn pause(p: &mut Portal) {
    p.arm.age(Duration::from_millis(1100));
}

/// Answers the panel gave for `id` since the last look.
fn take(p: &mut Portal, id: &str) -> Vec<Value> {
    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut p.sent)
        .into_iter()
        .partition(|(i, _)| i == id);
    p.sent = rest;
    mine.into_iter().map(|(_, v)| v).collect()
}

#[test]
fn access_allows_and_denies() {
    let c = ctx();
    let mut p = Portal::default();
    let _ = ask(
        &mut p,
        "/a/1",
        &json!({"kind": "access", "app_name": "Zen", "title": "Use the camera?", "choices": [{"id": "c", "label": "x", "options": [], "default": "false"}]}),
        &c,
    );
    assert_eq!(p.surfaces(&c).len(), 1);
    let _ = p.update(Message::Choice(0, "true".into()), &c);
    let _ = press(&mut p, ch("y"), &c);
    assert_eq!(
        take(&mut p, "/a/1"),
        vec![json!({"response": 0, "choices": [["c", "true"]]})]
    );
    // a second key answers nothing twice
    let _ = press(&mut p, ch("n"), &c);
    assert!(take(&mut p, "/a/1").is_empty());
    // still drawn while it pixelates out
    assert_eq!(p.surfaces(&c).len(), 1);
    let _ = p.update(Message::Closed, &c);
    assert!(p.surfaces(&c).is_empty());

    let _ = ask(&mut p, "/a/2", &json!({"kind": "access", "title": "t"}), &c);
    let _ = press(&mut p, named(Named::Escape, Modifiers::empty()), &c);
    assert_eq!(take(&mut p, "/a/2"), vec![json!({"response": 1})]);
}

#[test]
fn open_with_picks_by_key() {
    let c = ctx();
    let mut p = Portal::default();
    let _ = ask(
        &mut p,
        "/o/1",
        &json!({"kind": "app_chooser", "filename": "zine.pdf", "activation_token": "tok",
            "apps": [{"id": "okular"}, {"id": "scry"}, {"id": "zen"}]}),
        &c,
    );
    let _ = press(&mut p, ch("j"), &c);
    let _ = press(&mut p, ch("j"), &c);
    let _ = press(&mut p, ch("j"), &c);
    let _ = press(&mut p, ch("k"), &c);
    pause(&mut p);
    let _ = press(&mut p, ch("a"), &c);
    pause(&mut p);
    let _ = p.portal_update("/o/1", &json!({"apps": [{"id": "new"}, {"id": "scry"}]}), &c);
    let _ = press(&mut p, named(Named::Enter, Modifiers::empty()), &c);
    assert_eq!(
        take(&mut p, "/o/1"),
        vec![json!({"response": 0, "choice": "scry", "always": true, "activation_token": "tok"})]
    );
    let _ = p.update(Message::Closed, &c);
    let _ = ask(
        &mut p,
        "/o/2",
        &json!({"kind": "app_chooser", "apps": [{"id": "a"}, {"id": "b"}]}),
        &c,
    );
    let _ = press(&mut p, ch("2"), &c);
    pause(&mut p);
    let _ = press(&mut p, ch("y"), &c);
    assert_eq!(take(&mut p, "/o/2")[0]["choice"], "b");
}

#[test]
fn shortcuts_take_a_pressed_chord() {
    let c = ctx();
    let mut p = Portal::default();
    let _ = ask(
        &mut p,
        "/s/1",
        &json!({"kind": "shortcuts", "app_name": "Vesktop", "shortcuts": [
            {"id": "ptt", "description": "push to talk", "asked": "Ctrl+grave", "key": "Ctrl+grave", "error": ""},
            {"id": "deafen", "description": "toggle deafen", "asked": "Ctrl+Shift+d", "key": "Ctrl+Shift+d", "error": "Ctrl+Shift+d is a config bind"},
            {"id": "call", "description": "answer a call", "asked": "Ctrl+Shift+a", "key": "Ctrl+Shift+a", "error": ""}]}),
        &c,
    );
    // to the deafen row, listen, press Super+F10
    let _ = press(&mut p, ch("j"), &c);
    let _ = press(&mut p, named(Named::Enter, Modifiers::empty()), &c);
    // a lone modifier waits for the key
    let _ = press(&mut p, named(Named::Super, Modifiers::LOGO), &c);
    let _ = press(&mut p, named(Named::F10, Modifiers::LOGO), &c);
    // a typing key alone is refused at once, and the row keeps its key
    let _ = press(&mut p, ch("j"), &c);
    let _ = press(&mut p, named(Named::Enter, Modifiers::empty()), &c);
    let _ = press(
        &mut p,
        Message::Key(Key::Character("x".into()), Modifiers::SHIFT, false, ANY, false),
        &c,
    );
    {
        let Some(Question {
            kind: Kind::Shortcuts(s),
            ..
        }) = &p.shown
        else {
            panic!()
        };
        assert_eq!(s.rows[1].key, "Super+F10");
        assert!(s.rows[1].changed && s.rows[1].error.is_empty());
        assert!(s.rows[2].error.contains("typing key"));
        assert_eq!(s.rows[2].key, "Ctrl+Shift+a");
        assert!(!s.listening);
    }
    // Del leaves the call unbound; y binds
    let _ = press(&mut p, named(Named::Delete, Modifiers::empty()), &c);
    pause(&mut p);
    let _ = press(&mut p, ch("y"), &c);
    assert_eq!(
        take(&mut p, "/s/1"),
        vec![json!({"response": 0, "shortcuts": [
            {"id": "ptt", "key": "Ctrl+grave"}, {"id": "deafen", "key": "Super+F10"}, {"id": "call", "key": ""}]})]
    );
}

#[test]
fn a_chord_moves_from_the_row_that_had_it() {
    let c = ctx();
    let mut p = Portal::default();
    let _ = ask(
        &mut p,
        "/s/2",
        &json!({"kind": "shortcuts", "shortcuts": [
            {"id": "a", "key": "Ctrl+F1"}, {"id": "b", "key": "Ctrl+F2"}]}),
        &c,
    );
    let _ = p.update(Message::Listen(1), &c);
    let _ = press(&mut p, named(Named::F1, Modifiers::CTRL), &c);
    let Some(Question {
        kind: Kind::Shortcuts(s),
        ..
    }) = &p.shown
    else {
        panic!()
    };
    assert_eq!(s.rows[0].key, "");
    assert_eq!(s.rows[1].key, "Ctrl+F1");
    // Esc while listening only stops listening
    let _ = p.update(Message::Listen(0), &c);
    let _ = press(&mut p, named(Named::Escape, Modifiers::empty()), &c);
    assert!(take(&mut p, "/s/2").is_empty());
    let _ = press(&mut p, named(Named::Escape, Modifiers::empty()), &c);
    assert_eq!(take(&mut p, "/s/2"), vec![json!({"response": 1})]);
}

#[test]
fn background_remembers_or_not() {
    let c = ctx();
    let mut p = Portal::default();
    let _ = ask(
        &mut p,
        "/b/1",
        &json!({"kind": "background", "app_name": "Discord"}),
        &c,
    );
    let _ = press(&mut p, ch("r"), &c);
    pause(&mut p);
    let _ = press(&mut p, ch("y"), &c);
    assert_eq!(
        take(&mut p, "/b/1"),
        vec![json!({"response": 0, "allow": true, "remember": false})]
    );
    let _ = p.update(Message::Closed, &c);
    let _ = ask(&mut p, "/b/2", &json!({"kind": "background"}), &c);
    let _ = press(&mut p, ch("n"), &c);
    assert_eq!(
        take(&mut p, "/b/2"),
        vec![json!({"response": 0, "allow": false, "remember": true})]
    );
}

#[test]
fn a_closed_question_answers_nothing() {
    let c = ctx();
    let mut p = Portal::default();
    let _ = ask(&mut p, "/c/1", &json!({"kind": "background"}), &c);
    let _ = p.portal_close("/c/1", &c);
    let _ = press(&mut p, ch("y"), &c);
    assert!(take(&mut p, "/c/1").is_empty());
    // a question it can't read is answered 2 at once
    let _ = ask(&mut p, "/c/2", &json!({"kind": "screencast"}), &c);
    assert_eq!(take(&mut p, "/c/2"), vec![json!({"response": 2})]);
}

#[test]
fn wallpaper_places_and_destination() {
    let c = ctx();
    let mut p = Portal::default();
    let _ = ask(
        &mut p,
        "/w/1",
        &json!({"kind": "wallpaper", "app_name": "Zen", "path": "/p/a.jpg", "name": "a.jpg", "set_on": "background"}),
        &c,
    );
    let _ = press(&mut p, ch("s"), &c);
    let _ = press(&mut p, ch("d"), &c);
    let Some(Question {
        kind: Kind::Wallpaper(w),
        ..
    }) = &p.shown
    else {
        panic!()
    };
    assert_eq!(w.outputs, vec!["DP-1".to_owned(), "HDMI-A-1".to_owned()]);
    assert_eq!(
        question::wallpaper_answer(w, true),
        json!({"response": 0, "where": "DP-1", "dither": false})
    );
    pause(&mut p);
    let _ = press(&mut p, ch("n"), &c);
    assert_eq!(take(&mut p, "/w/1"), vec![json!({"response": 1})]);

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src/aurora.jpg");
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, b"one").unwrap();
    let walls = dir.path().join("walls");
    std::fs::create_dir_all(&walls).unwrap();
    assert_eq!(destination(&walls, &src), walls.join("aurora.jpg"));
    std::fs::write(walls.join("aurora.jpg"), b"other").unwrap();
    assert_eq!(destination(&walls, &src), walls.join("aurora-2.jpg"));
    std::fs::write(walls.join("aurora-2.jpg"), b"one").unwrap();
    assert_eq!(
        destination(&walls, &src),
        walls.join("aurora-2.jpg"),
        "the same picture again"
    );
}

/// A picture that is missing, isn't one, or is an SVG ended the whole shell.
#[test]
fn a_wallpaper_that_cant_be_read_is_still_asked_about() {
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken.png");
    std::fs::write(&broken, b"nope").unwrap();
    let svg = dir.path().join("a.svg");
    std::fs::write(
        &svg,
        b"<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/>",
    )
    .unwrap();
    let c = ctx();
    for path in [dir.path().join("missing.png"), broken, svg] {
        let mut p = Portal::default();
        let _ = ask(
            &mut p,
            "/w/1",
            &json!({"kind": "wallpaper", "app_name": "Zen", "path": path, "name": "a", "set_on": "background"}),
            &c,
        );
        let key = SurfaceKey {
            panel: "portal",
            key: "main".into(),
            output: None,
        };
        let mut ui = haiiro_iced::testing::Ui::sized(p.view(&key, &c), Size::new(800., 560.));
        // twice: the first look at a picture that can't be read is quiet
        for _ in 0..2 {
            ui.send(&[haiiro_iced::testing::redraw()]);
        }
    }
}

/// The config would name a file the desktop can't read, and the app be told it worked.
#[test]
fn a_wallpaper_that_cant_be_shown_cant_be_set() {
    let c = ctx();
    let mut p = Portal::default();
    let q = json!({"kind": "wallpaper", "app_name": "Zen", "path": "/p/a.png", "name": "a", "set_on": "background"});
    let _ = ask(&mut p, "/w/1", &q, &c);
    for dithered in [false, true] {
        let _ = p.update(Message::Preview("/p/a.png".into(), dithered, None), &c);
    }
    let _ = press(&mut p, ch("y"), &c);
    assert!(!p.busy && p.active);
    // with dithering off the plain one decides, whatever became of the dithered one
    let h = Handle::from_rgba(1, 1, vec![0; 4]);
    let _ = p.update(Message::Dither(false), &c);
    let _ = p.update(Message::Preview("/p/a.png".into(), true, Some(h)), &c);
    let _ = press(&mut p, ch("y"), &c);
    assert!(!p.busy && p.active);
    let _ = press(&mut p, ch("n"), &c);
    assert_eq!(take(&mut p, "/w/1"), vec![json!({"response": 1})]);
}

/// A preview goes to the picture it was read from, and the one that isn't there stays empty.
#[test]
fn wallpaper_previews_belong_to_their_picture() {
    let c = ctx();
    let mut p = Portal::default();
    let q = |path: &str| json!({"kind": "wallpaper", "app_name": "Zen", "path": path, "name": "a", "set_on": "background"});
    let _ = ask(&mut p, "/w/1", &q("/p/a.png"), &c);
    let h = Handle::from_rgba(1, 1, vec![0; 4]);
    let read = |p: &Portal| match &p.shown.as_ref().unwrap().kind {
        Kind::Wallpaper(w) => (w.plain.clone(), w.dithered.clone()),
        _ => panic!(),
    };
    let _ = p.update(Message::Preview("/p/old.png".into(), false, Some(h.clone())), &c);
    assert_eq!(read(&p), (None, None));
    let _ = p.update(Message::Preview("/p/a.png".into(), false, Some(h.clone())), &c);
    let _ = p.update(Message::Preview("/p/a.png".into(), true, None), &c);
    assert_eq!(read(&p), (Some(Some(h)), Some(None)));
}

/// X2 #1: an answer right after the dialog shows does nothing; keys held from before never
/// answer until released; refusing stays live.
#[test]
fn answers_wait_for_the_arm() {
    let c = ctx();
    let mut p = Portal::default();
    let q = json!({"kind": "background", "app_name": "Fox", "comment": ""});
    let _ = p.portal_ask("/k/1", &q, &c);
    let y = Physical::Code(Code::KeyY);
    let y_down = |repeat| Message::Key(Key::Character("y".into()), Modifiers::empty(), false, y, repeat);
    let _ = p.update(y_down(false), &c);
    let _ = p.update(Message::Yes, &c);
    assert!(
        take(&mut p, "/k/1").is_empty(),
        "a key or click at once answers nothing"
    );
    p.arm.backdate();
    p.seen = true;
    let _ = p.update(y_down(true), &c);
    assert!(
        take(&mut p, "/k/1").is_empty(),
        "the key held since then still answers nothing"
    );
    let _ = p.update(Message::KeyUp(y), &c);
    pause(&mut p);
    let _ = p.update(y_down(false), &c);
    assert_eq!(
        take(&mut p, "/k/1").len(),
        1,
        "a fresh press after the delay answers"
    );
    // The next question while the key is still down: the toolkit's own repeats say they aren't.
    let _ = ask(&mut p, "/k/1b", &q, &c);
    let _ = p.update(y_down(false), &c);
    assert!(take(&mut p, "/k/1b").is_empty(), "one press answers one question");
    let _ = p.update(Message::KeyUp(y), &c);
    pause(&mut p);
    let _ = p.update(y_down(false), &c);
    assert_eq!(take(&mut p, "/k/1b").len(), 1);
    let _ = p.update(Message::KeyUp(y), &c);
    let _ = p.update(Message::Closed, &c);

    // Enter in the open-with dialog, and the button, wait too; Esc does not
    let _ = p.portal_ask("/k/2", &json!({"kind": "app_chooser", "apps": [{"id": "a"}]}), &c);
    let _ = press(&mut p, named(Named::Enter, Modifiers::empty()), &c);
    let _ = p.update(Message::Yes, &c);
    assert!(take(&mut p, "/k/2").is_empty());
    let _ = press(&mut p, named(Named::Escape, Modifiers::empty()), &c);
    assert_eq!(take(&mut p, "/k/2"), vec![json!({"response": 1})]);
}

#[test]
fn remote_desktop_gives_less_by_key_and_waits_for_the_arm() {
    let c = ctx();
    let mut p = Portal::default();
    let q = json!({"kind": "remote_desktop", "app_name": "RustDesk", "keyboard": true, "pointer": true,
        "touch": false, "clipboard": true, "screen": true, "outputs": ["DP-1", "HDMI-A-1"], "persist": 2});
    // the instant it maps, y answers nothing (X2 #1)
    let _ = p.portal_ask("/rd/1", &q, &c);
    let _ = press(&mut p, ch("y"), &c);
    assert!(take(&mut p, "/rd/1").is_empty(), "too soon to allow");
    assert_eq!(p.shown.as_ref().unwrap().title(), "remote: rustdesk asks");
    let _ = p.update(Message::KeyUp(ANY), &c);
    p.arm.backdate();
    p.seen = true;
    // j to the pointer, space unticks it; s picks the other screen; r remembers
    let _ = press(&mut p, ch("j"), &c);
    let _ = press(&mut p, named(Named::Space, Modifiers::empty()), &c);
    let _ = press(&mut p, ch("s"), &c);
    pause(&mut p);
    let _ = press(&mut p, ch("r"), &c);
    pause(&mut p);
    let _ = press(&mut p, ch("y"), &c);
    assert_eq!(
        take(&mut p, "/rd/1"),
        vec![
            json!({"response": 0, "keyboard": true, "pointer": false, "touch": false,
                    "clipboard": false, "output": "HDMI-A-1", "remember": true})
        ]
    );

    let _ = p.update(Message::Closed, &c);
    let _ = ask(&mut p, "/rd/2", &q, &c);
    let _ = press(&mut p, ch("n"), &c);
    assert_eq!(take(&mut p, "/rd/2"), vec![json!({"response": 1})]);
}

#[test]
fn input_capture_allows_once_armed() {
    let c = ctx();
    let mut p = Portal::default();
    let q = json!({"kind": "input_capture", "app_name": "Deskflow", "keyboard": true, "pointer": true,
        "outputs": [{"name": "DP-1", "x": 0, "y": 0, "width": 1920, "height": 1080}]});
    let _ = p.portal_ask("/ic/1", &q, &c);
    let _ = press(&mut p, named(Named::Enter, Modifiers::empty()), &c);
    let _ = press(&mut p, ch("y"), &c);
    assert!(take(&mut p, "/ic/1").is_empty(), "too soon");
    let _ = p.update(Message::KeyUp(ANY), &c);
    p.arm.backdate();
    p.seen = true;
    let _ = press(&mut p, ch("y"), &c);
    assert_eq!(take(&mut p, "/ic/1"), vec![json!({"response": 0})]);
    assert_eq!(p.shown.as_ref().unwrap().title(), "input: deskflow asks");
}

#[test]
fn an_app_can_not_hide_behind_its_name() {
    let read = |id: &str, name: &str| {
        let q = json!({"kind": "background", "app_id": id, "app_name": name});
        super::question::Question::read("/q", &q, &[]).unwrap().app
    };
    // A sandboxed app that calls itself Firefox: its id says who it is.
    let app = read("com.example.Thief", "Firefox");
    assert_eq!(
        (app.name.as_str(), app.true_id().as_str()),
        ("firefox", "com.example.Thief")
    );
    // Nothing more to say.
    assert_eq!(read("zen", "Zen").true_id(), "");
    assert_eq!(read("", "").true_id(), "");
    // Nor can the name break out of its line.
    let app = read("a.b", "Fire\u{202e}fox\n is safe");
    assert_eq!(app.name, "firefox is safe");
    assert!(read("a.b", &"x".repeat(900)).name.chars().count() <= 64);
}

/// What is under the screen's edge is not said yes to: the dialog scrolls instead.
#[test]
fn nothing_says_yes_before_the_end_was_shown() {
    let c = ctx();
    for (id, q) in [
        (
            "/s/1",
            json!({"kind": "access", "app_name": "Fox", "title": "use the camera"}),
        ),
        ("/s/2", json!({"kind": "app_chooser", "apps": [{"id": "a"}]})),
        (
            "/s/3",
            json!({"kind": "background", "app_name": "Fox", "comment": ""}),
        ),
    ] {
        let mut p = Portal::default();
        let _ = p.portal_ask(id, &q, &c);
        p.arm.backdate();
        for key in [ch("y"), named(Named::Enter, Modifiers::empty())] {
            let _ = press(&mut p, key, &c);
        }
        pause(&mut p);
        let _ = p.update(Message::Yes, &c);
        assert!(take(&mut p, id).is_empty(), "{id} answered unseen");
        let _ = p.update(Message::Seen(true), &c);
        let _ = p.update(Message::Yes, &c);
        assert_eq!(take(&mut p, id).len(), 1, "{id}");
    }
    // the next question starts unseen again, and ending a program waits like a yes
    let mut p = Portal::default();
    let q = json!({"kind": "background", "app_name": "Fox", "comment": ""});
    let _ = ask(&mut p, "/s/4", &q, &c);
    let _ = ask(&mut p, "/s/5", &q, &c);
    let _ = p.update(Message::Seen(false), &c);
    let _ = p.update(Message::No, &c);
    assert!(take(&mut p, "/s/5").is_empty());
    // refusing and cancelling are always safe
    let _ = press(&mut p, named(Named::Escape, Modifiers::empty()), &c);
    assert_eq!(take(&mut p, "/s/5").len(), 1);
}

/// Two programs ask, and the first takes its question back while a button is held: letting go does
/// nothing to the second one's question, whatever kind either is.
#[test]
fn a_press_answers_only_the_question_it_went_down_on() {
    let mut cfg = Config::default();
    cfg.motion.reduced = true;
    let mut c = Ctx::new(Arc::new(cfg));
    c.outputs = ["DP-1".to_owned(), "HDMI-A-1".to_owned()].into_iter().collect();
    let kinds = [
        json!({"kind": "access", "app_name": "Zen", "title": "Use the camera?",
            "choices": [{"id": "c", "label": "x", "options": [], "default": "false"}]}),
        json!({"kind": "app_chooser", "apps": [{"id": "a"}, {"id": "b"}]}),
        json!({"kind": "shortcuts", "app_name": "OBS", "shortcuts": [{"id": "r", "description": "record"}]}),
        json!({"kind": "background", "app_name": "Fox", "comment": ""}),
        json!({"kind": "wallpaper", "app_name": "Fox", "path": "/p/a.png"}),
        json!({"kind": "remote_desktop", "app_name": "RustDesk", "keyboard": true, "pointer": true,
            "outputs": ["DP-1"], "persist": 2}),
        json!({"kind": "input_capture", "app_name": "Deskflow", "keyboard": true, "pointer": true}),
    ];
    let key = SurfaceKey {
        panel: "portal",
        key: "main".into(),
        output: None,
    };
    let after = |first: &Value, then: &Value| {
        let mut p = Portal::default();
        let _ = ask(&mut p, "/a", first, &c);
        let _ = p.portal_close("/a", &c);
        let _ = ask(&mut p, "/b", then, &c);
        p
    };
    // its own kind, where the buttons are in the same place, and once another
    let pairs = kinds.iter().map(|k| (k, k)).chain([(&kinds[0], &kinds[3])]);
    for (first, then) in pairs {
        let mut one = Portal::default();
        let _ = ask(&mut one, "/a", first, &c);
        let two = after(first, then);
        let said = held(
            Size::new(800., 560.),
            || one.view(&key, &c),
            || two.view(&key, &c),
        );
        assert!(said.len() > 10, "nothing to press on {first}");
        for (was, got) in said {
            assert!(
                got.is_empty(),
                "{first}, then {then}: pressed {was:?}, said {got:?}"
            );
        }
    }
}

/// The dialog stops listening once it is answered, so the answering key's release is never heard.
/// Its widgets see the keyboard come back before any later key is handled, and that ends the hold.
#[test]
fn a_new_press_answers_the_next_question_though_the_release_was_lost() {
    let c = ctx();
    let y = Physical::Code(Code::KeyY);
    let down = || Message::Key(Key::Character("y".into()), Modifiers::empty(), false, y, false);
    let q = json!({"kind": "access", "app_name": "Zen", "title": "Use the camera?"});
    let surface = SurfaceKey {
        panel: "portal",
        key: "main".into(),
        output: None,
    };
    let comes_back = |p: &Portal| {
        let focused = iced::Event::Window(iced::window::Event::Focused);
        let mut ui = Ui::sized(p.view(&surface, &c), Size::new(800., 560.));
        ui.send(std::slice::from_ref(&focused));
    };
    let mut p = Portal::default();
    let _ = ask(&mut p, "/a/1", &q, &c);
    let _ = p.update(down(), &c);
    assert_eq!(take(&mut p, "/a/1").len(), 1);

    let _ = ask(&mut p, "/a/2", &q, &c);
    comes_back(&p);
    let _ = p.update(down(), &c);
    assert_eq!(take(&mut p, "/a/2").len(), 1, "a new press answers at once");

    let _ = p.portal_ask("/a/3", &q, &c);
    p.seen = true;
    comes_back(&p);
    // down before the dialog is ready, and still down once it is
    let _ = p.update(down(), &c);
    p.arm.backdate();
    let _ = p.update(down(), &c);
    assert!(take(&mut p, "/a/3").is_empty(), "a held key never answers");
}

/// A question can come up in the middle of a sentence. Nothing in the line answers it, its Enter
/// included, nor makes the answer last.
#[test]
fn typing_on_answers_nothing() {
    let c = ctx();
    let kinds = [
        json!({"kind": "access", "app_name": "Zen", "title": "Use the camera?"}),
        json!({"kind": "app_chooser", "apps": [{"id": "a"}, {"id": "b"}]}),
        json!({"kind": "shortcuts", "app_name": "OBS", "shortcuts": [{"id": "r", "description": "record"}]}),
        json!({"kind": "background", "app_name": "Fox", "comment": ""}),
        json!({"kind": "wallpaper", "app_name": "Fox", "path": "/p/a.png"}),
        json!({"kind": "remote_desktop", "app_name": "RustDesk", "keyboard": true, "pointer": true,
            "outputs": ["DP-1"], "persist": 2}),
        json!({"kind": "input_capture", "app_name": "Deskflow", "keyboard": true, "pointer": true}),
    ];
    let lasts = |p: &Portal| match &p.shown.as_ref().unwrap().kind {
        Kind::Chooser(c) => c.always,
        Kind::Background(b) => b.remember,
        Kind::Remote(r) => r.remember,
        _ => false,
    };
    for q in &kinds {
        let mut p = Portal::default();
        let _ = p.portal_ask("/t/1", q, &c);
        let _ = p.update(Message::Drawn, &c);
        let _ = p.update(Message::Seen(true), &c);
        let before = lasts(&p);
        for (key, code) in crate::core::arm::line() {
            p.arm.age(Duration::from_millis(200));
            let what = format!("{key:?} on {q}");
            let _ = p.update(Message::Key(key, Modifiers::empty(), false, code, false), &c);
            let _ = p.update(Message::KeyUp(code), &c);
            assert!(p.active && !p.busy && p.sent.is_empty(), "{what} answered");
            assert_eq!(lasts(&p), before, "{what} changed how long it lasts");
        }
        let _ = p.update(Message::Yes, &c);
        assert!(p.active && !p.busy, "a button right after the line, on {q}");
        // a pause, and the same key is an answer
        p.arm.age(Duration::from_millis(1100));
        // the line's Enter listens for a shortcut's keys
        if matches!(p.shown.as_ref().unwrap().kind, Kind::Shortcuts(_)) {
            let _ = press(&mut p, named(Named::Escape, Modifiers::empty()), &c);
        }
        let _ = press(&mut p, ch("y"), &c);
        assert!(!p.active || p.busy, "y after a pause, on {q}");
    }
}

/// Nobody can know whether somebody was typing before the dialog had the keyboard.
#[test]
fn a_key_waits_a_second_from_the_first_frame_and_arrows_dont_count_as_typing() {
    let c = ctx();
    let mut p = Portal::default();
    let q = json!({"kind": "app_chooser", "apps": [{"id": "a"}, {"id": "b"}]});
    let enter = || named(Named::Enter, Modifiers::empty());
    let _ = p.portal_ask("/t/2", &q, &c);
    let _ = p.update(Message::Drawn, &c);
    let _ = p.update(Message::Seen(true), &c);
    p.arm.age(Duration::from_millis(700));
    let _ = press(&mut p, enter(), &c);
    assert!(p.active, "the end of a line after a short stop");
    p.arm.age(Duration::from_millis(1100));
    let _ = press(&mut p, named(Named::ArrowDown, Modifiers::empty()), &c);
    let _ = press(&mut p, enter(), &c);
    assert_eq!(take(&mut p, "/t/2")[0]["choice"], "b");
}

/// "close it" ends a program, so a typed n waits like a yes.
#[test]
fn closing_a_program_waits_like_a_yes() {
    let c = ctx();
    let mut p = Portal::default();
    let q = json!({"kind": "background", "app_name": "Fox", "comment": ""});
    let _ = p.portal_ask("/t/3", &q, &c);
    let _ = p.update(Message::Drawn, &c);
    let _ = p.update(Message::Seen(true), &c);
    let _ = press(&mut p, ch("n"), &c);
    assert!(p.active, "closed by the first key");
    p.arm.age(Duration::from_millis(1100));
    let _ = press(&mut p, ch("n"), &c);
    assert!(!p.active);
}

/// Everything a program writes stays a line of its own, in every kind of question.
#[test]
fn a_programs_words_cannot_rearrange_the_dialog() {
    let bad = format!("\u{202e}one{}two", "\n".repeat(300));
    let long = "x".repeat(5000);
    let kinds = |w: &str| {
        [
            json!({"kind": "access", "app_name": w, "title": w, "subtitle": w, "body": w,
                "grant_label": w, "deny_label": w,
                "choices": [{"id": "c", "label": w, "options": [{"id": "o", "label": w}], "default": "o"}]}),
            json!({"kind": "app_chooser", "app_name": w, "filename": w, "uri": w, "content_type": w,
                "apps": [{"id": "a", "name": w, "comment": w}]}),
            json!({"kind": "shortcuts", "app_name": w,
                "shortcuts": [{"id": "r", "description": w, "asked": w, "error": w}]}),
            json!({"kind": "background", "app_name": w, "comment": w}),
            json!({"kind": "wallpaper", "app_name": w, "path": "/p/a.png", "name": w}),
        ]
    };
    let shown = |q: &Value| {
        let q = question::Question::read("/w/1", q, &[]).unwrap();
        let mut all = vec![q.title(), q.app.name.clone()];
        match q.kind {
            Kind::Access(a) => {
                all.extend([a.title, a.subtitle, a.body, a.grant, a.deny]);
                for c in a.choices {
                    all.push(c.label);
                    all.extend(c.options.into_iter().map(|(_, l)| l));
                }
            }
            Kind::Chooser(c) => {
                all.extend([c.filename, c.uri, c.link, c.content_type]);
                for a in c.apps {
                    all.extend([a.name, a.comment]);
                }
            }
            Kind::Shortcuts(s) => {
                for r in s.rows {
                    all.extend([r.description, r.asked, r.error]);
                }
            }
            Kind::Background(b) => all.push(b.comment),
            Kind::Wallpaper(w) => all.push(w.name),
            _ => {}
        }
        all
    };
    for q in kinds(&bad) {
        for w in shown(&q) {
            assert!(!w.contains(['\n', '\u{202e}']), "{w:?} on {}", q["kind"]);
        }
    }
    for q in kinds(&long) {
        for w in shown(&q) {
            assert!(w.chars().count() <= 1000, "{} on {}", w.len(), q["kind"]);
        }
    }
}

/// What stands before an `@` is not where a link goes.
#[test]
fn a_link_is_named_by_its_host() {
    let title = |uri: &str| {
        question::Question::read("/w/1", &json!({"kind": "app_chooser", "uri": uri}), &[])
            .unwrap()
            .title()
    };
    assert_eq!(
        title(&format!(
            "https://bank.example{}@thief.example/login",
            "a".repeat(300)
        )),
        "open: thief.example"
    );
    assert_eq!(
        title("https://thief.example\\@bank.example/"),
        "open: thief.example"
    );
    assert_eq!(title("https://a.example?x@bank.example"), "open: a.example");
    // as a browser reads them
    for uri in [
        "https:/bank.example@evil.example/",
        "https:\\\\evil.example\\@bank.example",
        "https:evil.example",
        "ht\ntps://evil.example/",
        " HTTPS://u:p@EVIL.example:8443/https://bank.example",
    ] {
        assert_eq!(title(uri), "open: evil.example", "{uri}");
    }
    assert_eq!(title("https://b\u{e4}nk.example/"), "open: xn--bnk-qla.example");
    assert_eq!(title("https://[::1]/"), "open: [::1]");
}

/// Where there is no site, or none that is sure, none is named.
#[test]
fn a_link_without_a_sure_host_names_none() {
    for (uri, title, unsure) in [
        (
            "javascript:alert(1)//https://bank.example",
            "open: a javascript link",
            false,
        ),
        ("mailto:me@a.example", "open: a mailto link", false),
        ("steam://bank.example/run", "open: a steam link", false),
        ("https://bank.example:x@/", "open: a link", true),
        ("https://bank example/", "open: a link", true),
        ("bank.example", "open: a link", true),
    ] {
        let q = json!({"kind": "app_chooser", "uri": uri, "content_type": "x-scheme-handler/x"});
        let q = question::Question::read("/w/1", &q, &[]).unwrap();
        assert_eq!(q.title(), title, "{uri}");
        let Kind::Chooser(c) = &q.kind else { panic!() };
        assert_eq!(c.unsure, unsure, "{uri}");
        assert_eq!(c.uri, uri, "the address is shown with it");
    }
}

/// A yes went to the marked app; when that one goes, the person looks again.
#[test]
fn a_list_that_loses_the_marked_app_waits_again() {
    let c = ctx();
    let mut p = Portal::default();
    let _ = ask(
        &mut p,
        "/o/9",
        &json!({"kind": "app_chooser", "apps": [{"id": "a"}, {"id": "b"}]}),
        &c,
    );
    let _ = p.portal_update("/o/9", &json!({"apps": [{"id": "b"}]}), &c);
    let _ = p.update(Message::Yes, &c);
    assert!(take(&mut p, "/o/9").is_empty(), "b was not what was marked");
    p.arm.backdate();
    let _ = p.update(Message::Yes, &c);
    assert_eq!(take(&mut p, "/o/9")[0]["choice"], "b");
}

/// The end of one question's work says nothing about the next one's.
#[test]
fn late_work_does_not_free_the_next_question() {
    let c = ctx();
    let q = json!({"kind": "wallpaper", "app_name": "Fox", "path": "/p/a.png"});
    let mut p = Portal::default();
    let _ = ask(&mut p, "/wp/1", &q, &c);
    let _ = p.update(Message::Yes, &c);
    let job = p.job.clone().expect("its work");
    let _ = p.portal_close("/wp/1", &c);
    assert!(job.is_aborted(), "nobody waits for it any more");
    let _ = ask(&mut p, "/wp/2", &q, &c);
    let _ = p.update(Message::Yes, &c);
    assert!(p.busy);
    let _ = p.update(Message::Applied("/wp/1".into(), Ok(())), &c);
    assert!(p.busy && p.active, "its own work still runs");
}

/// Behind the lock screen it isn't seen, so its wait starts at the unlock.
#[test]
fn a_question_behind_the_lock_waits_to_be_seen() {
    let c = ctx();
    let mut locked = ctx();
    locked.locking = true;
    let y = || ch("y");
    let mut p = Portal::default();
    let q = json!({"kind": "access", "app_name": "Zen", "title": "Use the camera?"});
    let _ = ask(&mut p, "/l/1", &q, &c);
    let _ = p.event(&Event::Outputs, &locked);
    assert!(p.surfaces(&locked).is_empty());
    assert_eq!(p.surfaces(&c).len(), 1, "unlocked");
    let _ = press(&mut p, y(), &c);
    assert!(p.active, "it isn't back on screen yet");
    let _ = p.update(Message::Drawn, &c);
    let _ = p.update(Message::Seen(true), &c);
    let _ = press(&mut p, y(), &c);
    assert!(p.active, "it has only just come back");
    pause(&mut p);
    let _ = press(&mut p, y(), &c);
    assert_eq!(take(&mut p, "/l/1").len(), 1);

    // over while the session was locked: nothing is left to draw
    let _ = ask(&mut p, "/l/2", &q, &c);
    let _ = p.portal_close("/l/2", &locked);
    let _ = p.event(&Event::Outputs, &locked);
    assert!(p.surfaces(&c).is_empty());
}

/// Up, Up, Enter was meant for a terminal and opens no file.
#[test]
fn recalling_a_command_opens_nothing() {
    let c = ctx();
    let mut p = Portal::default();
    let q = json!({"kind": "app_chooser", "apps": [{"id": "a"}, {"id": "b"}]});
    let _ = p.portal_ask("/t/4", &q, &c);
    let _ = p.update(Message::Drawn, &c);
    let _ = p.update(Message::Seen(true), &c);
    for (wait, key, code) in crate::core::arm::recall() {
        p.arm.age(wait);
        let _ = p.update(Message::Key(key, Modifiers::empty(), false, code, false), &c);
        let _ = p.update(Message::KeyUp(code), &c);
    }
    let _ = press(&mut p, named(Named::Enter, Modifiers::empty()), &c);
    assert!(p.active && p.sent.is_empty());
}
