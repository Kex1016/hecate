//! The greeter against a fake supervisor on the other end of a socket pair.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use haiiro_iced::iced;
use iced::keyboard::{Key, Modifiers, key::Named};
use serde_json::{Value, json};

use super::link::{Choices, Down, Link, SessionChoice, UserChoice};
use super::*;
use crate::config::Config;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

/// The supervisor's end: reads the greeter's lines, writes its own.
struct Supervisor {
    lines: BufReader<UnixStream>,
    out: UnixStream,
}

impl Supervisor {
    /// The next line the greeter wrote, or `None` within 300 ms.
    fn next(&mut self) -> Option<Value> {
        let mut line = String::new();
        match self.lines.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(serde_json::from_str(&line).expect("a JSON line")),
        }
    }

    fn expect(&mut self) -> Value {
        self.next().expect("a line from the greeter")
    }

    /// Nothing more was written.
    fn quiet(&mut self) {
        if let Some(v) = self.next() {
            panic!("unexpected line from the greeter: {v}");
        }
    }

    fn say(&mut self, down: Down) {
        let mut line = serde_json::to_vec(&down).unwrap();
        line.push(b'\n');
        self.out.write_all(&line).unwrap();
    }
}

fn two_users() -> Choices {
    Choices {
        list_users: true,
        access: Default::default(),
        users: vec![
            UserChoice {
                name: "cakes".into(),
                display_name: "Cakes".into(),
                picture: None,
            },
            UserChoice {
                name: "guest".into(),
                display_name: String::new(),
                picture: None,
            },
        ],
        sessions: vec![
            SessionChoice {
                id: "hecate".into(),
                name: "hecate".into(),
            },
            SessionChoice {
                id: "plasma".into(),
                name: "Plasma".into(),
            },
        ],
        user: Some("cakes".into()),
        session: Some("hecate".into()),
        last_sessions: [("guest".to_owned(), "plasma".to_owned())].into(),
    }
}

struct Rig {
    greeter: Greeter,
    sup: Supervisor,
    inbox: UnboundedReceiver<Down>,
    ctx: Ctx,
}

impl Rig {
    fn new(preview: bool) -> Rig {
        Rig::with(preview, two_users())
    }

    fn with(preview: bool, choices: Choices) -> Rig {
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        let link = Link::over(ours);
        let inbox = link.take_inbox().unwrap();
        let mut rig = Rig {
            greeter: Greeter::on_link(link, preview),
            sup: Supervisor {
                lines: BufReader::new(theirs.try_clone().unwrap()),
                out: theirs,
            },
            inbox,
            ctx: ctx(),
        };
        rig.sup.say(Down::Choices(choices));
        rig.pump();
        rig
    }

    /// Hand the greeter what the supervisor said, as the inbox subscription would.
    fn pump(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_millis(300);
        // The first line may take a moment to come through the reader thread.
        loop {
            match self.inbox.try_recv() {
                Ok(d) => {
                    let _ = self.greeter.update(Message::Link(d), &self.ctx);
                    break;
                }
                Err(_) if std::time::Instant::now() > deadline => return,
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        while let Ok(d) = self.inbox.try_recv() {
            let _ = self.greeter.update(Message::Link(d), &self.ctx);
        }
    }

    /// A key pressed and let go.
    fn key(&mut self, key: Key, text: Option<&str>, modifiers: Modifiers) {
        let press = view::KeyPress {
            physical: view::physical(&key),
            key: key.clone(),
            text: text.map(Into::into),
            modifiers,
            repeat: false,
        };
        let _ = self
            .greeter
            .update(Message::View(LockMessage::Key(press)), &self.ctx);
        let _ = self
            .greeter
            .update(Message::View(LockMessage::KeyUp(view::physical(&key))), &self.ctx);
    }

    fn type_word(&mut self, word: &str) {
        for c in word.chars() {
            let s = c.to_string();
            self.key(Key::Character(s.as_str().into()), Some(&s), Modifiers::empty());
        }
    }

    fn named(&mut self, key: Named) {
        self.key(Key::Named(key), None, Modifiers::empty());
    }

    fn view(&mut self, m: LockMessage) {
        let _ = self.greeter.update(Message::View(m), &self.ctx);
    }

    fn tap(&mut self, on: LockMessage) {
        for m in [LockMessage::Touch(true), on, LockMessage::Touch(false)] {
            self.view(m);
        }
    }

    fn pad(&mut self, button: gamepad::Button) {
        for input in [gamepad::Input::Pressed(button), gamepad::Input::Released(button)] {
            self.view(LockMessage::Pad(gamepad::PadEvent {
                pad: gamepad::PadId(0),
                input,
                at: Instant::now(),
            }));
        }
    }

    fn idle(&mut self, off: bool) {
        let state = idle::State {
            idled: Idled {
                locked_screen_off: off,
                ..Idled::default()
            },
            ..idle::State::default()
        };
        let _ = self.greeter.update(Message::Idle(Arc::new(state)), &self.ctx);
    }

    fn shown(&self) -> view::Shown {
        self.greeter.shown(&self.ctx)
    }

    fn enter(&mut self) {
        self.key(Key::Named(Named::Enter), None, Modifiers::empty());
    }

    fn say(&mut self, down: Down) {
        self.sup.say(down);
        self.pump();
    }

    /// Run the leave: veil lifted, then the launch.
    fn leave(&mut self) {
        let g = self.greeter.leave_generation;
        let _ = self.greeter.update(Message::Bare(g), &self.ctx);
        let _ = self.greeter.update(Message::Launch(g), &self.ctx);
    }
}

fn password_prompt(id: u64) -> Down {
    Down::Prompt {
        id,
        text: "Password: ".into(),
        secret: true,
    }
}

#[test]
fn a_right_password_leaves_then_launches_the_chosen_session() {
    let mut r = Rig::new(false);
    assert_eq!(r.greeter.user, "cakes");
    assert_eq!(r.greeter.session, "hecate");
    r.type_word("right");
    r.enter();
    let start = r.sup.expect();
    assert_eq!(start["type"], "start");
    assert_eq!(start["user"], "cakes");
    let id = start["id"].as_u64().unwrap();
    r.say(password_prompt(id));
    assert_eq!(
        r.sup.expect(),
        json!({ "type": "answer", "id": id, "text": "right" })
    );
    r.say(Down::Success { id });
    assert_eq!(r.greeter.leave, Leave::Leaving);
    let shown = r.greeter.shown(&r.ctx);
    assert!(
        shown.leaving && !shown.unveiled,
        "the parts go first, the veil after"
    );
    r.sup.quiet();
    // Keys while leaving go nowhere.
    r.type_word("x");
    r.enter();
    r.key(Key::Named(Named::Tab), None, Modifiers::empty());
    r.sup.quiet();
    r.leave();
    assert!(r.greeter.shown(&r.ctx).unveiled);
    assert_eq!(
        r.sup.expect(),
        json!({ "type": "launch", "id": id, "session": "hecate" })
    );
    assert_eq!(r.greeter.leave, Leave::Launching);
    // It doesn't quit and doesn't cancel: the supervisor ends hecate.
    r.sup.quiet();
}

#[test]
fn a_wrong_password_says_so_and_the_next_try_is_a_new_conversation() {
    let mut r = Rig::new(false);
    r.type_word("wrong");
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    r.say(password_prompt(id));
    let _ = r.sup.expect();
    r.say(Down::Failure {
        id,
        text: "Authentication failure".into(),
    });
    let shown = r.greeter.shown(&r.ctx);
    assert!(shown.failed && shown.typed.is_empty() && !shown.busy);
    assert_eq!(shown.failure.as_deref(), Some("Authentication failure"));
    assert_eq!(r.greeter.conversation(), None);
    // The supervisor closed it with greetd already: nothing to cancel.
    r.sup.quiet();
    // A late success of the failed conversation logs nobody in.
    r.say(Down::Success { id });
    assert_eq!(r.greeter.leave, Leave::No);
    r.type_word("again");
    r.enter();
    let next = r.sup.expect();
    assert_eq!(next["type"], "start");
    assert_ne!(next["id"].as_u64().unwrap(), id);
}

#[test]
fn a_passwordless_account_logs_in_only_on_enter() {
    let mut r = Rig::new(false);
    // Picking a user opens nothing.
    r.key(Key::Named(Named::Tab), None, Modifiers::empty());
    assert_eq!(r.greeter.user, "guest");
    assert_eq!(r.greeter.session, "plasma", "their last session");
    assert_eq!(r.sup.expect(), json!({ "type": "select", "user": "guest" }));
    r.sup.quiet();
    assert_eq!(r.greeter.leave, Leave::No);
    // Enter does: greetd says success at once.
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    r.say(Down::Success { id });
    assert_eq!(r.greeter.leave, Leave::Leaving);
}

#[test]
fn switching_user_mid_conversation_cancels_it_and_drops_its_events() {
    let mut r = Rig::new(false);
    r.type_word("pw");
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    assert!(r.greeter.auth.busy());
    // Tab while greetd checks: the conversation goes, the field takes keys again.
    r.key(Key::Named(Named::Tab), None, Modifiers::empty());
    assert_eq!(r.sup.expect(), json!({ "type": "cancel", "id": id }));
    assert_eq!(r.sup.expect(), json!({ "type": "select", "user": "guest" }));
    assert!(!r.greeter.auth.busy());
    // The old conversation's prompt and success change nothing.
    r.say(password_prompt(id));
    r.say(Down::Success { id });
    r.sup.quiet();
    assert_eq!(r.greeter.leave, Leave::No);
    assert_eq!(r.greeter.conversation(), None);
}

#[test]
fn a_held_tab_or_enter_acts_once() {
    let mut r = Rig::new(false);
    let held = |r: &mut Rig, key: Key| {
        let press = view::KeyPress {
            physical: view::physical(&key),
            key,
            text: None,
            modifiers: Modifiers::empty(),
            repeat: true,
        };
        let _ = r.greeter.update(Message::View(LockMessage::Key(press)), &r.ctx);
    };
    r.key(Key::Named(Named::Tab), None, Modifiers::empty());
    for _ in 0..5 {
        held(&mut r, Key::Named(Named::Tab));
    }
    assert_eq!(r.greeter.user, "guest", "one step, not six");
    assert_eq!(r.sup.expect(), json!({ "type": "select", "user": "guest" }));
    held(&mut r, Key::Named(Named::Enter));
    r.sup.quiet();
    let up = |r: &mut Rig| {
        let up = LockMessage::KeyUp(view::physical(&Key::Named(Named::Tab)));
        let _ = r.greeter.update(Message::View(up), &r.ctx);
    };
    up(&mut r);
    // iced_exwlshell's own repeats say `repeat: false`: a press with no release in between is
    // one all the same.
    let press = |r: &mut Rig| {
        let p = view::KeyPress {
            physical: view::physical(&Key::Named(Named::Tab)),
            key: Key::Named(Named::Tab),
            text: None,
            modifiers: Modifiers::empty(),
            repeat: false,
        };
        let _ = r.greeter.update(Message::View(LockMessage::Key(p)), &r.ctx);
    };
    press(&mut r);
    press(&mut r);
    press(&mut r);
    assert!(
        r.greeter.stranger && !r.greeter.access.button,
        "one step for a press and its repeats"
    );
    up(&mut r);
    press(&mut r);
    assert!(
        r.greeter.access.button,
        "after the release, the next press counts"
    );
}

#[test]
fn a_held_letter_types_once_and_backspace_repeats() {
    let mut r = Rig::new(false);
    let down = |r: &mut Rig, key: Key, text: Option<&str>| {
        let p = view::KeyPress {
            physical: view::physical(&key),
            key,
            text: text.map(Into::into),
            modifiers: Modifiers::empty(),
            repeat: false,
        };
        let _ = r.greeter.update(Message::View(LockMessage::Key(p)), &r.ctx);
    };
    let up = |r: &mut Rig, key: Key| {
        let _ = r
            .greeter
            .update(Message::View(LockMessage::KeyUp(view::physical(&key))), &r.ctx);
    };
    let h = || Key::Character("h".into());
    // A tap whose release comes after the client's repeat timer fired: one letter.
    down(&mut r, h(), Some("h"));
    down(&mut r, h(), Some("h"));
    up(&mut r, h());
    // Rollover: u goes down before h comes up; h's late release changes nothing.
    down(&mut r, h(), Some("h"));
    down(&mut r, Key::Character("u".into()), Some("u"));
    up(&mut r, h());
    down(&mut r, Key::Character("u".into()), Some("u"));
    up(&mut r, Key::Character("u".into()));
    assert_eq!(r.greeter.auth.typed.chars(), 3, "h, h, u");
    let bs = || Key::Named(Named::Backspace);
    down(&mut r, bs(), None);
    down(&mut r, bs(), None);
    down(&mut r, bs(), None);
    up(&mut r, bs());
    assert_eq!(r.greeter.auth.typed.chars(), 0, "a held Backspace keeps deleting");
}

#[test]
fn enter_spam_while_checking_starts_one_conversation() {
    let mut r = Rig::new(false);
    r.type_word("pw");
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    for _ in 0..40 {
        r.type_word("spam");
        r.enter();
    }
    r.sup.quiet();
    r.say(password_prompt(id));
    assert_eq!(
        r.sup.expect(),
        json!({ "type": "answer", "id": id, "text": "pw" })
    );
}

#[test]
fn a_second_prompt_and_info_lines_reach_the_screen() {
    let mut r = Rig::new(false);
    r.type_word("pw");
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    r.say(Down::Info {
        id,
        text: "Place your finger on the reader".into(),
    });
    assert_eq!(
        r.greeter.shown(&r.ctx).info.as_deref(),
        Some("Place your finger on the reader")
    );
    r.say(password_prompt(id));
    let _ = r.sup.expect();
    r.say(Down::Prompt {
        id,
        text: "Verification code:".into(),
        secret: false,
    });
    let shown = r.greeter.shown(&r.ctx);
    assert_eq!(shown.prompt, "verification code");
    assert!(!shown.secret && !shown.busy);
    r.type_word("123456");
    assert_eq!(
        r.greeter.shown(&r.ctx).typed,
        "123456",
        "a visible prompt shows what is typed"
    );
    r.enter();
    assert_eq!(
        r.sup.expect(),
        json!({ "type": "answer", "id": id, "text": "123456" })
    );
}

#[test]
fn a_launch_greetd_refuses_brings_the_screen_back() {
    let mut r = Rig::new(false);
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    r.say(Down::Success { id });
    r.leave();
    let _ = r.sup.expect();
    r.say(Down::LaunchFailed {
        id,
        text: "exec failed".into(),
    });
    let shown = r.greeter.shown(&r.ctx);
    assert!(!shown.leaving && !shown.unveiled && shown.failed);
    assert_eq!(shown.failure.as_deref(), Some("exec failed"));
    assert_eq!(r.greeter.conversation(), None);
}

#[test]
fn ctrl_s_and_chips_pick_the_session_and_power_needs_no_password() {
    let mut r = Rig::new(true);
    let ctrl = Modifiers::CTRL;
    r.key(Key::Character("s".into()), Some("s"), ctrl);
    assert_eq!(r.greeter.session, "plasma");
    r.key(Key::Character("s".into()), Some("s"), ctrl);
    assert_eq!(r.greeter.session, "hecate");
    assert!(r.greeter.auth.typed.is_empty(), "Ctrl+S types nothing");
    let _ = r
        .greeter
        .update(Message::View(LockMessage::PickSession("plasma".into())), &r.ctx);
    assert_eq!(r.greeter.session, "plasma");
    let _ = r
        .greeter
        .update(Message::View(LockMessage::PickSession("nope".into())), &r.ctx);
    assert_eq!(r.greeter.session, "plasma", "only a listed session");
    let shown = r.greeter.shown(&r.ctx);
    assert_eq!(shown.sessions.len(), 2);
    assert!(shown.sessions.iter().any(|p| p.on && p.label == "plasma"));
    assert_eq!(shown.users.len(), 3, "both, and somebody else");
    // Preview: power does nothing (it would take the session down).
    let _ = r
        .greeter
        .update(Message::View(LockMessage::Arm(Target::Poweroff)), &r.ctx);
    assert_eq!(r.greeter.shown(&r.ctx).target, Target::Unlock);
}

#[test]
fn no_session_to_start_fails_without_leaving() {
    let mut r = Rig::new(false);
    r.greeter.choices.sessions.clear();
    r.greeter.session.clear();
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    r.say(Down::Success { id });
    assert_eq!(r.greeter.leave, Leave::No);
    let shown = r.greeter.shown(&r.ctx);
    assert_eq!(shown.failure.as_deref(), Some("There is no session to start."));
    assert_eq!(r.sup.expect(), json!({ "type": "cancel", "id": id }));
}

#[test]
fn the_greeter_locks_and_falls_back_to_an_overlay() {
    let mut r = Rig::new(false);
    assert!(r.greeter.session_lock(), "the greeter takes the session lock");
    assert!(r.greeter.surfaces(&r.ctx).is_empty());
    let _ = r.greeter.lock_event(LockEvent::Denied, &r.ctx);
    assert!(!r.greeter.session_lock());
    assert_eq!(r.greeter.surfaces(&r.ctx).len(), 1);
    let preview = Rig::new(true);
    assert!(!preview.greeter.session_lock(), "a preview never locks");
    assert_eq!(preview.greeter.surfaces(&preview.ctx).len(), 1);
}

/// Without hecate-greetd nobody can log in, so nothing could unlock: it never locks.
#[test]
fn without_a_supervisor_it_is_only_a_preview() {
    let mut greeter = Greeter {
        started: true,
        exit_on_close: false,
        ..Greeter::default()
    };
    greeter.connect(None);
    assert!(!greeter.session_lock(), "it would lock its owner out");
    let ctx = Ctx::new(Arc::default());
    assert_eq!(greeter.surfaces(&ctx).len(), 1);
    assert!(greeter.shown(&ctx).hint.contains("esc closes"));
}

#[test]
fn answers_never_show_in_debug_output() {
    let up = Up::Answer {
        id: 1,
        text: "hunter2".into(),
    };
    assert!(!format!("{up:?}").contains("hunter2"));
}

#[test]
fn the_supervisor_going_away_is_heard() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let link = Link::over(ours);
    let mut inbox = link.take_inbox().unwrap();
    drop(theirs);
    assert_eq!(futures::executor::block_on(inbox.next()), Some(Down::Closed));
}

#[test]
fn other_takes_a_name_then_a_password() {
    let mut r = Rig::new(false);
    let picks: Vec<_> = r.shown().users.into_iter().map(|p| p.label).collect();
    assert_eq!(picks, ["cakes", "guest", "other…"]);
    r.view(LockMessage::PickUser(String::new()));
    r.sup.quiet();
    let shown = r.shown();
    assert_eq!(
        (shown.prompt.as_str(), shown.who.as_str(), shown.secret),
        ("user", "someone else", false)
    );
    r.enter();
    assert!(r.greeter.naming, "an empty name goes nowhere");
    r.type_word("rooty");
    r.named(Named::Backspace);
    assert_eq!(r.shown().typed, "root");
    r.enter();
    let shown = r.shown();
    assert_eq!(
        (shown.prompt.as_str(), shown.who.as_str(), shown.typed.as_str()),
        ("password", "root", "")
    );
    assert!(shown.secret && shown.stranger && !shown.failed);
    r.sup.quiet();
    r.type_word("pw");
    r.enter();
    let start = r.sup.expect();
    assert_eq!(
        (&start["type"], &start["user"]),
        (&json!("start"), &json!("root"))
    );
    r.say(Down::Failure {
        id: start["id"].as_u64().unwrap(),
        text: "That's not it.".into(),
    });
    assert!(r.shown().failed);
    // Esc: to the name, an empty name, the list.
    r.named(Named::Escape);
    assert_eq!((r.greeter.naming, r.shown().typed.as_str()), (true, "root"));
    r.named(Named::Escape);
    assert_eq!((r.greeter.naming, r.shown().typed.as_str()), (true, ""));
    r.named(Named::Escape);
    assert_eq!((r.greeter.stranger, r.greeter.user.as_str()), (false, "cakes"));
    assert_eq!(r.sup.expect(), json!({ "type": "select", "user": "cakes" }));
}

#[test]
fn a_typed_name_from_the_list_is_that_user() {
    let mut r = Rig::new(false);
    r.view(LockMessage::PickUser(String::new()));
    r.type_word("guest");
    r.enter();
    assert_eq!(r.sup.expect(), json!({ "type": "select", "user": "guest" }));
    assert_eq!((r.greeter.stranger, r.greeter.naming), (false, false));
    assert_eq!(r.greeter.session, "plasma");
}

#[test]
fn without_a_list_every_login_starts_at_a_name() {
    let mut r = Rig::with(
        false,
        Choices {
            list_users: false,
            ..two_users()
        },
    );
    let shown = r.shown();
    assert!(shown.users.is_empty() && shown.prompt == "user");
    assert!(!shown.hint.contains("tab"), "{}", shown.hint);
    // A name the supervisor sent all the same isn't told apart from any other.
    r.type_word("guest");
    r.enter();
    r.sup.quiet();
    assert_eq!(
        (r.shown().who.as_str(), r.greeter.session.as_str()),
        ("guest", "hecate")
    );
    r.enter();
    assert_eq!(r.sup.expect()["user"], "guest");
}

#[test]
fn an_expired_password_is_changed_and_then_it_leaves() {
    let mut r = Rig::new(false);
    r.type_word("old");
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    r.say(password_prompt(id));
    let _ = r.sup.expect();
    let ask = |text: &str| Down::Prompt {
        id,
        text: text.into(),
        secret: true,
    };
    r.say(Down::Error {
        id,
        text: "You are required to change your password immediately (administrator enforced).".into(),
    });
    r.say(ask("New password: "));
    assert_eq!(r.shown().info.as_deref(), Some(words::EXPIRED));
    assert!(r.shown().users.is_empty() && r.shown().sessions.is_empty());
    for step in ["New password: ", "Retype new password: "] {
        r.type_word("fresh");
        r.enter();
        assert_eq!(
            r.sup.expect(),
            json!({ "type": "answer", "id": id, "text": "fresh" })
        );
        if step.starts_with("New") {
            r.say(ask("Retype new password: "));
        }
    }
    r.sup.quiet();
    assert_eq!(r.greeter.leave, Leave::No, "not before greetd says so");
    r.say(Down::Success { id });
    assert_eq!(r.greeter.leave, Leave::Leaving);
    assert_eq!(r.shown().hint, "password changed · logging in…");
}

#[test]
fn esc_at_a_question_ends_the_conversation() {
    let mut r = Rig::new(false);
    r.type_word("old");
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    r.say(password_prompt(id));
    let _ = r.sup.expect();
    r.say(Down::Prompt {
        id,
        text: "New password: ".into(),
        secret: true,
    });
    r.type_word("half");
    r.named(Named::Escape);
    assert_eq!(r.sup.expect(), json!({ "type": "cancel", "id": id }));
    r.say(Down::Success { id });
    r.sup.quiet();
    assert_eq!(r.greeter.leave, Leave::No);
    assert_eq!((r.shown().prompt.as_str(), r.shown().asks), ("password", false));
}

#[test]
fn the_accessibility_list_is_after_the_users_and_has_the_keys_while_open() {
    let mut r = Rig::new(false);
    r.type_word("pw");
    r.key(Key::Named(Named::Tab), None, Modifiers::SHIFT);
    assert!(r.greeter.access.button);
    assert_eq!(r.greeter.auth.typed.chars(), 2, "what was typed stays");
    r.named(Named::Space);
    r.named(Named::ArrowDown);
    r.named(Named::ArrowRight);
    let up = r.sup.expect();
    assert_eq!(
        (&up["type"], &up["text_size"]),
        (&json!("access"), &json!("large"))
    );
    r.type_word("x");
    r.enter();
    assert_eq!(r.sup.expect()["text_size"], "larger");
    assert_eq!(r.greeter.auth.typed.chars(), 2);
    // Another user's settings.
    r.say(Down::Access(access::Access {
        zoom: true,
        ..Default::default()
    }));
    assert!(r.shown().access.unwrap().now.zoom);
    r.named(Named::Escape);
    assert!(r.greeter.access.open.is_none() && !r.greeter.access.button);
    r.view(LockMessage::OpenAccess);
    r.view(LockMessage::Access(0));
    assert_eq!(r.sup.expect()["zoom"], false);
    r.view(LockMessage::OpenAccess);
    r.enter();
    assert_eq!(r.sup.expect()["type"], "start");
}

#[test]
fn what_wakes_the_screens_does_nothing_else() {
    let mut r = Rig::new(false);
    r.view(LockMessage::PickUser(String::new()));
    r.type_word("someone");
    r.idle(true);
    assert_eq!(r.sup.expect(), json!({ "type": "select", "user": "cakes" }));
    assert!(!r.greeter.stranger, "the name is gone");
    r.type_word("ab");
    r.idle(false);
    assert_eq!(r.greeter.auth.typed.as_str(), "b");
    // hecate may say so before the key arrives.
    r.idle(true);
    assert!(r.greeter.auth.typed.is_empty(), "nor does a password wait there");
    r.idle(false);
    r.type_word("ab");
    assert_eq!(r.greeter.auth.typed.as_str(), "b");
    // A finger that lands on something, and the next one.
    r.idle(true);
    r.tap(LockMessage::Field);
    r.idle(false);
    assert!(!r.greeter.entry.keyboard().is_open());
    r.tap(LockMessage::Field);
    assert!(r.greeter.entry.keyboard().is_open());
    // The mouse woke them a while ago: the first key counts.
    r.idle(true);
    r.idle(false);
    r.greeter.resumed = Instant::now().checked_sub(WAKE);
    r.type_word("a");
    assert_eq!(r.greeter.auth.typed.as_str(), "a");
}

#[test]
fn a_login_by_touch_and_one_by_pad() {
    use gamepad::Button as B;
    use haiiro_iced::pad::keyboard::{Half, Tap};
    let mut r = Rig::new(false);
    r.view(LockMessage::Field);
    assert!(!r.greeter.entry.keyboard().is_open(), "a click");
    r.tap(LockMessage::PickUser(String::new()));
    r.tap(LockMessage::Field);
    r.tap(LockMessage::Tap(Tap::Key(Half::Left, 0)));
    r.tap(LockMessage::Tap(Tap::Enter));
    assert_eq!((r.greeter.user.as_str(), r.greeter.naming), ("q", false));
    assert!(r.greeter.entry.keyboard().is_open(), "on to the password");
    r.tap(LockMessage::Tap(Tap::Key(Half::Left, 0)));
    r.tap(LockMessage::Tap(Tap::Enter));
    assert_eq!(r.sup.expect()["user"], "q");

    let mut r = Rig::new(false);
    // The first press shows the layout; up and right to guest, A picks, A opens the keyboard.
    for b in [B::Up, B::Up, B::Right, B::A, B::A, B::LB, B::Menu] {
        r.pad(b);
    }
    assert_eq!(r.sup.expect(), json!({ "type": "select", "user": "guest" }));
    let start = r.sup.expect();
    assert_eq!(start["user"], "guest");
    let id = start["id"].as_u64().unwrap();
    r.say(password_prompt(id));
    assert_eq!(r.sup.expect()["text"], "d");
}

#[test]
fn caps_lock_shows_over_a_password_only() {
    let mut r = Rig::new(false);
    r.ctx.compositor.caps_lock = true;
    assert!(r.shown().caps_lock);
    r.view(LockMessage::PickUser(String::new()));
    assert!(!r.shown().caps_lock, "a name shows what it is");
}

#[test]
fn the_screen_draws_in_every_layout() {
    let mut r = Rig::new(false);
    let draw = |r: &Rig| drop(view::view(r.shown(), &r.greeter.entry));
    draw(&r);
    r.view(LockMessage::OpenAccess);
    draw(&r);
    r.tap(LockMessage::Field);
    draw(&r);
    r.pad(gamepad::Button::A);
    draw(&r);
    r.pad(gamepad::Button::A);
    draw(&r);
}

#[test]
fn tab_after_a_typed_name_goes_on_to_the_password() {
    let unlisted = Choices {
        list_users: false,
        ..two_users()
    };
    for (what, choices) in [("no list", unlisted), ("a list", two_users())] {
        let mut r = Rig::with(false, choices);
        r.view(LockMessage::PickUser(String::new()));
        r.type_word("majo");
        r.named(Named::Tab);
        r.type_word("hunter2");
        let shown = r.shown();
        assert_eq!(
            (shown.prompt.as_str(), shown.secret, shown.typed.as_str()),
            ("password", true, "*******"),
            "{what}: never in the clear"
        );
        r.enter();
        let start = r.sup.expect();
        assert_eq!(
            (&start["type"], &start["user"]),
            (&json!("start"), &json!("majo")),
            "{what}"
        );
    }
}

#[test]
fn a_question_has_tab_to_itself_and_no_other_user_or_session() {
    let mut r = Rig::new(false);
    r.type_word("old");
    r.enter();
    let id = r.sup.expect()["id"].as_u64().unwrap();
    r.say(password_prompt(id));
    assert_eq!(r.sup.expect()["type"], "answer");
    // nothing asked yet, and still a question of this login once it was answered
    for ask in ["New password: ", "Retype new password: "] {
        r.say(Down::Prompt {
            id,
            text: ask.into(),
            secret: true,
        });
        r.named(Named::Tab);
        r.sup.quiet();
        r.type_word("brandnew");
        r.key(Key::Character("s".into()), Some("s"), Modifiers::CTRL);
        r.key(Key::Named(Named::Tab), None, Modifiers::SHIFT);
        r.view(LockMessage::PickUser("guest".into()));
        r.view(LockMessage::PickSession("plasma".into()));
        assert_eq!(r.shown().typed, "********", "{ask}");
        r.named(Named::Tab);
        assert_eq!(r.sup.expect()["text"], "brandnew", "{ask}");
        r.named(Named::Tab);
        assert_eq!(
            (r.greeter.user.as_str(), r.greeter.session.as_str()),
            ("cakes", "hecate")
        );
        assert!(r.shown().asks && !r.greeter.access.button);
    }
    r.sup.quiet();
}

#[test]
fn what_steam_makes_of_a_pad_press_is_not_a_key_or_a_click() {
    use gamepad::Button as B;
    let mut r = Rig::new(false);
    r.pad(B::Menu);
    r.enter();
    assert_eq!(r.greeter.entry.way, Way::Pad, "enter came with the press");
    r.sup.quiet();
    r.pad(B::A);
    r.enter();
    r.view(LockMessage::PickUser("guest".into()));
    r.view(LockMessage::PickSession("plasma".into()));
    assert_eq!(
        (r.greeter.user.as_str(), r.greeter.session.as_str()),
        ("cakes", "hecate")
    );
    assert!(r.greeter.entry.keyboard().is_open());
    r.pad(B::LB);
    r.type_word("x");
    assert_eq!(r.greeter.auth.typed.as_str(), "d");
    r.sup.quiet();
    r.greeter.entry.pad_was(super::super::entry::ECHO);
    r.named(Named::ArrowLeft);
    assert!(r.greeter.entry.keyboard().is_open(), "a stick that is arrow keys");
    // a finger is a hand, whatever the pad does
    r.tap(LockMessage::PickUser("guest".into()));
    assert_eq!(r.sup.expect(), json!({ "type": "select", "user": "guest" }));
    // nor does the press that woke the screens come again as Enter
    r.idle(true);
    r.idle(false);
    r.pad(B::A);
    r.enter();
    r.sup.quiet();
}

#[test]
fn a_stall_does_not_clear_what_is_typed() {
    let mut r = Rig::new(false);
    let ran_out = |r: &mut Rig| {
        let generation = r.greeter.clear.generation();
        let _ = r.greeter.update(Message::Expire(generation), &r.ctx);
    };
    r.type_word("a");
    ran_out(&mut r);
    r.type_word("b");
    assert_eq!(r.greeter.auth.typed.as_str(), "ab");
    ran_out(&mut r);
    ran_out(&mut r);
    assert!(r.greeter.auth.typed.is_empty());
}
