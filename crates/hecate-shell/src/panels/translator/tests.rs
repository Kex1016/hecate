use std::sync::Arc;

use super::*;
use crate::config::Config;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn shot() -> Box<Capture> {
    Box::new(Capture {
        output: "DP-1".into(),
        path: "/nonexistent.png".into(),
        handle: image::Handle::from_rgba(2, 2, vec![0; 16]),
        px_width: 2,
        px_height: 2,
        content: vec![],
    })
}

fn para(text: &str) -> Paragraph {
    Paragraph {
        text: text.into(),
        at: ocr::Px {
            x: 0.,
            y: 0.,
            w: 1.,
            h: 1.,
        },
        background: "#ffffff".into(),
        ink: "#000000".into(),
    }
}

#[test]
fn shows_only_after_the_capture_and_ends_on_escape() {
    let c = ctx();
    let mut t = Translator::default();
    let _ = t.shortcut("screenTranslate", true, &c);
    assert_eq!(t.phase, Phase::Capturing);
    // not mapped while the screen is captured, so it isn't in the picture
    assert!(t.surfaces(&c).is_empty());
    // a second press while it runs changes nothing
    let run = t.run;
    let _ = t.shortcut("screenTranslate", true, &c);
    assert_eq!(t.run, run);
    let _ = t.update(Message::Captured(Some(shot()), 1.), &c);
    assert_eq!(t.phase, Phase::Reading);
    assert_eq!(t.surfaces(&c).len(), 1);
    let _ = t.update(Message::Read(run, Ok(vec![para("Hallo"), para("Welt")])), &c);
    assert_eq!(t.phase, Phase::Translating);
    let _ = t.update(Message::Translated(run, vec![Some("Hello".into()), None]), &c);
    assert_eq!(t.phase, Phase::Done);
    let _ = t.update(Message::Key(Key::Named(Named::Escape)), &c);
    assert_eq!(t.phase, Phase::Idle);
    assert!(!t.open);
    let _ = t.update(Message::Closed, &c);
    assert!(t.surfaces(&c).is_empty());
}

#[test]
fn a_failed_capture_or_read_says_so() {
    let c = ctx();
    let mut t = Translator::default();
    let _ = t.update(Message::Key(Key::Named(Named::Escape)), &c);
    let _ = t.ipc(
        &crate::ipc::Call::new("screenTranslator", "translate", &[])
            .check()
            .unwrap(),
        &c,
    );
    let _ = t.update(Message::Captured(None, 1.), &c);
    assert_eq!(t.phase, Phase::Idle);
    let _ = t.shortcut("screenTranslate", true, &c);
    let _ = t.update(Message::Captured(Some(shot()), 1.), &c);
    let _ = t.update(Message::Read(t.run, Err("no hecate-ocr".into())), &c);
    assert_eq!(t.phase, Phase::Failed);
    assert_eq!(t.status().2, "no hecate-ocr");
    // an answer from an old run is ignored
    let _ = t.update(Message::Key(Key::Named(Named::Escape)), &c);
    let _ = t.shortcut("screenTranslate", true, &c);
    let _ = t.update(Message::Captured(Some(shot()), 1.), &c);
    let _ = t.update(Message::Read(t.run - 1, Ok(vec![])), &c);
    assert_eq!(t.phase, Phase::Reading);
}

#[test]
fn nothing_translated_is_a_failure() {
    let c = ctx();
    let mut t = Translator::default();
    let _ = t.shortcut("screenTranslate", true, &c);
    let _ = t.update(Message::Captured(Some(shot()), 1.), &c);
    let _ = t.update(Message::Read(t.run, Ok(vec![para("Hallo")])), &c);
    let _ = t.update(Message::Translated(t.run, vec![None]), &c);
    assert_eq!(t.phase, Phase::Failed);
}

#[test]
fn zoom_keeps_the_point_under_the_cursor() {
    let c = ctx();
    let mut t = Translator {
        scale: 1.,
        ..Translator::default()
    };
    let _ = t.update(Message::Move(Point::new(100., 50.)), &c);
    let _ = t.update(Message::Scroll(ScrollDelta::Lines { x: 0., y: 1. }), &c);
    assert!((t.scale - 1.1).abs() < 1e-6);
    assert!((t.offset.0 - (100. - 110.)).abs() < 1e-3);
    // drag moves the picture
    let _ = t.update(Message::Press, &c);
    let _ = t.update(Message::Move(Point::new(110., 60.)), &c);
    let _ = t.update(Message::Release, &c);
    assert!((t.offset.0 - 0.).abs() < 1e-3);
}

#[test]
fn the_bind_calls_this_shortcut() {
    let binds = include_str!("../../../../../nix/shell-binds.nix");
    assert!(binds.contains(r#""Mod+Ctrl+Shift+T" = trigger "screenTranslate";"#));
}
