use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::keyboard::{Key, Modifiers, key::Named};

use super::passwd::Refused;
use super::*;
use crate::config::Config;

const ENTER: Key = Key::Named(Named::Enter);
const ESC: Key = Key::Named(Named::Escape);
const TAB: Key = Key::Named(Named::Tab);
const RIGHT: Key = Key::Named(Named::ArrowRight);

fn c(s: &str) -> Key {
    Key::Character(s.into())
}

struct Page {
    p: State,
    s: Settings,
    ctx: Ctx,
    _home: tempfile::TempDir,
}

/// The page as it is once everything was read: a passwd, a reader with one finger, no picture.
fn page() -> Page {
    let home = tempfile::tempdir().unwrap();
    let ctx = Ctx::new(Arc::new(Config::default()));
    let mut s = Settings::new(ctx.config.clone());
    let mut p = State {
        home: home.path().to_path_buf(),
        ..State::default()
    };
    let _ = p.update(
        &mut s,
        Msg::Seen(Box::new(Seen {
            name: "cakes".into(),
            host: "universe".into(),
            os: Os::CakeOs,
            program: Some(PathBuf::from("/nonexistent/passwd")),
            age: Some(Age::Days(34)),
            ..Seen::default()
        })),
        &ctx,
    );
    let _ = p.update(
        &mut s,
        Msg::Reader(Reader::Saved(vec!["right-index-finger".into()])),
        &ctx,
    );
    Page {
        p,
        s,
        ctx,
        _home: home,
    }
}

impl Page {
    fn key(&mut self, key: Key) -> &'static str {
        self.key_as(key, false)
    }

    fn key_as(&mut self, key: Key, captured: bool) -> &'static str {
        match self
            .p
            .key(&mut self.s, &key, Modifiers::empty(), captured, &self.ctx)
        {
            Keyed::Done(_) => "done",
            Keyed::Back => "back",
            Keyed::Pass => "pass",
        }
    }

    fn send(&mut self, m: Msg) {
        let _ = self.p.update(&mut self.s, m, &self.ctx);
    }

    fn fill(&mut self, now: &str, new: &str, again: &str) {
        for (f, t) in [(Field::Now, now), (Field::New, new), (Field::Again, again)] {
            self.send(Msg::Typed(f, t.to_owned().into()));
        }
    }

    fn password(&self) -> &PasswordForm {
        match &self.p.form {
            Form::Password(f) => f,
            f => panic!("no password form: {f:?}"),
        }
    }
}

fn said(p: &State) -> &str {
    p.said.as_ref().map_or("", |(w, _)| w)
}

// ── the password ─────────────────────────────────────────────────────────────────────────

#[test]
fn enter_goes_field_by_field_and_changes_only_with_all_three() {
    let mut t = page();
    t.key(c("p"));
    assert_eq!(t.password().at, Field::Now);
    t.key_as(ENTER, true);
    assert_eq!(
        (t.password().at, t.password().busy),
        (Field::Now, false),
        "empty: it stays"
    );
    t.send(Msg::Typed(Field::Now, "old".to_owned().into()));
    t.key(ENTER);
    assert_eq!(t.password().at, Field::New);
    t.send(Msg::Typed(Field::New, "battery".to_owned().into()));
    t.key(ENTER);
    assert_eq!((t.password().at, t.password().busy), (Field::Again, false));
    t.send(Msg::Typed(Field::Again, "battery".to_owned().into()));
    t.key(ENTER);
    assert!(t.password().busy);
}

#[test]
fn two_different_new_passwords_never_reach_the_system() {
    let mut t = page();
    t.key(c("p"));
    t.fill("old", "battery", "bakery");
    t.key(ENTER);
    assert!(!t.password().busy);
    assert!(matches!(t.password().refused, Some(Refused::New(_))));
}

/// The toolkit's repeats of a held Enter look like fresh presses.
#[test]
fn a_held_enter_asks_the_system_once() {
    let mut t = page();
    t.key(c("p"));
    t.fill("wrong", "battery", "battery");
    t.key(ENTER);
    assert!(t.password().busy);
    t.key(ENTER);
    t.send(Msg::Changed(Err(Refused::Now("that is not it".into()))));
    for _ in 0..5 {
        t.key(ENTER);
    }
    assert!(!t.password().busy, "it asked again by itself");
    assert_eq!(t.password().at, Field::Now, "the field to correct");
    // a correction is what lets it try again
    t.send(Msg::Typed(Field::Now, "right".to_owned().into()));
    t.key(ENTER);
    assert!(t.password().busy);
}

#[test]
fn a_refused_new_password_keeps_the_fields_and_says_why() {
    let mut t = page();
    t.key(c("p"));
    t.fill("old", "abc", "abc");
    t.key(ENTER);
    t.send(Msg::Changed(Err(Refused::New(
        "You must choose a longer password.".into(),
    ))));
    let f = t.password();
    assert_eq!(f.at, Field::New);
    assert_eq!(
        f.refused.as_ref().unwrap().words(),
        "You must choose a longer password."
    );
    assert_eq!((&*f.now, &*f.new, &*f.again), ("old", "abc", "abc"));
}

#[test]
fn a_changed_password_closes_the_form_and_the_row_says_today() {
    let mut t = page();
    t.key(c("p"));
    t.fill("old", "battery", "battery");
    t.key(ENTER);
    t.send(Msg::Changed(Ok(())));
    assert!(matches!(t.p.form, Form::None));
    assert_eq!(said(&t.p), "password changed");
    assert_eq!(t.p.seen.age, Some(Age::Days(0)));
}

#[test]
fn leaving_the_page_drops_what_was_typed() {
    let mut t = page();
    t.key(c("p"));
    t.fill("old", "battery", "battery");
    t.p.hidden(&mut t.s, &t.ctx);
    assert!(matches!(t.p.form, Form::None));
}

#[test]
fn a_change_under_way_can_not_be_cancelled_or_typed_over() {
    let mut t = page();
    t.key(c("p"));
    t.fill("old", "battery", "battery");
    t.key(ENTER);
    t.key(ESC);
    t.send(Msg::Typed(Field::New, "other".to_owned().into()));
    t.send(Msg::Cancel);
    assert!(t.password().busy);
    assert_eq!(&*t.password().new, "battery");
}

#[test]
fn no_message_and_no_state_prints_a_password() {
    let mut t = page();
    t.key(c("p"));
    t.fill("hunter2", "hunter3", "hunter3");
    let msg = format!("{:?}", Msg::Typed(Field::Now, "hunter2".to_owned().into()));
    let form = format!("{:?}", t.p.form);
    assert!(
        !msg.contains("hunter") && !form.contains("hunter"),
        "{msg} {form}"
    );
}

#[test]
fn without_a_password_or_a_passwd() {
    let mut t = page();
    t.p.seen.age = Some(Age::Empty);
    t.key(c("p"));
    assert_eq!(t.password().at, Field::New, "there is no old one to ask for");
    t.fill("", "battery", "battery");
    t.key(ENTER);
    assert!(t.password().busy);

    let mut t = page();
    t.p.seen.program = None;
    t.key(c("p"));
    assert!(matches!(t.p.form, Form::None));
    assert!(!said(&t.p).is_empty());
}

#[test]
fn tab_walks_the_fields_and_letters_are_only_typed() {
    let mut t = page();
    t.key(c("p"));
    assert_eq!(t.key(TAB), "done", "the dashboard's tab would leave the page");
    assert_eq!(t.password().at, Field::New);
    let row = t.p.row;
    for k in ["j", "k", "d", "f", "c", "p", "/"] {
        assert_eq!(t.key_as(c(k), true), "done");
        assert_eq!(t.key(c(k)), "done", "a field that has no focus yet");
    }
    assert_eq!(t.p.row, row);
    t.password();
    t.key(ESC);
    assert!(matches!(t.p.form, Form::None));
    assert_eq!(t.key(ESC), "back");
}

// ── the name ─────────────────────────────────────────────────────────────────────────────

#[test]
fn the_name_is_saved_with_enter_and_left_with_esc() {
    let mut t = page();
    t.p.row = Row::Name;
    assert_eq!(
        t.p.shown_name(&t.s),
        "cakes",
        "the login name until there is another"
    );
    t.key(ENTER);
    t.send(Msg::NameInput("  Cakes  ".into()));
    t.key(ENTER);
    assert_eq!(t.s.get("profile.displayName"), "Cakes");
    assert_eq!(t.p.shown_name(&t.s), "Cakes");
    t.key(ENTER);
    t.send(Msg::NameInput("Someone".into()));
    t.key(ESC);
    assert_eq!(t.s.get("profile.displayName"), "Cakes");
    t.key(ENTER);
    t.send(Msg::NameInput(" ".into()));
    t.key(ENTER);
    assert_eq!(
        t.p.shown_name(&t.s),
        "cakes",
        "an empty one goes back to the login name"
    );
}

// ── fingerprints ─────────────────────────────────────────────────────────────────────────

fn learning(p: &State) -> &LearnForm {
    match &p.form {
        Form::Learn(f) => f,
        f => panic!("{f:?}"),
    }
}

#[test]
fn only_a_finger_that_is_not_saved_is_offered() {
    let mut t = page();
    t.key(c("f"));
    let f = learning(&t.p);
    assert_eq!(f.fingers.len(), 9);
    assert!(!f.fingers.contains(&"right-index-finger"));
    assert_eq!(f.finger(), "left-index-finger");
    t.key(RIGHT);
    assert_eq!(learning(&t.p).finger(), "right-thumb");
}

#[test]
fn a_finger_from_the_first_touch_to_the_last() {
    let mut t = page();
    t.key(c("f"));
    t.key(ENTER);
    assert!(learning(&t.p).going);
    t.key(RIGHT);
    assert_eq!(
        learning(&t.p).finger(),
        "left-index-finger",
        "not while the reader waits for it"
    );
    t.send(Msg::Touch(Touch::Ready { stages: 3 }));
    t.send(Msg::Touch(Touch::Good));
    t.send(Msg::Touch(Touch::Again("lift, and touch again")));
    let f = learning(&t.p);
    assert_eq!((f.stages, f.good, f.again), (3, 1, Some("lift, and touch again")));
    t.send(Msg::Touch(Touch::Good));
    assert_eq!(learning(&t.p).again, None);
    t.send(Msg::Touch(Touch::Done));
    assert!(matches!(t.p.form, Form::None));
    assert_eq!(said(&t.p), "left index saved");
}

#[test]
fn a_reader_that_gives_up_leaves_the_choice_open() {
    let mut t = page();
    t.key(c("f"));
    t.key(ENTER);
    t.send(Msg::Touch(Touch::Failed("that finger is already saved".into())));
    let f = learning(&t.p);
    assert!(!f.going);
    assert_eq!(f.failed.as_deref(), Some("that finger is already saved"));
    for _ in 0..3 {
        t.key(ENTER);
    }
    assert!(!learning(&t.p).going, "a held enter started it again");
    t.key(RIGHT);
    t.key(ENTER);
    assert!(learning(&t.p).going);
}

#[test]
fn esc_stops_the_reader() {
    let mut t = page();
    t.key(c("f"));
    t.key(ENTER);
    assert_eq!(t.key(ESC), "done");
    assert!(matches!(t.p.form, Form::None));
    // what was still under way changes nothing
    t.send(Msg::Touch(Touch::Good));
    assert!(matches!(t.p.form, Form::None));
}

#[test]
fn forgetting_a_finger_takes_two_different_keys() {
    let mut t = page();
    for _ in 0..5 {
        t.key(c("d"));
    }
    assert!(
        matches!(&t.p.form, Form::Forget { busy: false, .. }),
        "a held d is not a yes"
    );
    t.key(ENTER);
    assert!(matches!(&t.p.form, Form::Forget { busy: true, .. }));
    t.send(Msg::Forgot(Ok(())));
    assert!(matches!(t.p.form, Form::None));
}

#[test]
fn without_a_reader_the_keys_only_say_so() {
    let mut t = page();
    t.send(Msg::Reader(Reader::Missing));
    t.key(c("f"));
    assert!(matches!(t.p.form, Form::None));
    assert_eq!(said(&t.p), "no reader found");
    t.key(c("d"));
    assert!(matches!(t.p.form, Form::None));
}

// ── the picture ──────────────────────────────────────────────────────────────────────────

fn picked() -> Msg {
    let img = ::image::RgbaImage::from_pixel(400, 200, ::image::Rgba([200, 30, 90, 255]));
    Msg::Chosen(Ok(Some(Picked(Arc::new(img)))))
}

fn crop(p: &State) -> &CropForm {
    match &p.form {
        Form::Crop(f) => f,
        f => panic!("{f:?}"),
    }
}

#[test]
fn a_chosen_picture_opens_the_page_with_the_square() {
    let mut t = page();
    assert!(!t.s.open);
    t.send(picked());
    assert!(t.s.open, "the settings come back from under the file chooser");
    assert_eq!(t.s.current_page().id, "you");
    assert_eq!(t.s.zone, super::super::Zone::Page);
    let before = crop(&t.p).crop;
    assert_eq!((before.x, before.side), (100, 200));
    t.key(c("h"));
    assert!(crop(&t.p).crop.x < before.x);
    t.key(c("-"));
    assert!(crop(&t.p).crop.side < 200);
    t.key(c("+"));
    t.key(ESC);
    assert!(matches!(t.p.form, Form::None));
}

#[test]
fn changing_your_mind_in_the_chooser_brings_the_page_back() {
    let mut t = page();
    t.send(Msg::Chosen(Ok(None)));
    assert!(t.s.open);
    assert!(matches!(t.p.form, Form::None));
    t.send(Msg::Chosen(Err("the file chooser did not open".into())));
    assert_eq!(said(&t.p), "the file chooser did not open");
}

#[test]
fn a_picture_from_nix_can_not_be_changed_here() {
    let mut t = page();
    t.p.seen.face = Some(Found {
        path: PathBuf::from("/home/cakes/.face"),
        nix: true,
    });
    for k in ["c", "r"] {
        t.p.said = None;
        t.key(c(k));
        assert!(said(&t.p).contains("Nix"), "{k}: {:?}", said(&t.p));
        assert!(matches!(t.p.form, Form::None));
    }
}

#[test]
fn removing_the_picture_asks_first() {
    let mut t = page();
    t.key(c("r"));
    assert!(matches!(t.p.form, Form::None), "there is none");
    t.p.seen.face = Some(Found {
        path: t.p.home.join(".face"),
        nix: false,
    });
    for _ in 0..4 {
        t.key(c("r"));
    }
    assert!(matches!(t.p.form, Form::Remove { busy: false }));
    t.key(ENTER);
    assert!(matches!(t.p.form, Form::Remove { busy: true }));
}

// ── the rest ─────────────────────────────────────────────────────────────────────────────

#[test]
fn rows_walk_and_the_edge_goes_back_to_the_list() {
    let mut t = page();
    assert_eq!(t.p.row, Row::Picture);
    for _ in 0..20 {
        t.key(c("j"));
    }
    assert_eq!(t.p.row, Row::AutoLogin);
    t.key(c("k"));
    assert_eq!(t.p.row, Row::Fingers);
    assert_eq!(t.key(Key::Named(Named::ArrowLeft)), "back");
    assert_eq!(t.key(c("/")), "pass");
    assert_eq!(t.key(TAB), "pass");
}

#[test]
fn automatic_login_is_read_from_this_machines_file() {
    assert_eq!(
        auto_login("  cakeos = {\n    primaryUser = \"cakes\";\n    autoLogin = true;\n"),
        Some(true)
    );
    assert_eq!(auto_login("cakeos.autoLogin = false; # no\n"), Some(false));
    assert_eq!(auto_login("# autoLogin = true;\n"), None);
    assert_eq!(auto_login(""), None);
}

#[test]
fn the_page_is_in_the_list_with_your_name() {
    const { assert!(!PAGE.hidden) };
    let t = page();
    assert_eq!(t.p.meta(&t.s).as_deref(), Some("cakes"));
    assert!(t.p.draws());
    assert!(Path::new(&t.p.home).is_absolute());
}

#[test]
fn what_opens_under_the_lower_rows_is_scrolled_to() {
    assert_eq!(
        [Row::Picture, Row::Password, Row::Fingers].map(Row::depth),
        [0., 1., 1.]
    );
}

/// The lock screen's own fingerprint check needs the reader, and nothing typed should wait in
/// memory while the machine is away from its owner.
#[test]
fn locking_the_screen_wipes_the_password_and_lets_the_reader_go() {
    let mut t = page();
    t.key(c("p"));
    t.fill("old", "battery", "battery");
    assert_eq!(subscriptions(&t), 0);
    t.ctx.locking = true;
    assert_eq!(subscriptions(&t), 1, "nothing tells the page");
    t.send(Msg::Locked);
    assert!(matches!(t.p.form, Form::None));
    assert_eq!(subscriptions(&t), 0);

    let mut t = page();
    t.key(c("f"));
    t.key(ENTER);
    assert_eq!(subscriptions(&t), 1, "the reader");
    t.send(Msg::Locked);
    assert_eq!(subscriptions(&t), 0);
}

fn subscriptions(t: &Page) -> usize {
    iced::advanced::subscription::into_recipes(t.p.subscription(&t.ctx)).len()
}

#[test]
fn the_rows_nix_owns_copy_their_option() {
    let mut p = page();
    p.p.row = Row::UserName;
    p.key(c("y"));
    p.p.row = Row::AutoLogin;
    p.key(c("y"));
    p.p.row = Row::Name;
    p.key(c("y"));
    assert_eq!(
        p.s.options.did,
        [["copy", "cakeos.primaryUser"], ["copy", "cakeos.autoLogin"]]
    );
}
