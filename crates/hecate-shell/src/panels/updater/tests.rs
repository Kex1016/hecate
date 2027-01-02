use iced::keyboard::key::Code;

use super::jobs::{ASKS_NEW, BY_YOU, ItemState, NOT_STARTED};
use super::*;
use crate::core::arm::DELAY;
use crate::services::updates::Source as Found;
use crate::services::updates::flatpak::Ask;

fn state() -> updates::State {
    updates::State {
        available: true,
        tool: "/bin/update-cakeos".into(),
        ..Default::default()
    }
}

fn updater() -> Updater {
    Updater {
        info: Arc::new(state()),
        ..Updater::default()
    }
}

fn app(id: &str) -> App {
    App {
        id: id.into(),
        name: id.into(),
        from: "1".into(),
        to: "2".into(),
        branch: "stable".into(),
        origin: "flathub".into(),
        reference: format!("app/{id}/x86_64/stable"),
        inst: flatpak::Inst::User,
        runtime: false,
        size: 100,
        running: false,
        more: Vec::new(),
        moved: None,
    }
}

fn greedy(id: &str) -> App {
    let mut a = app(id);
    a.more = vec![Ask {
        rank: 1,
        key: "file=xdg-documents:2".into(),
        what: "read and change everything in your home folder".into(),
        before: None,
    }];
    a
}

fn with_apps(apps: Vec<App>) -> Updater {
    let mut s = state();
    s.flatpak = Found {
        found: Some(flatpak::Report {
            apps,
            installed: 3,
            silent: Vec::new(),
        }),
        at: 1,
        error: None,
    };
    Updater {
        info: Arc::new(s),
        open: true,
        mapped: true,
        ..Updater::default()
    }
}

fn device() -> fwupd::Device {
    fwupd::Device {
        id: "08d4".into(),
        name: "Drive".into(),
        version: "1".into(),
        supported: true,
        reboot: true,
        upgrade: Some(fwupd::Release {
            version: "2".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn with_device(d: fwupd::Device) -> Updater {
    let mut s = state();
    s.firmware = Found {
        found: Some(fwupd::Report {
            devices: vec![d],
            fetched: None,
        }),
        at: 1,
        error: None,
    };
    Updater {
        info: Arc::new(s),
        open: true,
        mapped: true,
        step: Some(Page::Firmware),
        ..Updater::default()
    }
}

fn ctx() -> Ctx {
    Ctx::new(Arc::new(crate::config::Config::default()))
}

fn press(u: &mut Updater, key: Key, code: Code) {
    let _ = u.handle(
        Message::Key(key, Modifiers::default(), false, Physical::Code(code)),
        &ctx(),
    );
}

fn lift(u: &mut Updater, code: Code) {
    let _ = u.handle(Message::KeyUp(Physical::Code(code)), &ctx());
}

fn y(u: &mut Updater) {
    press(u, Key::Character("y".into()), Code::KeyY);
}

/// The question has been on screen, all of it, for a while.
fn wake(u: &mut Updater) {
    assert!(u.asking.is_some(), "asking");
    let _ = u.handle(Message::Drawn, &ctx());
    let _ = u.handle(Message::Seen(true), &ctx());
    u.consent.arm.backdate();
}

#[test]
fn a_wrong_password_sends_you_back_to_the_prompt() {
    let mut u = updater();
    u.open = true;
    u.applying = true;
    assert_eq!(u.page(), Page::Progress);
    let _ = u.handle(Message::Refused(1, vec!["Sorry, try again.".into()]), &ctx());
    assert_eq!((u.outcome, u.page()), (Outcome::WrongPassword, Page::Password));
    assert!(!u.applying);
    // anything else that kept it from starting says so
    let mut busy = updater();
    busy.applying = true;
    let why = vec!["!!! an update is running already".into()];
    let _ = busy.handle(Message::Refused(75, why), &ctx());
    assert_eq!(busy.outcome, Outcome::Failed);
    assert_eq!(busy.result_line, "an update is running already");
}

/// Once it runs, the password was right, whatever a build prints.
#[test]
fn a_failed_build_is_not_a_wrong_password() {
    let mut u = updater();
    u.open = true;
    u.applying = true;
    let said = vec![
        "connection reset, will try again".into(),
        "!!! the build broke".into(),
    ];
    let _ = u.handle(Message::Lines(said), &ctx());
    let _ = u.handle(Message::Exit(1), &ctx());
    assert_eq!((u.outcome, u.page()), (Outcome::Failed, Page::Progress));
    assert_eq!(u.result_line, "the build broke");
}

/// The shell that comes up during an update shows it, and how it ended.
#[test]
fn a_new_shell_takes_the_running_update_over() {
    let mut u = updater();
    let looks = u.event(&Event::Enabled(true), &ctx());
    assert_eq!(looks.units(), 1, "it looks for one as it starts");
    let _ = u.handle(Message::Left(None), &ctx());
    assert!(!u.applying);
    let run = Run::new(Mode::Switch);
    let _ = u.handle(Message::Left(Some(run.clone())), &ctx());
    assert!(u.applying && u.busy() && u.apply_mode == Mode::Switch);
    let _ = u.handle(Message::Lines(vec!["==> Rebuilding the system".into()]), &ctx());
    assert_eq!(u.result_line, "Rebuilding the system");
    let _ = u.exited(0);
    assert_eq!(u.result_line, "CakeOS is up to date");
    let _ = u.set_open(true);
    assert_eq!(u.page(), Page::Progress, "the end is shown at the next opening");
}

#[test]
fn a_failure_names_what_went_wrong() {
    let mut u = updater();
    u.applying = true;
    u.log.push("!!! the build broke");
    let _ = u.exited(1);
    assert_eq!(u.outcome, Outcome::Failed);
    assert_eq!(u.result_line, "the build broke");
    let mut quiet = updater();
    quiet.applying = true;
    let _ = quiet.exited(3);
    assert_eq!(quiet.result_line, "The update failed (exit code 3)");
}

#[test]
fn a_boot_update_asks_for_a_restart() {
    let mut u = updater();
    u.applying = true;
    u.apply_mode = Mode::Boot;
    let _ = u.exited(0);
    assert_eq!(
        (u.outcome, u.result_line.as_str()),
        (Outcome::Ok, "Restart to finish the update")
    );
    assert_eq!(u.page(), Page::Progress);
}

#[test]
fn escape_goes_back_one_step_then_out() {
    let mut u = updater();
    u.open = true;
    u.mapped = true;
    u.step = Some(Page::Password);
    let _ = u.back();
    assert_eq!(u.page(), Page::Overview);
    assert!(u.open);
    let _ = u.back();
    assert!(!u.open);
}

#[test]
fn the_password_is_not_kept_after_it_is_sent() {
    let mut u = updater();
    u.password = String::from("hunter2").into();
    u.mode = Mode::Switch;
    let _ = u.submit();
    assert!(u.password.is_empty() && u.applying);
    assert_eq!(u.apply_mode, Mode::Switch);
    // an empty password is not sent
    let mut e = updater();
    let _ = e.submit();
    assert!(!e.applying);
}

#[test]
fn an_app_that_asks_for_more_waits_for_its_own_yes() {
    let mut u = with_apps(vec![app("a"), greedy("b")]);
    let _ = u.handle(Message::UpdateAll, &ctx());
    assert_eq!(u.page(), Page::Apps);
    assert!(
        u.asking.is_some() && !u.apps.running(),
        "nothing starts before the answer"
    );
    assert_eq!(u.at, 1, "the asking app is the one shown");
    // at once: a key already on its way
    y(&mut u);
    lift(&mut u, Code::KeyY);
    assert!(u.asking.is_some());
    let _ = u.handle(Message::Yes, &ctx());
    assert!(u.asking.is_some(), "the button sleeps as long");
    wake(&mut u);
    y(&mut u);
    assert!(u.asking.is_some(), "a yes is the key coming up");
    lift(&mut u, Code::KeyY);
    assert!(u.asking.is_none() && u.apps.running());
    assert_eq!(u.page(), Page::Updating);
}

#[test]
fn a_held_key_is_not_a_yes() {
    let mut u = with_apps(vec![greedy("b")]);
    let _ = u.handle(Message::UpdateAll, &ctx());
    wake(&mut u);
    // the toolkit reports a held key's repeats as presses of their own
    y(&mut u);
    y(&mut u);
    y(&mut u);
    lift(&mut u, Code::KeyY);
    assert!(u.asking.is_some());
    // held from before the question woke
    let _ = u.handle(Message::UpdateAll, &ctx());
    let _ = u.handle(Message::Drawn, &ctx());
    let _ = u.handle(Message::Seen(true), &ctx());
    y(&mut u);
    std::thread::sleep(DELAY);
    lift(&mut u, Code::KeyY);
    assert!(u.asking.is_some(), "pressed too early");
    y(&mut u);
    lift(&mut u, Code::KeyY);
    assert!(u.asking.is_none(), "a new press answers");
}

/// Enter or Space on a focused button arrives as the button's message, repeats included.
#[test]
fn a_held_key_does_not_press_the_yes_button() {
    let mut u = with_apps(vec![greedy("b")]);
    let _ = u.handle(Message::UpdateAll, &ctx());
    wake(&mut u);
    // down since before the question, and the button has the focus
    let _ = u.handle(
        Message::Key(
            Key::Named(Named::Enter),
            Modifiers::default(),
            true,
            Physical::Code(Code::Enter),
        ),
        &ctx(),
    );
    let _ = u.handle(Message::Yes, &ctx());
    assert!(u.asking.is_some(), "the repeat presses nothing");
    lift(&mut u, Code::Enter);
    let _ = u.handle(Message::Yes, &ctx());
    assert!(u.asking.is_none() && u.apps.running());
}

#[test]
fn enter_is_skip() {
    let mut u = with_apps(vec![app("a"), greedy("b")]);
    let _ = u.handle(Message::UpdateAll, &ctx());
    press(&mut u, Key::Named(Named::Enter), Code::Enter);
    assert!(u.asking.is_none() && u.apps.running());
    let skipped: Vec<&ItemState> = u.apps.items.iter().map(|i| &i.state).collect();
    assert_eq!(skipped, [&ItemState::Checking, &ItemState::Skipped(BY_YOU)]);
    // skipping the only one starts nothing
    let mut one = with_apps(vec![greedy("b")]);
    let _ = one.handle(Message::UpdateOne(0), &ctx());
    press(&mut one, Key::Named(Named::Escape), Code::Escape);
    assert!(one.asking.is_none() && !one.apps.running() && one.open);
}

#[test]
fn nothing_new_starts_under_the_lock() {
    let mut u = with_apps(vec![greedy("b")]);
    let mut locked = ctx();
    locked.locking = true;
    let _ = u.handle(Message::UpdateAll, &locked);
    assert!(u.asking.is_none() && !u.apps.running());
    let _ = u.handle(Message::UpdateAll, &ctx());
    wake(&mut u);
    let _ = u.handle(Message::Yes, &locked);
    assert!(u.asking.is_some());
}

#[test]
fn an_update_that_asks_for_more_than_was_seen_is_not_installed() {
    let commit = Some("c".repeat(64));
    let mut job = AppsJob::new(vec![app("a"), app("b")], &[]);
    job.next();
    let more = greedy("x").more;
    assert_eq!(job.allowed(found(commit.clone(), &more)), None);
    assert_eq!(job.items[0].state, ItemState::Skipped(ASKS_NEW));
    job.next();
    let args = job.allowed(found(commit.clone(), &[])).expect("nothing new");
    assert_eq!(
        args,
        [
            "update".to_owned(),
            "--user".into(),
            "-y".into(),
            format!("--commit={}", "c".repeat(64)),
            "app/b/x86_64/stable".into()
        ]
    );
    // an unreachable remote installs nothing
    let mut job = AppsJob::new(vec![app("a")], &[]);
    job.next();
    assert_eq!(job.allowed(found(None, &[])), None);
    // the system helper takes no named commit
    let mut system = app("a");
    system.inst = flatpak::Inst::System;
    let mut job = AppsJob::new(vec![system], &[]);
    job.next();
    let args = job.allowed(found(commit, &[])).unwrap();
    assert!(!args.iter().any(|a| a.starts_with("--commit")));
}

#[test]
fn one_app_failing_leaves_the_others() {
    let commit = Some("c".repeat(64));
    let mut job = AppsJob::new(vec![app("a"), app("b")], &[]);
    job.next();
    job.allowed(found(commit.clone(), &[]));
    job.line("Updating… ██ 40%".into());
    assert_eq!(job.items[0].state, ItemState::Running(0.4));
    assert_eq!(job.fetched(), (40, 200));
    job.line("error: While pulling: No space left on device".into());
    job.exit(1);
    job.next();
    job.allowed(found(commit, &[]));
    job.exit(0);
    assert!(job.next().is_none() && job.finished && job.disk_full);
    assert_eq!(job.summary(), ["1 app updated.", "a was not: the disk is full."]);
}

#[test]
fn stopping_finishes_the_current_one_only() {
    let mut job = AppsJob::new(vec![app("a"), app("b")], &[]);
    job.next();
    job.allowed(found(Some("c".repeat(64)), &[]));
    job.stop_after = true;
    job.exit(0);
    assert!(job.next().is_none());
    assert_eq!(job.items[1].state, ItemState::Skipped(NOT_STARTED));
}

#[test]
fn firmware_asks_first_and_defaults_to_not_now() {
    let mut u = with_device(device());
    press(&mut u, Key::Character("u".into()), Code::KeyU);
    let _ = u.handle(Message::Device(0), &ctx());
    assert!(u.asking.is_some() && u.firmware.is_none());
    press(&mut u, Key::Named(Named::Enter), Code::Enter);
    assert!(u.asking.is_none() && u.firmware.is_none());
}

#[test]
fn firmware_is_refused_on_battery_instead_of_asked_about() {
    let mut u = with_device(device());
    u.power = Arc::new(upower::State {
        on_battery: true,
        ..Default::default()
    });
    let _ = u.handle(Message::Device(0), &ctx());
    assert!(u.asking.is_none() && u.on_battery_at.is_some());
    // and a device that says so itself
    let mut low = device();
    low.needs_power = true;
    let mut u = with_device(low);
    let _ = u.handle(Message::Device(0), &ctx());
    assert!(u.asking.is_none() && u.on_battery_at.is_some());
}

#[test]
fn a_staged_device_only_offers_the_restart() {
    let mut staged = device();
    staged.staged = Some("2".into());
    let mut u = with_device(staged);
    let _ = u.handle(Message::Device(0), &ctx());
    assert!(u.asking.is_none());
    assert_eq!(u.page(), Page::Flashing);
    assert!(
        u.firmware
            .as_ref()
            .is_some_and(|f| !f.running() && f.waits_for_restart())
    );
}

#[test]
fn the_notification_says_what_waits() {
    let mut u = with_apps(vec![app("a")]);
    let mut s = (*u.info).clone();
    s.system.found = Some(Status::parse(Some(r#"{"behind":6,"commits":[]}"#)));
    s.count = 7;
    u.info = Arc::new(s);
    assert_eq!(
        notice_words(&u.info),
        ("7 updates".to_owned(), "cakeos 6 commits, apps 1".to_owned())
    );
}

fn found(commit: Option<String>, asks: &[Ask]) -> flatpak::Compared {
    flatpak::Compared {
        commit,
        asks: asks.to_vec(),
        moved: None,
        via: Vec::new(),
    }
}

fn compared(commit: &str, app: &App, moved: Option<&str>) -> flatpak::Compared {
    flatpak::Compared {
        commit: Some(commit.into()),
        asks: app.more.clone(),
        moved: moved.map(str::to_owned),
        via: Vec::new(),
    }
}

#[test]
fn an_app_that_was_replaced_since_the_check_is_not_installed() {
    let a = app("a");
    let mut job = AppsJob::new(vec![a.clone()], &[]);
    job.next();
    assert_eq!(
        job.allowed(compared("c", &a, Some("app/org.b/x86_64/stable"))),
        None
    );
    assert_eq!(job.items[0].state, ItemState::Skipped(jobs::MOVED));
}

#[test]
fn a_replaced_app_that_was_agreed_to_is_updated_without_a_named_commit() {
    let mut a = app("a");
    a.moved = Some(flatpak::Moved {
        reference: "app/org.b/x86_64/stable".into(),
        id: "org.b".into(),
    });
    let mut job = AppsJob::new(vec![a.clone()], &[]);
    job.next();
    let args = job
        .allowed(compared("c", &a, Some("app/org.b/x86_64/stable")))
        .unwrap();
    assert_eq!(args, ["update", "--user", "-y", a.reference.as_str()]);
}

#[test]
fn an_update_flatpak_did_nothing_for_is_not_called_updated() {
    let a = app("a");
    let mut job = AppsJob::new(vec![a.clone()], &[]);
    job.next();
    job.allowed(compared("c", &a, None));
    for line in ["Looking for updates\u{2026}", "Nothing to update."] {
        job.line(line.into());
    }
    job.exit(0);
    job.next();
    assert_eq!(job.summary()[0], "Nothing was updated.");
    assert_eq!(
        job.summary()[1],
        format!("{} was not: flatpak had nothing to update.", a.name)
    );
}

/// `fwupdmgr --assume-yes` skips its own warnings: the question carries them.
#[test]
fn the_firmware_question_carries_the_warnings_that_assume_yes_skips() {
    let said = |d: &fwupd::Device| {
        logic::firmware_words(d)
            .into_iter()
            .map(|(words, _)| words)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let plain = said(&device());
    assert!(plain.contains("Your files are not touched."), "{plain}");
    let mut d = device();
    d.affects_fde = true;
    d.unusable = true;
    d.also = vec!["Controller".into(), "Hub".into()];
    let all = said(&d);
    assert!(all.contains("recovery key"), "{all}");
    assert!(!all.contains("files are not touched"), "{all}");
    assert!(all.contains("may not work while it is written"), "{all}");
    assert!(all.contains("also writes Controller, Hub"), "{all}");
    let warned = logic::firmware_words(&d);
    assert!(
        warned
            .iter()
            .any(|(w, warns)| *warns && w.contains("recovery key"))
    );
}

#[test]
fn what_the_device_asks_for_is_kept_while_it_is_written() {
    let mut u = with_device(device());
    u.firmware = Some(FwJob::new(device()));
    let _ = u.handle(Message::FwRequest("Plug it in again.".into()), &ctx());
    assert_eq!(
        u.firmware.as_ref().unwrap().request.as_deref(),
        Some("Plug it in again.")
    );
}

/// The toolkit sends a held key's repeats as presses: one that was down before the question
/// is not a yes.
#[test]
fn a_key_held_from_before_the_question_is_not_a_yes() {
    let mut u = with_apps(vec![greedy("b")]);
    y(&mut u);
    let _ = u.handle(Message::UpdateAll, &ctx());
    wake(&mut u);
    // the first repeat comes after the half second, and the key is let go before the second
    y(&mut u);
    lift(&mut u, Code::KeyY);
    assert!(u.asking.is_some());
    y(&mut u);
    lift(&mut u, Code::KeyY);
    assert!(u.asking.is_none(), "a new press answers");
}

/// A job that ended while the window was away is the first thing shown, once.
#[test]
fn what_ended_while_the_window_was_away_is_shown() {
    let reopen = |u: &mut Updater| {
        let _ = u.set_open(true);
        u.page()
    };
    let mut u = with_apps(vec![app("a")]);
    let _ = u.handle(Message::UpdateAll, &ctx());
    let _ = u.set_open(false);
    let _ = u.handle(
        Message::Compared("app/a/x86_64/stable".into(), found(None, &[])),
        &ctx(),
    );
    assert!(u.apps.finished);
    assert_eq!(reopen(&mut u), Page::Updating);
    let _ = u.set_open(false);
    assert_eq!(reopen(&mut u), Page::Overview, "seen");

    let mut u = with_device(device());
    u.firmware = Some(FwJob::new(device()));
    u.step = Some(Page::Flashing);
    let _ = u.set_open(false);
    let _ = u.handle(Message::FwStep(Step::Exit(1)), &ctx());
    assert_eq!(reopen(&mut u), Page::Flashing);

    for (code, outcome) in [(1, Outcome::Failed), (0, Outcome::Ok)] {
        let mut u = updater();
        u.applying = true;
        let _ = u.handle(Message::Exit(code), &ctx());
        assert_eq!(reopen(&mut u), Page::Progress);
        assert_eq!(u.outcome, outcome);
        let _ = u.set_open(false);
        assert_eq!(reopen(&mut u), Page::Overview);
    }
}

/// What flatpak says it replaces while it updates is held against what was asked about.
#[test]
fn a_replacement_nobody_was_asked_about_is_an_error() {
    let line =
        |to: &str| format!("Info: app org.a branch stable is end-of-life, in favor of {to} branch stable");
    for (via, to, done) in [
        (vec!["org.b".to_owned()], "org.b", true),
        (vec!["org.b".to_owned()], "org.evil", false),
        (vec![], "org.evil", false),
    ] {
        let mut a = app("org.a");
        if !via.is_empty() {
            a.moved = Some(flatpak::Moved {
                reference: "app/org.b/x86_64/stable".into(),
                id: "org.b".into(),
            });
        }
        let mut job = AppsJob::new(vec![a.clone()], &[]);
        job.next();
        let moved = a.moved.as_ref().map(|m| m.reference.as_str());
        let found = flatpak::Compared {
            via: via.clone(),
            ..compared("c", &a, moved)
        };
        job.allowed(found).unwrap();
        job.line("Info: runtime org.p branch 1 is end-of-life, in favor of org.q branch 1".into());
        job.line(line(to));
        job.exit(0);
        if done {
            assert_eq!(job.items[0].state, ItemState::Done, "{via:?} {to}");
        } else {
            assert_eq!(
                job.items[0].state,
                ItemState::Failed("flatpak put org.evil in its place, which you weren't asked about".into()),
                "{via:?}"
            );
        }
    }
}

fn answered_by_y(u: &mut Updater) -> bool {
    y(u);
    lift(u, Code::KeyY);
    u.asking.is_none()
}

/// The wait counts from the drawing, not from the question.
#[test]
fn a_question_that_was_not_drawn_takes_no_yes() {
    let mut u = with_apps(vec![greedy("b")]);
    let _ = u.handle(Message::UpdateAll, &ctx());
    let _ = u.handle(Message::Seen(true), &ctx());
    std::thread::sleep(DELAY + std::time::Duration::from_millis(50));
    assert!(!answered_by_y(&mut u));
    let _ = u.handle(Message::Drawn, &ctx());
    assert!(!answered_by_y(&mut u), "only just drawn");
    std::thread::sleep(DELAY + std::time::Duration::from_millis(50));
    assert!(answered_by_y(&mut u));
}

#[test]
fn no_yes_to_what_was_not_shown() {
    let mut u = with_apps(vec![greedy("b"), greedy("c")]);
    let _ = u.handle(Message::UpdateAll, &ctx());
    let _ = u.handle(Message::Drawn, &ctx());
    u.consent.arm.backdate();
    assert!(!answered_by_y(&mut u), "the end was never on screen");
    let _ = u.handle(Message::Yes, &ctx());
    assert!(u.asking.is_some(), "nor by its button");
    // down before the end came into view
    y(&mut u);
    let _ = u.handle(Message::Seen(true), &ctx());
    lift(&mut u, Code::KeyY);
    assert!(u.asking.is_some());
    y(&mut u);
    lift(&mut u, Code::KeyY);
    assert_eq!(u.agreed.len(), 1);
    // the next question has been seen by nobody yet
    let _ = u.handle(Message::Drawn, &ctx());
    u.consent.arm.backdate();
    assert!(!answered_by_y(&mut u));
}

/// A new list, another order or a row picked: the question is still the one asked, and it
/// is drawn from itself.
#[test]
fn the_question_stays_whatever_the_list_does() {
    let mut u = with_apps(vec![app("a"), greedy("b")]);
    let _ = u.handle(Message::UpdateAll, &ctx());
    let _ = u.handle(Message::Select(0), &ctx());
    let gone = with_apps(vec![app("z")]);
    let _ = u.handle(Message::State(gone.info.clone()), &ctx());
    let Some(Question::App(asked)) = u.asking.as_ref().map(|a| &a.question) else {
        panic!("still asking");
    };
    assert_eq!(asked.id, "b");
}

#[test]
fn a_question_says_all_of_it_and_the_gravest_first() {
    let mut a = greedy("Bottles");
    a.more = (0..10)
        .map(|i| Ask {
            rank: i,
            key: format!("k{i}"),
            what: format!("thing {i}"),
            before: (i == 0).then(|| "only its own folder".into()),
        })
        .collect();
    let (heading, lines, yes) = logic::app_question(&a);
    assert_eq!(heading, "Bottles 2 asks for more than 1 had.");
    assert_eq!(lines.len(), 10);
    assert_eq!(lines[0], "+ thing 0 · before: only its own folder");
    assert_eq!(lines[9], "+ thing 9");
    assert_eq!(yes, "update it anyway");
    a.moved = Some(flatpak::Moved {
        reference: "app/org.t.New/x86_64/1".into(),
        id: "org.t.New".into(),
    });
    let (heading, lines, yes) = logic::app_question(&a);
    assert_eq!(heading, "Bottles has been replaced by org.t.New.");
    assert_eq!((lines.len(), yes), (10, "replace it"));
    a.more.clear();
    assert_eq!(logic::app_question(&a).1, ["It asks for no permissions."]);
}

#[test]
fn a_replaced_app_is_not_said_to_ask_for_more() {
    let mut replaced = app("a");
    replaced.moved = Some(flatpak::Moved {
        reference: "app/org.b/x86_64/stable".into(),
        id: "org.b".into(),
    });
    assert_eq!(
        logic::held(&replaced),
        Some(("replaced by another app", "replaced"))
    );
    assert_eq!(
        logic::held(&greedy("a")),
        Some(("asks for more than before", "asks for more"))
    );
    assert_eq!(logic::held(&app("a")), None);
}

#[test]
fn a_remote_that_did_not_answer_is_named() {
    let names = |n: &[&str]| n.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    assert_eq!(logic::silent_note(&[]), None);
    assert_eq!(
        logic::silent_note(&names(&["beta"])).unwrap(),
        "couldn't ask beta: what waits there isn't listed"
    );
    assert_eq!(
        logic::silent_note(&names(&["a", "b", "c"])).unwrap(),
        "couldn't ask a, b and c: what waits there isn't listed"
    );
}

/// fwupd passes on what the device and its vendor wrote.
#[test]
fn what_fwupd_says_is_made_safe_to_draw() {
    let mut job = FwJob::new(device());
    job.line("the drive said \u{202e}no\u{200b}".into());
    job.exit(1);
    assert_eq!(job.result, Some(Err("the drive said no".into())));
}
