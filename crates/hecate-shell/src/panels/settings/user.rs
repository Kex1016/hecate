//! Settings › you: your picture, your name, and how you get in (password, fingerprints).
//!
//! What each part does lives beside this file: [`passwd`], [`fingers`] and [`picture`]. This is
//! the page's state and keys; [`view`] draws it. Everything that asks for something opens in place,
//! under its row, as one [`Form`] at a time.

use std::path::PathBuf;
use std::sync::Arc;

use ::image::RgbaImage;
use haiiro_iced::iced;
use haiiro_iced::{Ink, Typed};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::image::Handle;
use iced::{Element, Subscription, Task};
use serde_json::json;

use super::model::{Body, Group, Page};
use super::region::facts::{self, Os};
use super::slot::{Keyed, Slot, SlotId};
use super::{Settings, Zone};
use crate::config::schema::section;
use crate::core::panel::Ctx;
use crate::panels::common;

pub mod fingers;
pub mod parts;
pub mod passwd;
pub mod picture;
mod view;

use fingers::{Reader, Touch};
use passwd::{Age, Refused};
use picture::{Crop, Found};

section! {
    /// The shell's own settings for this page (`user`).
    pub struct User {}
}

pub const PAGE: Page = Page {
    id: "you",
    group: Group::Shell,
    keywords: "user account avatar picture name password fingerprint login",
    note: "saved to your account",
    body: Body::Slot(SlotId::User),
    hidden: false,
};

const NAME: &str = "profile.displayName";
/// The longest name.
const NAME_LEN: usize = 24;

const NAME_ID: &str = "you-name";
const NOW_ID: &str = "you-password-now";
const NEW_ID: &str = "you-password-new";
const AGAIN_ID: &str = "you-password-again";

/// The rows, in the order j and k walk them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Row {
    #[default]
    Picture,
    Name,
    UserName,
    Password,
    Fingers,
    AutoLogin,
}

const ROWS: [Row; 6] = [
    Row::Picture,
    Row::Name,
    Row::UserName,
    Row::Password,
    Row::Fingers,
    Row::AutoLogin,
];

impl Row {
    /// How far down the page the row and what opens under it are, 0 to 1.
    fn depth(self) -> f32 {
        match self {
            Row::Picture | Row::Name => 0.,
            Row::UserName => 0.3,
            Row::Password | Row::Fingers | Row::AutoLogin => 1.,
        }
    }
}

/// What is read when the page comes up.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// The login name, by uid.
    pub name: String,
    pub host: String,
    pub os: Os,
    /// The `passwd` that can change a password.
    pub program: Option<PathBuf>,
    pub age: Option<Age>,
    /// Whether this machine logs in by itself, when its Nix file says so.
    pub auto: Option<bool>,
    pub face: Option<Found>,
    pub faces: Option<Faces>,
}

/// Your picture at the sizes the page shows.
#[derive(Debug, Clone)]
pub struct Faces {
    pub big: Handle,
    pub small: Handle,
}

/// A chosen picture, printed by its size only.
#[derive(Clone)]
pub struct Picked(pub Arc<RgbaImage>);

impl std::fmt::Debug for Picked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picked({} x {})", self.0.width(), self.0.height())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Field {
    #[default]
    Now,
    New,
    Again,
}

impl Field {
    fn id(self) -> &'static str {
        match self {
            Field::Now => NOW_ID,
            Field::New => NEW_ID,
            Field::Again => AGAIN_ID,
        }
    }
}

/// Changing the password.
#[derive(Debug, Default)]
pub struct PasswordForm {
    now: Typed,
    new: Typed,
    again: Typed,
    at: Field,
    /// The account has no password, so there is no old one to ask for.
    none_yet: bool,
    /// The system is being asked.
    busy: bool,
    /// Why it was not changed. It has to be corrected before it is asked again: a held Enter
    /// comes as many presses, and each would cost a try.
    refused: Option<Refused>,
}

impl PasswordForm {
    fn fields(&self) -> &'static [Field] {
        if self.none_yet {
            &[Field::New, Field::Again]
        } else {
            &[Field::Now, Field::New, Field::Again]
        }
    }

    fn text(&self, f: Field) -> &str {
        match f {
            Field::Now => &self.now,
            Field::New => &self.new,
            Field::Again => &self.again,
        }
    }
}

/// Learning a finger.
#[derive(Debug, Default)]
pub struct LearnForm {
    /// The ones that are not saved yet, and which of them.
    fingers: Vec<&'static str>,
    at: usize,
    /// The reader waits for touches.
    going: bool,
    stages: u32,
    good: u32,
    /// What to do about the last touch.
    again: Option<&'static str>,
    failed: Option<String>,
}

impl LearnForm {
    fn finger(&self) -> &'static str {
        self.fingers.get(self.at).copied().unwrap_or_default()
    }
}

/// Picking the square of a new picture.
#[derive(Debug)]
pub struct CropForm {
    img: Picked,
    /// The whole picture, small and dithered.
    small: Picked,
    crop: Crop,
    pane: Handle,
    /// 64, 40 and 24 pixels.
    faces: [Handle; 3],
    busy: bool,
}

/// The sizes the preview shows, large to small.
const PREVIEWS: [u32; 3] = [64, 40, 24];

impl CropForm {
    fn new(img: Picked) -> CropForm {
        let crop = Crop::new(img.0.width(), img.0.height());
        let small = Picked(Arc::new(picture::small(&img.0)));
        let (pane, faces) = CropForm::draw(&img.0, &small.0, crop);
        CropForm {
            img,
            small,
            crop,
            pane,
            faces,
            busy: false,
        }
    }

    fn draw(img: &RgbaImage, small: &RgbaImage, crop: Crop) -> (Handle, [Handle; 3]) {
        let square = picture::cut(img, crop);
        (
            picture::handle(picture::pane(small, crop)),
            PREVIEWS.map(|z| picture::handle(picture::shown(&square, z))),
        )
    }

    fn change(&mut self, f: impl FnOnce(&mut Crop)) {
        let before = self.crop;
        f(&mut self.crop);
        if self.crop != before {
            (self.pane, self.faces) = CropForm::draw(&self.img.0, &self.small.0, self.crop);
        }
    }
}

/// What is open under a row.
#[derive(Debug, Default)]
pub enum Form {
    #[default]
    None,
    Name(String),
    Password(PasswordForm),
    Learn(LearnForm),
    /// Which saved finger to forget.
    Forget {
        at: usize,
        busy: bool,
    },
    Crop(Box<CropForm>),
    /// Whether to take the picture away.
    Remove {
        busy: bool,
    },
}

/// What a button of the page opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Open {
    Picture,
    RemovePicture,
    Name,
    Password,
    Learn,
    Forget,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Seen(Box<Seen>),
    Reader(Reader),
    Row(Row),
    Open(Open),
    NameInput(String),
    Typed(Field, Typed),
    /// The form's main button, and Enter.
    Submit,
    Cancel,
    /// ‹ › of the finger to learn or forget.
    Turn(i32),
    Changed(Result<(), Refused>),
    Touch(Touch),
    Forgot(Result<(), String>),
    /// The screen is being locked over the open page.
    Locked,
    Chosen(Result<Option<Picked>, String>),
    /// The picture was saved or taken away.
    Kept(Result<(), String>),
}

#[derive(Default)]
pub struct State {
    home: PathBuf,
    seen: Seen,
    reader: Reader,
    row: Row,
    form: Form,
    /// What the last thing done came to.
    said: Option<(String, Ink)>,
    /// The file chooser that is open; dropping it closes the chooser.
    choosing: Option<iced::task::Handle>,
}

/// The login name.
pub fn whoami() -> String {
    // by uid, not $USER, which anything in the session can set
    // SAFETY: getuid never fails.
    let uid = unsafe { libc::getuid() };
    std::fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let mut f = l.split(':');
                let name = f.next()?;
                (f.nth(1)?.parse() == Ok(uid)).then(|| name.to_owned())
            })
        })
        .unwrap_or_else(common::user)
}

impl State {
    /// The Nix option of a row only the Nix config can change.
    fn option(&self, row: Row) -> Option<String> {
        let name = match (row, self.seen.os) {
            (Row::UserName, Os::CakeOs) => "cakeos.primaryUser".into(),
            (Row::UserName, Os::NixOs) => {
                format!("users.users.{}", super::source::option::nix_name(&self.seen.name))
            }
            (Row::AutoLogin, Os::CakeOs) => "cakeos.autoLogin".into(),
            (Row::AutoLogin, Os::NixOs) => "services.displayManager.autoLogin".into(),
            _ => return None,
        };
        Some(name)
    }
}

/// `autoLogin = true;` in this machine's Nix file.
fn auto_login(nix: &str) -> Option<bool> {
    nix.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| {
            let l = l.strip_prefix("cakeos.").unwrap_or(l);
            let v = l.strip_prefix("autoLogin")?.trim_start().strip_prefix('=')?;
            match v.split(';').next()?.trim() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            }
        })
}

/// Reads all of [`Seen`].
async fn look(home: PathBuf) -> Seen {
    let program = passwd::program();
    let age = match &program {
        Some(p) => passwd::own_age(p).await,
        None => None,
    };
    let files = tokio::task::spawn_blocking(move || {
        let f = facts::read(std::path::Path::new("/"), |k| std::env::var(k).ok());
        let face = picture::find(&home);
        let faces = face.as_ref().and_then(|f| {
            let img = picture::load(&f.path)
                .inspect_err(|e| tracing::warn!("your picture: {e}"))
                .ok()?;
            Some(Faces {
                big: picture::handle(picture::shown(&img, view::FACE)),
                small: picture::handle(picture::shown(&img, view::FACE_SMALL)),
            })
        });
        Seen {
            name: whoami(),
            host: std::fs::read_to_string("/proc/sys/kernel/hostname")
                .unwrap_or_default()
                .trim()
                .to_owned(),
            os: f.os,
            auto: super::source::option::machine_file(std::path::Path::new("/"))
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|t| auto_login(&t)),
            face,
            faces,
            ..Seen::default()
        }
    })
    .await
    .unwrap_or_default();
    Seen {
        program,
        age,
        ..files
    }
}

/// Runs `f` on the services' runtime, which D-Bus calls and child processes need.
async fn on_runtime<T: Send + 'static>(
    f: impl Future<Output = T> + Send + 'static,
    lost: impl FnOnce() -> T,
) -> T {
    crate::services::hub::runtime()
        .spawn(f)
        .await
        .unwrap_or_else(|_| lost())
}

impl State {
    /// What you are called: the name set here, else the login name.
    fn shown_name(&self, s: &Settings) -> String {
        match s.get(NAME).as_str() {
            Some(n) if !n.is_empty() => n.to_owned(),
            _ => self.seen.name.clone(),
        }
    }

    fn say(&mut self, words: impl Into<String>, ink: Ink) {
        self.said = Some((words.into(), ink));
    }

    fn read(&self) -> Task<Msg> {
        Task::perform(on_runtime(look(self.home.clone()), Seen::default), |s| {
            Msg::Seen(Box::new(s))
        })
    }

    fn read_fingers(&self) -> Task<Msg> {
        Task::perform(on_runtime(fingers::list(), Reader::default), Msg::Reader)
    }

    fn walk(&mut self, by: isize) -> Task<Msg> {
        let at = ROWS.iter().position(|r| *r == self.row).unwrap_or(0);
        self.row = ROWS[at.saturating_add_signed(by).min(ROWS.len() - 1)];
        self.said = None;
        parts::reveal(self.row.depth())
    }

    fn saved(&self) -> &[String] {
        match &self.reader {
            Reader::Saved(v) => v,
            _ => &[],
        }
    }

    // ── opening ──────────────────────────────────────────────────────────────────────

    fn open(&mut self, what: Open, s: &mut Settings, ctx: &Ctx) -> Task<Msg> {
        let task = self.open_form(what, s, ctx);
        Task::batch([parts::reveal_form(self.row.depth()), task])
    }

    fn open_form(&mut self, what: Open, s: &mut Settings, ctx: &Ctx) -> Task<Msg> {
        self.said = None;
        self.form = Form::None;
        match what {
            Open::Picture | Open::RemovePicture => {
                self.row = Row::Picture;
                if self.seen.face.as_ref().is_some_and(|f| f.nix) {
                    self.say(picture::NIX_OWNS, Ink::Iris);
                } else if what == Open::Picture {
                    return self.choose(s, ctx);
                } else if self.seen.face.is_some() {
                    self.form = Form::Remove { busy: false };
                }
                Task::none()
            }
            Open::Name => {
                self.row = Row::Name;
                self.form = Form::Name(s.get(NAME).as_str().unwrap_or_default().to_owned());
                common::focus(NAME_ID)
            }
            Open::Password => {
                self.row = Row::Password;
                if self.seen.program.is_none() {
                    self.say("there is no passwd here that can change it", Ink::Gold);
                    return Task::none();
                }
                let none_yet = self.seen.age == Some(Age::Empty);
                let at = if none_yet { Field::New } else { Field::Now };
                self.form = Form::Password(PasswordForm {
                    none_yet,
                    at,
                    ..PasswordForm::default()
                });
                common::focus(at.id())
            }
            Open::Learn | Open::Forget => {
                self.row = Row::Fingers;
                match &self.reader {
                    Reader::Saved(saved) if what == Open::Learn => {
                        let fingers: Vec<_> = fingers::FINGERS
                            .iter()
                            .map(|(id, _)| *id)
                            .filter(|id| !saved.iter().any(|s| s == id))
                            .collect();
                        if fingers.is_empty() {
                            self.say("all ten are saved", Ink::Subtle);
                        } else {
                            self.form = Form::Learn(LearnForm {
                                fingers,
                                ..LearnForm::default()
                            });
                        }
                    }
                    Reader::Saved(saved) if saved.is_empty() => self.say("no finger is saved", Ink::Subtle),
                    Reader::Saved(_) => self.form = Form::Forget { at: 0, busy: false },
                    Reader::Missing => self.say("no reader found", Ink::Subtle),
                    Reader::Broken(e) => {
                        let e = e.clone();
                        self.say(e, Ink::Gold);
                    }
                    Reader::Unknown => {}
                }
                Task::none()
            }
        }
    }

    /// Opens the desktop's file chooser. The settings cover the whole screen and hold the
    /// keyboard, so they step aside until it is done.
    fn choose(&mut self, s: &mut Settings, ctx: &Ctx) -> Task<Msg> {
        let work = async {
            let Some(path) = picture::choose().await? else {
                return Ok(None);
            };
            on_runtime(
                async {
                    tokio::task::spawn_blocking(move || picture::load(&path))
                        .await
                        .unwrap_or_else(|_| Err("the picture can't be read".into()))
                },
                || Err("the picture can't be read".into()),
            )
            .await
            .map(|img| Some(Picked(Arc::new(img))))
        };
        let (task, handle) = Task::perform(work, Msg::Chosen).abortable();
        self.choosing = Some(handle.abort_on_drop());
        let close = s.set_open(false, ctx);
        s.pending.push(close);
        task
    }

    fn chosen(&mut self, got: Result<Option<Picked>, String>, s: &mut Settings, ctx: &Ctx) {
        self.choosing = None;
        if !s.open {
            let back = s.open_page(PAGE.id, ctx);
            s.zone = Zone::Page;
            s.pending.push(back);
        }
        self.row = Row::Picture;
        match got {
            Ok(Some(img)) => self.form = Form::Crop(Box::new(CropForm::new(img))),
            Ok(None) => {}
            Err(e) => self.say(e, Ink::Love),
        }
    }

    // ── a form's keys and buttons ────────────────────────────────────────────────────

    fn submit(&mut self, s: &mut Settings) -> Task<Msg> {
        match &mut self.form {
            Form::None => Task::none(),
            Form::Name(name) => {
                let name = name.trim().to_owned();
                self.form = Form::None;
                if s.get(NAME).as_str() != Some(&name) {
                    s.write_cfg(NAME, json!(name));
                }
                Task::none()
            }
            Form::Password(f) => {
                if f.busy || f.refused.is_some() {
                    return Task::none();
                }
                if let Some(empty) = f.fields().iter().find(|x| f.text(**x).is_empty()) {
                    f.at = *empty;
                    return common::focus(empty.id());
                }
                if f.new != f.again {
                    f.refused = Some(Refused::New("the two new ones are not the same".into()));
                    f.at = Field::Again;
                    return common::focus(AGAIN_ID);
                }
                let Some(program) = self.seen.program.clone() else {
                    return Task::none();
                };
                f.busy = true;
                let (now, new) = (f.now.clone(), f.new.clone());
                Task::perform(
                    on_runtime(
                        async move { passwd::change(&program, now, new, passwd::DEADLINE).await },
                        || Err(Refused::Other("the change was cut short".into())),
                    ),
                    Msg::Changed,
                )
            }
            Form::Learn(f) => {
                if !f.going && f.failed.is_none() {
                    f.going = true;
                }
                Task::none()
            }
            Form::Forget { at, busy } => {
                if std::mem::replace(busy, true) {
                    return Task::none();
                }
                let at = *at;
                let Some(finger) = self.saved().get(at).cloned() else {
                    self.form = Form::None;
                    return Task::none();
                };
                Task::perform(
                    on_runtime(fingers::remove(finger), || Err("it was cut short".into())),
                    Msg::Forgot,
                )
            }
            Form::Crop(f) => {
                if std::mem::replace(&mut f.busy, true) {
                    return Task::none();
                }
                let (home, img, crop) = (self.home.clone(), f.img.clone(), f.crop);
                self.keep(move || picture::save(&home, &picture::cut(&img.0, crop)))
            }
            Form::Remove { busy } => {
                if std::mem::replace(busy, true) {
                    return Task::none();
                }
                let home = self.home.clone();
                self.keep(move || picture::remove(&home))
            }
        }
    }

    fn keep(&self, work: impl FnOnce() -> Result<(), String> + Send + 'static) -> Task<Msg> {
        let lost = || Err("it was cut short".to_owned());
        Task::perform(
            on_runtime(
                async move { tokio::task::spawn_blocking(work).await.unwrap_or_else(|_| lost()) },
                lost,
            ),
            Msg::Kept,
        )
    }

    /// Esc: closes the form, unless something is under way that can't be taken back.
    fn cancel(&mut self) {
        let under_way = matches!(
            &self.form,
            Form::Password(PasswordForm { busy: true, .. })
                | Form::Forget { busy: true, .. }
                | Form::Remove { busy: true }
        );
        if !under_way {
            // a reader that waits stops with its subscription
            self.form = Form::None;
        }
    }

    fn turn(&mut self, by: i32) {
        let step = |at: usize, n: usize| (at as i64 + i64::from(by)).rem_euclid(n.max(1) as i64) as usize;
        let saved = self.saved().len();
        match &mut self.form {
            Form::Learn(f) if !f.going => {
                f.at = step(f.at, f.fingers.len());
                f.failed = None;
            }
            Form::Forget { at, busy: false } => *at = step(*at, saved),
            _ => {}
        }
    }

    /// Tab and the arrows among the password fields.
    fn next_field(&mut self, by: i32) -> Task<Msg> {
        let Form::Password(f) = &mut self.form else {
            return Task::none();
        };
        let all = f.fields();
        let at = all.iter().position(|x| *x == f.at).unwrap_or(0) as i32;
        f.at = all[(at + by).rem_euclid(all.len() as i32) as usize];
        common::focus(f.at.id())
    }

    fn form_key(&mut self, key: &Key, mods: keyboard::Modifiers, s: &mut Settings) -> Task<Msg> {
        match key.as_ref() {
            Key::Named(Named::Escape) => self.cancel(),
            Key::Named(Named::Enter) => return self.submit(s),
            Key::Named(Named::Tab) => return self.next_field(if mods.shift() { -1 } else { 1 }),
            Key::Named(Named::ArrowDown) if matches!(self.form, Form::Password(_)) => {
                return self.next_field(1);
            }
            Key::Named(Named::ArrowUp) if matches!(self.form, Form::Password(_)) => {
                return self.next_field(-1);
            }
            k => {
                if let Form::Crop(f) = &mut self.form {
                    if f.busy {
                        return Task::none();
                    }
                    match k {
                        Key::Named(Named::ArrowLeft) | Key::Character("h") => f.change(|c| c.go(-1, 0)),
                        Key::Named(Named::ArrowRight) | Key::Character("l") => f.change(|c| c.go(1, 0)),
                        Key::Named(Named::ArrowUp) | Key::Character("k") => f.change(|c| c.go(0, -1)),
                        Key::Named(Named::ArrowDown) | Key::Character("j") => f.change(|c| c.go(0, 1)),
                        Key::Character("+" | "=") => f.change(|c| c.resize(1)),
                        Key::Character("-") => f.change(|c| c.resize(-1)),
                        _ => {}
                    }
                } else {
                    match k {
                        Key::Named(Named::ArrowLeft) | Key::Character("h") => self.turn(-1),
                        Key::Named(Named::ArrowRight) | Key::Character("l") => self.turn(1),
                        _ => {}
                    }
                }
            }
        }
        Task::none()
    }

    fn touched(&mut self, t: Touch) -> Task<Msg> {
        let Form::Learn(f) = &mut self.form else {
            return Task::none();
        };
        if !f.going {
            return Task::none();
        }
        match t {
            Touch::Ready { stages } => {
                f.stages = stages;
                f.good = 0;
                f.again = None;
            }
            Touch::Good => {
                f.good = (f.good + 1).min(f.stages);
                f.again = None;
            }
            Touch::Again(what) => f.again = Some(what),
            Touch::Failed(why) => {
                f.going = false;
                f.again = None;
                f.failed = Some(why);
            }
            Touch::Done => {
                let name = fingers::name(f.finger()).to_owned();
                self.form = Form::None;
                self.say(format!("{name} saved"), Ink::Foam);
                return self.read_fingers();
            }
        }
        Task::none()
    }
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("you", "picture", "Your picture, cut square."),
        ("you", "name", "What the shell calls you."),
        ("getting in", "password", "Change the password you log in with."),
        (
            "getting in",
            "fingerprints",
            "Add or remove a finger that opens the lock screen.",
        ),
        ("getting in", "log in without asking", "Set in your Nix config."),
    ];

    fn meta(&self, s: &Settings) -> Option<String> {
        let name = self.shown_name(s);
        (!name.is_empty()).then(|| name.to_lowercase())
    }

    fn draws(&self) -> bool {
        true
    }

    fn hints(&self) -> &'static [(&'static str, &'static str)] {
        match &self.form {
            Form::None if !matches!(self.reader, Reader::Saved(_)) => &[
                ("j k", "row"),
                ("c", "picture"),
                ("enter", "edit"),
                ("p", "password"),
            ],
            Form::None => &[
                ("j k", "row"),
                ("c", "picture"),
                ("enter", "edit"),
                ("p", "password"),
                ("f", "add a finger"),
                ("d", "remove a finger"),
            ],
            Form::Password(_) => &[("tab", "next field"), ("enter", "change"), ("esc", "cancel")],
            Form::Crop(_) => &[
                ("h j k l", "move"),
                ("+ -", "size"),
                ("enter", "keep"),
                ("esc", "back"),
            ],
            Form::Learn(LearnForm { going: true, .. }) => &[("esc", "stop")],
            Form::Learn(_) => &[("h l", "finger"), ("enter", "start"), ("esc", "back")],
            Form::Forget { .. } => &[("h l", "finger"), ("enter", "remove it"), ("esc", "keep it")],
            Form::Remove { .. } => &[("enter", "remove it"), ("esc", "keep it")],
            Form::Name(_) => &[("enter", "save"), ("esc", "cancel")],
        }
    }

    fn from_pointer(msg: &Msg) -> bool {
        matches!(
            msg,
            Msg::Row(_)
                | Msg::Open(_)
                | Msg::NameInput(_)
                | Msg::Typed(..)
                | Msg::Submit
                | Msg::Cancel
                | Msg::Turn(_)
        )
    }

    fn shown(&mut self, _: &mut Settings, _: &Ctx) -> Task<Msg> {
        if let Some(home) = std::env::var_os("HOME") {
            self.home = home.into();
        }
        Task::batch([self.read(), self.read_fingers()])
    }

    /// Off the screen: a half-typed password is wiped and a waiting reader is let go.
    fn hidden(&mut self, _: &mut Settings, _: &Ctx) {
        self.form = Form::None;
        self.said = None;
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Msg> {
        match &self.form {
            // `hidden` is not called for a lock: the settings are still there behind it
            Form::Password(_) | Form::Learn(_) if ctx.locking => {
                Subscription::run(|| futures::stream::iter([Msg::Locked]))
            }
            Form::Learn(f) if f.going => {
                Subscription::run_with(f.finger(), |finger| fingers::learn((*finger).to_owned()))
                    .map(Msg::Touch)
            }
            _ => Subscription::none(),
        }
    }

    fn update(&mut self, s: &mut Settings, msg: Msg, ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Seen(seen) => self.seen = *seen,
            Msg::Reader(r) => self.reader = r,
            Msg::Row(r) => {
                s.options.forget();
                if matches!(self.form, Form::None) {
                    self.row = r;
                    self.said = None;
                }
            }
            Msg::Open(what) => return self.open(what, s, ctx),
            Msg::NameInput(t) => {
                if let Form::Name(name) = &mut self.form {
                    *name = t;
                }
            }
            Msg::Typed(field, t) => {
                if let Form::Password(f) = &mut self.form
                    && !f.busy
                {
                    f.at = field;
                    f.refused = None;
                    match field {
                        Field::Now => f.now = t,
                        Field::New => f.new = t,
                        Field::Again => f.again = t,
                    }
                }
            }
            Msg::Submit => return self.submit(s),
            Msg::Cancel => self.cancel(),
            Msg::Turn(by) => self.turn(by),
            Msg::Changed(Ok(())) => {
                self.form = Form::None;
                self.seen.age = Some(Age::Days(0));
                self.say("password changed", Ink::Foam);
            }
            Msg::Changed(Err(why)) => match &mut self.form {
                Form::Password(f) => {
                    f.busy = false;
                    f.at = match &why {
                        Refused::Now(_) => Field::Now,
                        _ => Field::New,
                    };
                    f.refused = Some(why);
                    return common::focus(f.at.id());
                }
                // the page was left while the system was being asked
                _ => self.say(format!("password not changed · {}", why.words()), Ink::Love),
            },
            Msg::Touch(t) => return self.touched(t),
            Msg::Forgot(r) => {
                self.form = Form::None;
                match r {
                    Ok(()) => self.say("finger removed", Ink::Foam),
                    Err(e) => self.say(format!("not removed · {e}"), Ink::Love),
                }
                return self.read_fingers();
            }
            Msg::Locked => self.form = Form::None,
            Msg::Chosen(got) => self.chosen(got, s, ctx),
            Msg::Kept(r) => {
                self.form = Form::None;
                match r {
                    Ok(()) => self.say("picture saved", Ink::Foam),
                    Err(e) => self.say(e, Ink::Love),
                }
                return self.read();
            }
        }
        Task::none()
    }

    fn key(
        &mut self,
        s: &mut Settings,
        key: &Key,
        mods: keyboard::Modifiers,
        captured: bool,
        ctx: &Ctx,
    ) -> Keyed<Msg> {
        if !matches!(self.form, Form::None) {
            // a field takes its letters itself; Enter, Esc and Tab are the form's either way
            let ours = matches!(
                key.as_ref(),
                Key::Named(Named::Escape | Named::Enter | Named::Tab | Named::ArrowUp | Named::ArrowDown)
            );
            return Keyed::Done(if ours || !captured {
                self.form_key(key, mods, s)
            } else {
                Task::none()
            });
        }
        if mods.control() || mods.alt() || mods.logo() {
            return Keyed::Pass;
        }
        let open = match key.as_ref() {
            Key::Named(Named::Escape | Named::ArrowLeft) => return Keyed::Back,
            Key::Named(Named::Tab) | Key::Character("/") => return Keyed::Pass,
            _ if captured => return Keyed::Done(Task::none()),
            Key::Named(Named::ArrowDown) | Key::Character("j") => return Keyed::Done(self.walk(1)),
            Key::Named(Named::ArrowUp) | Key::Character("k") => return Keyed::Done(self.walk(-1)),
            Key::Character("c") => Some(Open::Picture),
            Key::Character("r") => Some(Open::RemovePicture),
            Key::Character("p") => Some(Open::Password),
            Key::Character("f") => Some(Open::Learn),
            Key::Character("d") => Some(Open::Forget),
            Key::Named(Named::Enter) => match self.row {
                Row::Picture => Some(Open::Picture),
                Row::Name => Some(Open::Name),
                Row::Password => Some(Open::Password),
                Row::Fingers => Some(Open::Learn),
                Row::UserName | Row::AutoLogin => None,
            },
            _ => None,
        };
        if open.is_none()
            && let Some(o) = self.option(self.row)
        {
            s.options.key(&o, key);
        }
        Keyed::Done(match open {
            Some(what) => self.open(what, s, ctx),
            None => Task::none(),
        })
    }

    fn view<'a>(&'a self, s: &'a Settings, _: &'a Ctx) -> Element<'a, Msg> {
        view::page(self, s)
    }
}

#[cfg(test)]
mod tests;
