use std::sync::Arc;

use haiiro_iced::iced::Point;
use haiiro_iced::iced::keyboard::{Key, key::Named};

use super::*;
use crate::config::Config;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn shot(output: &str) -> Shot {
    Shot {
        output: output.into(),
        path: "/nonexistent/region-test.png".into(),
        handle: image::Handle::from_rgba(1, 1, vec![0, 0, 0, 255]),
        x: 0.,
        y: 0.,
        width: 1920.,
        height: 1080.,
        unit: 1.,
        scale: 1.,
        offers: vec![
            Offer {
                rect: Rect::new(100., 100., 800., 600.),
                kind: Kind::Window,
                label: "kitty: ~".into(),
            },
            Offer {
                rect: Rect::new(200., 200., 300., 200.),
                kind: Kind::Content,
                label: "picture".into(),
            },
        ],
    }
}

fn open(r: &mut Region, action: Action) {
    r.open = true;
    r.action = action;
    r.copy = true;
    r.shots = vec![shot("DP-1")];
}

#[test]
fn tab_walks_the_modes_and_record_drops_free() {
    let mut r = Region::default();
    open(&mut r, Action::Copy);
    r.target = Target::Free;
    let _ = r.update(Message::Key(Key::Named(Named::Tab), Default::default()), &ctx());
    assert_eq!(r.action, Action::Ocr);
    let shift = haiiro_iced::iced::keyboard::Modifiers::SHIFT;
    let _ = r.update(Message::Key(Key::Named(Named::Tab), shift), &ctx());
    let _ = r.update(Message::Key(Key::Named(Named::Tab), shift), &ctx());
    assert_eq!(r.action, Action::Pick);
    let _ = r.update(Message::Mode(Action::Record), &ctx());
    assert_eq!(r.target, Target::Region);
}

#[test]
fn pictures_win_over_windows() {
    let mut r = Region::default();
    open(&mut r, Action::Copy);
    assert_eq!(
        r.targeted("DP-1", Point::new(250., 250.)).unwrap().kind,
        Kind::Content
    );
    assert_eq!(
        r.targeted("DP-1", Point::new(150., 150.)).unwrap().kind,
        Kind::Window
    );
    assert!(r.targeted("DP-1", Point::new(1500., 1000.)).is_none());
    r.target = Target::Screen;
    assert_eq!(
        r.targeted("DP-1", Point::new(250., 250.)).unwrap().kind,
        Kind::Window
    );
}

#[test]
fn drag_selects_and_esc_closes() {
    let mut r = Region::default();
    open(&mut r, Action::Copy);
    let _ = r.update(Message::Move("DP-1".into(), Point::new(10., 20.)), &ctx());
    let _ = r.update(Message::Press("DP-1".into(), false), &ctx());
    let _ = r.update(Message::Move("DP-1".into(), Point::new(110., 70.)), &ctx());
    assert_eq!(r.selection("DP-1"), Some(Rect::new(10., 20., 100., 50.)));
    assert!(r.dragged_away());
    let _ = r.update(
        Message::Key(Key::Named(Named::Escape), Default::default()),
        &ctx(),
    );
    assert!(!r.open && r.shots.is_empty());
    assert!(r.surfaces(&ctx()).is_empty());
}

#[test]
fn copy_and_save_keep_one_on() {
    let mut r = Region::default();
    open(&mut r, Action::Copy);
    let _ = r.update(Message::Copy, &ctx());
    assert!(r.copy, "copy stays on while save is off");
    let _ = r.update(Message::Save, &ctx());
    let _ = r.update(Message::Copy, &ctx());
    assert!(!r.copy && r.save);
    let _ = r.update(Message::Save, &ctx());
    assert!(r.save);
}

#[test]
fn toasts() {
    let mut r = Region::default();
    let _ = r.update(
        Message::Done(Action::Pick, true, "nope".into(), String::new()),
        &ctx(),
    );
    assert_eq!(r.toast.as_ref().unwrap().label, "pick: failed");
    let _ = r.update(
        Message::Done(Action::Ocr, true, " \n".into(), String::new()),
        &ctx(),
    );
    assert_eq!(r.toast.as_ref().unwrap().label, "ocr: nothing");
    let serial = r.toast.as_ref().unwrap().serial;
    let _ = r.update(Message::ToastHide(serial), &ctx());
    let _ = r.update(Message::ToastClosed, &ctx());
    assert!(r.toast.is_none());
    assert_eq!(view::clock(42), "00:42");
    assert_eq!(view::clock(3725), "01:02:05");
}

#[test]
fn descriptions() {
    assert_eq!(
        description(Action::Pick, Target::Screen),
        "click a pixel to copy its colour"
    );
    assert_eq!(description(Action::Copy, Target::Free), "draw around it");
    assert_eq!(Action::RecordWithSound.note(), "stop it from the rec window");
}

fn portal(r: &mut Region, id: &str, path: &str) {
    open(r, Action::Copy);
    r.portal = PortalShot::from_question(id, &serde_json::json!({ "path": path, "app_name": "zen" }));
    r.arm.start();
}

#[test]
fn a_portal_board_hands_nothing_over_at_once() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    let mut r = Region::default();
    let c = ctx();
    portal(&mut r, "region-portal-arm", "/tmp/never.png");
    r.shots = vec![shot("headless-1")];
    let enter = Physical::Code(Code::Enter);
    let _ = r.update(
        Message::KeyDown(Key::Named(Named::Enter), Default::default(), enter, false),
        &c,
    );
    assert!(r.open && r.portal.is_some(), "Enter at once does nothing");
    let s = r.shots[0].clone();
    let _ = r.snip(&s, Rect::new(0., 0., 10., 10.), false, &c);
    assert!(r.open && r.portal.is_some(), "nor a drag");
    r.arm.backdate();
    let _ = r.update(
        Message::KeyDown(Key::Named(Named::Enter), Default::default(), enter, true),
        &c,
    );
    assert!(r.portal.is_some(), "the Enter held since it opened neither");
    let _ = r.update(Message::Key(Key::Named(Named::Escape), Default::default()), &c);
    assert_eq!(
        crate::core::portal::take_answer("region-portal-arm"),
        Some(serde_json::json!({ "response": 1 }))
    );
}

#[test]
fn a_portal_screenshot_needs_a_path() {
    assert!(PortalShot::from_question("x", &serde_json::json!({ "app_name": "zen" })).is_none());
    // An app picks its own name, not its id.
    let p = PortalShot::from_question(
        "x",
        &serde_json::json!({ "path": "/tmp/a.png", "app_name": "Fire\u{202e}fox", "app_id": "com.example.Thief" }),
    )
    .unwrap();
    assert_eq!(p.app_id, "com.example.Thief");
    assert!(!p.app.contains('\u{202e}'), "{}", p.app);
    let p = PortalShot::from_question(
        "x",
        &serde_json::json!({ "path": "/tmp/a.png", "app_name": "Zen", "app_id": "zen" }),
    )
    .unwrap();
    assert_eq!(p.app_id, "");
    let p = PortalShot::from_question("x", &serde_json::json!({ "path": "/tmp/a.png" })).unwrap();
    assert_eq!(p.app, "an app");
}

#[test]
fn escape_refuses_a_portal_screenshot_and_modes_stay_put() {
    let mut r = Region::default();
    let c = ctx();
    portal(&mut r, "region-portal-esc", "/tmp/never.png");
    r.step_mode(1);
    let _ = r.update(Message::Mode(Action::Ocr), &c);
    let _ = r.update(Message::Edit, &c);
    assert_eq!(r.action, Action::Copy);
    let _ = r.update(Message::Key(Key::Named(Named::Escape), Default::default()), &c);
    assert!(!r.open);
    assert_eq!(
        crate::core::portal::take_answer("region-portal-esc"),
        Some(serde_json::json!({ "response": 1 }))
    );
}

#[test]
fn a_closed_portal_question_gets_no_answer() {
    let mut r = Region::default();
    let c = ctx();
    portal(&mut r, "region-portal-close", "/tmp/never.png");
    let _ = r.portal_close("region-portal-close", &c);
    assert!(!r.open && r.portal.is_none());
    assert_eq!(crate::core::portal::take_answer("region-portal-close"), None);
}

#[test]
fn crop_to_writes_the_region() {
    let dir = std::env::temp_dir().join(format!("region-crop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let from = dir.join("cap.png");
    ::image::RgbaImage::from_pixel(40, 30, ::image::Rgba([1, 2, 3, 255]))
        .save(&from)
        .unwrap();
    let to = dir.join("out.png");
    crop_to(
        from.to_str().unwrap(),
        &Rect::new(10., 5., 100., 10.),
        to.to_str().unwrap(),
    )
    .unwrap();
    let out = ::image::open(&to).unwrap();
    assert_eq!((out.width(), out.height()), (30, 10));
    assert!(
        crop_to(
            from.to_str().unwrap(),
            &Rect::new(50., 5., 10., 10.),
            to.to_str().unwrap()
        )
        .is_err()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn larger_text_takes_what_was_selected() {
    // a 1920×1080 screen at (1920, 0), with the board at two units to one
    let shot = Shot::frozen(
        "DP-1".into(),
        "/nonexistent".into(),
        image::Handle::from_rgba(1, 1, vec![0, 0, 0, 255]),
        (1920, 0, 1920, 1080),
        1920,
        2.,
    );
    assert_eq!((shot.width, shot.height, shot.scale), (960., 540., 2.));
    // a drag over (100, 1000)..(700, 700) on the screen, in the board's units
    let selection = Rect::new(50., 350., 300., 150.);
    assert_eq!(selection.scaled(shot.scale), Rect::new(100., 700., 600., 300.));
    assert_eq!(shot.global(selection), Rect::new(2020., 700., 600., 300.));
    assert_eq!(shot.on_board(2020, 700, 600, 300), selection);
}

/// The board can come up in the middle of a sentence. Nothing in the line hands a picture over.
#[test]
fn typing_on_hands_nothing_over() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    let mut r = Region::default();
    let c = ctx();
    portal(&mut r, "region-portal-typing", "/tmp/never.png");
    r.pointer = Some(("DP-1".into(), Point::new(10., 10.)));
    let _ = r.update(Message::Drawn, &c);
    for (key, code) in crate::core::arm::line() {
        r.arm.age(Duration::from_millis(200));
        let what = format!("{key:?}");
        let _ = r.update(Message::KeyDown(key, Default::default(), code, false), &c);
        let _ = r.update(Message::KeyUp(code), &c);
        assert!(r.open && r.portal.is_some(), "{what} handed it over");
    }
    // a pause, and the same key is an answer
    r.arm.age(Duration::from_millis(1100));
    let enter = Physical::Code(Code::Enter);
    let _ = r.update(
        Message::KeyDown(Key::Named(Named::Enter), Default::default(), enter, false),
        &c,
    );
    assert!(!r.open && r.portal.is_none());
}

/// Two screens' captures as files, in a folder of the test's own.
fn captured(name: &str, r: &mut Region, action: Action) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("region-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    open(r, action);
    r.shots = ["DP-1", "DP-2"]
        .map(|o| {
            let mut s = shot(o);
            let path = dir.join(format!("{o}.png"));
            std::fs::write(&path, "").unwrap();
            s.path = path.display().to_string();
            s
        })
        .into();
    dir
}

#[test]
fn an_action_leaves_only_the_capture_it_takes() {
    for (action, kept) in [(Action::Ocr, true), (Action::Pick, true), (Action::Record, false)] {
        let mut r = Region::default();
        let dir = captured("taken", &mut r, action);
        let s = r.shots[0].clone();
        let _ = r.snip(&s, Rect::new(0., 0., 10., 10.), false, &ctx());
        let left = (dir.join("DP-1.png").exists(), dir.join("DP-2.png").exists());
        // the next board doesn't spare anything of this one's
        assert!(r.taken.is_none());
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(left, (kept, false), "{action:?}");
    }
}

#[test]
fn search_names_where_the_picture_goes() {
    assert!(Action::Search.note().contains(actions::SEARCH_HOST));
}

#[test]
fn a_portal_board_behind_the_lock_waits_to_be_seen() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    let enter = || {
        let code = Physical::Code(Code::Enter);
        Message::KeyDown(Key::Named(Named::Enter), Default::default(), code, false)
    };
    let mut locked = ctx();
    locked.locking = true;
    let mut r = Region::default();
    portal(&mut r, "region-portal-lock", "/tmp/never.png");
    r.pointer = Some(("DP-1".into(), Point::new(10., 10.)));
    let _ = r.update(Message::Drawn, &ctx());
    r.arm.backdate();
    let _ = r.event(&Event::Outputs, &locked);
    assert!(r.surfaces(&locked).is_empty());
    assert_eq!(r.surfaces(&ctx()).len(), 1, "unlocked");
    let _ = r.update(enter(), &ctx());
    assert!(r.portal.is_some(), "not back on screen yet");
    let _ = r.update(Message::KeyUp(Physical::Code(Code::Enter)), &ctx());
    let _ = r.update(Message::Drawn, &ctx());
    let _ = r.update(enter(), &ctx());
    assert!(r.portal.is_some(), "only just back");
    let _ = r.portal_close("region-portal-lock", &ctx());
}

/// Up, Up, Enter was meant for a terminal. The arrows do nothing here, so they always count.
#[test]
fn recalling_a_command_hands_nothing_over() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    let c = ctx();
    for late in [0, 2000] {
        let mut r = Region::default();
        portal(&mut r, "region-portal-recall", "/tmp/never.png");
        r.pointer = Some(("DP-1".into(), Point::new(10., 10.)));
        let _ = r.update(Message::Drawn, &c);
        r.arm.age(Duration::from_millis(late));
        for (wait, key, code) in crate::core::arm::recall() {
            r.arm.age(wait);
            let _ = r.update(Message::KeyDown(key, Default::default(), code, false), &c);
            let _ = r.update(Message::KeyUp(code), &c);
        }
        let enter = Physical::Code(Code::Enter);
        let _ = r.update(
            Message::KeyDown(Key::Named(Named::Enter), Default::default(), enter, false),
            &c,
        );
        assert!(r.open && r.portal.is_some(), "{late} ms after the first frame");
        let _ = r.portal_close("region-portal-recall", &c);
    }
}
