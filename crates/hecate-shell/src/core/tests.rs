//! The core's lock rules: while the session is locked, only the lock hears the keyboard, and the
//! desktop hides what must not show through it.

use std::sync::Arc;

use futures::StreamExt;
use iced::advanced::subscription::{self as sub, Event as SubEvent};
use iced::keyboard::{self, Key, Location, Modifiers, key};
use iced::window;

use iced_exwlshell::reexport::{KeyboardInteractivity, Layer};

use super::arm::Arm;
use super::panel::{Ctx, Erased, Event, Panel};
use super::surfaces::{On, Surface, SurfaceKey};
use super::{KeyWindows, LockPhase, Message, hears_keys, key_subscriptions, locking_now, services_may_start};
use crate::config::Config;
use crate::panels::{claude, common, devices, launcher, lock, polkit, reliquary, updater};
use crate::services::polkit::{Prompt, Request, State, User};

/// What every listener in `subscription` makes of `event` typed into `window`, as iced would
/// hand it to them: on a lock surface, captured by the lock's key trap.
fn deliver(
    subscription: iced::Subscription<Message>,
    window: window::Id,
    event: &iced::Event,
) -> Vec<Message> {
    deliver_as(subscription, window, event, iced::event::Status::Captured)
}

/// [`deliver`] with the event's status: `Ignored` is a key no widget took (no field focused).
fn deliver_as(
    subscription: iced::Subscription<Message>,
    window: window::Id,
    event: &iced::Event,
    status: iced::event::Status,
) -> Vec<Message> {
    let mut out = Vec::new();
    for recipe in sub::into_recipes(subscription) {
        let input = futures::stream::iter([SubEvent::Interaction {
            window,
            event: event.clone(),
            status,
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

/// The Claude ask (an answer on screen), the launcher, a polkit request and
/// the updater, all open, and the lock last.
fn open_panels(ctx: &Ctx) -> Vec<Box<dyn Erased>> {
    let mut launcher = launcher::Launcher::default();
    let _ = Panel::event(&mut launcher, &Event::Enabled(true), ctx);
    let _ = Panel::shortcut(&mut launcher, "searchToggle", true, ctx);
    let mut history = reliquary::Reliquary::default();
    let _ = Panel::shortcut(&mut history, "overviewClipboardToggle", true, ctx);
    let mut drives = devices::Devices::default();
    let _ = Panel::shortcut(&mut drives, "devicesToggle", true, ctx);
    vec![
        Box::new(claude::ClaudeAsk::opened()),
        Box::new(launcher),
        Box::new(polkit_request()),
        Box::new(updater::Updater::opened()),
        Box::new(history),
        Box::new(drives),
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

/// Which panels (by index) get a message for `event` typed into `window`.
fn reached(subs: Vec<iced::Subscription<Message>>, window: window::Id, event: &iced::Event) -> Vec<usize> {
    let mut reached: Vec<usize> = subs
        .into_iter()
        .flat_map(|s| deliver(s, window, event))
        .filter_map(|m| match m {
            Message::Panel(i, _) => Some(i),
            _ => None,
        })
        .collect();
    reached.sort_unstable();
    reached.dedup();
    reached
}

/// One window per panel, as the core would have opened them.
fn windows_for(panels: &[Box<dyn Erased>]) -> Vec<Vec<window::Id>> {
    panels.iter().map(|_| vec![window::Id::unique()]).collect()
}

/// `windows` as the core shares them with the keyboard listeners.
fn shared(windows: &[Vec<window::Id>]) -> Vec<KeyWindows> {
    windows
        .iter()
        .map(|w| {
            let shared = KeyWindows::default();
            shared.set(w.clone());
            shared
        })
        .collect()
}

#[test]
fn unlocked_the_open_panels_hear_their_keys() {
    let ctx = Ctx::new(Arc::new(Config::default()));
    let panels = open_panels(&ctx);
    let enabled = vec![true; panels.len()];
    let windows = windows_for(&panels);
    let subs = || key_subscriptions(&panels, &enabled, &ctx, LockPhase::Idle, None, &shared(&windows));
    let reached_by = |name: &str, panel: usize| {
        let (_, event) = keys().into_iter().find(|(n, _)| *n == name).unwrap();
        reached(subs(), windows[panel][0], &event)
    };
    assert_eq!(reached_by("Ctrl+Enter", 0), [0], "the ask hears Ctrl+Enter");
    assert_eq!(reached_by("Delete", 1), [1], "the launcher hears Delete");
    assert_eq!(reached_by("Escape", 2), [2], "polkit hears Esc");
    assert_eq!(reached_by("Escape", 3), [3], "the updater hears Esc");
}

/// R5 #1: a key typed into one panel's window reaches no other panel.
#[test]
fn a_key_reaches_only_the_panel_whose_window_it_was_typed_into() {
    let ctx = Ctx::new(Arc::new(Config::default()));
    let panels = open_panels(&ctx);
    let enabled = vec![true; panels.len()];
    let windows = windows_for(&panels);
    for (window, owned) in windows.iter().enumerate() {
        for (name, event) in keys() {
            let subs = key_subscriptions(&panels, &enabled, &ctx, LockPhase::Idle, None, &shared(&windows));
            let reached = reached(subs, owned[0], &event);
            assert!(
                reached.iter().all(|&i| i == window),
                "{name} in panel {window}'s window reached panels {reached:?}"
            );
        }
    }
    // A window nobody owns (closed meanwhile) gives its keys to nobody.
    for (name, event) in keys() {
        let subs = key_subscriptions(&panels, &enabled, &ctx, LockPhase::Idle, None, &shared(&windows));
        let reached = reached(subs, window::Id::unique(), &event);
        assert!(
            reached.is_empty(),
            "{name} in no panel's window reached {reached:?}"
        );
    }
}

/// R5 #1: a polkit password typed before its field has focus (no widget takes the keys) lands
/// in neither the Claude ask's question nor the launcher's search, and its Enter presses
/// nothing there. The same keys typed into the ask do reach it, so the test can fail.
#[test]
fn a_polkit_password_typed_before_its_field_has_focus_stays_in_polkit() {
    let ctx = Ctx::new(Arc::new(Config::default()));
    let panels = open_panels(&ctx);
    let enabled = vec![true; panels.len()];
    let windows = windows_for(&panels);
    let mut typed: Vec<iced::Event> = "hunter2"
        .chars()
        .map(|c| press(Key::Character(c.to_string().into()), Modifiers::empty()))
        .collect();
    typed.push(press(Key::Named(key::Named::Enter), Modifiers::empty()));
    let reached_in = |panel: usize, event: &iced::Event| {
        let mut reached: Vec<usize> =
            key_subscriptions(&panels, &enabled, &ctx, LockPhase::Idle, None, &shared(&windows))
                .into_iter()
                .flat_map(|s| deliver_as(s, windows[panel][0], event, iced::event::Status::Ignored))
                .filter_map(|m| match m {
                    Message::Panel(i, _) => Some(i),
                    _ => None,
                })
                .collect();
        reached.sort_unstable();
        reached.dedup();
        reached
    };
    for event in &typed {
        let reached = reached_in(2, event);
        assert!(
            reached.iter().all(|&i| i == 2),
            "{event:?} in polkit reached {reached:?}"
        );
    }
    assert!(
        reached_in(0, &typed[0]).contains(&0),
        "the ask hears its own stray keys"
    );
    assert!(
        reached_in(1, &typed[0]).contains(&1),
        "the launcher hears its own stray keys"
    );
}

/// R5 #17: a surface that opens (the lock on a second output) leaves the running listeners
/// alone, so keys already on their way arrive, and its own keys are heard at once.
#[test]
fn a_window_opening_keeps_the_key_streams_running() {
    let ctx = Ctx::new(Arc::new(Config::default()));
    let panels = open_panels(&ctx);
    let enabled = vec![true; panels.len()];
    let (first, second) = (window::Id::unique(), window::Id::unique());
    let windows = shared(&panels.iter().map(|_| vec![first]).collect::<Vec<_>>());
    let recipes = || {
        key_subscriptions(&panels, &enabled, &ctx, LockPhase::Idle, None, &windows)
            .into_iter()
            .flat_map(sub::into_recipes)
            .collect::<Vec<_>>()
    };
    let hashes = || {
        recipes()
            .iter()
            .map(|r| {
                let mut hasher = sub::Hasher::default();
                r.hash(&mut hasher);
                std::hash::Hasher::finish(&hasher)
            })
            .collect::<Vec<_>>()
    };
    let before = hashes();
    assert!(!before.is_empty());

    let (_, event) = keys().remove(1);
    let (typed, mut heard): (Vec<_>, Vec<_>) = recipes()
        .into_iter()
        .map(|r| {
            let (tx, rx) = futures::channel::mpsc::unbounded();
            (tx, r.stream(rx.boxed()))
        })
        .unzip();
    let mut heard_from = |window| {
        for tx in &typed {
            tx.unbounded_send(SubEvent::Interaction {
                window,
                event: event.clone(),
                status: iced::event::Status::Captured,
            })
            .unwrap();
        }
        heard
            .iter_mut()
            .filter_map(|s| futures::FutureExt::now_or_never(s.next()))
            .count()
    };
    let on_first = heard_from(first);
    assert!(on_first > 0, "no panel hears Esc");
    assert_eq!(heard_from(second), 0, "nobody owns the second window yet");

    for w in &windows {
        let mut ids = vec![first, second];
        ids.sort_unstable();
        w.set(ids);
    }
    assert_eq!(hashes(), before, "iced would restart the streams");
    assert_eq!(heard_from(second), on_first);

    for w in &windows {
        w.set(vec![second]);
    }
    assert_eq!(heard_from(first), 0, "the first window is gone");
}

/// R4 #3 and #5: keys typed on the lock screen, or into any other window while locked, reach
/// no other panel.
#[test]
fn while_locked_no_panel_but_the_lock_hears_the_keyboard() {
    let ctx = Ctx::new(Arc::new(Config::default()));
    let panels = open_panels(&ctx);
    let enabled = vec![true; panels.len()];
    let windows = windows_for(&panels);
    let owner = Some(panels.len() - 1);
    for phase in [LockPhase::Requested, LockPhase::Locked, LockPhase::Refused] {
        for owned in &windows {
            for (name, event) in keys() {
                let subs = key_subscriptions(&panels, &enabled, &ctx, phase, owner, &shared(&windows));
                let reached = reached(subs, owned[0], &event);
                assert!(
                    reached.iter().all(|&i| Some(i) == owner),
                    "{name} while {phase:?} reached panels {reached:?}"
                );
            }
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

/// X1 #3: the services that must not run under the lock start only once hecate has said
/// whether the session is locked, and the lock flags are set by then.
#[test]
fn clipboard_and_drives_wait_for_the_lock_state() {
    use crate::ipc::compositor;
    // The socket variable is the process's, so the "no hecate" half only holds without it.
    if compositor::socket().is_some() {
        let mut hecate = compositor::State::default();
        assert!(!services_may_start(&hecate), "before the first LockChanged");
        let event = hecate_ipc::Event::LockChanged { locked: false };
        assert!(hecate.apply(&compositor::Update::Event(Box::new(event))));
        assert!(services_may_start(&hecate), "the state is known, unlocked");
        let event = hecate_ipc::Event::LockChanged { locked: true };
        hecate.apply(&compositor::Update::Event(Box::new(event)));
        assert!(services_may_start(&hecate), "known, locked: they start paused");
    } else {
        assert!(
            services_may_start(&compositor::State::default()),
            "no hecate, nothing to wait for"
        );
    }
}

#[test]
fn a_panel_list_never_runs_the_greeter() {
    assert_eq!(super::panels::listed("bar, greeter ,,lock"), ["bar", "lock"]);
}

/// `iced::exit` in a locked shell unlocks the session: `exwlshellev` answers it with
/// `unlock_and_destroy`. A shell that has to go exits the process instead, which leaves the
/// session locked for the next one.
#[test]
fn nothing_here_calls_iced_exit() {
    fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("core/tests.rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for (n, line) in text.lines().enumerate() {
                    let code = line.split("//").next().unwrap_or_default();
                    let call = ["iced::", "runtime::"]
                        .iter()
                        .any(|m| code.contains(&format!("{m}exit")))
                        || (code.contains("use iced") && code.contains("exit"));
                    if call {
                        found.push(format!("{}:{}", path.display(), n + 1));
                    }
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(found.is_empty(), "{found:?} would unlock a locked session");
}

/// Asks a question over the whole screen, never under a lock.
#[derive(Default)]
struct Asking(bool);

impl Panel for Asking {
    type Message = ();

    fn name(&self) -> &'static str {
        "portal"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        let spec = common::fullscreen(Layer::Overlay, KeyboardInteractivity::Exclusive, 0);
        let question = Surface::layer("main", On::Focused, spec);
        (self.0 && !ctx.locking).then_some(question).into_iter().collect()
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> iced::Element<'a, ()> {
        iced::widget::Space::new().into()
    }

    fn update(&mut self, _: (), _: &Ctx) -> iced::Task<()> {
        iced::Task::none()
    }

    fn portal_kinds(&self) -> &'static [&'static str] {
        &["access"]
    }

    fn portal_ask(&mut self, id: &str, question: &serde_json::Value, _: &Ctx) -> iced::Task<()> {
        if question["title"].is_null() {
            super::portal::answer(id, serde_json::json!({ "response": 2 }));
        } else {
            self.0 = true;
        }
        iced::Task::none()
    }

    fn portal_close(&mut self, _: &str, _: &Ctx) -> iced::Task<()> {
        self.0 = false;
        iced::Task::none()
    }
}

/// A shell with one output and only that panel.
fn asking_shell() -> super::Shell {
    let options = super::Options {
        panels: Some(vec!["portal".into()]),
        ..Default::default()
    };
    let (mut shell, _) = super::Shell::new(options, iced_exwlshell::shell::channel().1);
    shell.panels = vec![Box::new(Asking::default())];
    shell.enabled = vec![true];
    shell.key_windows = vec![KeyWindows::default()];
    shell.ctx.outputs.insert("DP-1".into());
    shell
}

fn ask(shell: &mut super::Shell, question: &str) -> tokio::sync::oneshot::Receiver<crate::ipc::Response> {
    let (responder, answer) = crate::ipc::server::Responder::new();
    let _ = shell.portal_call(&crate::ipc::Call::new("portal", "ask", &[question]), responder);
    answer
}

/// An idle shell gets no second message to catch up on, so what one message changes is on screen
/// after that message.
#[test]
fn one_message_opens_and_hides_what_it_should() {
    let mut shell = asking_shell();
    let _answer = ask(&mut shell, r#"{"id": "/a/1", "kind": "access", "title": "t"}"#);
    let _ = shell.settle();
    assert_eq!(shell.open.len(), 1, "the question is on screen");

    let locked = hecate_ipc::Event::LockChanged { locked: true };
    let locked = crate::ipc::compositor::Update::Event(Box::new(locked));
    shell.ctx.compositor.apply(&locked);
    let _ = shell.settle();
    assert!(shell.open.is_empty(), "gone under the lock");
}

#[test]
fn a_refused_question_is_answered_and_the_next_one_opens_at_once() {
    let mut shell = asking_shell();
    let mut refused = ask(&mut shell, r#"{"id": "/a/1", "kind": "access"}"#);
    let mut next = ask(&mut shell, r#"{"id": "/a/2", "kind": "access", "title": "t"}"#);
    let _ = shell.settle();
    assert!(refused.try_recv().is_ok(), "the program has its answer");
    assert!(next.try_recv().is_err(), "the next one waits for the person");
    assert_eq!(shell.open.len(), 1, "and is on screen");
}

/// A dialog stops listening once it is answered, so the answering key's release is never heard.
/// The core hears the keyboard move, and that ends the hold.
#[test]
fn a_keyboard_that_moved_ends_a_hold_whose_release_nobody_heard() {
    let enter = key::Physical::Code(key::Code::Enter);
    let mut shell = asking_shell();
    for moved in [window::Event::Focused, window::Event::Unfocused] {
        let mut arm = Arm::default();
        arm.start();
        arm.backdate();
        assert!(arm.press(&enter, false), "the first question");

        let event = iced::Event::Window(moved);
        let status = iced::event::Status::Ignored;
        if let Some(message) = super::heard(event, status, window::Id::unique()) {
            let _ = shell.update(message);
        }

        arm.start();
        arm.backdate();
        assert!(arm.may_click(), "nothing is held any more");
        assert!(arm.press(&enter, false), "the next question");
        assert!(!arm.press(&enter, false), "which is a hold again");
    }
}
