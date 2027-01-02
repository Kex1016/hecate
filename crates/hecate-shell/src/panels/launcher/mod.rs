//! `launcher`: the launcher (Mod+A, `searchToggle`): tarot cards on a veil over the desktop. The
//! prompt stands over them, the answers are dealt side by side with the chosen one large, and the
//! prefixes lie along the foot ([`deck`] has the places, [`view`] the look). Mod+V and Mod+. open
//! it in the clipboard and emoji modes.
//!
//! The query keeps its prefix (`v foo`); the field holds only what follows it. Results come in
//! groups ([`sources`]); the slow sources (qalc, trans, file search) answer after a pause in
//! typing.

pub mod apps;
mod art;
mod calc;
mod deck;
pub mod matching;
pub mod pad;
mod recent;
pub mod sources;
mod view;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced;
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::widget::image::Handle;
use iced::{Element, Subscription, Task, event};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::panels::quick::support;
use apps::App;
use haiiro_iced::pad as kit;
use matching::Mode;
use sources::{Act, FileHit, Inputs};
use std::time::Instant;

/// The field's widget id.
pub const FIELD: &str = "launcher-field";
/// The emoji's scrollable.
pub const LIST: &str = "launcher-list";
/// A copied picture on its card is decoded to at most this many pixels.
const THUMB: (u32, u32) = (320, 320);
/// `trans` asks a server.
const TRANSLATE_LIMIT: Duration = Duration::from_secs(30);
/// The file search stops itself after 3 s.
const FILES_LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub enum Message {
    /// The field's new text (after the prefix).
    Input(String),
    /// A key, and whether a widget (the field) took it already.
    Key(Key, Modifiers, bool),
    /// The pointer is on this row's emoji.
    Hover(String),
    /// Bring the card of this row into the middle.
    Choose(String),
    /// The wheel over the cards, in lines.
    Wheel(f32),
    /// A prefix's card: into that mode with what is typed, or out of it.
    Mode(Mode),
    Activate(String, Act, bool),
    /// The keycap under an app's card: deal its actions beside it, or put them away.
    Unfold(String),
    Close,
    /// The close frames have played.
    Closed,
    Apps(Arc<Vec<App>>),
    /// The apps opened last, and the file they are kept in.
    Recent(PathBuf, Vec<String>),
    /// An app's icon was read, by [`icon_key`].
    Icon(String, Handle),
    /// A copied picture was decoded (`None`: it can't be).
    Thumb(u64, Option<Handle>),
    /// The clipboard service's state, as the launcher opens and while the clipboard is on the table.
    ClipState(Arc<crate::services::clipboard::State>),
    Contacts(Arc<Vec<crate::services::apple::contacts::Contact>>),
    /// The pause after typing is over.
    Typed(u64),
    Translate(u64),
    Files(u64),
    Math(String, String),
    Translated(String, String),
    FileHits(String, Vec<FileHit>),
    Scrolled(f32, f32),
    // pad mode (plan part 5, part 9)
    Pad(kit::Input),
    PadTick(Instant),
    PadEvent(kit::Event),
    /// A or Y: the caret back into the field.
    PadField,
    /// B or Escape in the field: leave it for the results.
    PadLeaveField,
    /// B while the pad focus is on the field: ask iced whether the field has the caret.
    PadB,
    /// The answer: whether the field really has the caret. It may
    /// not (its focus missed, the mouse took it away), and then B closes.
    PadBack(bool),
    Gamepad(Arc<crate::services::gamepad::State>),
}

#[derive(Default)]
pub struct Launcher {
    open: bool,
    /// Mapped from the open until the close frames have played.
    mapped: bool,
    query: String,
    /// The row in hand, by its key, once one was chosen: the list changes by itself.
    chosen: Option<String>,
    /// Lines the wheel turned, short of a card.
    wheel: f32,
    /// Apps' icons, by [`icon_key`]; `None` while one is read.
    icons: HashMap<String, Option<Handle>>,
    /// Copied pictures, by entry; `None` while one is decoded, and when it can't be.
    thumbs: HashMap<u64, Option<Handle>>,
    /// The history behind the clipboard's cards.
    history: Arc<crate::services::clipboard::State>,
    /// Where the apps opened last are kept, once they were read.
    recent_file: Option<PathBuf>,
    inputs: Inputs,
    /// Bumped on every query change: a slow answer for an old query is dropped.
    generation: u64,
    /// The field just took an edit (Backspace or Delete then removed a character, not the mode
    /// or a card).
    edited: bool,
    /// The emoji's scroll offset and height, to keep the chosen one in view.
    scroll: (f32, f32),
    /// The sizes on the screen it is on.
    fit: deck::Fit,
    pub(crate) pad: kit::Pad,
}

/// What an app's icon is kept under. Its inks change with the stronger contrast.
fn icon_key(app: &App) -> String {
    format!("{}\n{}\n{}", app.id, app.icon, haiiro_iced::access::strong())
}

impl Launcher {
    fn mode(&self) -> Mode {
        matching::parse(&self.query).mode
    }

    fn text(&self) -> &str {
        matching::parse(&self.query).text
    }

    pub fn groups(&self) -> Vec<sources::Group> {
        sources::groups(&self.query, &self.inputs)
    }

    /// The entry `id` of the clipboard history.
    fn clip(&self, id: u64) -> Option<&crate::services::clipboard::EntryInfo> {
        self.history.entries.iter().find(|e| e.id == id)
    }

    /// The chosen row's index: the one picked, else the first on the table.
    fn selected_in(&self, groups: &[sources::Group], table: &deck::Table) -> usize {
        let flat = sources::flatten(groups);
        let chosen = self.chosen.as_deref();
        chosen
            .and_then(|key| flat.iter().position(|(_, r)| r.key == key))
            .or(table.first.filter(|_| !self.inputs.pad))
            .unwrap_or(0)
    }

    fn selected(&self) -> usize {
        let groups = self.groups();
        self.selected_in(&groups, &deck::table(self.mode(), &groups))
    }

    /// Take the row at `index` in hand.
    fn choose(&mut self, index: usize) -> Task<Message> {
        let groups = self.groups();
        self.chosen = sources::flatten(&groups).get(index).map(|(_, r)| r.key.clone());
        self.ensure_visible()
    }

    fn sync_inputs(&mut self, ctx: &Ctx) {
        let c = &ctx.config;
        self.inputs.aliases =
            matching::normalize_aliases(&serde_json::Value::Object(c.launcher.aliases.clone()));
        self.inputs.engine_base_url = c.search.engine_base_url.clone();
        self.inputs.excluded_sites = c.search.excluded_sites.clone();
        self.inputs.claude_ready = c.claude.enable;
    }

    /// Opens with `query`, or closes when the same mode is asked for again.
    fn open_in(&mut self, mode: Mode) -> Task<Message> {
        if self.open && self.mode() == mode {
            return self.close();
        }
        self.show(matching::prefix_for(mode).to_owned())
    }

    fn toggle(&mut self) -> Task<Message> {
        if self.open {
            self.close()
        } else {
            self.show(String::new())
        }
    }

    fn show(&mut self, query: String) -> Task<Message> {
        let opening = !self.open;
        self.open = true;
        self.mapped = true;
        let mut tasks = vec![self.set_query(query), common::focus(FIELD)];
        // pad mode opens with the caret in the field (the board)
        self.pad.release_all();
        self.pad.set_focus(Some(pad::FIELD_ID.into()));
        if opening {
            tasks.push(load_apps());
            tasks.push(load_recent());
            tasks.push(load_clips());
            tasks.push(load_contacts());
        }
        Task::batch(tasks)
    }

    fn close(&mut self) -> Task<Message> {
        self.open = false;
        Task::none()
    }

    fn set_query(&mut self, query: String) -> Task<Message> {
        let entering_clipboard =
            matching::parse(&query).mode == Mode::Clipboard && self.mode() != Mode::Clipboard;
        self.query = query;
        self.chosen = None;
        self.wheel = 0.;
        self.inputs.unfolded = None;
        self.generation += 1;
        let generation = self.generation;
        let mut tasks = vec![
            iced::widget::operation::scroll_to(
                iced::widget::Id::new(LIST),
                iced::widget::scrollable::AbsoluteOffset { x: 0., y: 0. },
            ),
            later(Duration::from_millis(30), Message::Typed(generation)),
        ];
        if entering_clipboard && self.open {
            tasks.push(load_clips());
        }
        Task::batch(tasks)
    }

    /// What the QML `startAsync` did after the pause.
    fn start_async(&mut self) -> Task<Message> {
        let t = self.text().trim().to_owned();
        let mode = self.mode();
        let generation = self.generation;
        let mut tasks = vec![];
        let wants_math = mode == Mode::Calc || (mode == Mode::Search && matching::looks_like_math(&t));
        if wants_math && !t.is_empty() && self.inputs.math.as_ref().is_none_or(|(f, _)| *f != t) {
            tasks.push(Task::perform(calc::result(t.clone()), |(e, r)| {
                Message::Math(e, r)
            }));
        }
        if mode == Mode::Translate
            && !t.is_empty()
            && self.inputs.translation.as_ref().is_none_or(|(s, _)| *s != t)
        {
            // trans is slow and online: wait for a pause in typing
            tasks.push(later(Duration::from_millis(400), Message::Translate(generation)));
        }
        let wants_files = matches!(mode, Mode::Files | Mode::Search)
            && t.chars().count() > if mode == Mode::Files { 0 } else { 1 };
        if wants_files && self.inputs.files.as_ref().is_none_or(|(n, _)| *n != t) {
            tasks.push(later(Duration::from_millis(150), Message::Files(generation)));
        } else if !wants_files {
            self.inputs.files = None;
        }
        Task::batch(tasks)
    }

    fn rows_len(&self) -> usize {
        self.groups().iter().map(|g| g.rows.len()).sum()
    }

    fn grid_mode(&self) -> bool {
        self.mode() == Mode::Emoji
    }

    /// Along the list, however it lies.
    fn step(&mut self, delta: i64) -> Task<Message> {
        let n = self.rows_len();
        if n == 0 {
            return Task::none();
        }
        let to = (self.selected() as i64 + delta).clamp(0, n as i64 - 1) as usize;
        self.choose(to)
    }

    /// Along the cards, or along the line while the choice is there.
    fn along(&mut self, delta: i64) -> Task<Message> {
        let groups = self.groups();
        let table = deck::table(self.mode(), &groups);
        let now = self.selected_in(&groups, &table);
        let (rows, at) = match (table.seat(now), table.line.iter().position(|r| *r == now)) {
            (Some(seat), _) => (&table.cards, seat),
            (None, Some(at)) => (&table.line, at),
            _ => return Task::none(),
        };
        let to = (at as i64 + delta).clamp(0, rows.len() as i64 - 1) as usize;
        self.choose(rows[to])
    }

    /// An arrow, Tab or a page key on the table.
    fn walk(&mut self, key: Named, back: bool) -> Task<Message> {
        let groups = self.groups();
        let table = deck::table(self.mode(), &groups);
        let now = self.selected_in(&groups, &table);
        if self.grid_mode() {
            let lines = deck::lines(&groups);
            let to = |by| deck::over(&lines, now, by);
            return match key {
                Named::ArrowLeft => self.step(-1),
                Named::ArrowRight => self.step(1),
                Named::ArrowUp => self.choose(to(-1)),
                Named::ArrowDown => self.choose(to(1)),
                Named::PageUp => self.choose(to(-3)),
                Named::PageDown => self.choose(to(3)),
                _ => self.next_group(if back { -1 } else { 1 }),
            };
        }
        let flat = sources::flatten(&groups);
        let Some((_, row)) = flat.get(now) else {
            return Task::none();
        };
        let in_line = table.seat(now).is_none();
        let first_action = row.nested && table.seat(now) == Some(1);
        let to_line = table.line.first().copied().filter(|_| !in_line);
        match key {
            Named::ArrowLeft if row.unfolded || first_action => self.unfold(false),
            Named::ArrowLeft => self.along(-1),
            Named::ArrowRight => self.along(1),
            Named::ArrowDown if row.unfolded => self.along(1),
            Named::ArrowDown if row.actions > 0 => self.unfold(true),
            Named::ArrowDown => match to_line {
                Some(row) => self.choose(row),
                None => self.along(1),
            },
            Named::ArrowUp if row.unfolded || row.nested => self.unfold(false),
            Named::ArrowUp => match table.first.filter(|_| in_line) {
                Some(row) => self.choose(row),
                None => self.along(-1),
            },
            Named::PageUp => self.along(-5),
            Named::PageDown => self.along(5),
            Named::Tab => match to_line.or(table.first.filter(|_| in_line)) {
                Some(row) => self.choose(row),
                None => Task::none(),
            },
            _ => Task::none(),
        }
    }

    /// Deal the chosen app's own actions beside it, or put them away.
    fn unfold(&mut self, open: bool) -> Task<Message> {
        let groups = self.groups();
        let flat = sources::flatten(&groups);
        let now = self.selected_in(&groups, &deck::table(self.mode(), &groups));
        let Some((_, row)) = flat.get(now) else {
            return Task::none();
        };
        match (&row.act, open) {
            (Act::App(i), true) if row.actions > 0 => {
                let Some(app) = self.inputs.apps.get(*i) else {
                    return Task::none();
                };
                self.chosen = app.actions.first().map(|a| format!("action:{}:{}", app.id, a.id));
                self.inputs.unfolded = Some(app.id.clone());
            }
            (Act::App(_), false) if row.unfolded => {
                self.chosen = Some(row.key.clone());
                self.inputs.unfolded = None;
            }
            (Act::Action(..), false) if row.nested => {
                let app = flat[..now].iter().rfind(|(_, r)| !r.nested);
                self.chosen = app.map(|(_, r)| r.key.clone());
                self.inputs.unfolded = None;
            }
            _ => return Task::none(),
        }
        self.ensure_visible()
    }

    fn next_group(&mut self, dir: i64) -> Task<Message> {
        let groups = self.groups();
        let flat = sources::flatten(&groups);
        let now = self.selected();
        let Some(&(gi, _)) = flat.get(now) else {
            return Task::none();
        };
        let n = groups.len() as i64;
        if n < 2 {
            return Task::none();
        }
        let target = ((gi as i64 + dir + n) % n) as usize;
        self.choose(flat.iter().position(|(g, _)| *g == target).unwrap_or(0))
    }

    /// Scroll the emoji to the chosen one. The cards always have theirs in view.
    fn ensure_visible(&self) -> Task<Message> {
        if !self.grid_mode() || self.inputs.pad {
            return Task::none();
        }
        let groups = self.groups();
        let Some((y, h)) = view::tile_box(&groups, self.selected(), &self.fit) else {
            return Task::none();
        };
        let (offset, height) = (self.scroll.0, self.fit.big.1);
        let to = if y < offset {
            y
        } else if y + h > offset + height {
            y + h - height
        } else {
            return Task::none();
        };
        iced::widget::operation::scroll_to(
            iced::widget::Id::new(LIST),
            iced::widget::scrollable::AbsoluteOffset { x: 0., y: to },
        )
    }

    /// Read the icons and pictures of the cards that have none yet, off the main loop.
    fn load_pictures(&mut self) -> Task<Message> {
        if !self.open || self.inputs.pad {
            return Task::none();
        }
        let groups = self.groups();
        let table = deck::table(self.mode(), &groups);
        let flat = sources::flatten(&groups);
        // the cards in view, and what a step or two brings in
        let seat = table.seat(self.selected_in(&groups, &table)).unwrap_or(0);
        let near = deck::in_view(table.cards.len(), seat, 15);
        let mut tasks = vec![];
        for (_, row) in table.cards[near].iter().filter_map(|i| flat.get(*i)) {
            match &row.act {
                Act::App(i) | Act::Action(i, _) => {
                    let Some(app) = self.inputs.apps.get(*i) else {
                        continue;
                    };
                    let key = icon_key(app);
                    if self.icons.contains_key(&key) {
                        continue;
                    }
                    self.icons.insert(key.clone(), None);
                    let app = app.clone();
                    let read = crate::services::hub::runtime().spawn_blocking(move || {
                        let p = crate::panels::windows::icons::card(&app, &apps::data_dirs());
                        Handle::from_rgba(p.side, p.side, p.rgba)
                    });
                    tasks.push(Task::future(read).then(move |read| match read {
                        Ok(handle) => Task::done(Message::Icon(key.clone(), handle)),
                        Err(_) => Task::none(),
                    }));
                }
                Act::Clip(entry) if row.image.is_some() => {
                    let Some(e) = sources::clip_number_id(entry).and_then(|id| self.clip(id)) else {
                        continue;
                    };
                    let (id, path) = (e.id, e.path.clone());
                    if self.thumbs.contains_key(&id) {
                        continue;
                    }
                    self.thumbs.insert(id, None);
                    let read = crate::panels::reliquary::thumbnail(path, THUMB);
                    tasks.push(Task::perform(read, move |h| Message::Thumb(id, h)));
                }
                _ => {}
            }
        }
        Task::batch(tasks)
    }

    /// An app was opened: it lies on the table next time.
    fn remember(&mut self, app: usize) {
        let Some(app) = self.inputs.apps.get(app) else {
            return;
        };
        recent::opened(&mut self.inputs.recent, &app.id);
        if let Some(file) = self.recent_file.clone() {
            let ids = self.inputs.recent.clone();
            // in order: two quick ones must not end the wrong way round
            if let Err(e) = recent::save(&file, &ids) {
                tracing::warn!("launcher: can't keep the last apps in {}: {e}", file.display());
            }
        }
    }

    /// Clipboard numbers: the n-th unpinned entry, 1-based; 0 for a pinned one.
    pub fn clip_number(rows: &[(usize, &sources::Row)], index: usize) -> usize {
        if rows.get(index).is_some_and(|(_, r)| r.pinned) {
            return 0;
        }
        rows.iter().take(index + 1).filter(|(_, r)| !r.pinned).count()
    }

    /// Do what the row `key` does, if it is still there and still does `act`.
    fn activate(&mut self, key: &str, act: &Act, alternate: bool, ctx: &Ctx) -> Task<Message> {
        let does = |r: &sources::Row| r.key == key && r.act == *act && !r.placeholder;
        if *act == Act::Nothing || !self.groups().iter().flat_map(|g| &g.rows).any(does) {
            return Task::none();
        }
        let terminal = &ctx.config.apps.terminal;
        if let Act::App(i) | Act::Action(i, _) = act {
            self.remember(*i);
        }
        match act {
            Act::App(i) => {
                if let Some(app) = self.inputs.apps.get(*i) {
                    app.start(None, terminal);
                }
            }
            Act::Action(i, k) => {
                if let Some(app) = self.inputs.apps.get(*i) {
                    app.start(Some(*k), terminal);
                }
            }
            Act::Run(t) if t.starts_with("sudo ") => apps::in_terminal(terminal, t),
            Act::Run(t) | Act::Sh(t) => apps::user_sh(t),
            Act::Terminal(t) => apps::in_terminal(terminal, t),
            Act::Copy(t) => common::copy_text(t),
            Act::Clip(entry) => {
                // Reliquary's service puts it back on the clipboard; `clipboard.paste` also
                // sends Ctrl+V to the window that had the focus (plan part 4).
                if let Some(id) = sources::clip_number_id(entry) {
                    send_clip(crate::services::clipboard::Command::Select(id));
                    if ctx.config.clipboard.paste {
                        type_into_focused(None);
                    }
                }
            }
            Act::Emoji { glyph, name } => {
                common::copy_text(glyph);
                let entry = (glyph.clone(), name.clone());
                self.inputs.recent_emoji.retain(|e| *e != entry);
                self.inputs.recent_emoji.insert(0, entry);
                self.inputs.recent_emoji.truncate(20);
                if !alternate {
                    type_into_focused(Some(glyph));
                }
            }
            Act::Url(url) => apps::open(url),
            Act::File(path) => {
                let home = std::env::var("HOME").unwrap_or_default();
                apps::open(&file_url(&format!("{home}/{path}")));
            }
            Act::Claude(t) => apps::spawn(&[
                "hecate-shell".into(),
                "msg".into(),
                "claudeAsk".into(),
                "ask".into(),
                t.clone(),
            ]),
            Act::Nothing => {}
        }
        self.close()
    }

    fn key(&mut self, key: Key, mods: Modifiers, captured: bool, ctx: &Ctx) -> Task<Message> {
        if !self.open {
            return Task::none();
        }
        // pad mode: Escape leaves the field first (the board), then closes
        if pp::on(ctx) && matches!(key, Key::Named(Named::Escape)) && pad::typing(self) {
            return self.leave_field();
        }
        let edited = std::mem::take(&mut self.edited);
        let grid = self.grid_mode();
        let groups = self.groups();
        let flat = sources::flatten(&groups);
        let now = self.selected();
        let current = flat.get(now).map(|(_, r)| (*r).clone());
        let pad = self.inputs.pad;
        match key.as_ref() {
            // the field leaves these to the cards (`yield_arrows`)
            Key::Named(
                n @ (Named::ArrowLeft
                | Named::ArrowRight
                | Named::ArrowUp
                | Named::ArrowDown
                | Named::PageUp
                | Named::PageDown
                | Named::Tab),
            ) if !pad => {
                if captured || !(mods - Modifiers::SHIFT).is_empty() {
                    return Task::none();
                }
                self.walk(n, mods.shift())
            }
            // gamepad mode's list: the field takes these for its caret, and leaves the list those
            // it has no use for (`share_arrows`)
            Key::Named(Named::ArrowLeft) if grid => self.step(-1),
            Key::Named(Named::ArrowRight) if grid => self.step(1),
            Key::Named(Named::ArrowRight) if mods.is_empty() && !captured => self.unfold(true),
            Key::Named(Named::ArrowLeft) if mods.is_empty() && !captured => self.unfold(false),
            Key::Named(Named::Backspace) => {
                // backspace on an empty field leaves the mode
                if !edited && self.text().is_empty() && self.mode() != Mode::Search {
                    self.set_query(String::new())
                } else {
                    Task::none()
                }
            }
            // one that took a character from the field is no Delete for the cards
            Key::Named(Named::Delete) if self.mode() == Mode::Clipboard && !edited => {
                match current.map(|r| r.act) {
                    Some(Act::Clip(entry)) => {
                        if let Some(id) = sources::clip_number_id(&entry) {
                            // the next one takes its place in hand
                            let next = flat.get(now + 1).or(now.checked_sub(1).and_then(|i| flat.get(i)));
                            self.chosen = next.map(|(_, r)| r.key.clone());
                            send_clip(crate::services::clipboard::Command::Delete(id));
                        }
                        Task::none()
                    }
                    _ => Task::none(),
                }
            }
            _ if captured => Task::none(),
            // The field missed its focus (its surface came up after the last try): it takes
            // the key that slipped past it, and the focus.
            Key::Character(c) if !mods.control() && !mods.alt() && !mods.logo() => {
                let text = format!("{}{c}", self.text());
                Task::batch([self.input(text), common::focus(FIELD)])
            }
            Key::Named(Named::Space) => {
                let text = format!("{} ", self.text());
                Task::batch([self.input(text), common::focus(FIELD)])
            }
            Key::Named(Named::Escape) => self.close(),
            Key::Named(Named::ArrowDown) => self.step(1),
            Key::Named(Named::ArrowUp) => self.step(-1),
            Key::Named(Named::PageDown) => self.step(8),
            Key::Named(Named::PageUp) => self.step(-8),
            Key::Named(Named::Tab) => self.next_group(if mods.shift() { -1 } else { 1 }),
            Key::Named(Named::Enter) => match current {
                Some(r) => self.activate(&r.key, &r.act, mods.shift(), ctx),
                None => Task::none(),
            },
            Key::Character("p") if mods.control() && self.mode() == Mode::Clipboard => {
                if let Some(Act::Clip(entry)) = current.map(|r| r.act) {
                    self.toggle_pin(&entry);
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// The pad's commands: B leaves the field when it has the caret, otherwise closes; Y puts
    /// the caret back.
    fn pad_cmds(&self, cmds: Vec<kit::Cmd>) -> Task<Message> {
        let typing = pad::typing(self);
        pp::handle(&self.pad, cmds, Message::PadEvent, move |cmd| match cmd {
            kit::Cmd::B if typing => Some(Message::PadB),
            kit::Cmd::B => Some(Message::Close),
            kit::Cmd::Y => Some(Message::PadField),
            _ => None,
        })
    }

    /// Out of the field: the pad focus goes to the first result and the field lets go of the
    /// keyboard, so a key typed now leaves gamepad mode. With no result to go to, it closes:
    /// a pad focus on nothing would still count as the field, and B would never close.
    fn leave_field(&mut self) -> Task<Message> {
        let groups = self.groups();
        let first = sources::flatten(&groups).iter().position(|(_, r)| !r.placeholder);
        match first {
            Some(i) => {
                self.pad.set_focus(Some(pad::row_id(i)));
                unfocus_field()
            }
            None => self.close(),
        }
    }

    /// Pin or unpin the entry in the clipboard service (Reliquary's pins are the same ones).
    fn toggle_pin(&mut self, entry: &str) {
        if let Some(id) = sources::clip_number_id(entry) {
            let pinned = sources::is_pinned(&self.inputs.pins, entry);
            send_clip(crate::services::clipboard::Command::Pin(id, !pinned));
        }
    }

    fn handle(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Input(text) => self.input(text),
            Message::Key(key, mods, captured) => self.key(key, mods, captured, ctx),
            Message::Hover(key) => {
                self.chosen = Some(key);
                Task::none()
            }
            Message::Choose(key) => {
                self.chosen = Some(key);
                common::focus(FIELD)
            }
            Message::Wheel(lines) => {
                self.wheel += lines;
                let whole = self.wheel.trunc();
                self.wheel -= whole;
                if whole == 0. {
                    return Task::none();
                }
                self.along(whole.clamp(-3., 3.) as i64)
            }
            Message::Mode(mode) => {
                let text = self.text().to_owned();
                let prefix = if self.mode() == mode {
                    ""
                } else {
                    matching::prefix_for(mode)
                };
                let set = self.set_query(format!("{prefix}{text}"));
                Task::batch([set, common::focus(FIELD)])
            }
            Message::Activate(key, act, alt) => self.activate(&key, &act, alt, ctx),
            Message::Unfold(key) => {
                let groups = self.groups();
                let flat = sources::flatten(&groups);
                let Some((_, row)) = flat.iter().find(|(_, r)| r.key == key) else {
                    return Task::none();
                };
                let open = row.unfolded;
                self.chosen = Some(key);
                self.unfold(!open)
            }
            Message::Pad(input) => {
                if !self.open {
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
                if let Some(i) = self.pad.focused().and_then(pad::row_index) {
                    let _ = self.choose(i);
                }
                match (was, pad::typing(self)) {
                    (true, false) => unfocus_field(),
                    // the D-pad moved back up onto the field: the caret goes with it
                    (false, true) => common::focus(FIELD),
                    _ => Task::none(),
                }
            }
            Message::PadField => {
                self.pad.set_focus(Some(pad::FIELD_ID.into()));
                common::focus(FIELD)
            }
            Message::PadLeaveField => self.leave_field(),
            Message::PadB => {
                tracing::debug!("launcher: pad B in the field, asking for the caret");
                field_has_caret().map(Message::PadBack)
            }
            // One answer per B. An earlier B may have left the field while this one waited
            // (two quick presses): then this B is one on the results, and closes.
            Message::PadBack(caret) => {
                tracing::debug!(
                    "launcher: pad B, caret {caret}, open {}, typing {}",
                    self.open,
                    pad::typing(self)
                );
                if !self.open {
                    Task::none()
                } else if caret && pad::typing(self) {
                    self.leave_field()
                } else {
                    self.close()
                }
            }
            Message::Gamepad(_) => {
                if !(self.open && pp::on(ctx)) {
                    self.pad.release_all();
                }
                Task::none()
            }
            Message::Close => self.close(),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
                Task::none()
            }
            Message::Apps(apps) => {
                self.inputs.searchable = Arc::new(apps.iter().map(App::searchable).collect());
                self.inputs.apps = apps;
                Task::none()
            }
            Message::Contacts(list) => {
                self.inputs.contacts = list;
                Task::none()
            }
            Message::Recent(file, ids) => {
                // what was opened since is newer than the file
                if self.recent_file.is_none() {
                    self.inputs.recent = ids;
                    self.recent_file = Some(file).filter(|f| !f.as_os_str().is_empty());
                }
                Task::none()
            }
            Message::Icon(key, handle) => {
                self.icons.insert(key, Some(handle));
                Task::none()
            }
            Message::Thumb(id, handle) => {
                self.thumbs.insert(id, handle);
                Task::none()
            }
            Message::ClipState(state) => {
                let (clips, pins) = sources::clips_from_state(&state);
                self.inputs.clips = clips;
                self.inputs.pins = pins;
                self.history = state;
                Task::none()
            }
            Message::Typed(g) if g == self.generation => self.start_async(),
            Message::Translate(g) if g == self.generation => {
                let source = self.text().trim().to_owned();
                self.inputs.translating = true;
                let argv = translate_argv(ctx, &source);
                Task::perform(output(argv, TRANSLATE_LIMIT), move |out| {
                    Message::Translated(source.clone(), out.trim().to_owned())
                })
            }
            Message::Files(g) if g == self.generation => {
                let needle = self.text().trim().to_owned();
                let limit = if self.mode() == Mode::Files { 40 } else { 12 };
                Task::perform(find_files(needle, limit), |(n, h)| Message::FileHits(n, h))
            }
            Message::Typed(_) | Message::Translate(_) | Message::Files(_) => Task::none(),
            Message::Math(expr, result) => {
                self.inputs.math = Some((expr, result));
                Task::none()
            }
            Message::Translated(source, result) => {
                self.inputs.translating = false;
                self.inputs.translation = Some((source, result));
                Task::none()
            }
            Message::FileHits(needle, hits) => {
                self.inputs.files = Some((needle, hits));
                Task::none()
            }
            Message::Scrolled(offset, height) => {
                self.scroll = (offset, height);
                Task::none()
            }
        }
    }

    fn input(&mut self, text: String) -> Task<Message> {
        // 1-9 picks a clipboard entry while nothing is typed
        if self.mode() == Mode::Clipboard
            && self.text().is_empty()
            && text.len() == 1
            && let Some(want) = text
                .chars()
                .next()
                .and_then(|c| c.to_digit(10))
                .filter(|d| *d > 0)
        {
            let groups = self.groups();
            let flat = sources::flatten(&groups);
            if let Some(i) = (0..flat.len()).find(|&i| Self::clip_number(&flat, i) == want as usize) {
                return Task::done(flat[i].1.activate());
            }
            return Task::none();
        }
        self.edited = true;
        // Typing a prefix at the start of a plain search switches the mode and drops it from
        // the field; the prefix of the current mode stays in front of the field's text.
        let prefix = matching::parse(&self.query).prefix;
        self.set_query(format!("{prefix}{text}"))
    }
}

/// `msg` after `delay`.
/// Takes the keyboard caret out of every field.
/// Whether the search field has the keyboard now.
fn field_has_caret() -> Task<bool> {
    iced::widget::operation::is_focused(iced::widget::Id::new(FIELD))
        .collect()
        .map(|found: Vec<bool>| found.contains(&true))
}

fn unfocus_field() -> Task<Message> {
    iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
}

fn later(delay: Duration, msg: Message) -> Task<Message> {
    Task::perform(common::sleep(delay), move |_| msg.clone())
}

/// A command's stdout, or empty. After `limit` it is ended.
async fn output(argv: Vec<String>, limit: Duration) -> String {
    let Some((program, args)) = argv.split_first() else {
        return String::new();
    };
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args);
    support::read(cmd, limit)
        .await
        .map_or_else(String::new, |(_, out)| out)
}

fn load_apps() -> Task<Message> {
    Task::perform(
        async {
            crate::services::hub::runtime()
                .spawn_blocking(|| apps::load(&apps::data_dirs()))
                .await
                .unwrap_or_default()
        },
        |a| Message::Apps(Arc::new(a)),
    )
}

/// The apps opened last.
fn load_recent() -> Task<Message> {
    Task::perform(
        async {
            crate::services::hub::runtime()
                .spawn_blocking(|| {
                    let path = recent::path();
                    let ids = recent::load(&path);
                    (path, ids)
                })
                .await
                .unwrap_or_default()
        },
        |(path, ids)| Message::Recent(path, ids),
    )
}

/// The clipboard history, from Reliquary's service when it is running.
fn load_clips() -> Task<Message> {
    use crate::services::{Handle, clipboard::Clipboard};
    let state = if Handle::<Clipboard>::is_running() {
        Handle::<Clipboard>::get().state()
    } else {
        Arc::default()
    };
    Task::done(Message::ClipState(state))
}

/// A command for the clipboard service, if it is running (it isn't before hecate has said
/// whether the session is locked; nothing to change then).
fn send_clip(command: crate::services::clipboard::Command) {
    use crate::services::{Handle, clipboard::Clipboard};
    if Handle::<Clipboard>::is_running() {
        Handle::<Clipboard>::get().send(command);
    }
}

fn load_contacts() -> Task<Message> {
    Task::perform(
        async { crate::services::apple::contacts::load(&crate::services::apple::calendars::contacts_path()) },
        |list| Message::Contacts(Arc::new(list)),
    )
}

/// Types into the window that had focus once the launcher has gone: `text`, or Ctrl+V.
pub(crate) fn type_into_focused(text: Option<&str>) {
    match text {
        None => apps::sh(
            "sleep 0.2; if command -v wtype >/dev/null; then wtype -M ctrl -k v -m ctrl; \
             elif command -v ydotool >/dev/null; then ydotool key 29:1 47:1 47:0 29:0; fi",
        ),
        Some(t) => apps::sh_args("sleep 0.2; command -v wtype >/dev/null && wtype -- \"$1\"", &[t]),
    }
}

/// `path` as the address a program is handed: with the characters an address gives a meaning
/// (`%`, `#`, `?`, a space) written out.
fn file_url(path: &str) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const KEPT: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    format!("file://{}", utf8_percent_encode(path, KEPT))
}

/// The file search: fd when it is there, else find; `mtime<TAB>path` relative to `~`, each with
/// a NUL after it, since a name may hold a line break.
const FILES_SCRIPT: &str = "q=$1; n=$2; cd \"$HOME\" || exit 0\n\
{ if command -v fd >/dev/null; then timeout 3 fd --print0 --type f --fixed-strings --ignore-case --max-results \"$n\" -- \"$q\" . ;\n\
  else g=${q//[\\*\\?\\[\\]]/}; timeout 3 find . -maxdepth 6 \\( -path '*/.*' -o -name node_modules -o -name target \\) -prune -o -type f -iname \"*$g*\" -print0 | head -z -n \"$n\"; fi; } 2>/dev/null |\n\
while IFS= read -r -d '' f; do f=${f#./}; printf '%s\\t%s\\0' \"$(stat -c %Y -- \"$f\" 2>/dev/null || echo 0)\" \"$f\"; done";

async fn find_files(needle: String, limit: usize) -> (String, Vec<FileHit>) {
    let argv = vec![
        "bash".into(),
        "-c".into(),
        FILES_SCRIPT.into(),
        "launcher-files".into(),
        needle.clone(),
        limit.to_string(),
    ];
    let out = output(argv, FILES_LIMIT).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0., |d| d.as_secs_f64());
    let lower = needle.to_lowercase();
    let mut hits: Vec<(bool, i64, String)> = out
        .split('\0')
        .filter_map(|l| {
            let (t, path) = l.split_once('\t')?;
            let base = path.rsplit('/').next().unwrap_or(path).to_lowercase();
            Some((base.starts_with(&lower), t.parse().unwrap_or(0), path.to_owned()))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let hits = hits
        .into_iter()
        .map(|(_, mtime, path)| FileHit {
            path,
            age: matching::age(now - mtime as f64),
        })
        .collect();
    (needle, hits)
}

/// `trans` for `source`, with the configured engine and languages; the text comes after `--`.
pub(crate) fn translate_argv(ctx: &Ctx, source: &str) -> Vec<String> {
    let tr = &ctx.config.language.translator;
    let extra = |k: &str| tr.extra.get(k).and_then(|v| v.as_str()).filter(|v| *v != "auto");
    vec![
        "trans".into(),
        "-brief".into(),
        "-no-ansi".into(),
        "-e".into(),
        extra("engine").unwrap_or("google").into(),
        "-s".into(),
        extra("sourceLanguage").unwrap_or("auto").into(),
        "-t".into(),
        Some(tr.target_language.as_str())
            .filter(|v| *v != "auto")
            .unwrap_or("en")
            .into(),
        // the text may be anyone's (read off the screen): `trans` takes options anywhere
        // before a `--`, and `-i=<file>` would send a local file to the engine (R5 #4)
        "--".into(),
        // after `--` too, translate-shell reads a text that starts with `file://` as a local
        // file and opens `http(s)://` in a browser (R5 #16): a leading space keeps it text
        if starts_with_scheme(source) {
            format!(" {source}")
        } else {
            source.into()
        },
    ]
}

/// `source` starts with `<scheme>://` (RFC 3986 scheme characters).
fn starts_with_scheme(source: &str) -> bool {
    source.split_once("://").is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            Some(Message::Key(key, modifiers, status == event::Status::Captured))
        }
        _ => None,
    }
}

impl Panel for Launcher {
    type Message = Message;

    fn name(&self) -> &'static str {
        "launcher"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        // pad mode bookkeeping (the core asks for surfaces after every message): the pad
        // bar's crumb, and part 9's text field that keeps gamepad mode on
        pp::set_open("launcher", kit::Icon::Search, self.open);
        pp::set_typing("launcher", pad::typing(self) && pp::on(ctx));
        if !self.mapped {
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

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        if pp::on(ctx) {
            return pad::view(self, ctx);
        }
        view::view(self, surface, ctx)
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        self.inputs.pad = pp::on(ctx);
        let (width, height) = view::screen(ctx.compositor.focused_output.as_ref(), ctx);
        self.fit = deck::fit(width, height);
        let done = self.handle(message, ctx);
        Task::batch([done, self.load_pictures()])
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(true) | Event::Config => self.sync_inputs(ctx),
            Event::Enabled(false) => {
                self.open = false;
                self.mapped = false;
            }
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let gamepad = Subscription::batch([
            pp::watch(ctx).map(Message::Gamepad),
            pp::input(ctx, self.open).map(Message::Pad),
        ]);
        // The clipboard list follows the history while it is open. The service is only joined
        // once it runs (Reliquary starts it after the lock state is known), never started here.
        let clips = if self.open
            && self.mode() == Mode::Clipboard
            && crate::core::services_may_start(&ctx.compositor)
            && crate::services::Handle::<crate::services::clipboard::Clipboard>::is_running()
        {
            crate::services::watch::<crate::services::clipboard::Clipboard>(ctx).map(Message::ClipState)
        } else {
            Subscription::none()
        };
        if self.open {
            Subscription::batch([gamepad, clips, self.pad.subscription().map(Message::PadTick)])
        } else {
            gamepad
        }
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["search", "cliphistService"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        if call.target() == "cliphistService" {
            // `Cliphist.qml`'s `update`: read the history again (the clipboard mode reads it
            // each time it opens; this is for a list already showing). It now comes from
            // Reliquary's service, which the list follows by itself.
            return match call.function() {
                "update" => Answer::ok(load_clips()),
                _ => Answer::Pass,
            };
        }
        let task = match call.function() {
            "toggle" => self.toggle(),
            "close" => self.close(),
            "open" => self.open_in(Mode::Search),
            // with a query, prefix included: `hecate-shell msg search query "v "`
            "query" => self.show(call.str_arg(0).to_owned()),
            "clipboardToggle" => self.open_in(Mode::Clipboard),
            "emojiToggle" => self.open_in(Mode::Emoji),
            _ => return Answer::Pass,
        };
        Answer::ok(task)
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["searchToggle", "overviewEmojiToggle"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, _: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        match name {
            "searchToggle" => self.toggle(),
            "overviewEmojiToggle" => self.open_in(Mode::Emoji),
            _ => Task::none(),
        }
    }
}

#[cfg(test)]
mod tests;
