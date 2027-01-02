//! `share`: the screen sharing picker (D0's SharePicker board). It answers Crossroads'
//! `screencast` questions (`portal ask`, routed here by the core; the contract is in
//! `crates/hecate-crossroads/src/screencast.rs`): an app wants a screen or a window, the person
//! picks one (or several, when the app takes several), may hide the pointer the app asked for,
//! and may let the app share the same thing next time without asking.
//!
//! Screens and windows are small live captures through Lens (`hecate_lens::Preview`), windows
//! on other workspaces included; until a source's first frame comes it shows the dither. The
//! frame is gold, because another program is asking. When a remembered choice couldn't be
//! found the picker first says so ("asks again") and opens on Enter, with what is left of the
//! choice (or the window whose title changed) selected.
//!
//! Keys: arrows or h j k l move, Tab switches between screens and windows, Space adds or drops
//! the selected one (several only), Enter shares, Esc or a click on the veil cancels; a double
//! click shares that one at once.

use std::collections::HashMap;
use std::hash::Hash;

use haiiro_iced::iced;
use haiiro_iced::tokens::BAR_HEIGHT;
use haiiro_iced::{
    Dith, Frame, Ink, InkButton, Pixelate, SettingRow, badge, card, dith, hr, rich, seg, segmented,
};
use iced::keyboard::{self, Key, key::Named, key::Physical};
use iced::widget::{Column, Row, Space, column, container, image, row, stack};
use iced::{Border, Color, Element, Length, Subscription, Task, event};
use serde_json::{Value, json};

use crate::core::arm::Arm;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::panels::common;
use crate::panels::portal::question::{cut, plain, true_id};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Category {
    #[default]
    Screens,
    Windows,
}

/// One screen or window to offer.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// `o:<output>` or `w:<window id>`: unique among the offered.
    pub key: String,
    /// For the share button and the remember line.
    pub short: String,
    pub label: String,
    pub screen: bool,
    /// What goes into the answer's `sources`.
    pub source: Value,
}

/// What the app asked (the question's fields).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ask {
    pub id: String,
    pub app_name: String,
    /// Who it really is, when that isn't the name ([`true_id`]).
    pub app_id: String,
    pub monitors: bool,
    pub windows: bool,
    pub multiple: bool,
    /// `hidden`, `embedded` or `metadata`.
    pub cursor: String,
    /// 0 never, 1 while the app runs, 2 until revoked.
    pub persist: u64,
    /// A remembered choice that is gone, in words.
    pub again: String,
    /// The keys of the choices to select first ([`Choice::key`]).
    pub preselect: Vec<String>,
}

impl Ask {
    pub fn from_question(id: &str, q: &Value) -> Ask {
        let s = |k: &str| q.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let b = |k: &str, d: bool| q.get(k).and_then(Value::as_bool).unwrap_or(d);
        let app_name = match plain(&s("app_name")) {
            n if n.is_empty() => "a program".into(),
            n => n,
        };
        Ask {
            id: id.to_owned(),
            app_id: true_id(&s("app_id"), &app_name),
            app_name,
            monitors: b("monitors", true),
            windows: b("windows", false),
            multiple: b("multiple", false),
            cursor: s("cursor"),
            persist: q.get("persist").and_then(Value::as_u64).unwrap_or(0),
            again: cut(&s("again"), 120),
            preselect: q
                .get("preselect")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(
                    |p| match (p.get("output").and_then(Value::as_str), p.get("window")) {
                        (Some(o), _) => Some(format!("o:{o}")),
                        (None, Some(w)) => w.as_u64().map(|w| format!("w:{w}")),
                        _ => None,
                    },
                )
                .collect(),
        }
    }

    fn pointer_asked(&self) -> bool {
        matches!(self.cursor.as_str(), "embedded" | "metadata")
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Key(Key),
    /// A key went down on the picker (keys the arm hasn't cleared don't share).
    Press(Key, Physical, bool),
    /// A key went down, but a focused button already acted on it.
    Taken(Physical, bool),
    KeyUp(Physical),
    /// The end of the dialog's words came on screen, or left it.
    Seen(bool),
    /// The dialog is on screen.
    Drawn,
    Tab(Category),
    Select(String),
    Share(String),
    Cancel,
    PickAgain,
    Pointer(usize),
    Remember(usize),
    Frame(String, image::Handle),
    Closed,
}

#[derive(Default)]
pub struct Share {
    /// The question being answered.
    pub ask: Option<Ask>,
    /// Nothing shares in the picker's first moments, nor from a key held when it opened (X2 #1).
    pub arm: Arm,
    /// The "asks again" step is showing, before the picker.
    pub again: bool,
    pub mapped: bool,
    pub category: Category,
    pub selected: String,
    /// What is chosen, when the app takes several (in the order chosen).
    pub chosen: Vec<String>,
    pub pointer_shown: bool,
    pub remember: bool,
    previews: HashMap<String, image::Handle>,
    /// Bumped each time the picker opens, so its previews start fresh.
    generation: u64,
    /// The end of the picker's words and switches is on screen; until it is, nothing shares.
    pub seen: bool,
    /// A share that was held back for that: the dialog scrolls on.
    held_back: bool,
    /// [`pictures`] for the screen the picker is on.
    picture: (f32, f32, f32),
    /// What was offered when the picker opened.
    pub screens: Vec<Choice>,
    pub windows: Vec<Choice>,
}

pub fn screen_choices(ctx: &Ctx) -> Vec<Choice> {
    let focused = ctx.compositor.focused_output.as_deref();
    let mut screens: Vec<(bool, Choice)> = ctx
        .compositor
        .outputs
        .values()
        .filter_map(|o| {
            let l = o.logical.as_ref()?;
            let main = focused == Some(o.name.as_str());
            let px = o
                .current_mode
                .and_then(|i| o.modes.get(i))
                .map(|m| (u32::from(m.width), u32::from(m.height)))
                .unwrap_or((l.width, l.height));
            Some((
                main,
                Choice {
                    key: format!("o:{}", o.name),
                    short: o.name.clone(),
                    label: format!(
                        "{} · {}×{}{}",
                        o.name,
                        px.0,
                        px.1,
                        if main { " · main" } else { "" }
                    ),
                    screen: true,
                    source: json!({ "output": o.name }),
                },
            ))
        })
        .collect();
    // The main screen first, then by name.
    screens.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.short.cmp(&b.1.short)));
    screens.into_iter().map(|(_, c)| c).collect()
}

pub fn window_choices(ctx: &Ctx) -> Vec<Choice> {
    let mut windows: Vec<&hecate_ipc::Window> = ctx.compositor.windows.iter().collect();
    // Most recently used first.
    windows.sort_by_key(|w| std::cmp::Reverse(w.focus_serial));
    windows
        .into_iter()
        .map(|w| {
            let app = plain(w.app_id.as_deref().unwrap_or_default());
            let title = plain(w.title.as_deref().unwrap_or_default());
            Choice {
                key: format!("w:{}", w.id),
                short: if title.is_empty() {
                    app.clone()
                } else {
                    title.clone()
                },
                label: match (app.is_empty(), title.is_empty()) {
                    (false, false) => format!("{app}: {title}"),
                    (false, true) => app,
                    _ => title,
                },
                screen: false,
                source: json!({ "window": w.id }),
            }
        })
        .collect()
}

impl Share {
    /// Counts the questions; "asks again" and the picker after it are two.
    fn question(&self) -> u64 {
        2 * self.generation + u64::from(self.again)
    }

    /// Each question has its own buttons: one held down on the question before doesn't answer this one.
    fn dialog(&self) -> Element<'_, Message> {
        let window = if self.again {
            again_window(self)
        } else {
            window(self)
        };
        haiiro_iced::by_id([(self.question(), window)]).into()
    }

    pub fn open(&self) -> bool {
        self.ask.is_some()
    }

    fn current(&self) -> &[Choice] {
        match self.category {
            Category::Screens => &self.screens,
            Category::Windows => &self.windows,
        }
    }

    fn find(&self, key: &str) -> Option<&Choice> {
        self.screens.iter().chain(&self.windows).find(|c| c.key == key)
    }

    fn multiple(&self) -> bool {
        self.ask.as_ref().is_some_and(|a| a.multiple)
    }

    /// What Enter shares: the chosen ones (several), else the selected one.
    pub fn sharing(&self) -> Vec<&Choice> {
        if self.multiple() && !self.chosen.is_empty() {
            return self.chosen.iter().filter_map(|k| self.find(k)).collect();
        }
        self.find(&self.selected).into_iter().collect()
    }

    /// Open on a question.
    pub fn begin(&mut self, ask: Ask, ctx: &Ctx) {
        self.arm.start();
        self.picture = pictures(crate::panels::session::screen(ctx).1);
        self.screens = if ask.monitors {
            screen_choices(ctx)
        } else {
            Vec::new()
        };
        self.windows = if ask.windows {
            window_choices(ctx)
        } else {
            Vec::new()
        };
        self.preselect(&ask);
        self.seen = false;
        self.pointer_shown = ask.pointer_asked();
        self.remember = false;
        self.again = !ask.again.is_empty();
        self.previews.clear();
        self.generation += 1;
        self.ask = Some(ask);
        self.mapped = true;
    }

    /// Select what was remembered and is still on offer, else the first screen or window.
    fn preselect(&mut self, ask: &Ask) {
        let kept: Vec<(String, bool)> = ask
            .preselect
            .iter()
            .enumerate()
            // Once each: Space has to take a choice out for good.
            .filter(|(i, k)| !ask.preselect[..*i].contains(k))
            .filter_map(|(_, k)| self.find(k))
            .map(|c| (c.key.clone(), c.screen))
            .collect();
        let screens = kept
            .first()
            .map_or(!self.screens.is_empty(), |(_, screen)| *screen);
        self.category = if screens {
            Category::Screens
        } else {
            Category::Windows
        };
        self.selected = kept
            .first()
            .map(|(k, _)| k.clone())
            .or_else(|| self.current().first().map(|c| c.key.clone()))
            .unwrap_or_default();
        self.chosen = match (ask.multiple, kept.is_empty()) {
            (false, _) => Vec::new(),
            (true, false) => kept.into_iter().map(|(k, _)| k).collect(),
            (true, true) => Some(self.selected.clone())
                .filter(|k| !k.is_empty())
                .into_iter()
                .collect(),
        };
    }

    /// From "asks again" to the picker. The key that did it doesn't share as well.
    fn pick_again(&mut self) {
        self.again = false;
        self.seen = false;
        self.arm.start();
    }

    /// Nothing is drawn under the lock: a question that was up is looked at afresh once it is back,
    /// and one that is over has no window left to pixelate out.
    fn under_the_lock(&mut self, ctx: &Ctx) {
        if ctx.locking || ctx.compositor.session_locked {
            self.arm.start();
            self.seen = false;
            if !self.open() {
                self.mapped = false;
                self.previews.clear();
            }
        }
    }

    /// Answer and close.
    fn finish(&mut self, answer: Value) {
        if let Some(ask) = self.ask.take() {
            crate::core::portal::answer(&ask.id, answer);
        }
        self.selected.clear();
        self.chosen.clear();
    }

    fn share(&mut self, only: Option<&str>) {
        if !self.arm.ready() {
            return;
        }
        if !self.seen {
            self.held_back = true;
            return;
        }
        let sources: Vec<Value> = match only {
            Some(key) => self.find(key).map(|c| c.source.clone()).into_iter().collect(),
            None => self.sharing().iter().map(|c| c.source.clone()).collect(),
        };
        if sources.is_empty() {
            return;
        }
        let answer = json!({
            "response": 0,
            "sources": sources,
            "cursor": if self.pointer_shown { "shown" } else { "hidden" },
            "remember": self.remember,
        });
        self.finish(answer);
    }

    fn cancel(&mut self) {
        self.finish(json!({ "response": 1 }));
    }

    fn switch_to(&mut self, category: Category) {
        if self.category == category {
            return;
        }
        let list = match category {
            Category::Screens => &self.screens,
            Category::Windows => &self.windows,
        };
        if let Some(first) = list.first() {
            self.category = category;
            self.selected = first.key.clone();
        }
    }

    fn columns(&self) -> isize {
        if self.category == Category::Screens { 2 } else { 4 }
    }

    fn step(&mut self, step: isize) {
        let list = self.current();
        if list.is_empty() {
            return;
        }
        let at = list.iter().position(|c| c.key == self.selected);
        let i = match at {
            None => 0,
            Some(at) => (at as isize + step).clamp(0, list.len() as isize - 1) as usize,
        };
        self.selected = list[i].key.clone();
    }

    fn toggle_chosen(&mut self) {
        if !self.multiple() || self.selected.is_empty() {
            return;
        }
        match self.chosen.iter().position(|k| *k == self.selected) {
            Some(i) => {
                self.chosen.remove(i);
            }
            None => self.chosen.push(self.selected.clone()),
        }
    }

    fn key(&mut self, key: Key) {
        if self.again {
            match key.as_ref() {
                Key::Named(Named::Escape) => self.cancel(),
                Key::Named(Named::Enter) => self.pick_again(),
                _ => {}
            }
            return;
        }
        let columns = self.columns();
        match key.as_ref() {
            Key::Named(Named::Escape) => self.cancel(),
            Key::Named(Named::Enter) => self.share(None),
            Key::Named(Named::Space) => self.toggle_chosen(),
            // the two switches, for keyboard-only sharing
            Key::Character("p") if self.ask.as_ref().is_some_and(Ask::pointer_asked) => {
                self.pointer_shown = !self.pointer_shown
            }
            Key::Character("r") if self.ask.as_ref().is_some_and(|a| a.persist > 0) => {
                self.remember = !self.remember
            }
            Key::Named(Named::ArrowLeft) | Key::Character("h") => self.step(-1),
            Key::Named(Named::ArrowRight) | Key::Character("l") => self.step(1),
            Key::Named(Named::ArrowUp) | Key::Character("k") => self.step(-columns),
            Key::Named(Named::ArrowDown) | Key::Character("j") => self.step(columns),
            Key::Named(Named::Tab) => self.switch_to(match self.category {
                Category::Screens => Category::Windows,
                Category::Windows => Category::Screens,
            }),
            _ => {}
        }
    }

    /// The sources to preview while the picker shows: (key, what Lens captures).
    fn preview_list(&self) -> Vec<(String, String)> {
        self.screens
            .iter()
            .chain(&self.windows)
            .map(|c| {
                let spec = match (&c.source["output"], &c.source["window"]) {
                    (Value::String(o), _) => format!("o:{o}"),
                    (_, Value::Number(n)) => format!("w:{n}"),
                    _ => String::new(),
                };
                (c.key.clone(), spec)
            })
            .collect()
    }
}

/// The dialog's scrolling body, and the pictures' own list inside it.
const MIDDLE: &str = "share-middle";
const LIST: &str = "share-list";

/// How tall the pictures' list gets on a screen `screen` units high, and a screen's and a
/// window's picture in it.
fn pictures(screen: f32) -> (f32, f32, f32) {
    let list = (screen - 460.).max(120.);
    let fits = (list - 40.).max(60.);
    (list, fits.min(240.), fits.min(120.))
}

impl Share {
    /// Scrolls the pictures so the selected one's row is in view. The rows are as tall as on
    /// the screen the sizes come from; on a low one the offset errs towards the row above.
    fn follow(&self) -> Task<Message> {
        let columns = self.columns() as usize;
        let Some(at) = self.current().iter().position(|c| c.key == self.selected) else {
            return Task::none();
        };
        let (row, above) = match self.category {
            Category::Screens => (self.picture.1, 0.),
            // the screens' rows and the "windows" heading come first
            Category::Windows => (
                self.picture.2,
                self.screens.len().div_ceil(2) as f32 * (self.picture.1 + 40.) + 30.,
            ),
        };
        iced::widget::operation::scroll_to(
            iced::widget::Id::new(LIST),
            iced::widget::operation::AbsoluteOffset {
                x: 0.,
                y: above + (at / columns) as f32 * (row + 40.),
            },
        )
    }
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            repeat,
            ..
        }) => Some(match status {
            event::Status::Ignored => Message::Press(key, physical_key, repeat),
            // A focused button took it.
            event::Status::Captured => Message::Taken(physical_key, repeat),
        }),
        iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyUp(physical_key))
        }
        _ => None,
    }
}

/// What the preview subscription is keyed on: a new opening restarts every preview.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Previews {
    generation: u64,
    sources: Vec<(String, String)>,
}

/// Live previews of every offered source, for as long as the subscription lives. Each runs
/// on Lens's own thread with its own Wayland connection; frames that come faster than the
/// picker takes them are dropped.
fn previews(p: &Previews) -> impl iced::futures::Stream<Item = Message> + use<> {
    let sources = p.sources.clone();
    iced::stream::channel(
        16,
        async move |mut out: iced::futures::channel::mpsc::Sender<Message>| {
            use iced::futures::SinkExt;
            let (tx, mut rx) =
                tokio::sync::mpsc::channel::<(String, hecate_lens::Image)>(2 * sources.len().max(1));
            let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
            // Preview::start blocks for a few round trips: start them all on one thread, which
            // holds them until this stream is dropped (`stop_tx` with it).
            std::thread::Builder::new()
                .name("share previews".into())
                .spawn(move || {
                    let mut running = Vec::new();
                    for (key, spec) in sources {
                        let (source, fps, size) = match spec.split_once(':') {
                            Some(("o", name)) => (hecate_lens::Source::Output(name.into()), 5, (480, 270)),
                            Some(("w", id)) => match id.parse::<u64>() {
                                Ok(id) => (hecate_lens::Source::window(id), 4, (320, 180)),
                                Err(_) => continue,
                            },
                            _ => continue,
                        };
                        let mut opts = hecate_lens::PreviewOptions::new(source);
                        opts.fps = fps;
                        opts.max_size = Some(size);
                        let tx = tx.clone();
                        let k = key.clone();
                        match hecate_lens::Preview::start(opts, move |e| {
                            if let hecate_lens::PreviewEvent::Frame(image) = e {
                                let _ = tx.try_send((k.clone(), image));
                            }
                        }) {
                            Ok(p) => running.push(p),
                            Err(e) => tracing::debug!("share: no preview of {key}: {e}"),
                        }
                    }
                    drop(tx);
                    let _ = stop_rx.recv();
                    drop(running);
                })
                .ok();
            while let Some((key, image)) = rx.recv().await {
                let handle = image::Handle::from_rgba(image.width, image.height, image.rgba);
                if out.send(Message::Frame(key, handle)).await.is_err() {
                    break;
                }
            }
            drop(stop_tx);
            std::future::pending::<()>().await;
        },
    )
}

impl Panel for Share {
    type Message = Message;

    fn name(&self) -> &'static str {
        "share"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        if !self.mapped || ctx.locking {
            return vec![];
        }
        let keyboard = if self.open() {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        };
        vec![Surface::layer(
            "main",
            On::Focused,
            common::fullscreen(Layer::Overlay, keyboard, BAR_HEIGHT as i32),
        )]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        stack([
            common::veil(true, self.open().then_some(Message::Cancel)),
            container(
                Pixelate::new(
                    common::drawn(self.dialog(), self.question(), Message::Drawn),
                    self.open(),
                )
                .reduced_motion(common::reduced_motion(ctx))
                .on_closed(Message::Closed),
            )
            .center(Length::Fill)
            .into(),
        ])
        .into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        if !self.open() && !matches!(message, Message::Closed) {
            return Task::none();
        }
        let was = self.selected.clone();
        match message {
            Message::Seen(seen) => self.seen = seen,
            // said once for each window it comes up in, so it was not in sight before
            Message::Drawn => {
                self.arm.start();
                self.arm.drawn();
            }
            // The share button, when several are chosen.
            Message::Key(Key::Named(Named::Enter)) if !self.arm.may_click() => {}
            Message::Key(key) => self.key(key),
            Message::Taken(physical, repeat) => {
                self.arm.press(&physical, repeat);
            }
            Message::Press(key, physical, repeat) => {
                let enter = matches!(key.as_ref(), Key::Named(Named::Enter));
                let may = self.arm.answer(&key, &physical, repeat, enter);
                // "remember" makes the answer last, so it waits like one
                if may.yes || !(enter || matches!(key.as_ref(), Key::Character("r"))) {
                    self.key(key);
                }
            }
            Message::KeyUp(physical) => self.arm.release(&physical),
            Message::Tab(c) => self.switch_to(c),
            Message::Select(key) => {
                self.category = if key.starts_with("o:") {
                    Category::Screens
                } else {
                    Category::Windows
                };
                self.selected = key;
            }
            Message::Share(key) if self.arm.may_click() => self.share(Some(&key)),
            Message::Share(_) => {}
            Message::Cancel => self.cancel(),
            Message::PickAgain => self.pick_again(),
            Message::Pointer(i) => self.pointer_shown = i == 1,
            Message::Remember(i) => self.remember = i == 1,
            Message::Frame(key, handle) => {
                self.previews.insert(key, handle);
            }
            Message::Closed => {
                if !self.open() {
                    self.mapped = false;
                    self.previews.clear();
                }
            }
        }
        self.under_the_lock(ctx);
        if std::mem::take(&mut self.held_back) {
            return common::more(MIDDLE);
        }
        if self.selected != was {
            return self.follow();
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        self.under_the_lock(ctx);
        if let Event::Enabled(false) = event {
            // The core ends the question itself when a panel goes off.
            self.ask = None;
            self.mapped = false;
            self.previews.clear();
        }
        Task::none()
    }

    fn subscription(&self, _: &Ctx) -> Subscription<Message> {
        if !self.open() {
            return Subscription::none();
        }
        let key = Previews {
            generation: self.generation,
            sources: self.preview_list(),
        };
        Subscription::run_with(key, previews)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open() {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn portal_kinds(&self) -> &'static [&'static str] {
        &["screencast"]
    }

    fn portal_ask(&mut self, id: &str, question: &Value, ctx: &Ctx) -> Task<Message> {
        self.begin(Ask::from_question(id, question), ctx);
        Task::none()
    }

    fn portal_close(&mut self, id: &str, _: &Ctx) -> Task<Message> {
        if self.ask.as_ref().is_some_and(|a| a.id == id) {
            self.ask = None;
            self.selected.clear();
            self.chosen.clear();
        }
        Task::none()
    }
}

fn border(width: f32, color: Color) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        border: Border {
            width,
            color,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    }
}

/// One screen or window: its live picture in a frame, the live tag, the check when chosen,
/// and what it is.
fn source<'a>(s: &'a Share, c: &'a Choice, preview_height: f32) -> Element<'a, Message> {
    let on = s.selected == c.key;
    let chosen = s.multiple() && s.chosen.contains(&c.key);
    let mut picture: Vec<Element<'a, Message>> = vec![
        dith(if on { Dith::Pine } else { Dith::Muted })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    ];
    if let Some(h) = s.previews.get(&c.key) {
        picture.push(
            image(h.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(iced::ContentFit::Cover)
                .into(),
        );
        picture.push(
            container(badge("live", Ink::Love))
                .padding(6.)
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        );
    }
    if chosen {
        picture.push(
            container(haiiro_iced::ink_block("✓", Ink::Gold))
                .padding(6.)
                .align_right(Length::Fill)
                .height(Length::Fill)
                .into(),
        );
    }
    let picture = stack(picture).width(Length::Fill).height(Length::Fill);
    let rose: Color = Ink::Rose.into();
    let framed: Element<'a, Message> = container(picture)
        .style(border(2., if on { rose } else { Color::TRANSPARENT }))
        .padding(2.)
        .width(Length::Fill)
        .height(preview_height)
        .into();
    let label = haiiro_iced::label(c.label.as_str())
        .ink(if on || chosen { Ink::Text } else { Ink::Muted })
        .truncate()
        .width(Length::Fill);
    let body = container(column![framed, label].spacing(6.))
        .padding(2.)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: on.then(|| Ink::Overlay.into()),
            border: Border {
                width: if on { 2. } else { 0. },
                color: rose,
                radius: 0.0.into(),
            },
            ..container::Style::default()
        });
    card(&c.key, body)
        .on_press(Message::Select(c.key.clone()))
        .on_double(Message::Share(c.key.clone()))
        .into()
}

fn grid<'a>(s: &'a Share, list: &'a [Choice], columns: usize, preview_height: f32) -> Element<'a, Message> {
    let mut rows = Column::new().spacing(12.).width(Length::Fill);
    for chunk in list.chunks(columns) {
        let mut r = Row::new().spacing(12.).width(Length::Fill);
        for c in chunk {
            r = r.push(container(source(s, c, preview_height)).width(Length::FillPortion(1)));
        }
        for _ in chunk.len()..columns {
            r = r.push(Space::new().width(Length::FillPortion(1)));
        }
        rows = rows.push(r);
    }
    rows.into()
}

fn tab<'a>(s: &Share, text: String, c: Category) -> Element<'a, Message> {
    let b = InkButton::new(text)
        .pine()
        .on(s.category == c)
        .on_press(Message::Tab(c));
    if s.category == c {
        b.into()
    } else {
        b.flat().into()
    }
}

/// What the app may take, in words: "one or more screens or windows", "a screen".
fn wants(ask: &Ask) -> (&'static str, &'static str) {
    match (ask.multiple, ask.monitors, ask.windows) {
        (true, true, true) => ("one or more", " screens or windows."),
        (true, true, false) => ("one or more", " screens."),
        (true, false, _) => ("one or more", " windows."),
        (false, true, true) => ("one", " screen or window."),
        (false, true, false) => ("one", " screen."),
        (false, false, _) => ("one", " window."),
    }
}

fn window(s: &Share) -> Element<'_, Message> {
    let (list, screen_picture, window_picture) = s.picture;
    let Some(ask) = &s.ask else {
        return Space::new().into();
    };
    let app = ask.app_name.as_str();
    let (how_many, what) = wants(ask);
    let mut body = Column::new().spacing(12.).width(Length::Fill);
    body = body.push(rich([seg(
        "Another program wants to see your screen.",
        Ink::Rose,
    )]));
    if !ask.app_id.is_empty() {
        body = body.push(app_id(ask));
    }
    body = body.push(rich([
        seg(app, Ink::Iris),
        seg(" wants to share ", Ink::Text),
        seg(how_many, Ink::Gold),
        seg(what, Ink::Text),
    ]));
    let mut tabs = Row::new().spacing(4.).align_y(iced::Alignment::Center);
    if !s.screens.is_empty() {
        tabs = tabs.push(tab(s, format!("screens {}", s.screens.len()), Category::Screens));
    }
    if !s.windows.is_empty() {
        tabs = tabs.push(tab(s, format!("windows {}", s.windows.len()), Category::Windows));
    }
    tabs = tabs
        .push(Space::new().width(Length::Fill))
        .push(haiiro_iced::caption("the pictures are live").ink(Ink::Muted));
    body = body.push(tabs);

    let mut sections = Column::new().spacing(12.).width(Length::Fill);
    if !s.screens.is_empty() {
        sections = sections.push(grid(s, &s.screens, 2, screen_picture));
    }
    if ask.windows {
        if !s.screens.is_empty() {
            sections = sections.push(haiiro_iced::label("WINDOWS").ink(Ink::Muted));
        }
        if s.windows.is_empty() {
            sections = sections.push(haiiro_iced::body("No windows to share.").ink(Ink::Muted));
        } else {
            sections = sections.push(grid(s, &s.windows, 4, window_picture));
        }
    }
    let sections = haiiro_iced::scroll(sections)
        .id(iced::widget::Id::new(LIST))
        .height(Length::Shrink);
    body = body.push(container(sections).max_height(list).width(Length::Fill));

    if ask.pointer_asked() {
        body = body.push(hr());
        body = body.push(
            SettingRow::new("pointer")
                .description(format!("{app} asked for it to be part of the picture"))
                .control(segmented(
                    ["hidden", "shown"],
                    usize::from(s.pointer_shown),
                    Message::Pointer,
                ))
                .first(),
        );
    }
    let sharing = s.sharing();
    let short = match sharing.as_slice() {
        [one] => one.short.clone(),
        many => format!("{} sources", many.len()),
    };
    if ask.persist > 0 {
        body = body.push(hr());
        let (name, line) = if ask.persist >= 2 {
            (
                format!("remember for {app}"),
                format!("next time it shares {short} without asking; undo in Lens"),
            )
        } else {
            (
                format!("remember while {app} runs"),
                format!("until it quits it shares {short} again without asking"),
            )
        };
        body = body.push(
            SettingRow::new(name)
                .description(line)
                .control(segmented(
                    ["off", "on"],
                    usize::from(s.remember),
                    Message::Remember,
                ))
                .first(),
        );
    }
    let mut buttons = Row::new().spacing(8.).align_y(iced::Alignment::Center);
    if ask.multiple {
        buttons = buttons.push(
            haiiro_iced::caption(format!("{} chosen · space adds another", sharing.len())).ink(Ink::Muted),
        );
    }
    buttons = buttons
        .push(Space::new().width(Length::Fill))
        .push(InkButton::new("cancel esc").muted().on_press(Message::Cancel));
    let share = InkButton::new(format!("share {short} enter")).gold();
    buttons = buttons.push(match sharing.first() {
        Some(_) if sharing.len() == 1 => share.on_press(Message::Share(sharing[0].key.clone())),
        Some(_) => share.on_press(Message::Key(Key::Named(Named::Enter))),
        None => share.disabled(true),
    });
    let mut hints = Vec::new();
    let mut key = |k: &str, does: &str| hints.push((k.to_owned(), does.to_owned()));
    if !s.screens.is_empty() && !s.windows.is_empty() {
        key("tab", "screens / windows");
    }
    key("h j k l", "move");
    if ask.multiple {
        key("space", "choose");
    }
    if ask.pointer_asked() {
        key("p", "pointer");
    }
    if ask.persist > 0 {
        key("r", "remember");
    }
    key("enter", "share");

    Frame::new()
        .gold()
        .label(format!("share: {app} wants your screen"))
        .width(1080.)
        .padding(0.)
        .push(common::asking(
            body,
            buttons,
            hints,
            MIDDLE,
            2 * s.generation,
            s.seen,
            Message::Seen,
        ))
        .into()
}

/// Who asks, whatever it calls itself.
fn app_id(ask: &Ask) -> Element<'_, Message> {
    haiiro_iced::caption(format!("app id {}", ask.app_id))
        .ink(Ink::Muted)
        .into()
}

/// A remembered choice is gone: say so before the picker.
fn again_window(s: &Share) -> Element<'_, Message> {
    let Some(ask) = &s.ask else {
        return Space::new().into();
    };
    let app = ask.app_name.as_str();
    let what = if ask.again.contains(':') {
        "window"
    } else {
        "screen"
    };
    let now = if s
        .find(&s.selected)
        .is_some_and(|c| ask.preselect.contains(&c.key))
    {
        " before. It isn't as it was: the picker has what comes closest selected.".to_owned()
    } else {
        format!(" before. That {what} is gone.")
    };
    let mut body = Column::new().spacing(12.).width(Length::Fill);
    if !ask.app_id.is_empty() {
        body = body.push(app_id(ask));
    }
    let body = body
        .push(rich([
            seg(app, Ink::Iris),
            seg(" shared ", Ink::Text),
            seg(ask.again.as_str(), Ink::Foam),
            seg(now, Ink::Text),
        ]))
        .push(
            haiiro_iced::caption(
                "A remembered choice is this screen by make and serial, or this window by app and title. \
                 When it can't be found the picker opens again.",
            )
            .ink(Ink::Muted)
            .wrap(),
        );
    let answers = row![
        InkButton::new("pick again enter")
            .gold()
            .on_press(Message::PickAgain),
        InkButton::new("cancel esc").muted().on_press(Message::Cancel),
    ]
    .spacing(8.);
    Frame::new()
        .gold()
        .label(format!("share: {app} asks again"))
        .width(640.)
        .padding(0.)
        .push(common::asking(
            body,
            answers,
            Vec::new(),
            MIDDLE,
            2 * s.generation + 1,
            true,
            |_| Message::Seen(false),
        ))
        .into()
}

/// The previews running, for tests.
#[cfg(test)]
fn preview_keys(s: &Share) -> std::collections::BTreeSet<String> {
    s.preview_list().into_iter().map(|(k, _)| k).collect()
}

#[cfg(test)]
mod tests;
