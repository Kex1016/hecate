//! `reliquary`: the clipboard history (plan part 4), Mod+V or `hecate-shell msg clipboard
//! toggle`. The newest copy first, pinned ones on top, typing filters, Enter puts the entry
//! back on the clipboard (and pastes it, with `clipboard.paste`). The launcher's `v` prefix
//! reads the same service.
//!
//! The panel holds the clipboard service for the whole session: it is what starts it, and
//! the history only grows while a handle exists. It never draws what the service didn't
//! keep (secrets are dropped there, not hidden here), and it does not exist while the session
//! is locked: its surface goes with the lock and the pad stops listening.
//!
//! Pictures show as thumbnails decoded off the main loop; the whole entry (Tab) is read from
//! the history's file on demand, so a long text is never held in the list.

mod model;
pub mod pad;
mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use haiiro_iced::iced;
use haiiro_iced::iced::widget::image::Handle;
use haiiro_iced::pad as kit;
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::{Element, Subscription, Task, event};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::services::clipboard::store::Kind;
use crate::services::clipboard::{Clipboard, Command, EntryInfo, State};
use crate::services::{Handle as Lease, gamepad, watch};

/// The search field's widget id.
pub const FIELD: &str = "reliquary-field";
/// The list's scrollable.
pub const LIST: &str = "reliquary-list";
/// The search field's pad id.
pub const FIELD_ID: &str = "reliquary-field";
/// Picture thumbnails are decoded to at most this many pixels.
const THUMB: (u32, u32) = (160, 90);
/// How much of an entry the whole-entry view reads.
const DETAIL_BYTES: usize = 64 * 1024;
/// How much of it is shown.
const DETAIL_CHARS: usize = 1500;

#[derive(Debug, Clone)]
pub enum Message {
    State(Arc<State>),
    Input(String),
    /// A key, and whether a widget (the field) took it already.
    Key(Key, Modifiers, bool),
    Hover(usize),
    /// Put the row's entry back on the clipboard.
    Activate(u64),
    Pin(u64),
    Forget(u64),
    Clear,
    Close,
    /// The close frames have played.
    Closed,
    Scrolled(f32, f32),
    /// A thumbnail was decoded (`None`: it can't be).
    Thumb(u64, Option<Handle>),
    /// The whole entry's text, for the entry id.
    Detail(u64, String),
    // pad mode
    Pad(kit::Input),
    PadTick(Instant),
    PadEvent(kit::Event),
    PadField,
    PadLeaveField,
    Gamepad(Arc<gamepad::State>),
}

#[derive(Default)]
pub struct Reliquary {
    open: bool,
    /// Mapped from the open until the close frames have played.
    mapped: bool,
    query: String,
    /// The field just took an edit: a Delete then removed a character, not an entry.
    edited: bool,
    selected: usize,
    state: Arc<State>,
    /// The whole entry (Tab) is shown beside the list.
    detail: bool,
    /// "what it never keeps" is shown.
    info: bool,
    thumbs: HashMap<u64, Option<Handle>>,
    /// Pictures being decoded.
    decoding: std::collections::HashSet<u64>,
    /// The whole text of the entry `.0`.
    full: Option<(u64, String)>,
    /// The list's scroll offset and height, to keep the selection in view.
    scroll: (f32, f32),
    pub(crate) pad: kit::Pad,
}

impl Reliquary {
    fn rows(&self) -> Vec<model::Row<'_>> {
        model::rows(&self.state.entries, &self.query)
    }

    fn current(&self) -> Option<EntryInfo> {
        self.rows().get(self.selected).map(|r| r.entry.clone())
    }

    /// Whether a surface is up: mapped, and the session is not locked.
    fn shown(&self, ctx: &Ctx) -> bool {
        self.mapped && !ctx.locking
    }

    /// The surfaces it wants, without the pad bookkeeping [`Panel::surfaces`] adds.
    fn wanted(&self, ctx: &Ctx) -> Vec<Surface> {
        if !self.shown(ctx) {
            return vec![];
        }
        let keyboard = if self.open {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        };
        vec![Surface::layer(
            "main",
            On::Focused,
            common::fullscreen(Layer::Top, keyboard, 0),
        )]
    }

    fn show(&mut self) -> Task<Message> {
        let opening = !self.open;
        self.open = true;
        self.mapped = true;
        if opening {
            self.query.clear();
            self.selected = 0;
            self.detail = false;
            self.info = false;
        }
        self.pad.release_all();
        self.pad.set_focus(Some(FIELD_ID.into()));
        Task::batch([common::focus(FIELD), self.load_thumbs(), self.load_detail()])
    }

    fn toggle(&mut self) -> Task<Message> {
        if self.open { self.close() } else { self.show() }
    }

    fn close(&mut self) -> Task<Message> {
        self.open = false;
        // what was typed, and the whole entry, don't wait for the next time
        self.query.clear();
        self.full = None;
        Task::none()
    }

    /// The session locked: nothing of the history stays on screen.
    fn hide_now(&mut self) {
        self.open = false;
        self.mapped = false;
        self.query.clear();
        self.full = None;
        self.detail = false;
        self.info = false;
    }

    fn set_state(&mut self, state: Arc<State>) -> Task<Message> {
        let live: std::collections::HashSet<u64> = state.entries.iter().map(|e| e.id).collect();
        self.thumbs.retain(|id, _| live.contains(id));
        self.state = state;
        let n = self.rows().len();
        self.selected = self.selected.min(n.saturating_sub(1));
        if self.open {
            Task::batch([self.load_thumbs(), self.load_detail()])
        } else {
            Task::none()
        }
    }

    /// Decode the thumbnails of the first pictures in the list that have none yet.
    fn load_thumbs(&mut self) -> Task<Message> {
        if !self.open {
            return Task::none();
        }
        let wanted: Vec<(u64, PathBuf)> = self
            .rows()
            .iter()
            .filter(|r| r.entry.kind == Kind::Image)
            .take(24)
            .map(|r| (r.entry.id, r.entry.path.clone()))
            .filter(|(id, _)| !self.thumbs.contains_key(id) && !self.decoding.contains(id))
            .collect();
        let mut tasks = Vec::new();
        for (id, path) in wanted {
            self.decoding.insert(id);
            tasks.push(Task::perform(thumbnail(path, THUMB), move |h| {
                Message::Thumb(id, h)
            }));
        }
        Task::batch(tasks)
    }

    /// Read the whole text of the selected entry while the whole-entry view is up.
    fn load_detail(&mut self) -> Task<Message> {
        if !(self.open && self.detail) {
            return Task::none();
        }
        let Some(e) = self.current() else {
            self.full = None;
            return Task::none();
        };
        if e.kind == Kind::Image || self.full.as_ref().is_some_and(|(id, _)| *id == e.id) {
            return Task::none();
        }
        let id = e.id;
        Task::perform(read_text(e.path, e.kind), move |t| Message::Detail(id, t))
    }

    fn step(&mut self, delta: i64) -> Task<Message> {
        let n = self.rows().len();
        if n == 0 {
            return Task::none();
        }
        self.selected = (self.selected as i64 + delta).clamp(0, n as i64 - 1) as usize;
        self.pad.set_focus(Some(pad::row_id(self.selected)));
        Task::batch([self.ensure_visible(), self.load_detail()])
    }

    fn ensure_visible(&self) -> Task<Message> {
        let rows = self.rows();
        let Some((y, h)) = view::row_box(&rows, self.selected) else {
            return Task::none();
        };
        let (offset, height) = self.scroll;
        let to = if y < offset {
            y
        } else if height > 0. && y + h > offset + height {
            y + h - height
        } else {
            return Task::none();
        };
        iced::widget::operation::scroll_to(
            iced::widget::Id::new(LIST),
            iced::widget::scrollable::AbsoluteOffset { x: 0., y: to },
        )
    }

    fn input(&mut self, text: String) -> Task<Message> {
        // 1-9 picks an entry while nothing is typed
        if self.query.is_empty()
            && text.len() == 1
            && let Some(want) = text
                .chars()
                .next()
                .and_then(|c| c.to_digit(10))
                .filter(|d| *d > 0)
        {
            let rows = self.rows();
            return match rows.iter().find(|r| r.number == want as usize) {
                Some(r) => Task::done(Message::Activate(r.entry.id)),
                None => Task::none(),
            };
        }
        self.query = text;
        self.selected = 0;
        self.pad.set_focus(Some(FIELD_ID.into()));
        Task::batch([
            iced::widget::operation::scroll_to(
                iced::widget::Id::new(LIST),
                iced::widget::scrollable::AbsoluteOffset { x: 0., y: 0. },
            ),
            self.load_thumbs(),
            self.load_detail(),
        ])
    }

    fn entry(&self, id: u64) -> Option<&EntryInfo> {
        self.state.entries.iter().find(|e| e.id == id)
    }

    fn activate(&mut self, id: u64, ctx: &Ctx) -> Task<Message> {
        if self.entry(id).is_none() {
            return Task::none();
        }
        Lease::<Clipboard>::get().send(Command::Select(id));
        if ctx.config.clipboard.paste {
            crate::panels::launcher::type_into_focused(None);
        }
        self.close()
    }

    fn pin(&mut self, id: u64) {
        if let Some(pinned) = self.entry(id).map(|e| e.pinned) {
            Lease::<Clipboard>::get().send(Command::Pin(id, !pinned));
        }
    }

    fn forget(&mut self, id: u64) -> Task<Message> {
        Lease::<Clipboard>::get().send(Command::Delete(id));
        Task::none()
    }

    fn key(&mut self, key: Key, mods: Modifiers, captured: bool, ctx: &Ctx) -> Task<Message> {
        if !self.open {
            return Task::none();
        }
        // pad mode: Escape leaves the field first, then closes
        if pp::on(ctx) && matches!(key, Key::Named(Named::Escape)) && pad::typing(self) {
            return self.leave_field();
        }
        let current = self.current().map(|e| e.id);
        // the field is told first: a Delete that edited the filter is no Delete for the list
        let edited = std::mem::take(&mut self.edited);
        match key.as_ref() {
            Key::Named(Named::Delete) if edited => Task::none(),
            Key::Named(Named::Delete) if mods.control() => Task::done(Message::Clear),
            Key::Named(Named::Delete) => current.map_or_else(Task::none, |id| self.forget(id)),
            _ if captured => Task::none(),
            // The field missed its focus (its surface came up after the last try): it takes
            // the key that slipped past it, and the focus.
            Key::Character(c) if !mods.control() && !mods.alt() && !mods.logo() => {
                let text = format!("{}{c}", self.query);
                Task::batch([self.input(text), common::focus(FIELD)])
            }
            Key::Named(Named::Space) => {
                let text = format!("{} ", self.query);
                Task::batch([self.input(text), common::focus(FIELD)])
            }
            Key::Named(Named::Escape) if self.info => {
                self.info = false;
                Task::none()
            }
            Key::Named(Named::Escape) if self.detail => {
                self.detail = false;
                Task::none()
            }
            Key::Named(Named::Escape) => self.close(),
            Key::Named(Named::ArrowDown) => self.step(1),
            Key::Named(Named::ArrowUp) => self.step(-1),
            Key::Named(Named::PageDown) => self.step(8),
            Key::Named(Named::PageUp) => self.step(-8),
            Key::Named(Named::Enter) => current.map_or_else(Task::none, |id| self.activate(id, ctx)),
            Key::Named(Named::Tab) => {
                self.detail = !self.detail;
                self.load_detail()
            }
            Key::Named(Named::F1) => {
                self.info = !self.info;
                Task::none()
            }
            Key::Character("p") if mods.control() => {
                if let Some(id) = current {
                    self.pin(id);
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// B leaves the field, then closes; Y forgets; X pins; Menu puts the caret back.
    fn pad_cmds(&self, cmds: Vec<kit::Cmd>) -> Task<Message> {
        let typing = pad::typing(self);
        let current = self.current().map(|e| e.id);
        pp::handle(&self.pad, cmds, Message::PadEvent, move |cmd| match cmd {
            kit::Cmd::B if typing => Some(Message::PadLeaveField),
            kit::Cmd::B => Some(Message::Close),
            kit::Cmd::X if !typing => current.map(Message::Pin),
            kit::Cmd::Y if !typing => current.map(Message::Forget),
            kit::Cmd::Menu | kit::Cmd::Y => Some(Message::PadField),
            _ => None,
        })
    }

    /// Out of the field: the pad focus goes to the first row and the field lets go of the
    /// keyboard, so a key typed now leaves gamepad mode.
    fn leave_field(&mut self) -> Task<Message> {
        self.selected = 0;
        self.pad
            .set_focus((!self.rows().is_empty()).then(|| pad::row_id(0)));
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
    }
}

/// A picture entry's thumbnail, `most` large, decoded off the main loop.
pub(crate) async fn thumbnail(path: PathBuf, most: (u32, u32)) -> Option<Handle> {
    let turn = DECODING.acquire().await.ok()?;
    let small = crate::services::hub::runtime()
        .spawn_blocking(move || {
            let _turn = turn;
            decode(&path, most, DECODED_BYTES)
        })
        .await
        .ok()??;
    Some(Handle::from_rgba(small.width(), small.height(), small.into_raw()))
}

/// How many pictures are decoded at once: an entry holds whatever a program offered, and a small
/// file can unpack to a great many pixels.
static DECODING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// The most one may take unpacked: an 8K screen's picture fits. A larger one has no thumbnail.
const DECODED_BYTES: u64 = 192 * 1024 * 1024;

fn decode(path: &std::path::Path, most: (u32, u32), bytes: u64) -> Option<::image::RgbaImage> {
    let mut limits = ::image::Limits::default();
    limits.max_image_width = Some(32_768);
    limits.max_image_height = Some(32_768);
    limits.max_alloc = Some(bytes);
    let mut reader = ::image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    reader.limits(limits);
    Some(reader.decode().ok()?.thumbnail(most.0, most.1).to_rgba8())
}

/// The head of an entry's text (or the names of its files), read from the history's file.
async fn read_text(path: PathBuf, kind: Kind) -> String {
    crate::services::hub::runtime()
        .spawn_blocking(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            let _ = std::fs::File::open(path).and_then(|f| f.take(DETAIL_BYTES as u64).read_to_end(&mut buf));
            let text = String::from_utf8_lossy(&buf).into_owned();
            match kind {
                Kind::Uris => crate::services::clipboard::select::uri_names(&text).join("\n"),
                _ => text,
            }
        })
        .await
        .unwrap_or_default()
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            Some(Message::Key(key, modifiers, status == event::Status::Captured))
        }
        _ => None,
    }
}

impl Panel for Reliquary {
    type Message = Message;

    fn name(&self) -> &'static str {
        "reliquary"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        // pad mode bookkeeping (the core asks for surfaces after every message): the pad
        // bar's crumb, and part 9's text field that keeps gamepad mode on
        pp::set_open("reliquary", kit::Icon::Check, self.open && !ctx.locking);
        pp::set_typing("reliquary", self.shown(ctx) && pad::typing(self) && pp::on(ctx));
        self.wanted(ctx)
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        if pp::on(ctx) {
            return pad::view(self, ctx);
        }
        view::view(self, surface, ctx)
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::State(s) => self.set_state(s),
            Message::Input(text) => {
                self.edited = true;
                self.input(text)
            }
            Message::Key(key, mods, captured) => self.key(key, mods, captured, ctx),
            Message::Hover(i) => {
                self.selected = i;
                self.load_detail()
            }
            Message::Activate(id) => self.activate(id, ctx),
            Message::Pin(id) => {
                self.pin(id);
                Task::none()
            }
            Message::Forget(id) => self.forget(id),
            Message::Clear => {
                Lease::<Clipboard>::get().send(Command::Clear {
                    include_pinned: false,
                });
                self.selected = 0;
                Task::none()
            }
            Message::Close => self.close(),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
                Task::none()
            }
            Message::Scrolled(offset, height) => {
                self.scroll = (offset, height);
                Task::none()
            }
            Message::Thumb(id, handle) => {
                self.decoding.remove(&id);
                self.thumbs.insert(id, handle);
                Task::none()
            }
            Message::Detail(id, text) => {
                // an answer for an entry that is no longer the selected one is dropped
                if self.current().is_some_and(|e| e.id == id) {
                    self.full = Some((id, text));
                }
                Task::none()
            }
            Message::Pad(input) => {
                if !self.open || ctx.locking {
                    return Task::none();
                }
                let cmds = self.pad.input(input, Instant::now());
                self.pad_cmds(cmds)
            }
            Message::PadTick(now) => {
                let cmds = self.pad.tick(now);
                self.pad_cmds(cmds)
            }
            Message::PadEvent(e) => {
                let was = pad::typing(self);
                self.pad.apply(e, Instant::now());
                let moved = self.pad.focused().and_then(pad::row_index);
                if let Some(i) = moved {
                    self.selected = i;
                }
                let mut tasks = vec![];
                if moved.is_some() {
                    tasks.push(self.ensure_visible());
                    tasks.push(self.load_detail());
                }
                if was && !pad::typing(self) {
                    tasks.push(iced::advanced::widget::operate(
                        iced::advanced::widget::operation::focusable::unfocus(),
                    ));
                }
                Task::batch(tasks)
            }
            Message::PadField => {
                self.pad.set_focus(Some(FIELD_ID.into()));
                common::focus(FIELD)
            }
            Message::PadLeaveField => self.leave_field(),
            Message::Gamepad(_) => {
                if !(self.open && pp::on(ctx)) {
                    self.pad.release_all();
                }
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(false) => {
                self.hide_now();
                self.state = Arc::default();
                self.thumbs.clear();
            }
            // The lock comes up: the history is off screen before the lock surface is.
            _ if ctx.locking => self.hide_now(),
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![
            pp::watch(ctx).map(Message::Gamepad),
            pp::input(ctx, self.open).map(Message::Pad),
        ];
        // The panel is what keeps the clipboard service running (and so the history growing),
        // but only once hecate has said whether the session is locked: a shell restarted under
        // the lock would otherwise record a copy before the pause reached the service (X1 #3).
        if crate::core::services_may_start(&ctx.compositor) {
            subs.push(watch::<Clipboard>(ctx).map(Message::State));
        }
        if self.open {
            subs.push(self.pad.subscription().map(Message::PadTick));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["clipboard"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        if ctx.locking {
            return Answer::Done(Err("the session is locked".into()), Task::none());
        }
        let task = match call.function() {
            "toggle" => self.toggle(),
            "open" => self.show(),
            "close" => self.close(),
            _ => return Answer::Pass,
        };
        Answer::ok(task)
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["overviewClipboardToggle"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if pressed && !ctx.locking && name == "overviewClipboardToggle" {
            self.toggle()
        } else {
            Task::none()
        }
    }
}

#[cfg(test)]
mod tests;
