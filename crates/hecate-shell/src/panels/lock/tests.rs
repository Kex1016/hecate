use std::sync::{Arc, Mutex};

use futures::StreamExt;
use haiiro_iced::iced;
use iced::keyboard::{Key, Modifiers, key::Named};

use super::auth::{self, Auth, Backend, Conversation, Effect, Event, Outcome, Phase, Target};
use super::idle::{Actions, actions};
use super::secret::Secret;
use super::view::KeyPress;
use super::*;
use crate::config::Config;
use crate::core::panel::Event as PanelEvent;
use crate::services::idle::Idled;
use crate::services::schedule;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn typed(a: &mut Auth, s: &str) {
    for c in s.chars() {
        a.type_text(&c.to_string());
    }
}

fn answer_of(e: Effect) -> String {
    match e {
        Effect::Answer(s) => s.as_str().to_owned(),
        other => panic!("expected an answer, got {other:?}"),
    }
}

fn secret_prompt() -> Event {
    Event::Prompt {
        text: "Password: ".into(),
        secret: true,
    }
}

#[test]
fn enter_answers_the_first_secret_prompt_with_what_was_typed() {
    let mut a = Auth::default();
    typed(&mut a, "hunter2");
    let Effect::Start(serial) = a.submit(false) else {
        panic!()
    };
    assert!(a.busy() && a.typed.is_empty(), "the field empties while checking");
    assert_eq!(answer_of(a.event(serial, secret_prompt())), "hunter2");
    match a.event(serial, Event::Done(Outcome::Success)) {
        Effect::Unlocked {
            target: Target::Unlock,
            keep_awake: false,
            password: None,
        } => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(a.phase, Phase::Idle);
}

#[test]
fn a_failure_clears_and_says_so_until_the_next_key() {
    let mut a = Auth::default();
    typed(&mut a, "wrong");
    let Effect::Start(serial) = a.submit(false) else {
        panic!()
    };
    let _ = a.event(serial, secret_prompt());
    assert!(matches!(
        a.event(
            serial,
            Event::Done(Outcome::Failure("Authentication failure".into()))
        ),
        Effect::None
    ));
    assert!(a.failed && a.typed.is_empty() && !a.busy());
    assert_eq!(a.failures, 1);
    typed(&mut a, "x");
    assert!(!a.failed, "typing clears the failure");
}

#[test]
fn only_the_conversation_in_flight_can_unlock() {
    let mut a = Auth::default();
    // Nothing in flight: a success unlocks nothing.
    assert!(matches!(a.event(0, Event::Done(Outcome::Success)), Effect::None));
    assert!(matches!(a.event(1, Event::Done(Outcome::Success)), Effect::None));
    typed(&mut a, "pw");
    let Effect::Start(first) = a.submit(false) else {
        panic!()
    };
    let _ = a.event(first, Event::Done(Outcome::Failure(String::new())));
    typed(&mut a, "pw");
    let Effect::Start(second) = a.submit(false) else {
        panic!()
    };
    assert_ne!(first, second);
    // A late success of the first conversation does nothing.
    assert!(matches!(
        a.event(first, Event::Done(Outcome::Success)),
        Effect::None
    ));
    assert!(a.busy());
    // Cancelled: its own success no longer counts either.
    assert!(matches!(a.cancel(), Effect::Cancel));
    assert!(matches!(
        a.event(second, Event::Done(Outcome::Success)),
        Effect::None
    ));
}

#[test]
fn keys_while_checking_go_nowhere() {
    let mut a = Auth::default();
    typed(&mut a, "pw");
    let Effect::Start(serial) = a.submit(false) else {
        panic!()
    };
    for _ in 0..50 {
        typed(&mut a, "spam");
        a.backspace();
        a.clear();
        assert!(matches!(a.submit(false), Effect::None), "no second conversation");
    }
    assert!(a.typed.is_empty());
    assert_eq!(
        answer_of(a.event(serial, secret_prompt())),
        "pw",
        "the answer is what Enter sent"
    );
}

#[test]
fn a_second_prompt_waits_for_its_own_answer() {
    let mut a = Auth::default();
    typed(&mut a, "pw");
    let Effect::Start(serial) = a.submit(false) else {
        panic!()
    };
    assert_eq!(answer_of(a.event(serial, secret_prompt())), "pw");
    let otp = Event::Prompt {
        text: "Verification code: ".into(),
        secret: false,
    };
    assert!(matches!(a.event(serial, otp), Effect::None));
    assert_eq!(a.prompt(), ("verification code".into(), false));
    assert!(!a.busy());
    typed(&mut a, "123456");
    assert_eq!(answer_of(a.submit(false)), "123456");
    assert!(a.busy());
}

/// An expired password: PAM asks for the old one, a new one, and that again. What it says about
/// an answer goes with the next answer.
#[test]
fn an_expired_password_is_asked_for_anew() {
    use auth::Ask;
    let ask = |text: &str| Event::Prompt {
        text: text.into(),
        secret: true,
    };
    let mut a = Auth::default();
    typed(&mut a, "old");
    let Effect::Start(serial) = a.submit(false) else {
        panic!()
    };
    assert_eq!(answer_of(a.event(serial, secret_prompt())), "old");
    assert_eq!(a.ask, None, "the first password is no question");
    let expired = "You are required to change your password immediately (password expired).";
    let _ = a.event(serial, Event::Error(expired.into()));
    for (prompt, what, answer) in [
        ("Current password: ", Ask::Old, "old"),
        ("New password: ", Ask::New, "new one"),
        ("Retype new password: ", Ask::Again, "another"),
    ] {
        let _ = a.event(serial, ask(prompt));
        assert_eq!(a.ask, Some(what), "{prompt}");
        typed(&mut a, answer);
        assert_eq!(answer_of(a.submit(false)), answer);
        assert_eq!(a.ask, Some(what), "while it is checked");
        assert_eq!(a.info, None, "answered");
    }
    let _ = a.event(serial, Event::Error("Sorry, passwords do not match.".into()));
    let _ = a.event(serial, ask("New password: "));
    assert!(a.info_is_error && a.info.is_some());
    typed(&mut a, "new one");
    let _ = a.submit(false);
    assert!(matches!(
        a.event(serial, Event::Done(Outcome::Success)),
        Effect::Unlocked { .. }
    ));
    assert!(a.renewed && a.ask.is_none());
}

/// Both lines for the new password are on screen, so people type on while the first one is on its
/// way to PAM.
#[test]
fn the_new_password_again_can_be_typed_before_it_is_asked_for() {
    use auth::Ask;
    let ask = |text: &str| Event::Prompt {
        text: text.into(),
        secret: true,
    };
    let at_the_new_one = || {
        let mut a = Auth::default();
        typed(&mut a, "old");
        let Effect::Start(serial) = a.submit(false) else {
            panic!()
        };
        let _ = a.event(serial, secret_prompt());
        let _ = a.event(serial, ask("New password: "));
        typed(&mut a, "fresh");
        assert_eq!(answer_of(a.submit(false)), "fresh");
        (a, serial)
    };

    // half of it before the question, half after
    let (mut a, serial) = at_the_new_one();
    typed(&mut a, "frx");
    a.backspace();
    let now = words::of(&a);
    assert_eq!((now.prompt.as_str(), now.typed.as_str()), ("again", "**"));
    assert!(matches!(
        a.event(serial, ask("Retype new password: ")),
        Effect::None
    ));
    typed(&mut a, "esh");
    assert_eq!(answer_of(a.submit(false)), "fresh");

    // all of it and Enter; what comes after Enter is not part of it
    let (mut a, serial) = at_the_new_one();
    typed(&mut a, "fresh");
    assert!(matches!(a.submit(false), Effect::None), "not asked for yet");
    typed(&mut a, "more");
    a.backspace();
    assert_eq!(answer_of(a.event(serial, ask("Retype new password: "))), "fresh");
    assert!(a.busy() && a.ask == Some(Ask::Again) && a.typed.is_empty());

    // a second Enter alone doesn't answer with nothing
    let (mut a, serial) = at_the_new_one();
    let _ = a.submit(false);
    assert!(matches!(
        a.event(serial, ask("Retype new password: ")),
        Effect::None
    ));

    // any other question gets none of it, nor does the next try
    for next in ["New password: ", "Verification code: "] {
        let (mut a, serial) = at_the_new_one();
        typed(&mut a, "fresh");
        let _ = a.submit(false);
        assert!(matches!(a.event(serial, ask(next)), Effect::None), "{next}");
        assert!(a.typed.is_empty() && !a.busy(), "{next}");
        typed(&mut a, "x");
        let _ = a.submit(false);
        assert!(
            matches!(a.event(serial, ask("Retype new password: ")), Effect::None),
            "the Enter from before is forgotten"
        );
    }

    // nor does one that would show it
    let (mut a, serial) = at_the_new_one();
    typed(&mut a, "fresh");
    let _ = a.submit(false);
    let shows = Event::Prompt {
        text: "Retype new password: ".into(),
        secret: false,
    };
    assert!(matches!(a.event(serial, shows), Effect::None));
    assert!(a.typed.is_empty());

    // forgotten after ten seconds, like anything typed
    let (mut a, serial) = at_the_new_one();
    typed(&mut a, "fresh");
    let _ = a.submit(false);
    a.expire();
    assert!(a.typed.is_empty());
    assert!(matches!(
        a.event(serial, ask("Retype new password: ")),
        Effect::None
    ));
}

/// Leaving at a question ends the conversation: what comes after it unlocks nothing.
#[test]
fn a_password_change_left_half_way_unlocks_nothing() {
    let mut a = Auth::default();
    typed(&mut a, "old");
    let Effect::Start(serial) = a.submit(false) else {
        panic!()
    };
    let _ = a.event(serial, secret_prompt());
    let _ = a.event(
        serial,
        Event::Prompt {
            text: "New password: ".into(),
            secret: true,
        },
    );
    typed(&mut a, "half");
    assert!(matches!(a.cancel(), Effect::Cancel));
    assert!(a.typed.is_empty() && a.ask.is_none());
    assert!(matches!(
        a.event(serial, Event::Done(Outcome::Success)),
        Effect::None
    ));
    assert!(!a.renewed);
}

#[test]
fn the_password_is_kept_for_the_keyring_only_when_asked() {
    let mut a = Auth::default();
    a.keep_password = true;
    typed(&mut a, "pw");
    let Effect::Start(serial) = a.submit(true) else {
        panic!()
    };
    let _ = a.event(serial, secret_prompt());
    match a.event(serial, Event::Done(Outcome::Success)) {
        Effect::Unlocked {
            keep_awake: true,
            password: Some(p),
            ..
        } => assert_eq!(p.as_str(), "pw"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn arming_and_the_clear_timer() {
    let mut a = Auth::default();
    a.arm(Target::Reboot);
    assert_eq!(a.target, Target::Reboot);
    a.arm(Target::Reboot);
    assert_eq!(a.target, Target::Unlock, "arming twice disarms");
    a.arm(Target::Poweroff);
    typed(&mut a, "pw");
    a.expire();
    assert!(a.typed.is_empty());
    assert_eq!(a.target, Target::Unlock);
    // Control characters (a stray tab or newline from a key's text) are not typed.
    a.type_text("\t");
    a.type_text("\r");
    assert!(a.typed.is_empty());
}

/// A backend that checks against a fixed password, as PAM with pam_unix would.
struct Fake {
    password: &'static str,
    started: Mutex<u32>,
}

impl Backend for Fake {
    fn start(&self, _user: &str) -> Conversation {
        *self.started.lock().unwrap() += 1;
        let (tx, rx) = futures::channel::mpsc::unbounded();
        let (atx, mut arx) = futures::channel::mpsc::unbounded::<Option<Secret>>();
        let password = self.password;
        tx.unbounded_send(Event::Prompt {
            text: "Password: ".into(),
            secret: true,
        })
        .unwrap();
        std::thread::spawn(move || {
            let answer = futures::executor::block_on(arx.next()).flatten();
            let ok = answer.is_some_and(|a| a.as_bytes() == password.as_bytes());
            let _ = tx.unbounded_send(Event::Done(if ok {
                Outcome::Success
            } else {
                Outcome::Failure("Authentication failure".into())
            }));
        });
        Conversation {
            events: Box::pin(rx),
            answers: atx,
        }
    }
}

fn press(key: Key, text: Option<&str>) -> Message {
    Message::Key(KeyPress {
        physical: view::physical(&key),
        key,
        text: text.map(Into::into),
        modifiers: Modifiers::empty(),
        repeat: false,
    })
}

/// A key pressed and let go.
fn tap(lock: &mut Lock, key: Key, text: Option<&str>, ctx: &Ctx) {
    let _ = lock.update(press(key.clone(), text), ctx);
    let _ = lock.update(Message::KeyUp(view::physical(&key)), ctx);
}

/// Drives the panel the way the core would, feeding the backend's events back by hand.
fn type_and_enter(lock: &mut Lock, backend: &Fake, ctx: &Ctx, word: &str) -> Vec<auth::Event> {
    for c in word.chars() {
        let s = c.to_string();
        tap(lock, Key::Character(s.as_str().into()), Some(&s), ctx);
    }
    let before = *backend.started.lock().unwrap();
    tap(lock, Key::Named(Named::Enter), None, ctx);
    assert_eq!(
        *backend.started.lock().unwrap(),
        before + 1,
        "Enter starts one conversation"
    );
    Vec::new()
}

fn lock_with(password: &'static str) -> (Lock, Arc<Fake>) {
    let fake = Arc::new(Fake {
        password,
        started: Mutex::new(0),
    });
    let mut lock = Lock::new(fake.clone(), None);
    lock.flag = std::env::temp_dir().join(format!("hecate-lock-test-{}-{password}", std::process::id()));
    (lock, fake)
}

/// The fake's conversation, run to the end as the core's `Task::run` would.
fn converse(lock: &mut Lock, backend: &Fake, ctx: &Ctx, serial: u64) {
    // Start a conversation like the panel did and play it through the panel's own messages.
    let conv = backend.start(&lock.user);
    lock.answers = Some(conv.answers);
    let mut events = conv.events;
    while let Some(e) = futures::executor::block_on(events.next()) {
        let done = matches!(e, auth::Event::Done(_));
        let _ = lock.update(Message::Auth(serial, e), ctx);
        if done {
            break;
        }
    }
}

#[test]
fn the_panel_unlocks_on_the_right_password_only() {
    let ctx = ctx();
    let (mut lock, fake) = lock_with("right");
    let _ = lock.activate(&ctx);
    assert!(lock.session_lock(), "activate asks for the session lock");
    let _ = lock.lock_event(LockEvent::Locked, &ctx);

    type_and_enter(&mut lock, &fake, &ctx, "wrong");
    let serial = lock.auth.serial();
    converse(&mut lock, &fake, &ctx, serial);
    assert!(lock.session_lock(), "still locked after a wrong password");
    assert!(lock.auth.failed);
    let shown = lock.shown(&ctx);
    assert!(shown.failed && shown.typed.is_empty());

    type_and_enter(&mut lock, &fake, &ctx, "right");
    assert_eq!(lock.shown(&ctx).hint, "checking…");
    let serial = lock.auth.serial();
    converse(&mut lock, &fake, &ctx, serial);
    assert!(!lock.session_lock(), "unlocked");
    assert!(!lock.flag.exists(), "the crash flag goes with the lock");
    assert!(
        !lock.locked,
        "the confirmation goes too: the next sleep waits for the next lock"
    );
}

/// Plan part 3: the machine never sleeps unlocked unless locking on idle is off *and*
/// `lock.beforeSleep` is off.
#[test]
fn sleep_locks_first_unless_both_switches_are_off() {
    let mut config = Config::default();
    assert!(sleep::lock_before_sleep(&config), "the defaults lock");
    config.hyprland.idle.lock = 0;
    assert!(sleep::lock_before_sleep(&config), "beforeSleep alone keeps it");
    config.hyprland.idle.lock = 300;
    config.lock.before_sleep = false;
    assert!(sleep::lock_before_sleep(&config), "idle.lock alone keeps it");
    config.hyprland.idle.lock = 0;
    assert!(!sleep::lock_before_sleep(&config));

    let (mut lock, _) = lock_with("x");
    let _ = lock.update(Message::Logind(sleep::Sleep::Preparing), &ctx());
    assert!(lock.session_lock(), "PrepareForSleep locks");
    let _ = std::fs::remove_file(&lock.flag);

    let off = Ctx::new(Arc::new(config));
    let (mut lock, _) = lock_with("x");
    let _ = lock.update(Message::Logind(sleep::Sleep::Preparing), &off);
    assert!(!lock.session_lock(), "both off: sleeps unlocked, as asked");
    let _ = lock.update(Message::Logind(sleep::Sleep::LockRequested), &off);
    assert!(lock.session_lock(), "loginctl lock-session still locks");
    let _ = std::fs::remove_file(&lock.flag);
}

#[test]
fn nothing_but_authentication_unlocks() {
    let ctx = ctx();
    let (mut lock, _) = lock_with("x");
    let _ = lock.activate(&ctx);
    let _ = lock.lock_event(LockEvent::Locked, &ctx);
    assert!(lock.flag.exists(), "locked: the crash flag is there");
    // IPC and shortcuts only lock or re-focus.
    let _ = lock.shortcut("lock", true, &ctx);
    let _ = lock.shortcut("lockFocus", true, &ctx);
    let _ = lock.shortcut("lock", false, &ctx);
    // Esc, a key storm, the clear timer, the config changing, switching the panel off.
    let _ = lock.update(press(Key::Named(Named::Escape), None), &ctx);
    for _ in 0..100 {
        let _ = lock.update(press(Key::Named(Named::Escape), None), &ctx);
        let _ = lock.update(press(Key::Character("a".into()), Some("a")), &ctx);
    }
    let _ = lock.update(Message::Expire(lock.clear.generation()), &ctx);
    let _ = lock.event(&crate::core::panel::Event::Config, &ctx);
    let _ = lock.event(&crate::core::panel::Event::Enabled(false), &ctx);
    // Success of a conversation that isn't in flight.
    let _ = lock.update(Message::Auth(0, auth::Event::Done(Outcome::Success)), &ctx);
    let _ = lock.update(Message::Auth(999, auth::Event::Done(Outcome::Success)), &ctx);
    let _ = lock.update(Message::Finger(999, auth::Event::Done(Outcome::Success)), &ctx);
    // Sleep and logind's lock signal lock again, never unlock.
    let _ = lock.update(Message::Logind(sleep::Sleep::Woke), &ctx);
    let _ = lock.update(Message::Logind(sleep::Sleep::LockRequested), &ctx);
    assert!(lock.session_lock());
    let _ = std::fs::remove_file(&lock.flag);
}

#[test]
fn power_buttons_follow_require_password_to_power() {
    let mut config = Config::default();
    config.lock.security.require_password_to_power = true;
    let ctx = Ctx::new(Arc::new(config));
    let (mut lock, _) = lock_with("p");
    let _ = lock.activate(&ctx);
    let _ = lock.update(Message::Arm(Target::Reboot), &ctx);
    assert_eq!(lock.auth.target, Target::Reboot, "armed, waits for the password");
    assert_eq!(lock.shown(&ctx).hint, "enter to reboot");
    let _ = lock.update(Message::Arm(Target::Reboot), &ctx);
    assert_eq!(lock.auth.target, Target::Unlock);
    assert!(lock.session_lock());
    let _ = std::fs::remove_file(&lock.flag);
}

#[test]
fn a_denied_lock_lets_go() {
    let ctx = ctx();
    let (mut lock, _) = lock_with("p");
    let _ = lock.activate(&ctx);
    let _ = lock.lock_event(LockEvent::Denied, &ctx);
    assert!(!lock.session_lock());
    assert!(!lock.flag.exists());
}

/// The shell died while locked, another locker took over, and the restarted shell is refused:
/// it keeps asking until it gets the lock, or until the other one unlocks.
#[test]
fn a_shell_that_died_locked_takes_the_lock_back_once_the_other_locker_goes() {
    let mut ctx = ctx();
    ctx.compositor.lock_known = true;
    ctx.compositor.session_locked = true;
    let restarted = |ctx: &Ctx, name: &'static str| {
        let (mut lock, _) = lock_with(name);
        std::fs::write(&lock.flag, b"").unwrap();
        let _ = lock.event(&PanelEvent::Enabled(true), ctx);
        assert!(lock.session_lock(), "it was locked: lock again");
        let _ = lock.lock_event(LockEvent::Denied, ctx);
        assert!(
            !lock.session_lock(),
            "refused: the core has to see it let go first"
        );
        assert!(lock.flag.exists(), "but the session is still locked");
        lock
    };

    // The other locker dies: the next try gets the lock.
    let mut lock = restarted(&ctx, "takeover-dies");
    for _ in 0..3 {
        let _ = lock.update(Message::Relock, &ctx);
        assert!(lock.session_lock(), "asks again");
        let _ = lock.lock_event(LockEvent::Denied, &ctx);
        assert!(lock.flag.exists());
    }
    let _ = lock.update(Message::Relock, &ctx);
    let _ = lock.lock_event(LockEvent::Locked, &ctx);
    assert!(lock.session_lock() && lock.locked);
    let _ = lock.update(Message::Relock, &ctx);
    assert!(lock.relock.is_none(), "it has the lock: nothing to take back");
    let _ = std::fs::remove_file(&lock.flag);

    // The other locker unlocks: the session stays unlocked.
    let mut lock = restarted(&ctx, "takeover-unlocks");
    ctx.compositor.session_locked = false;
    let unlocked = hecate_ipc::Event::LockChanged { locked: false };
    let _ = lock.event(&PanelEvent::Compositor(Arc::new(unlocked)), &ctx);
    assert!(!lock.flag.exists(), "a later restart doesn't lock either");
    let _ = lock.update(Message::Relock, &ctx);
    assert!(!lock.session_lock());
}

#[test]
fn the_account_is_the_uid_s_not_the_environment_s() {
    let _env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let old = std::env::var_os("USER");
    // SAFETY: under the lock every test that changes the environment takes.
    unsafe { std::env::set_var("USER", "somebody-else") };
    let (mut lock, _) = lock_with("account");
    let at_start = lock.user.clone();
    let _ = lock.activate(&ctx());
    // SAFETY: as above.
    unsafe {
        match old {
            Some(u) => std::env::set_var("USER", u),
            None => std::env::remove_var("USER"),
        }
    }
    let _ = std::fs::remove_file(&lock.flag);
    // SAFETY: getuid never fails.
    let uid = unsafe { libc::getuid() };
    let me = crate::services::polkit::user_name(uid).unwrap_or_else(|| uid.to_string());
    assert_eq!(
        (at_start.as_str(), lock.user.as_str()),
        (me.as_str(), me.as_str())
    );
    // A lookup that fails later doesn't lose the name.
    lock.found_account(None);
    assert_eq!(lock.user, me);
}

/// A tap whose release comes after the toolkit's repeat timer fired (the screens coming back on
/// stall the shell): one letter, though the repeat says it is none.
#[test]
fn a_stall_does_not_double_a_letter() {
    let (mut lock, _) = lock_with("hunter2");
    let ctx = ctx();
    lock.want = true;
    let e = || Key::Character("e".into());
    let _ = lock.update(press(e(), Some("e")), &ctx);
    let _ = lock.update(press(e(), Some("e")), &ctx);
    let _ = lock.update(Message::KeyUp(view::physical(&e())), &ctx);
    assert_eq!(lock.auth.typed.chars(), 1);
    let _ = lock.update(press(e(), Some("e")), &ctx);
    assert_eq!(lock.auth.typed.chars(), 2, "pressed again");
    // the release went to another surface
    let _ = lock.update(Message::KeyboardMoved, &ctx);
    let _ = lock.update(press(e(), Some("e")), &ctx);
    assert_eq!(lock.auth.typed.chars(), 3, "a lost release costs no letter");
}

#[test]
fn key_presses_never_print_what_was_typed() {
    let k = KeyPress {
        physical: view::physical(&Key::Character("s".into())),
        key: Key::Character("s".into()),
        text: Some("s".into()),
        modifiers: Modifiers::empty(),
        repeat: false,
    };
    let shown = format!("{:?}", Message::Key(k));
    assert!(!shown.contains('s') || !shown.contains("\"s\""), "{shown}");
    assert!(shown.contains('…'), "{shown}");
    assert_eq!(format!("{:?}", Secret::new()), "Secret(..)");
}

#[test]
fn idle_acts_on_rising_edges() {
    let off = Idled::default();
    let lock = Idled { lock: true, ..off };
    assert_eq!(
        actions(off, lock, true),
        Actions {
            lock: true,
            ..Actions::default()
        }
    );
    assert_eq!(
        actions(lock, lock, true),
        Actions::default(),
        "still idle: nothing new"
    );
    let all = Idled {
        lock: true,
        screen_off: true,
        suspend: true,
        locked_screen_off: false,
    };
    assert_eq!(
        actions(lock, all, true),
        Actions {
            lock: true,
            screen_off: true,
            suspend: true
        },
        "suspending locks first"
    );
    let suspend_only = Idled { suspend: true, ..off };
    assert_eq!(
        actions(off, suspend_only, false),
        Actions {
            suspend: true,
            ..Actions::default()
        },
        "no lock when the machine may sleep unlocked"
    );
    let locked_off = Idled {
        locked_screen_off: true,
        ..off
    };
    assert_eq!(
        actions(off, locked_off, true),
        Actions {
            screen_off: true,
            ..Actions::default()
        },
        "lockedScreenOff turns the screens off and nothing else"
    );
}

#[test]
fn only_other_apps_captures_hold_the_screen() {
    use super::idle::capturing;
    use hecate_ipc::{CaptureProtocol, CaptureSession, CaptureTarget, ClientInfo};
    let session = |pid: i32, cursor: bool| CaptureSession {
        id: 1,
        protocol: CaptureProtocol::ExtImageCopyCapture,
        target: CaptureTarget::Output { name: "DP-1".into() },
        cursor,
        client: ClientInfo {
            pid: Some(pid),
            executable: None,
            sandboxed: false,
            sandbox_engine: None,
        },
    };
    assert!(!capturing(&[], 10, &[]));
    assert!(capturing(&[session(20, false)], 10, &[]), "OBS records");
    assert!(
        !capturing(&[session(10, false)], 10, &[]),
        "the shell's own preview"
    );
    assert!(
        !capturing(&[session(20, true)], 10, &[]),
        "a cursor session alone"
    );
    assert!(
        !capturing(&[session(30, false)], 10, &[30]),
        "Memento's replay buffer"
    );
    assert!(
        capturing(&[session(30, false), session(31, false)], 10, &[30]),
        "a recording beside it"
    );
}

#[test]
fn the_view_draws_with_and_without_everything() {
    let ctx = ctx();
    let (mut lock, _) = lock_with("p");
    let _ = lock.activate(&ctx);
    let mut s = lock.shown(&ctx);
    assert_eq!(s.prompt, "password");
    assert_eq!(s.locked, "locked just now");
    let _ = view::view(s.clone(), &entry::Entry::default());
    s.failed = true;
    s.media = Some(view::Media {
        words: "♪ song — someone".into(),
        playing: true,
        can_previous: true,
        can_toggle: true,
        can_next: false,
    });
    s.battery = Some(view::Battery {
        charging: false,
        percent: 12,
        low: true,
    });
    s.unread = 3;
    s.recent = vec![("app".into(), "2".into())];
    s.senses = vec![Default::default()];
    s.can_mute = true;
    let _ = view::view(s, &entry::Entry::default());
    let _ = std::fs::remove_file(&lock.flag);
}

#[test]
fn the_lock_marks_and_mutes_the_microphone_and_never_unmutes_it() {
    use crate::services::privacy::{Command, End, Sense, State, Use};
    let call = |muted: bool| {
        Message::Senses(Arc::new(State {
            uses: vec![Use {
                sense: Sense::Microphone,
                app: "discord".into(),
                device: "Mic".into(),
                muted,
                since: 1,
                sources: vec!["mv7".into()],
                silenced: if muted { vec!["mv7".into()] } else { vec![] },
                streams: vec![1],
                holders: vec![],
            }],
            ..Default::default()
        }))
    };
    let ctx = ctx();
    let (mut lock, _) = lock_with("marks");
    let _ = lock.activate(&ctx);
    assert!(lock.shown(&ctx).senses.is_empty() && !lock.shown(&ctx).can_mute);

    let _ = lock.update(call(false), &ctx);
    let s = lock.shown(&ctx);
    assert_eq!(s.senses[0].name, "discord");
    assert!(s.can_mute);
    assert!(matches!(lock.silence(), Some(Command::End(End::Mute(m))) if m == ["mv7"]));

    // muted, it is still marked, and nothing here gives it back
    let _ = lock.update(call(true), &ctx);
    let s = lock.shown(&ctx);
    assert_eq!(s.senses[0].microphone, Some(false));
    assert!(!s.can_mute);
    assert!(lock.silence().is_none());

    // Alt+M is not a letter of the password; m is
    let m = Key::Character("m".into());
    let alt_m = Message::Key(KeyPress {
        physical: view::physical(&m),
        key: m.clone(),
        text: Some("m".into()),
        modifiers: Modifiers::ALT,
        repeat: false,
    });
    let _ = lock.update(alt_m, &ctx);
    let _ = lock.update(Message::KeyUp(view::physical(&m)), &ctx);
    assert!(lock.shown(&ctx).typed.is_empty());
    tap(&mut lock, Key::Character("m".into()), Some("m"), &ctx);
    assert_eq!(lock.shown(&ctx).typed, "*");
    let _ = std::fs::remove_file(&lock.flag);
}

/// Opt-in, against a real PAM service and the real helper:
/// `HECATE_TEST_PAM='<hecate-shell binary>;<service>;<user>;<right password>;<wrong password>'`.
/// The N13 run used a throwaway user with pam_unix.
#[test]
fn pam_helper_against_a_real_service() {
    let Ok(spec) = std::env::var("HECATE_TEST_PAM") else {
        eprintln!("skipped: HECATE_TEST_PAM is not set");
        return;
    };
    let parts: Vec<&str> = spec.split(';').collect();
    let [helper, service, user, right, wrong] = parts[..] else {
        panic!("HECATE_TEST_PAM: helper;service;user;right;wrong");
    };
    let backend = pam::Pam {
        service: service.into(),
        confdir: None,
        helper: helper.into(),
    };
    let run = |answer: &str| {
        let conv = backend.start(user);
        let mut events = conv.events;
        let mut seen = Vec::new();
        while let Some(e) = futures::executor::block_on(events.next()) {
            if let Event::Prompt { .. } = e {
                let mut s = Secret::new();
                s.push_str(answer);
                conv.answers.unbounded_send(Some(s)).unwrap();
            }
            let done = matches!(e, Event::Done(_));
            seen.push(e);
            if done {
                break;
            }
        }
        seen
    };
    let bad = run(wrong);
    assert!(
        matches!(bad.last(), Some(Event::Done(Outcome::Failure(_)))),
        "{bad:?}"
    );
    let good = run(right);
    assert_eq!(good.last(), Some(&Event::Done(Outcome::Success)), "{good:?}");
    // Dropping a conversation mid-prompt ends the helper without an outcome.
    let conv = backend.start(user);
    let mut events = conv.events;
    let first = futures::executor::block_on(events.next());
    assert!(matches!(first, Some(Event::Prompt { .. })), "{first:?}");
    drop(conv.answers);
    let rest: Vec<Event> = futures::executor::block_on(events.collect());
    assert!(!rest.contains(&Event::Done(Outcome::Success)), "{rest:?}");
}

/// A lock that is up with `ringing` alarms (ids from 1), and what it told the scheduler.
fn ringing_lock(
    password: &'static str,
    ringing: usize,
) -> (Lock, Arc<Fake>, Arc<Mutex<Vec<schedule::Command>>>) {
    let (mut lock, fake) = lock_with(password);
    lock.want = true;
    let sent = Arc::new(Mutex::new(Vec::new()));
    let record = sent.clone();
    lock.alarm_commands = Arc::new(move |c| record.lock().unwrap().push(c));
    let state = schedule::State {
        ready: true,
        ringing: (1..=ringing as u64).map(ring).collect(),
        ..schedule::State::default()
    };
    let _ = lock.update(Message::Schedule(Arc::new(state)), &ctx());
    (lock, fake, sent)
}

fn ring(id: u64) -> schedule::engine::Ring {
    schedule::engine::Ring {
        id,
        label: "wake up".into(),
        hour: 7,
        minute: 0,
        sound: "bell".into(),
        at: 0,
    }
}

fn snoozed(sent: &Mutex<Vec<schedule::Command>>) -> Vec<u64> {
    let sent = sent.lock().unwrap();
    sent.iter()
        .map(|c| match c {
            schedule::Command::Snooze(id) => *id,
            other => panic!("the lock may only snooze: {other:?}"),
        })
        .collect()
}

#[test]
fn a_ringing_alarm_takes_no_letter_of_the_password_and_leaves_enter_alone() {
    let (mut lock, fake, sent) = ringing_lock("a b", 1);
    let ctx = ctx();
    tap(&mut lock, Key::Character("a".into()), Some("a"), &ctx);
    tap(&mut lock, Key::Named(Named::Space), Some(" "), &ctx);
    tap(&mut lock, Key::Character("b".into()), Some("b"), &ctx);
    assert_eq!(lock.auth.typed.as_str(), "a b");
    tap(&mut lock, Key::Named(Named::Enter), None, &ctx);
    assert_eq!(*fake.started.lock().unwrap(), 1, "enter submits the password");
    assert_eq!(snoozed(&sent), Vec::<u64>::new());
    let _ = std::fs::remove_file(&lock.flag);
}

#[test]
fn esc_snoozes_a_ringing_alarm_and_keeps_what_was_typed() {
    let (mut lock, _, sent) = ringing_lock("esc-snoozes", 2);
    let ctx = ctx();
    tap(&mut lock, Key::Character("a".into()), Some("a"), &ctx);
    let esc = Key::Named(Named::Escape);
    let _ = lock.update(press(esc.clone(), None), &ctx);
    let _ = lock.update(press(esc.clone(), None), &ctx);
    let _ = lock.update(Message::KeyUp(view::physical(&esc)), &ctx);
    assert_eq!(snoozed(&sent), [1], "the oldest, once, however long Esc is held");
    assert_eq!(lock.auth.typed.as_str(), "a");
}

#[test]
fn esc_clears_as_ever_once_nothing_rings_out_loud() {
    let (mut lock, _, sent) = ringing_lock("esc-clears", 1);
    let ctx = ctx();
    let quiet = schedule::State {
        ready: true,
        ringing: vec![ring(1)],
        quiet: [1].into(),
        ..schedule::State::default()
    };
    let _ = lock.update(Message::Schedule(Arc::new(quiet)), &ctx);
    assert_eq!(lock.shown(&ctx).alarm, None, "do not disturb keeps it quiet");
    tap(&mut lock, Key::Character("a".into()), Some("a"), &ctx);
    tap(&mut lock, Key::Named(Named::Escape), None, &ctx);
    assert!(lock.auth.typed.is_empty());
    assert_eq!(snoozed(&sent), Vec::<u64>::new());
}

#[test]
fn the_lock_shows_the_alarm_and_says_how_to_stop_it() {
    let (mut lock, _, sent) = ringing_lock("shown", 1);
    let ctx = ctx();
    let shown = lock.shown(&ctx);
    assert_eq!(
        shown.alarm,
        Some(view::Alarm {
            time: "07:00".into(),
            label: "wake up".into(),
            snooze_minutes: ctx.config.schedule.alarm_snooze,
        })
    );
    assert_eq!(shown.hint, "unlock to stop the alarm");
    let _ = view::view(shown, &entry::Entry::default());
    let _ = lock.update(Message::SnoozeAlarm, &ctx);
    assert_eq!(snoozed(&sent), [1], "the button snoozes");
}

fn finger(lock: &mut Lock, on: Message, ctx: &Ctx) {
    for m in [Message::Touch(true), on, Message::Touch(false)] {
        let _ = lock.update(m, ctx);
    }
}

fn pad(lock: &mut Lock, button: gamepad::Button, ctx: &Ctx) {
    for input in [gamepad::Input::Pressed(button), gamepad::Input::Released(button)] {
        let ev = gamepad::PadEvent {
            pad: gamepad::PadId(0),
            input,
            at: std::time::Instant::now(),
        };
        let _ = lock.update(Message::Pad(ev), ctx);
    }
}

#[test]
fn a_finger_types_the_password_and_a_click_changes_nothing() {
    use haiiro_iced::pad::keyboard::{Half, Tap};
    let ctx = ctx();
    let (mut lock, fake) = lock_with("q");
    let _ = lock.activate(&ctx);
    let _ = lock.update(Message::Field, &ctx);
    assert!(!lock.entry.keyboard().is_open(), "that was the mouse");
    finger(&mut lock, Message::Field, &ctx);
    assert!(lock.entry.keyboard().is_open());
    finger(&mut lock, Message::Tap(Tap::Key(Half::Left, 0)), &ctx);
    assert_eq!(lock.shown(&ctx).typed, "*");
    assert_eq!(lock.shown(&ctx).hint, "tap the password to type");
    finger(&mut lock, Message::Tap(Tap::Enter), &ctx);
    assert_eq!(*fake.started.lock().unwrap(), 1);
    let _ = std::fs::remove_file(&lock.flag);
}

#[test]
fn a_pad_types_the_password_only_while_locked() {
    use gamepad::Button as B;
    let ctx = ctx();
    let (mut lock, fake) = lock_with("d");
    for b in [B::A, B::A, B::LB, B::Menu] {
        pad(&mut lock, b, &ctx);
    }
    assert!(lock.auth.typed.is_empty() && !lock.entry.keyboard().is_open());
    let _ = lock.activate(&ctx);
    for b in [B::A, B::A, B::LB] {
        pad(&mut lock, b, &ctx);
    }
    assert_eq!(lock.auth.typed.as_str(), "d");
    pad(&mut lock, B::Menu, &ctx);
    assert_eq!(*fake.started.lock().unwrap(), 1);
    let _ = std::fs::remove_file(&lock.flag);
}

#[test]
fn caps_lock_shows_over_a_password_typed_on_keys() {
    let mut ctx = ctx();
    let (mut lock, _) = lock_with("caps");
    let _ = lock.activate(&ctx);
    assert!(!lock.shown(&ctx).caps_lock);
    ctx.compositor.caps_lock = true;
    assert!(lock.shown(&ctx).caps_lock);
    finger(&mut lock, Message::Field, &ctx);
    assert!(
        !lock.shown(&ctx).caps_lock,
        "the keys on the screen say what they type"
    );
    let _ = std::fs::remove_file(&lock.flag);
}

#[test]
fn the_lock_shows_the_name_from_the_settings() {
    let mut ctx = ctx();
    let (lock, _) = lock_with("name");
    assert_eq!(lock.shown(&ctx).who, lock.user);
    let mut config = Config::default();
    config.profile.display_name = "Cakes".into();
    ctx.config = Arc::new(config);
    assert_eq!(lock.shown(&ctx).who, "Cakes");
}

#[test]
fn esc_leaves_a_question_and_the_password_starts_over() {
    let ctx = ctx();
    let (mut lock, fake) = lock_with("esc-question");
    let _ = lock.activate(&ctx);
    tap(&mut lock, Key::Character("a".into()), Some("a"), &ctx);
    tap(&mut lock, Key::Named(Named::Enter), None, &ctx);
    let serial = lock.auth.serial();
    for text in ["Password: ", "New password: "] {
        let ask = Event::Prompt {
            text: text.into(),
            secret: true,
        };
        let _ = lock.update(Message::Auth(serial, ask), &ctx);
    }
    assert_eq!(lock.shown(&ctx).prompt, "new password");
    tap(&mut lock, Key::Named(Named::Escape), None, &ctx);
    let shown = lock.shown(&ctx);
    assert_eq!((shown.prompt.as_str(), shown.asks), ("password", false));
    assert!(lock.answers.is_none(), "the helper is gone with its answers");
    let _ = lock.update(Message::Auth(serial, Event::Done(Outcome::Success)), &ctx);
    assert!(lock.want, "still locked");
    tap(&mut lock, Key::Named(Named::Enter), None, &ctx);
    assert_eq!(*fake.started.lock().unwrap(), 2);
    let _ = std::fs::remove_file(&lock.flag);
}

#[test]
fn what_steam_makes_of_a_pad_press_is_not_a_key_or_a_click() {
    use gamepad::Button as B;
    let (mut lock, fake, sent) = ringing_lock("steam", 1);
    let ctx = ctx();
    pad(&mut lock, B::Menu, &ctx);
    pad(&mut lock, B::A, &ctx);
    // the same presses again, as Steam's desktop layout types and clicks them
    tap(&mut lock, Key::Named(Named::Enter), None, &ctx);
    tap(&mut lock, Key::Named(Named::Escape), None, &ctx);
    let _ = lock.update(Message::Arm(Target::Reboot), &ctx);
    let _ = lock.update(Message::SnoozeAlarm, &ctx);
    assert_eq!((lock.entry.way, lock.auth.target), (Way::Pad, Target::Unlock));
    assert!(lock.entry.keyboard().is_open());
    assert_eq!(*fake.started.lock().unwrap(), 0);
    assert_eq!(snoozed(&sent), Vec::<u64>::new());
    // Backspace repeats while it is held: the echo of a long press is still one
    let back = Key::Named(Named::Backspace);
    pad(&mut lock, B::LB, &ctx);
    let _ = lock.update(press(back.clone(), None), &ctx);
    lock.entry.pad_was(entry::ECHO);
    let _ = lock.update(press(back.clone(), None), &ctx);
    assert_eq!((lock.entry.way, lock.auth.typed.as_str()), (Way::Pad, "d"));
    let _ = lock.update(Message::KeyUp(view::physical(&back)), &ctx);
    // where a stick is Steam's arrow keys, aiming it is no hand on the keyboard either
    tap(&mut lock, Key::Named(Named::ArrowLeft), None, &ctx);
    assert_eq!(
        (lock.entry.way, lock.entry.keyboard().is_open()),
        (Way::Pad, true)
    );
    // and a hand on the keyboard is one again
    tap(&mut lock, Key::Character("a".into()), Some("a"), &ctx);
    assert_eq!((lock.entry.way, lock.auth.typed.as_str()), (Way::Keys, "da"));
    pad(&mut lock, B::A, &ctx);
    finger(&mut lock, Message::SnoozeAlarm, &ctx);
    assert_eq!(snoozed(&sent), [1], "a finger is a hand at any time");
    let _ = std::fs::remove_file(&lock.flag);
}

/// The kit's buttons answer a finger when it is lifted, so the screen hears that it has gone after
/// them: a finger that wakes the screens, or lands while a pad is used, is known to the end.
#[test]
fn a_finger_is_down_until_what_it_was_on_has_answered() {
    use haiiro_iced::iced;
    use iced::advanced::renderer::Headless;
    use iced::advanced::{Layout, Shell, clipboard, layout, widget::Tree};
    use iced::widget::{Space, mouse_area};
    use iced::{Element, Event, Point, Rectangle, Size, mouse::Cursor, touch};
    let new = <iced::Renderer as Headless>::new(Default::default(), 16.into(), Some("tiny-skia"));
    let renderer = futures::executor::block_on(new).unwrap();
    let size = Size::new(40., 40.);
    let button: Element<'_, Message> = mouse_area(Space::new().width(40.).height(40.))
        .on_release(Message::Suspend)
        .into();
    let mut root: Element<'_, Message> = view::KeyTrap::new(button).into();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
    let (id, position) = (touch::Finger(0), Point::new(20., 20.));
    let mut said = Vec::new();
    for event in [
        touch::Event::FingerPressed { id, position },
        touch::Event::FingerLifted { id, position },
    ] {
        root.as_widget_mut().update(
            &mut tree,
            &Event::Touch(event),
            Layout::new(&node),
            Cursor::Available(position),
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut said),
            &Rectangle::with_size(size),
        );
    }
    assert!(
        matches!(
            said[..],
            [Message::Touch(true), Message::Suspend, Message::Touch(false)]
        ),
        "{said:?}"
    );
}

/// A shell that stalls for longer than the timer (waking the screens) finds that it ran out before
/// the keys that waited, though nobody stopped typing.
#[test]
fn a_stall_does_not_clear_what_is_typed() {
    let ctx = ctx();
    let (mut lock, _) = lock_with("ab");
    let _ = lock.activate(&ctx);
    let ran_out = |lock: &mut Lock| {
        let _ = lock.update(Message::Expire(lock.clear.generation()), &ctx);
    };
    tap(&mut lock, Key::Character("a".into()), Some("a"), &ctx);
    ran_out(&mut lock);
    tap(&mut lock, Key::Character("b".into()), Some("b"), &ctx);
    assert_eq!(lock.auth.typed.as_str(), "ab");
    ran_out(&mut lock);
    assert_eq!(lock.auth.typed.as_str(), "ab", "one more look for keys");
    ran_out(&mut lock);
    assert!(lock.auth.typed.is_empty());
    let _ = std::fs::remove_file(&lock.flag);
}

/// What a finger sets off anywhere on the screen, each once.
fn under_a_finger(shown: view::Shown) -> Vec<String> {
    use haiiro_iced::iced;
    use iced::advanced::renderer::Headless;
    use iced::advanced::{Layout, Shell, clipboard, layout, widget::Tree};
    use iced::{Event, Point, Rectangle, Size, mouse::Cursor, touch};
    let size = Size::new(1280., 720.);
    let new = <iced::Renderer as Headless>::new(Default::default(), 16.into(), Some("tiny-skia"));
    let renderer = futures::executor::block_on(new).unwrap();
    let mut root = view::view(shown, &entry::Entry::default());
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
    let mut out = Vec::new();
    for (x, y) in (0..720)
        .step_by(10)
        .flat_map(|y| (0..1280).step_by(10).map(move |x| (x, y)))
    {
        let position = Point::new(x as f32, y as f32);
        let id = touch::Finger(0);
        for event in [
            touch::Event::FingerPressed { id, position },
            touch::Event::FingerLifted { id, position },
        ] {
            let mut said = Vec::new();
            root.as_widget_mut().update(
                &mut tree,
                &Event::Touch(event),
                Layout::new(&node),
                Cursor::Available(position),
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut said),
                &Rectangle::with_size(size),
            );
            out.extend(
                said.iter()
                    .filter(|m| !matches!(m, Message::Touch(_)))
                    .map(|m| format!("{m:?}")),
            );
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn a_finger_reaches_the_alarm_and_the_music() {
    let (lock, _, _) = ringing_lock("finger", 1);
    let mut shown = lock.shown(&ctx());
    shown.reduced_motion = true;
    let media = |can_next| view::Media {
        words: "♪ song".into(),
        playing: true,
        can_previous: true,
        can_toggle: true,
        can_next,
    };
    shown.media = Some(media(true));
    let all = under_a_finger(shown.clone());
    for m in [
        "SnoozeAlarm",
        "Media(Previous(None))",
        "Media(PlayPause(None))",
        "Media(Next(None))",
        "Arm(Reboot)",
    ] {
        assert!(all.iter().any(|a| a == m), "{m} in {all:?}");
    }
    shown.media = Some(media(false));
    let all = under_a_finger(shown);
    assert!(!all.iter().any(|a| a == "Media(Next(None))"), "{all:?}");
}

/// `keyring/unlock.sh` hands the daemon that runs the password as it was typed, and starts one
/// only where none listens.
#[test]
fn the_keyring_gets_the_password_as_it_is() {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    if !Command::new("python3")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        eprintln!("no python3; skipped");
        return;
    }
    let password = r"  pa\ss wo\\rd  ";
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    let run = tmp.path().join("run");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(run.join("keyring")).unwrap();
    let started = tmp.path().join("started");
    let daemon = format!("#!/usr/bin/env bash\ncat > '{}'\n", started.display());
    crate::services::testing::write_script(&bin.join("gnome-keyring-daemon"), &daemon);
    // the login keyring is locked
    crate::services::testing::write_script(&bin.join("busctl"), "#!/usr/bin/env bash\necho b true\n");
    let killed = tmp.path().join("killed");
    let killall = format!("#!/usr/bin/env bash\n: > '{}'\n", killed.display());
    crate::services::testing::write_script(&bin.join("killall"), &killall);
    let unlock = || {
        let path = std::env::var("PATH").unwrap();
        let mut child = Command::new("bash")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/keyring/unlock.sh"))
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("XDG_RUNTIME_DIR", &run)
            .env_remove("GNOME_KEYRING_CONTROL")
            .env_remove("UNLOCK_PASSWORD")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let line = format!("{password}\n");
        child.stdin.take().unwrap().write_all(line.as_bytes()).unwrap();
        child.wait().unwrap().success()
    };

    assert!(unlock());
    assert_eq!(std::fs::read_to_string(&started).unwrap(), password);
    std::fs::remove_file(&started).unwrap();

    let socket = std::os::unix::net::UnixListener::bind(run.join("keyring/control")).unwrap();
    // 0: unlocked, 1: another password
    for (answer, good) in [(0u32, true), (1, false)] {
        let socket = socket.try_clone().unwrap();
        let heard = std::thread::spawn(move || {
            let (mut client, _) = socket.accept().unwrap();
            let mut head = [0; 13];
            client.read_exact(&mut head).unwrap();
            let number = |at: usize| u32::from_be_bytes(head[at..at + 4].try_into().unwrap());
            let mut said = vec![0; number(9) as usize];
            client.read_exact(&mut said).unwrap();
            assert_eq!((head[0], number(1), number(5)), (0, 12 + number(9), 1));
            client
                .write_all(&[8u32.to_be_bytes(), answer.to_be_bytes()].concat())
                .unwrap();
            String::from_utf8(said).unwrap()
        });
        assert_eq!(unlock(), good);
        assert_eq!(heard.join().unwrap(), password);
    }
    assert!(
        !started.exists() && !killed.exists(),
        "the daemon that runs is left alone"
    );
}
