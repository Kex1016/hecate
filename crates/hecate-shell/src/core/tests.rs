//! The core's lock rules: while the session is locked, only the lock hears the keyboard, and the
//! desktop hides what must not show through it.

use std::sync::Arc;

use futures::StreamExt;
use iced::advanced::subscription::{self as sub, Event as SubEvent};
use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::window;

use super::panel::{Ctx, Erased, Event, Panel};
use super::{LockPhase, Message, hears_keys, key_subscriptions, locking_now};
use crate::config::Config;
use crate::panels::{claude, launcher, lock, polkit, updater};
use crate::services::polkit::{Prompt, Request, State, User};

/// What every listener in `subscription` makes of `event`, as iced would hand it to them: on a
/// lock surface, captured by the lock's key trap.
fn deliver(subscription: iced::Subscription<Message>, event: &iced::Event) -> Vec<Message> {
    let mut out = Vec::new();
    for recipe in sub::into_recipes(subscription) {
        let input = futures::stream::iter([SubEvent::Interaction {
            window: window::Id::unique(),
            event: event.clone(),
            status: iced::event::Status::Captured,
        }])
        .boxed();
        out.extend(futures::executor::block_on(
            recipe.stream(input).collect::<Vec<_>>(),
        ));
    }
    out
}

fn press(key: Key, modifiers: Modifiers) -> iced::Event {
    iced::Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
        location: Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })
}

fn polkit_request() -> polkit::Polkit {
    let mut panel = polkit::Polkit::default();
    panel.state = Arc::new(State {
        request: Some(Request {
            serial: 1,
            action_id: "org.freedesktop.systemd1.manage-units".into(),
            message: "Authentication is required to restart 'sshd.service'.".into(),
            icon_name: String::new(),
            details: Default::default(),
            users: vec![User {
                uid: 1000,
                name: "kex".into(),
            }],
            user: 0,
            prompt: Some(Prompt {
                text: "Password: ".into(),
                echo: false,
            }),
            info: None,
            error: None,
            failures: 0,
        }),
        ..Default::default()
    });
    panel
}

/// The Claude ask (an answer on screen), the launcher in clipboard mode, a polkit request and
/// the updater, all open, and the lock last.
fn open_panels(ctx: &Ctx) -> Vec<Box<dyn Erased>> {
    let mut launcher = launcher::Launcher::default();
    let _ = Panel::event(&mut launcher, &Event::Enabled(true), ctx);
    let _ = Panel::shortcut(&mut launcher, "overviewClipboardToggle", true, ctx);
    vec![
        Box::new(claude::ClaudeAsk::opened()),
        Box::new(launcher),
        Box::new(polkit_request()),
        Box::new(updater::Updater::opened()),
        Box::new(lock::Lock::default()),
    ]
}

/// Ctrl+Enter runs the ask's command, Esc denies polkit and steps the updater back, Delete
/// deletes the launcher's clipboard entry, Backspace on its empty field leaves the mode.
fn keys() -> Vec<(&'static str, iced::Event)> {
    vec![
        (
            "Ctrl+Enter",
            press(Key::Named(key::Named::Enter), Modifiers::CTRL),
        ),
        (
            "Escape",
            press(Key::Named(key::Named::Escape), Modifiers::empty()),
        ),
        (
            "Delete",
            press(Key::Named(key::Named::Delete), Modifiers::empty()),
        ),
        (
            "Backspace",
            press(Key::Named(key::Named::Backspace), Modifiers::empty()),
        ),
    ]
}

/// Which panels (by index) get a message for `event`.
fn reached(subs: Vec<iced::Subscription<Message>>, event: &iced::Event) -> Vec<usize> {
    let mut reached: Vec<usize> = subs
        .into_iter()
        .flat_map(|s| deliver(s, event))
        .filter_map(|m| match m {
            Message::Panel(i, _) => Some(i),
            _ => None,
        })
        .collect();
    reached.sort_unstable();
    reached.dedup();
    reached
}

#[test]
fn unlocked_the_open_panels_hear_their_keys() {
    let ctx = Ctx::new(Arc::new(Config::default()));
    let panels = open_panels(&ctx);
    let enabled = vec![true; panels.len()];
    let subs = || key_subscriptions(&panels, &enabled, &ctx, LockPhase::Idle, None);
    let reached_by = |name: &str| {
        let (_, event) = keys().into_iter().find(|(n, _)| *n == name).unwrap();
        reached(subs(), &event)
    };
    assert!(reached_by("Ctrl+Enter").contains(&0), "the ask hears Ctrl+Enter");
    assert!(reached_by("Delete").contains(&1), "the launcher hears Delete");
    assert!(reached_by("Escape").contains(&2), "polkit hears Esc");
    assert!(reached_by("Escape").contains(&3), "the updater hears Esc");
}

/// R4 #3 and #5: keys typed on the lock screen reach no other panel.
#[test]
fn while_locked_no_panel_but_the_lock_hears_the_keyboard() {
    let ctx = Ctx::new(Arc::new(Config::default()));
    let panels = open_panels(&ctx);
    let enabled = vec![true; panels.len()];
    let owner = Some(panels.len() - 1);
    for phase in [LockPhase::Requested, LockPhase::Locked, LockPhase::Refused] {
        for (name, event) in keys() {
            let subs = key_subscriptions(&panels, &enabled, &ctx, phase, owner);
            let reached = reached(subs, &event);
            assert!(
                reached.iter().all(|&i| Some(i) == owner),
                "{name} while {phase:?} reached panels {reached:?}"
            );
        }
    }
}

#[test]
fn only_the_lock_owner_hears_keys_until_the_unlock() {
    assert!(hears_keys(LockPhase::Idle, None, 3));
    for phase in [LockPhase::Requested, LockPhase::Locked, LockPhase::Refused] {
        assert!(hears_keys(phase, Some(3), 3));
        assert!(!hears_keys(phase, Some(3), 0));
        assert!(!hears_keys(phase, None, 0));
    }
}

/// R4 #16: the desktop hides what must not show through the lock under any locker, not only
/// while this shell holds the lock.
#[test]
fn the_desktop_hides_while_anyone_holds_the_session_lock() {
    use crate::ipc::compositor;
    let mut hecate = compositor::State::default();
    assert!(!locking_now(LockPhase::Idle, &hecate));
    for phase in [LockPhase::Requested, LockPhase::Locked, LockPhase::Refused] {
        assert!(locking_now(phase, &hecate), "{phase:?}");
    }
    // Another locker took the session, or this shell's lock was refused after a crash.
    let event = hecate_ipc::Event::LockChanged { locked: true };
    hecate.apply(&compositor::Update::Event(Box::new(event)));
    assert!(locking_now(LockPhase::Idle, &hecate), "locked by someone else");
    let event = hecate_ipc::Event::LockChanged { locked: false };
    hecate.apply(&compositor::Update::Event(Box::new(event)));
    assert!(!locking_now(LockPhase::Idle, &hecate), "unlocked");
}
