//! Settings › privacy: where the keys go, what a question takes, and what a switch writes. The
//! store is tested in `grants/tests.rs`, the list in `apps/tests.rs`.

use std::collections::BTreeMap;

use haiiro_iced::iced::keyboard::Modifiers;
use haiiro_iced::testing::press_stays;

use super::grants::Entry;
use super::*;
use crate::config::Config;
use crate::core::panel::Panel;

struct Rig {
    page: State,
    settings: Settings,
    ctx: Ctx,
}

fn allowed(app: &str) -> Entry {
    Entry {
        table: "background",
        id: "background".into(),
        apps: BTreeMap::from([(app.to_owned(), vec!["yes".to_owned()])]),
        token: None,
    }
}

impl Rig {
    fn new() -> Rig {
        let config = Arc::new(Config::default());
        let mut settings = Settings::new(config.clone());
        settings.zone = Zone::Page;
        let page = State {
            known: Some(Ok(Known {
                entries: vec![allowed("alpha"), allowed("beta")],
                ..Known::default()
            })),
            recent: Some(Ok(Recent {
                remember: true,
                days: Some(30),
                count: 212,
            })),
            clips: Some(143),
            ..State::default()
        };
        Rig {
            page,
            settings,
            ctx: Ctx::new(config),
        }
    }

    fn key(&mut self, key: Key) -> Keyed<Msg> {
        self.page
            .key(&mut self.settings, &key, Modifiers::empty(), false, &self.ctx)
    }

    fn named(&mut self, key: Named) {
        let _ = self.key(Key::Named(key));
    }

    fn typed(&mut self, keys: &str) {
        for c in keys.chars() {
            let _ = self.key(Key::Character(c.to_string().into()));
        }
    }

    fn at(&self) -> Cursor {
        self.page.cursor
    }

    /// The chosen app's "run in the background" line.
    fn background_row(&self) -> usize {
        let apps = self.page.apps(&self.ctx);
        self.page
            .chosen(&apps)
            .unwrap()
            .rows
            .iter()
            .position(|r| r.may == "run in the background")
            .unwrap()
    }

    fn chosen(&self) -> String {
        let apps = self.page.apps(&self.ctx);
        self.page.chosen(&apps).unwrap().name.clone()
    }

    /// Ask to forget what the first app may do in the background.
    fn ask(&mut self) {
        self.typed("l");
        for _ in 0..self.background_row() {
            self.typed("j");
        }
        self.typed("x");
    }

    fn view(&self) -> Element<'_, Msg> {
        view::page(&self.page, &self.settings, &self.ctx)
    }

    /// The page as the window draws it, and what its widgets say then.
    fn draw(&mut self) {
        let said = {
            let mut ui = haiiro_iced::testing::Ui::new(self.view());
            let mut said = ui.send(&[haiiro_iced::testing::redraw()]);
            said.extend(ui.send(&[haiiro_iced::testing::redraw()]));
            said
        };
        for msg in said {
            let _ = self.page.update(&mut self.settings, msg, &self.ctx);
        }
    }

    fn ready(&mut self) {
        self.page.ask.as_mut().unwrap().arm.backdate();
    }
}

#[test]
fn j_and_k_walk_the_apps_and_the_settings_under_them() {
    let mut rig = Rig::new();
    assert_eq!(rig.at(), Cursor::App);
    assert_eq!(rig.chosen(), "alpha");
    rig.typed("j");
    assert_eq!((rig.at(), rig.chosen().as_str()), (Cursor::App, "beta"));
    for item in ITEMS {
        rig.typed("j");
        assert_eq!(rig.at(), Cursor::Item(item));
    }
    rig.typed("j");
    assert_eq!(rig.at(), Cursor::Item(Item::ForgetFiles), "the end");
    for _ in 0..ITEMS.len() {
        rig.typed("k");
    }
    assert_eq!((rig.at(), rig.chosen().as_str()), (Cursor::App, "beta"));
    rig.typed("kk");
    assert_eq!((rig.at(), rig.chosen().as_str()), (Cursor::App, "alpha"));
}

#[test]
fn tab_and_the_arrows_go_between_the_apps_and_what_they_may() {
    let mut rig = Rig::new();
    rig.named(Named::Tab);
    assert_eq!(rig.at(), Cursor::Grant(0));
    rig.named(Named::Tab);
    assert_eq!(rig.at(), Cursor::App);
    rig.typed("l");
    assert_eq!(rig.at(), Cursor::Grant(0));
    rig.typed("jj");
    assert_eq!(rig.at(), Cursor::Grant(2));
    rig.typed("h");
    assert_eq!(rig.at(), Cursor::App);
    assert_eq!(rig.chosen(), "alpha");
}

#[test]
fn search_escape_and_shortcuts_are_the_windows() {
    let mut rig = Rig::new();
    assert!(matches!(rig.key(Key::Character("/".into())), Keyed::Pass));
    assert!(matches!(rig.key(Key::Named(Named::Escape)), Keyed::Back));
    let ctrl = rig.page.key(
        &mut rig.settings,
        &Key::Character("x".into()),
        Modifiers::CTRL,
        false,
        &rig.ctx,
    );
    assert!(matches!(ctrl, Keyed::Pass));
    // in the lower half Tab is the window's again
    for _ in 0..3 {
        rig.typed("j");
    }
    assert!(matches!(rig.key(Key::Named(Named::Tab)), Keyed::Pass));
}

#[test]
fn x_asks_and_nothing_is_taken_until_the_answer() {
    let mut rig = Rig::new();
    rig.ask();
    let ask = rig.page.ask.as_ref().expect("a question");
    assert_eq!(ask.title, "forget that alpha may run in the background?");
    assert_eq!(
        ask.doing,
        Doing::Revoke(vec![Target::Perm {
            table: "background",
            id: "background".into(),
            app: "alpha".into()
        }])
    );
    assert!(!ask.yes, "the keys rest on keep");
    // too soon
    rig.typed("f");
    assert!(rig.page.ask.is_some(), "f at once does nothing");
    rig.ready();
    rig.typed("f");
    assert!(rig.page.ask.is_none(), "answered");
}

#[test]
fn enter_on_a_question_keeps_unless_moved_to_forget() {
    let mut rig = Rig::new();
    rig.ask();
    rig.ready();
    rig.named(Named::Enter);
    assert!(rig.page.ask.is_none());
    let row = rig.at();
    rig.typed("x");
    rig.named(Named::ArrowRight);
    assert!(rig.page.ask.as_ref().unwrap().yes);
    rig.named(Named::Enter);
    assert!(rig.page.ask.is_some(), "too soon for Enter too");
    // Escape keeps, at any time
    rig.named(Named::Escape);
    assert!(rig.page.ask.is_none());
    assert_eq!(rig.at(), row, "back where it was");
}

#[test]
fn a_question_takes_every_key() {
    let mut rig = Rig::new();
    rig.ask();
    let at = rig.at();
    rig.typed("jk/xXms");
    assert_eq!(rig.at(), at);
    assert!(rig.page.ask.is_some());
}

#[test]
fn a_click_answers_after_the_same_wait() {
    let mut rig = Rig::new();
    rig.ask();
    let _ = rig.page.update(&mut rig.settings, Msg::Yes, &rig.ctx);
    assert!(rig.page.ask.is_some(), "too soon");
    // while the question is up, the page behind it takes no click
    let _ = rig
        .page
        .update(&mut rig.settings, Msg::Choose("beta".into()), &rig.ctx);
    assert_eq!(rig.chosen(), "alpha");
    rig.ready();
    let _ = rig.page.update(&mut rig.settings, Msg::Yes, &rig.ctx);
    assert!(rig.page.ask.is_none());
}

/// Enter on a focused button asks, and the panel hears of the same Enter as taken.
#[test]
fn a_key_a_button_took_answers_nothing() {
    let mut rig = Rig::new();
    rig.ask();
    rig.ready();
    let enter = Key::Named(Named::Enter);
    let _ = rig
        .page
        .key(&mut rig.settings, &enter, Modifiers::empty(), true, &rig.ctx);
    assert!(rig.page.ask.is_some());
}

#[test]
fn x_all_takes_everything_of_the_app() {
    let mut rig = Rig::new();
    rig.typed("X");
    let ask = rig.page.ask.as_ref().unwrap();
    assert_eq!(ask.title, "forget everything alpha was allowed?");
    assert!(matches!(&ask.doing, Doing::Revoke(t) if t.len() == 1));
}

#[test]
fn f_on_a_forget_row_asks_and_says_how_many() {
    let mut rig = Rig::new();
    rig.page.cursor = Cursor::Item(Item::ForgetClips);
    rig.typed("f");
    let ask = rig.page.ask.take().unwrap();
    assert_eq!(ask.title, "forget 143 clipboard entries?");
    assert!(ask.danger && ask.doing == Doing::Clips);
    rig.page.cursor = Cursor::Item(Item::ForgetFiles);
    rig.named(Named::Enter);
    let ask = rig.page.ask.take().unwrap();
    assert_eq!(ask.title, "forget 212 recent files?");
    assert_eq!(ask.doing, Doing::Files);
    // nothing to forget, nothing to ask
    rig.page.clips = Some(0);
    rig.page.cursor = Cursor::Item(Item::ForgetClips);
    rig.typed("f");
    assert!(rig.page.ask.is_none());
    // f on a switch is nothing
    rig.page.cursor = Cursor::Item(Item::Keep);
    rig.typed("f");
    assert!(rig.page.ask.is_none());
}

#[test]
fn the_switches_write_the_shells_settings() {
    // the bus gives the tests a config home of their own
    if crate::services::testing::bus().is_none() {
        return;
    }
    let mut rig = Rig::new();
    let get = |rig: &Rig, k: &str| rig.settings.get(k);
    for (item, key, start) in [
        (Item::Keep, "clipboard.keep", true),
        (Item::SkipSecrets, "clipboard.skipSecrets", true),
        (Item::ForgetOnLock, "clipboard.forgetOnLock", false),
    ] {
        rig.page.cursor = Cursor::Item(item);
        assert_eq!(get(&rig, key), json!(start), "{key}");
        rig.named(Named::Space);
        assert_eq!(get(&rig, key), json!(!start), "{key}");
        // ← is off and → is on, whatever it was
        rig.typed("h");
        assert_eq!(get(&rig, key), json!(false), "{key}");
        rig.typed("l");
        assert_eq!(get(&rig, key), json!(true), "{key}");
    }
    rig.page.cursor = Cursor::Item(Item::KeepFor);
    assert_eq!(get(&rig, "clipboard.days"), json!(7));
    rig.typed("l");
    assert_eq!(get(&rig, "clipboard.days"), json!(30));
    rig.typed("hhhh");
    assert_eq!(get(&rig, "clipboard.days"), json!(1));
}

#[test]
fn a_held_key_is_one_press() {
    let rig = Rig::new();
    for k in ["f", "x", "X", "m", "s"] {
        assert!(rig.page.once(&Key::Character(k.into())), "{k}");
    }
    assert!(rig.page.once(&Key::Named(Named::Enter)));
    assert!(rig.page.once(&Key::Named(Named::Space)));
    assert!(!rig.page.once(&Key::Character("j".into())));
    assert!(!rig.page.once(&Key::Named(Named::ArrowDown)));
}

#[test]
fn a_store_that_cannot_be_read_is_said_and_offers_nothing() {
    let mut rig = Rig::new();
    let _ = rig.page.update(
        &mut rig.settings,
        Msg::Read(Err("the database is broken".into())),
        &rig.ctx,
    );
    assert!(matches!(&rig.page.known, Some(Err(e)) if e.contains("broken")));
    assert!(rig.page.apps(&rig.ctx).is_empty());
    rig.typed("lxX");
    assert!(rig.page.ask.is_none());
}

#[test]
fn what_could_not_be_forgotten_is_said() {
    let mut rig = Rig::new();
    let target = Target::Perm {
        table: "background",
        id: "background".into(),
        app: "alpha".into(),
    };
    // the store still has it
    let still = Box::new(Known {
        entries: vec![allowed("alpha")],
        ..Known::default()
    });
    let _ = rig.page.update(
        &mut rig.settings,
        Msg::Revoked(vec![target.clone()], None, Ok(still)),
        &rig.ctx,
    );
    assert_eq!(rig.page.error.as_deref(), Some("The store still holds it."));
    assert_eq!(rig.chosen(), "alpha", "and it is still listed");
    let gone = Box::new(Known::default());
    let _ = rig.page.update(
        &mut rig.settings,
        Msg::Revoked(vec![target], None, Ok(gone)),
        &rig.ctx,
    );
    assert_eq!(rig.page.error, None);
}

#[test]
fn leaving_the_page_drops_the_question() {
    let mut rig = Rig::new();
    rig.ask();
    rig.page.hidden(&mut rig.settings, &rig.ctx);
    assert!(rig.page.ask.is_none());
}

/// A program that only quitting ends, so what `s` picks shows as a question.
fn holds_a_camera(app: &str) -> crate::services::privacy::Use {
    crate::services::privacy::Use {
        sense: crate::services::privacy::Sense::Camera,
        app: app.into(),
        device: "cam".into(),
        muted: false,
        since: 0,
        sources: Vec::new(),
        silenced: Vec::new(),
        streams: Vec::new(),
        holders: vec![crate::services::privacy::Process { pid: 7, started: 1 }],
    }
}

#[test]
fn s_ends_only_what_the_cursor_is_on() {
    let mut rig = Rig::new();
    Arc::make_mut(&mut rig.page.senses).uses = vec![holds_a_camera("gamma")];
    // alpha has nothing to stop: another program's line is not taken instead
    assert_eq!(rig.chosen(), "alpha");
    rig.typed("s");
    assert!(rig.page.ask.is_none());
    rig.typed("ls");
    assert!(rig.page.ask.is_none(), "nor from a line of what alpha may");
    // on the line itself it is
    rig.page.cursor = Cursor::Use(0);
    rig.typed("s");
    assert_eq!(rig.page.ask.take().unwrap().title, "quit gamma?");
}

#[test]
fn a_held_end_stays_with_its_line_when_another_program_starts() {
    let shows = |apps: &[&str], error: Option<&str>| {
        let mut rig = Rig::new();
        Arc::make_mut(&mut rig.page.senses).uses = apps.iter().map(|a| holds_a_camera(a)).collect();
        for (i, u) in Arc::make_mut(&mut rig.page.senses).uses.iter_mut().enumerate() {
            u.holders[0].pid = apps[i].len() as i32;
        }
        rig.page.error = error.map(Into::into);
        rig
    };
    let (one, two) = (shows(&["zen"], None), shows(&["gamma", "zen"], None));
    let failed = shows(&["zen"], Some("no"));
    let page = |r| -> Element<'_, Msg> { Rig::view(r) };
    let ends = |m: &Msg| matches!(m, Msg::End(_));
    press_stays(|| page(&one), || page(&two), ends);
    press_stays(|| page(&two), || page(&one), ends);
    press_stays(|| page(&two), || page(&failed), ends);
}

#[test]
fn s_on_an_app_ends_its_own_line() {
    let mut rig = Rig::new();
    Arc::make_mut(&mut rig.page.senses).uses = vec![holds_a_camera("gamma"), holds_a_camera("Alpha")];
    rig.page.app = Some("alpha".into());
    rig.typed("s");
    assert_eq!(rig.page.ask.take().unwrap().title, "quit Alpha?");
}

#[test]
fn enter_and_space_on_a_line_that_can_be_forgotten_ask() {
    for key in [Named::Enter, Named::Space] {
        let mut rig = Rig::new();
        rig.typed("l");
        for _ in 0..rig.background_row() {
            rig.typed("j");
        }
        rig.named(key);
        let ask = rig.page.ask.as_ref().expect("asks");
        assert!(matches!(ask.doing, Doing::Revoke(_)) && !ask.yes, "{key:?}");
    }
}

#[test]
fn a_switch_that_only_half_worked_shows_where_it_stands_and_says_why() {
    let mut rig = Rig::new();
    let now = Recent {
        remember: false,
        days: None,
        count: 0,
    };
    let _ = rig.page.update(
        &mut rig.settings,
        Msg::Recent(Ok(now), Some("Nix sets kdeglobals.".into())),
        &rig.ctx,
    );
    assert!(matches!(&rig.page.recent, Some(Ok(r)) if !r.remember));
    assert_eq!(rig.page.error.as_deref(), Some("Nix sets kdeglobals."));
}

/// Nobody marks the question as drawn for this one: the page has to hear it from its own view.
#[test]
fn a_question_on_screen_can_be_answered() {
    for click in [false, true] {
        let mut rig = Rig::new();
        rig.ask();
        rig.draw();
        rig.typed("f");
        assert!(rig.page.ask.is_some(), "too soon");
        std::thread::sleep(std::time::Duration::from_millis(1100));
        // drawing it again doesn't start the wait over
        rig.draw();
        if click {
            let _ = rig.page.update(&mut rig.settings, Msg::Yes, &rig.ctx);
        } else {
            rig.typed("f");
        }
        assert!(rig.page.ask.is_none(), "click {click}");
    }
}

/// A program can't ask here, but the x that asks is a letter of the line too.
#[test]
fn typing_on_answers_no_question() {
    let mut rig = Rig::new();
    rig.settings.open = true;
    rig.settings.home = false;
    rig.settings.page = "privacy".into();
    rig.ask();
    rig.draw();
    std::mem::swap(&mut rig.settings.slots.privacy, &mut rig.page);
    for (key, physical) in crate::core::arm::line() {
        std::thread::sleep(std::time::Duration::from_millis(60));
        let down = super::super::Message::KeyDown(key, Modifiers::empty(), false, physical, false);
        let _ = rig.settings.route(down, &rig.ctx);
        let _ = rig
            .settings
            .route(super::super::Message::KeyUp(physical), &rig.ctx);
    }
    assert!(rig.settings.slots.privacy.ask.is_some());
}

#[test]
fn the_lock_drops_the_question() {
    let mut rig = Rig::new();
    rig.ask();
    std::mem::swap(&mut rig.settings.slots.privacy, &mut rig.page);
    rig.ctx.locking = true;
    let _ = rig.settings.event(&crate::core::panel::Event::Outputs, &rig.ctx);
    assert!(rig.settings.slots.privacy.ask.is_none());
}
