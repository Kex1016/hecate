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
