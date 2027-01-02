//! Settings › privacy: who listens, watches or records right now, what each app was allowed (the
//! portal's permission store and Crossroads), and what the shell itself keeps about you: the
//! clipboard's history and the list of recent files.
//!
//! "Forget" takes a permission out of the store, so the app has to ask again. It always asks
//! first; the question ignores answers for half a second, and a held key never answers it (see
//! [`Slot::once`]).

use std::collections::BTreeSet;
use std::sync::Arc;

use haiiro_iced::iced;
use iced::keyboard::{
    self, Key,
    key::{Named, Physical},
};
use iced::{Element, Subscription, Task};
use serde_json::json;

use self::apps::{Act, App, Sense};
use self::grants::{At, Known, Target};
use self::history::{Places, Recent};
use super::model::{Body, CONFIG_NOTE, Group, Page};
use super::slot::{Keyed, Slot, SlotId};
use super::{Settings, Zone};
use crate::config::schema::section;
use crate::core::arm::Arm;
use crate::core::panel::Ctx;
use crate::panels::bar::{captures, senses};
use crate::panels::widgets::time::now_ms;
use crate::services::casts::{self, Casts};
use crate::services::clipboard::{self, Clipboard};
use crate::services::hub::Handle;
use crate::services::privacy::{self, End, Privacy as Senses};
use crate::services::recorder;

mod apps;
mod grants;
mod history;
mod view;

section! {
    /// The shell's own settings for this page (`privacy`).
    pub struct Privacy {}
}

pub const PAGE: Page = Page {
    id: "privacy",
    group: Group::Shell,
    keywords: "permissions microphone camera clipboard recent forget revoke screen share location",
    note: CONFIG_NOTE,
    body: Body::Slot(SlotId::Privacy),
    hidden: false,
};

/// How many days the clipboard's "keep it for" steps through.
const CLIP_DAYS: [i64; 5] = [1, 7, 30, 90, 365];

/// The settings of the lower half.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Keep,
    KeepFor,
    SkipSecrets,
    ForgetOnLock,
    ForgetClips,
    Remember,
    KeepFiles,
    ForgetFiles,
}

pub const ITEMS: [Item; 8] = [
    Item::Keep,
    Item::KeepFor,
    Item::SkipSecrets,
    Item::ForgetOnLock,
    Item::ForgetClips,
    Item::Remember,
    Item::KeepFiles,
    Item::ForgetFiles,
];

/// Where the keys are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Cursor {
    /// A line of "in use now".
    Use(usize),
    /// The list of apps, on the chosen one.
    #[default]
    App,
    /// A line of the chosen app.
    Grant(usize),
    Item(Item),
}

/// What a question, answered yes, does.
#[derive(Debug, Clone, PartialEq)]
pub enum Doing {
    Revoke(Vec<Target>),
    Clips,
    Files,
    /// Ask a program to quit, to end what it does.
    Quit(senses::Act),
}

#[derive(Debug)]
struct Ask {
    title: String,
    body: &'static str,
    /// The word on the button that does it.
    word: &'static str,
    /// It can't be undone.
    danger: bool,
    doing: Doing,
    /// Whether the keys are on that button rather than on "keep".
    yes: bool,
    arm: Arm,
    /// New for each question ([`common::drawn`]).
    id: u64,
}

#[derive(Debug, Clone)]
pub enum Msg {
    /// What the store and Crossroads hold.
    Read(Result<Box<Known>, String>),
    /// The same after something was taken back, with what went wrong doing it.
    Revoked(Vec<Target>, Option<String>, Result<Box<Known>, String>),
    /// The recent files as they are, and what could not be done to them.
    Recent(Result<Recent, String>, Option<String>),
    /// The store says one of its tables changed.
    Changed,
    Senses(Arc<privacy::State>),
    Casts(Arc<casts::State>),
    Recorder(Arc<recorder::State>),
    Clips(Arc<clipboard::State>),
    Point(Cursor),
    Choose(String),
    /// A button of "in use now".
    End(senses::Act),
    /// The "forget" of the chosen app's line.
    Forget(usize),
    /// The "enter open" of the chosen app's line.
    Open(&'static str),
    Toggle(Item, bool),
    Step(Item, i32),
    Press(Item),
    /// The question is on screen.
    Drawn,
    Yes,
    No,
}

#[derive(Default)]
pub struct State {
    /// `None` while the first answer is out.
    known: Option<Result<Known, String>>,
    recent: Option<Result<Recent, String>>,
    /// The entries of the clipboard's history, when its service runs.
    clips: Option<usize>,
    senses: Arc<privacy::State>,
    casts: Arc<casts::State>,
    recorder: Arc<recorder::State>,
    autostart: BTreeSet<String>,
    cursor: Cursor,
    /// The chosen app, by [`App::key`].
    app: Option<String>,
    ask: Option<Ask>,
    asked: u64,
    /// What went wrong with the last thing done.
    error: Option<String>,
}

/// Run `f` off the UI's thread, on the services' runtime.
fn spawned<T: Send + 'static>(
    f: impl std::future::Future<Output = T> + Send + 'static,
    to: impl FnOnce(Result<T, String>) -> Msg + Send + 'static,
) -> Task<Msg> {
    Task::perform(
        async move {
            crate::services::hub::runtime()
                .spawn(f)
                .await
                .map_err(|e| e.to_string())
        },
        to,
    )
}

async fn read_known() -> Result<Box<Known>, String> {
    let at = At::session().await?;
    grants::read(&at).await.map(Box::new)
}

fn fetch() -> Task<Msg> {
    spawned(read_known(), |r| Msg::Read(r.and_then(|r| r)))
}

fn revoke(targets: Vec<Target>) -> Task<Msg> {
    let asked = targets.clone();
    spawned(
        async move {
            let error = match At::session().await {
                Ok(at) => grants::forget(&at, &targets).await.err(),
                Err(e) => Some(e),
            };
            (error, read_known().await)
        },
        move |r| match r {
            Ok((error, known)) => Msg::Revoked(asked, error, known),
            Err(e) => Msg::Revoked(asked, Some(e.clone()), Err(e)),
        },
    )
}

/// Do something to the recent files, then read them again.
fn recent(f: impl FnOnce(&Places) -> Result<(), String> + Send + 'static) -> Task<Msg> {
    spawned(
        async move {
            tokio::task::spawn_blocking(move || {
                let at = Places::session();
                // read after a failure too: part of it may have been done
                let failed = f(&at).err();
                (history::read(&at), failed)
            })
            .await
            .map_err(|e| e.to_string())
        },
        |r| match r.and_then(|r| r) {
            Ok((read, failed)) => Msg::Recent(read, failed),
            Err(e) => Msg::Recent(Err(e), None),
        },
    )
}

/// The store's signal that something in it changed.
fn changes() -> Subscription<Msg> {
    use iced::futures::{SinkExt, StreamExt};
    Subscription::run_with("privacy-permission-store", |_| {
        iced::stream::channel(
            1,
            async move |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
                let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(1);
                crate::services::hub::runtime().spawn(async move {
                    let Ok(at) = At::session().await else { return };
                    let Ok(mut signals) = grants::changed(&at).await else {
                        return;
                    };
                    while signals.next().await.is_some() {
                        // one waiting note says it for all that come meanwhile
                        if let Err(tokio::sync::mpsc::error::TrySendError::Closed(())) = tx.try_send(()) {
                            break;
                        }
                    }
                });
                while rx.recv().await.is_some() {
                    if out.send(Msg::Changed).await.is_err() {
                        break;
                    }
                }
            },
        )
    })
}

fn autostart_now() -> BTreeSet<String> {
    let config = crate::config::config_home();
    let system = std::env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    let dirs: Vec<_> = std::iter::once(config)
        .chain(std::env::split_paths(&system))
        .map(|d| d.join("autostart"))
        .collect();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "hecate".into());
    apps::autostart(&dirs, &desktop)
}

impl State {
    /// Who records, shares or controls right now.
    fn marks(&self, ctx: &Ctx) -> Vec<captures::Mark> {
        captures::marks(
            &ctx.compositor.captures,
            &self.casts,
            &ctx.compositor.windows,
            std::process::id() as i32,
            crate::services::capture_helpers::is_helper,
        )
    }

    /// The lines of "in use now", as the bar's window lists them.
    fn uses(&self, ctx: &Ctx) -> Vec<senses::Line> {
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut lines = senses::lines(
            &self.senses.uses,
            &self.marks(ctx),
            &self.recorder,
            std::time::Instant::now(),
            unix,
            &ctx.config.time.format,
        );
        // the first are the microphones and cameras, in the service's order
        for (line, u) in lines.iter_mut().zip(&self.senses.uses) {
            let does = match u.sense {
                privacy::Sense::Microphone if u.muted => "muted",
                privacy::Sense::Microphone => "listens",
                privacy::Sense::Camera => "watches",
            };
            line.what = if line.what.is_empty() {
                does.into()
            } else {
                format!("{does} · {}", line.what)
            };
        }
        lines
    }

    /// Who senses something, by name.
    fn live(&self, ctx: &Ctx) -> Vec<(String, Sense)> {
        let sensed = self.senses.uses.iter().map(|u| {
            let sense = match u.sense {
                privacy::Sense::Microphone => Sense::Microphone,
                privacy::Sense::Camera => Sense::Camera,
            };
            (u.app.clone(), sense)
        });
        let marked = self.marks(ctx).into_iter().map(|m| {
            let sense = if m.control { Sense::Control } else { Sense::Screen };
            (m.name, sense)
        });
        sensed.chain(marked).collect()
    }

    /// The list of apps.
    fn apps(&self, ctx: &Ctx) -> Vec<App> {
        let Some(Ok(known)) = &self.known else {
            return Vec::new();
        };
        let rules = crate::services::notifications::rules::Rules::new(&ctx.config);
        let now = now_ms();
        let notify = |name: &str| {
            let rule = rules.app(&crate::services::notifications::rules::key(name), now);
            match (rule.muted, rule.popups, rule.sound) {
                (Some(_), ..) => "muted",
                (None, false, _) => "no popups",
                (None, true, true) => "popups and sound",
                (None, true, false) => "popups, no sound",
            }
        };
        apps::list(&apps::Around {
            known,
            live: &self.live(ctx),
            autostart: &self.autostart,
            notify: &notify,
            startup_page: !super::startup::PAGE.hidden,
        })
    }

    /// The chosen app: the one picked, or else the first.
    fn chosen<'a>(&self, apps: &'a [App]) -> Option<&'a App> {
        apps.iter()
            .find(|a| Some(&a.key) == self.app.as_ref())
            .or_else(|| apps.first())
    }

    /// Where the keys are now: what left the page gives its place to a neighbour.
    fn at(&self, uses: usize, apps: &[App]) -> Cursor {
        match self.cursor {
            Cursor::Use(i) if i >= uses => match uses {
                0 => Cursor::App,
                n => Cursor::Use(n - 1),
            },
            Cursor::Grant(i) => match self.chosen(apps).map_or(0, |a| a.rows.len()) {
                0 => Cursor::App,
                n => Cursor::Grant(i.min(n - 1)),
            },
            c => c,
        }
    }

    fn walk(&mut self, by: isize, uses: usize, apps: &[App]) {
        let at = self.chosen(apps).map(|a| a.key.clone());
        let place = at.and_then(|k| apps.iter().position(|a| a.key == k)).unwrap_or(0);
        let above = match uses {
            0 => None,
            n => Some(Cursor::Use(n - 1)),
        };
        let first = Cursor::Item(ITEMS[0]);
        self.cursor = match self.at(uses, apps) {
            Cursor::Use(i) if by < 0 => Cursor::Use(i.saturating_sub(1)),
            Cursor::Use(i) if i + 1 < uses => Cursor::Use(i + 1),
            Cursor::Use(_) if apps.is_empty() => first,
            Cursor::Use(_) => Cursor::App,
            Cursor::App => match place.checked_add_signed(by) {
                Some(i) if i < apps.len() => {
                    self.app = Some(apps[i].key.clone());
                    Cursor::App
                }
                Some(_) => first,
                None => above.unwrap_or(Cursor::App),
            },
            Cursor::Grant(i) => {
                let rows = self.chosen(apps).map_or(0, |a| a.rows.len());
                match i.checked_add_signed(by) {
                    Some(j) if j < rows => Cursor::Grant(j),
                    Some(_) => first,
                    None => above.unwrap_or(Cursor::Grant(0)),
                }
            }
            Cursor::Item(item) => {
                let i = ITEMS.iter().position(|x| *x == item).unwrap_or(0);
                match i.checked_add_signed(by) {
                    Some(j) => Cursor::Item(*ITEMS.get(j).unwrap_or(&item)),
                    None if !apps.is_empty() => Cursor::App,
                    None => above.unwrap_or(first),
                }
            }
        };
    }

    fn question(
        &mut self,
        title: String,
        body: &'static str,
        word: &'static str,
        danger: bool,
        doing: Doing,
    ) {
        let mut arm = Arm::default();
        arm.start();
        self.asked += 1;
        self.ask = Some(Ask {
            title,
            body,
            word,
            danger,
            doing,
            yes: false,
            arm,
            id: self.asked,
        });
    }

    fn ask_forget(&mut self, app: &App, row: usize) {
        if let Some(Act::Forget { targets, ask }) = app.rows.get(row).map(|r| &r.act) {
            let screen = app.rows[row].may == "share the screen";
            let body = if screen {
                "It asks again the next time it wants the screen. A share that runs now goes on until you stop it."
            } else {
                "It asks again the next time. What runs now goes on until you stop it."
            };
            self.question(ask.clone(), body, "forget", false, Doing::Revoke(targets.clone()));
        }
    }

    fn ask_forget_all(&mut self, app: &App) {
        let targets = app.everything();
        if !targets.is_empty() {
            self.question(
                format!("forget everything {} was allowed?", app.name),
                "It asks again for each. What runs now goes on until you stop it.",
                "forget all",
                false,
                Doing::Revoke(targets),
            );
        }
    }

    fn ask_clear(&mut self, item: Item) {
        match item {
            Item::ForgetClips => {
                if let Some(n) = self.clips.filter(|n| *n > 0) {
                    self.question(
                        format!("forget {}?", counted(n, "clipboard entry", "clipboard entries")),
                        "This cannot be undone. Pinned entries go too.",
                        "forget them",
                        true,
                        Doing::Clips,
                    );
                }
            }
            Item::ForgetFiles => {
                let n = self
                    .recent
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .map(|r| r.count);
                if let Some(n) = n.filter(|n| *n > 0) {
                    self.question(
                        format!("forget {}?", counted(n, "recent file", "recent files")),
                        "This cannot be undone. The files stay, only the list goes.",
                        "forget them",
                        true,
                        Doing::Files,
                    );
                }
            }
            _ => {}
        }
    }

    /// Do one of the buttons of "in use now". A program is asked before it is quit.
    fn end(&mut self, act: senses::Act, name: &str) {
        if act.quits().is_some() {
            self.question(
                format!("quit {name}?"),
                "Nothing less ends what it does. What it hasn't saved may be lost.",
                "quit",
                true,
                Doing::Quit(act),
            );
            return;
        }
        run(act);
    }

    /// The screen is being locked: what was asked before it is not answered after it.
    pub(super) fn locked(&mut self) {
        self.ask = None;
    }

    /// The answer "yes".
    fn answer(&mut self) -> Task<Msg> {
        let Some(ask) = self.ask.take() else {
            return Task::none();
        };
        self.error = None;
        match ask.doing {
            Doing::Revoke(targets) => return revoke(targets),
            Doing::Clips => {
                if Handle::<Clipboard>::is_running() {
                    Handle::<Clipboard>::get().send(clipboard::Command::Clear { include_pinned: true });
                }
            }
            Doing::Files => return recent(history::clear),
            Doing::Quit(act) => run(act),
        }
        Task::none()
    }

    /// A key while a question is up: nothing else gets one. `stroke`: which key it is, and whether it
    /// was held already.
    fn answer_key(&mut self, key: &Key, (physical, held): (Physical, bool)) -> Task<Msg> {
        let Some(ask) = &mut self.ask else {
            return Task::none();
        };
        let answers = matches!(
            key.as_ref(),
            Key::Named(Named::Enter | Named::Space) | Key::Character("f" | "h" | "l")
        );
        let may = ask.arm.answer(key, &physical, held, answers);
        // the window keeps the holds
        ask.arm.release(&physical);
        match key.as_ref() {
            Key::Named(Named::Escape) => self.ask = None,
            Key::Named(Named::ArrowLeft) | Key::Character("h") => ask.yes = false,
            Key::Named(Named::ArrowRight) | Key::Character("l") => ask.yes = true,
            Key::Named(Named::Tab) => ask.yes = !ask.yes,
            Key::Named(Named::Enter | Named::Space) if !ask.yes => {
                if may.no {
                    self.ask = None;
                }
            }
            Key::Named(Named::Enter | Named::Space) | Key::Character("f") if may.yes => {
                return self.answer();
            }
            _ => {}
        }
        Task::none()
    }

    fn set_item(&mut self, settings: &mut Settings, item: Item, on: bool) -> Task<Msg> {
        let key = match item {
            Item::Keep => "clipboard.keep",
            Item::SkipSecrets => "clipboard.skipSecrets",
            Item::ForgetOnLock => "clipboard.forgetOnLock",
            Item::Remember => {
                self.error = None;
                return recent(move |at| history::set_remember(at, on));
            }
            _ => return Task::none(),
        };
        settings.write_cfg(key, json!(on));
        Task::none()
    }

    fn step_item(&mut self, settings: &mut Settings, item: Item, by: i32) -> Task<Msg> {
        match item {
            Item::KeepFor => {
                let now = settings.get("clipboard.days").as_i64().unwrap_or(7);
                let next = history::step(&CLIP_DAYS, now, by);
                if next != now {
                    settings.write_cfg("clipboard.days", json!(next));
                }
                Task::none()
            }
            Item::KeepFiles => {
                let Some(Ok(r)) = &self.recent else {
                    return Task::none();
                };
                let next = history::step(&history::DAYS, r.days, by);
                if next == r.days {
                    return Task::none();
                }
                self.error = None;
                recent(move |at| history::set_days(at, next))
            }
            _ => Task::none(),
        }
    }

    /// What ← → and Enter do on a row of the lower half.
    fn item_key(&mut self, settings: &mut Settings, item: Item, key: &Key) -> Task<Msg> {
        let by = match key.as_ref() {
            Key::Named(Named::ArrowLeft) | Key::Character("h") => Some(-1),
            Key::Named(Named::ArrowRight) | Key::Character("l") => Some(1),
            Key::Named(Named::Enter | Named::Space) => None,
            Key::Character("f") => {
                self.ask_clear(item);
                return Task::none();
            }
            _ => return Task::none(),
        };
        let is_on = |k: &str| settings.get(k).as_bool().unwrap_or(false);
        let on = match item {
            Item::Keep => is_on("clipboard.keep"),
            Item::SkipSecrets => is_on("clipboard.skipSecrets"),
            Item::ForgetOnLock => is_on("clipboard.forgetOnLock"),
            Item::Remember => matches!(&self.recent, Some(Ok(r)) if r.remember),
            Item::KeepFor | Item::KeepFiles => {
                return self.step_item(settings, item, by.unwrap_or(0));
            }
            Item::ForgetClips | Item::ForgetFiles => {
                if by.is_none() {
                    self.ask_clear(item);
                }
                return Task::none();
            }
        };
        let next = by.map_or(!on, |by| by > 0);
        if next == on {
            return Task::none();
        }
        self.set_item(settings, item, next)
    }

    /// m or s: the line under the cursor, or on an app the line of that app. A key that ends
    /// something acts on what the cursor is on, or does nothing.
    fn end_one(&mut self, ctx: &Ctx, app: Option<&str>, wants: impl Fn(&senses::Act) -> bool) {
        let all = self.uses(ctx);
        let fits = |l: &&senses::Line| l.act.as_ref().is_some_and(&wants);
        let line = match self.cursor {
            Cursor::Use(i) => all.get(i).filter(fits),
            _ => app.and_then(|a| all.iter().filter(fits).find(|l| l.name.eq_ignore_ascii_case(a))),
        };
        if let Some(l) = line
            && let Some(act) = l.act.clone()
        {
            let name = l.name.clone();
            self.end(act, &name);
        }
    }
}

/// `1 app`, `8 apps`.
fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Do what a button of "in use now" says.
fn run(act: senses::Act) {
    match act {
        senses::Act::Capture(captures::Stop::Portal(session)) => {
            Handle::<Casts>::get().send(casts::Command::Stop(session));
        }
        senses::Act::Capture(captures::Stop::Compositor(ids)) => {
            crate::services::hub::runtime().spawn(async move {
                for id in ids {
                    if let Err(e) =
                        crate::ipc::compositor::request(hecate_ipc::Request::StopCapture { id }).await
                    {
                        tracing::warn!("privacy: stopping a capture: {e}");
                    }
                }
            });
        }
        senses::Act::StopRecording => {
            Handle::<recorder::Recorder>::get().send(recorder::Command::Stop);
        }
        other => {
            if let Some(command) = senses::command(other) {
                Handle::<Senses>::get().send(command);
            }
        }
    }
}

/// Another settings page, as `hecate-shell msg settings open` reaches it.
fn open(page: &'static str) -> Task<Msg> {
    crate::services::hub::runtime().spawn_blocking(move || {
        crate::ipc::client::msg(crate::ipc::Call::new("settings", "open", &[page]));
    });
    Task::none()
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        (
            "in use now",
            "microphone and camera",
            "who listens and watches, and mute",
        ),
        ("apps", "permissions", "what each app may do, and forget it"),
        (
            "clipboard history",
            "keep what you copy",
            "Reliquary's history, and forget it all",
        ),
        (
            "recent files",
            "remember what you opened",
            "the file chooser's list, and forget it all",
        ),
    ];

    fn meta(&self, _: &Settings) -> Option<String> {
        match self.senses.uses.len() {
            0 => None,
            n => Some(format!("{n} in use")),
        }
    }

    fn draws(&self) -> bool {
        true
    }

    fn view<'a>(&'a self, settings: &'a Settings, ctx: &'a Ctx) -> Element<'a, Msg> {
        view::page(self, settings, ctx)
    }

    fn from_pointer(msg: &Msg) -> bool {
        matches!(
            msg,
            Msg::Point(_)
                | Msg::Choose(_)
                | Msg::End(_)
                | Msg::Forget(_)
                | Msg::Open(_)
                | Msg::Toggle(..)
                | Msg::Step(..)
                | Msg::Press(_)
                | Msg::Yes
                | Msg::No
        )
    }

    fn hints(&self) -> &'static [(&'static str, &'static str)] {
        if self.ask.is_some() {
            return &[("esc", "keep"), ("f", "forget")];
        }
        match self.cursor {
            Cursor::Item(_) => &[
                ("j k", "row"),
                ("h l", "change"),
                ("f", "forget"),
                ("/", "search"),
            ],
            _ => &[
                ("j k", "row"),
                ("tab", "apps or what they may"),
                ("x", "forget"),
                ("X", "forget all of the app's"),
                ("m", "mute"),
                ("s", "stop"),
            ],
        }
    }

    fn once(&self, key: &Key) -> bool {
        matches!(key.as_ref(), Key::Named(Named::Enter | Named::Space))
            || matches!(key.as_ref(), Key::Character(c) if ["f", "x", "m", "s"].iter().any(|k| c.eq_ignore_ascii_case(k)))
    }

    fn shown(&mut self, _: &mut Settings, _: &Ctx) -> Task<Msg> {
        self.ask = None;
        self.error = None;
        self.autostart = autostart_now();
        Task::batch([fetch(), recent(|_| Ok(()))])
    }

    fn hidden(&mut self, _: &mut Settings, _: &Ctx) {
        self.ask = None;
        self.cursor = Cursor::default();
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Msg> {
        use crate::services::watch;
        let mut subs = vec![
            watch::<Senses>(ctx).map(Msg::Senses),
            watch::<Casts>(ctx).map(Msg::Casts),
            watch::<recorder::Recorder>(ctx).map(Msg::Recorder),
            changes(),
        ];
        // only when Reliquary keeps one: the page must not start it
        if Handle::<Clipboard>::is_running() {
            subs.push(watch::<Clipboard>(ctx).map(Msg::Clips));
        }
        Subscription::batch(subs)
    }

    fn update(&mut self, settings: &mut Settings, msg: Msg, ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Read(known) => self.known = Some(known.map(|k| *k)),
            Msg::Revoked(targets, error, known) => {
                let still = match &known {
                    Ok(k) => targets.iter().any(|t| k.holds(t)),
                    Err(_) => false,
                };
                self.error = match error {
                    Some(e) => Some(format!("It couldn't all be forgotten: {e}")),
                    None if still => Some("The store still holds it.".into()),
                    None => None,
                };
                self.known = Some(known.map(|k| *k));
            }
            Msg::Recent(read, failed) => {
                match read {
                    Ok(r) => self.recent = Some(Ok(r)),
                    Err(e) if matches!(self.recent, Some(Ok(_))) => self.error = Some(e),
                    Err(e) => self.recent = Some(Err(e)),
                }
                if failed.is_some() {
                    self.error = failed;
                }
            }
            Msg::Changed => return fetch(),
            Msg::Senses(s) => self.senses = s,
            Msg::Casts(s) => self.casts = s,
            Msg::Recorder(s) => self.recorder = s,
            Msg::Clips(s) => self.clips = Some(s.entries.len()),
            _ if self.ask.is_some() => match msg {
                Msg::No => self.ask = None,
                Msg::Drawn => {
                    if let Some(ask) = &mut self.ask {
                        ask.arm.drawn();
                    }
                }
                // a click answers too, after the same wait
                Msg::Yes
                    if !settings.held.presses_buttons()
                        && self.ask.as_ref().is_some_and(|a| a.arm.may_click()) =>
                {
                    return self.answer();
                }
                _ => {}
            },
            Msg::Point(c) => self.cursor = c,
            Msg::Choose(key) => {
                self.app = Some(key);
                self.cursor = Cursor::App;
            }
            Msg::End(act) => {
                let name = self
                    .uses(ctx)
                    .into_iter()
                    .find(|l| l.act.as_ref() == Some(&act))
                    .map(|l| l.name)
                    .unwrap_or_default();
                self.end(act, &name);
            }
            Msg::Forget(row) => {
                let apps = self.apps(ctx);
                if let Some(app) = self.chosen(&apps) {
                    self.ask_forget(app, row);
                }
            }
            Msg::Open(page) => return open(page),
            Msg::Toggle(item, on) => {
                self.cursor = Cursor::Item(item);
                return self.set_item(settings, item, on);
            }
            Msg::Step(item, by) => {
                self.cursor = Cursor::Item(item);
                return self.step_item(settings, item, by);
            }
            Msg::Press(item) => {
                self.cursor = Cursor::Item(item);
                self.ask_clear(item);
            }
            Msg::Drawn | Msg::Yes | Msg::No => {}
        }
        Task::none()
    }

    fn key(
        &mut self,
        settings: &mut Settings,
        key: &Key,
        mods: keyboard::Modifiers,
        captured: bool,
        ctx: &Ctx,
    ) -> Keyed<Msg> {
        if mods.control() || mods.alt() || mods.logo() {
            return Keyed::Pass;
        }
        // a key one of the page's buttons took already must not answer the question it asked
        if captured && !matches!(key.as_ref(), Key::Named(Named::Escape)) {
            return Keyed::Done(Task::none());
        }
        if self.ask.is_some() {
            return Keyed::Done(self.answer_key(key, settings.stroke));
        }
        if matches!(key.as_ref(), Key::Character("/")) {
            return Keyed::Pass;
        }
        let apps = self.apps(ctx);
        let uses = self.uses(ctx);
        let at = self.at(uses.len(), &apps);
        self.cursor = at;
        let app = self.chosen(&apps);
        let name = app.map(|a| a.name.clone());
        match (at, key.as_ref()) {
            (_, Key::Named(Named::Escape)) => return Keyed::Back,
            (_, Key::Named(Named::ArrowDown) | Key::Character("j")) => {
                self.walk(1, uses.len(), &apps);
            }
            (_, Key::Named(Named::ArrowUp) | Key::Character("k")) => {
                self.walk(-1, uses.len(), &apps);
            }
            (Cursor::Item(_), Key::Named(Named::Tab)) => return Keyed::Pass,
            (Cursor::Item(item), _) => return Keyed::Done(self.item_key(settings, item, key)),
            (Cursor::Grant(_), Key::Named(Named::Tab | Named::ArrowLeft) | Key::Character("h")) => {
                self.cursor = Cursor::App;
            }
            (
                Cursor::App,
                Key::Named(Named::Tab | Named::ArrowRight | Named::Enter) | Key::Character("l"),
            ) => {
                if app.is_some_and(|a| !a.rows.is_empty()) {
                    self.cursor = Cursor::Grant(0);
                }
            }
            (Cursor::Use(_), Key::Named(Named::Tab)) => self.cursor = Cursor::App,
            (_, Key::Character("m")) => self.end_one(ctx, name.as_deref(), |a| {
                matches!(a, senses::Act::Privacy(End::Mute(_)))
            }),
            (_, Key::Character("s")) => self.end_one(ctx, name.as_deref(), |a| {
                matches!(
                    a,
                    senses::Act::Capture(_)
                        | senses::Act::StopRecording
                        | senses::Act::Privacy(End::Stop(_) | End::Quit(_))
                )
            }),
            (Cursor::Use(i), Key::Named(Named::Enter | Named::Space)) => {
                if let Some(l) = uses.get(i)
                    && let Some(act) = l.act.clone()
                {
                    let name = l.name.clone();
                    self.end(act, &name);
                }
            }
            (Cursor::Grant(i), Key::Character("x")) => {
                if let Some(app) = app {
                    self.ask_forget(app, i);
                }
            }
            (Cursor::Grant(_) | Cursor::App, Key::Character("X")) => {
                if let Some(app) = app {
                    self.ask_forget_all(app);
                }
            }
            // what the line offers, since Enter is all a pad has
            (Cursor::Grant(i), Key::Named(Named::Enter | Named::Space)) => {
                if let Some(app) = app {
                    match app.rows.get(i).map(|r| &r.act) {
                        Some(Act::Open(page)) => return Keyed::Done(open(page)),
                        Some(Act::Forget { .. }) => self.ask_forget(app, i),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        Keyed::Done(view::reveal())
    }
}

/// Whether the page has the keys, so its cursor shows.
fn has_keys(settings: &Settings) -> bool {
    settings.zone == Zone::Page
}

#[cfg(test)]
mod tests;
