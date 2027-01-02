//! `lens`: the one place for everything the capture path does (plan part 9, reading (a): the
//! capture control panel, no streaming and no studio). `hecate-shell msg lens toggle`, or a click
//! on the bar's capture mark. Three windows on the board `Lens`:
//!
//! - **record**: what to record (a screen with its live picture, a window, a region), what
//!   you hear, the microphone, the replay buffer, and the record, pause and save-a-clip
//!   buttons. Memento does the work ([`crate::services::recorder`]); the sound and replay
//!   switches are the same config keys Settings › recording has.
//! - **who is looking**: every live capture, the same list the bar's dot counts (hecate's
//!   capture sessions and Crossroads' portal casts, the shell's own helpers left out) plus
//!   what the shell itself records (your recording and the replay buffer, which the bar's list
//!   leaves out because they are the shell's children). Each can be stopped.
//! - **library**: your recent recordings, clips and screenshots with thumbnails: open (Scry),
//!   show in the file manager, copy, move to the trash.
//!
//! It is a panel like Reliquary: a layer over the whole output with the keyboard while open,
//! gone with the session lock (nothing of the library or the previews stays on screen or in
//! memory under the lock), and answering no IPC while locked. Every key that acts (record, stop,
//! trash, open) waits for the [`Arm`] delay and ignores a key that was down before the panel
//! came up, so the key that opened it, held, can't also stop somebody's capture.
//!
//! No pad layout: the board has none, and the pad shell menu already records a clip. In pad
//! mode it draws the desktop layout.

pub mod header;
pub mod library;
pub mod model;
mod view;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::iced;
use haiiro_iced::iced::widget::image::Handle;
use iced::keyboard::{self, Key, Modifiers, key::Named, key::Physical};
use iced::{Element, Subscription, Task, event};
use serde_json::Value;

use crate::core::arm::Arm;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::bar::captures;
use crate::panels::common;
use crate::services::casts::{self, Casts};
use crate::services::recorder::{self, Recorder};
use crate::services::{Handle as Lease, watch};
use model::{Folders, Item, Looker, Source, Stop};

/// The library filter's widget id.
pub const FILTER: &str = "lens-filter";
/// The scrollables' ids.
pub const WHO_LIST: &str = "lens-who";
pub const LIBRARY_LIST: &str = "lens-library";
/// Tiles in a row of the library and of the record window.
pub const COLUMNS: usize = 3;
/// How many thumbnails are decoded at once.
const THUMBS_AT_ONCE: usize = 24;

/// The three windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Record,
    Who,
    Library,
}

impl Section {
    fn next(self, by: i8) -> Section {
        const ALL: [Section; 3] = [Section::Record, Section::Who, Section::Library];
        let at = ALL.iter().position(|s| *s == self).unwrap_or(0) as i8;
        ALL[(at + by).rem_euclid(3) as usize]
    }
}

/// What a key means, before the panel decides whether it may act.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Close,
    Section(i8),
    Left,
    Right,
    Up,
    Down,
    /// Enter: record or stop (the record window), open (the library).
    Enter,
    Pause,
    SaveClip,
    Hear,
    Mic,
    Replay,
    Settings,
    StopOne,
    StopAll,
    Show,
    Copy,
    Trash,
    Filter,
}

impl Intent {
    /// It changes something outside the panel: it waits for the arm delay.
    pub fn acts(self) -> bool {
        !matches!(
            self,
            Intent::Close
                | Intent::Section(_)
                | Intent::Left
                | Intent::Right
                | Intent::Up
                | Intent::Down
                | Intent::Filter
        )
    }
}

/// A key in a section, as what it means (`None`: nothing).
pub fn intent(section: Section, key: &Key, mods: Modifiers) -> Option<Intent> {
    let plain = !mods.control() && !mods.alt() && !mods.logo();
    match key.as_ref() {
        Key::Named(Named::Escape) => return Some(Intent::Close),
        Key::Named(Named::Tab) => return Some(Intent::Section(if mods.shift() { -1 } else { 1 })),
        Key::Named(Named::ArrowLeft) => return Some(Intent::Left),
        Key::Named(Named::ArrowRight) => return Some(Intent::Right),
        Key::Named(Named::ArrowUp) => return Some(Intent::Up),
        Key::Named(Named::ArrowDown) => return Some(Intent::Down),
        _ => {}
    }
    if !plain {
        return None;
    }
    let key_char = match key.as_ref() {
        Key::Character(c) => Some(c),
        _ => None,
    };
    match (section, key.as_ref(), key_char) {
        (_, _, Some("h")) => Some(Intent::Left),
        (_, _, Some("l")) => Some(Intent::Right),
        (_, _, Some("j")) => Some(Intent::Down),
        (_, _, Some("k")) => Some(Intent::Up),
        (Section::Record, Key::Named(Named::Enter), _) => Some(Intent::Enter),
        (Section::Record, _, Some("p")) => Some(Intent::Pause),
        (Section::Record, _, Some("c")) => Some(Intent::SaveClip),
        (Section::Record, _, Some("a")) => Some(Intent::Hear),
        (Section::Record, _, Some("m")) => Some(Intent::Mic),
        (Section::Record, _, Some("r")) => Some(Intent::Replay),
        (Section::Record, _, Some("s")) => Some(Intent::Settings),
        (Section::Who, _, Some("x")) => Some(Intent::StopOne),
        (Section::Who, _, Some("X")) => Some(Intent::StopAll),
        (Section::Library, Key::Named(Named::Enter), _) => Some(Intent::Enter),
        (Section::Library, _, Some("s")) => Some(Intent::Show),
        (Section::Library, _, Some("y")) => Some(Intent::Copy),
        (Section::Library, _, Some("d")) | (Section::Library, Key::Named(Named::Delete), _) => {
            Some(Intent::Trash)
        }
        (Section::Library, _, Some("/")) => Some(Intent::Filter),
        _ => None,
    }
}

/// What [`Lens::decide`] made of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Nothing,
    Do(Intent),
    /// Enter in the filter: the field lets go of the keyboard.
    LeaveFilter,
    /// A key the filter field missed: the text it makes.
    Type(String),
}

#[derive(Debug, Clone)]
pub enum Message {
    Casts(Arc<casts::State>),
    Recorder(Arc<recorder::State>),
    /// The clock: once a second while something records, else every half minute.
    Tick,
    /// The panel is on screen.
    Drawn,
    /// A live picture of a screen.
    Frame(String, Handle),
    Scanned(Vec<Item>),
    /// A thumbnail was made (`None`: it can't be).
    Thumb(PathBuf, Option<Handle>),
    /// A key, which physical key it was, whether it repeats, whether a widget took it already.
    Key(Key, Modifiers, Physical, bool, bool),
    KeyUp(Physical),
    Focus(Section),
    /// A source tile was clicked.
    Source(usize),
    /// A window of the list was picked.
    Window(usize),
    Record,
    Pause,
    SaveClip,
    Hear(bool),
    Mic(bool),
    ReplaySwitch(bool),
    Settings,
    Stop(usize),
    StopAll,
    /// A row of who is looking was clicked.
    Looker(usize),
    /// A library tile was clicked.
    Tile(usize),
    /// A library tile was double-clicked.
    OpenTile(usize),
    Filter(String),
    Scrolled(Section, f32, f32),
    /// What an action said (an error, or `None` for fine).
    Done(Result<String, String>),
    Close,
    /// The close frames have played.
    Closed,
}

#[derive(Default)]
pub struct Lens {
    open: bool,
    /// Mapped from the open until the close frames have played.
    mapped: bool,
    section: Section,
    arm: Arm,
    /// Bumped each time the panel opens, so its previews start fresh.
    generation: u64,
    // record
    source: usize,
    /// The window picked for the "a window" tile.
    window: Option<(u64, String)>,
    /// The window list while one is being picked: (id, label) and the selected row.
    picking: Option<(Vec<(u64, String)>, usize)>,
    previews: HashMap<String, Handle>,
    // who
    casts: Arc<casts::State>,
    recorder: Arc<recorder::State>,
    who: usize,
    /// Which one that is: others come and go above it.
    who_is: Option<Stop>,
    who_scroll: (f32, f32),
    // library
    items: Vec<Item>,
    scanned: bool,
    tile: usize,
    thumbs: HashMap<PathBuf, Option<Handle>>,
    decoding: HashSet<PathBuf>,
    filter: String,
    filtering: bool,
    lib_scroll: (f32, f32),
    /// What the last action said, and whether it failed.
    status: Option<(String, bool)>,
    /// The newest file the recorder had finished when the library was last read.
    saved_seen: Option<String>,
    /// The recorder's last error when the panel opened: only a newer one is shown.
    error_baseline: Option<u64>,
}

impl Lens {
    /// Whether a surface is up: mapped, and the session is not locked.
    fn shown(&self, ctx: &Ctx) -> bool {
        self.mapped && !ctx.locking
    }

    fn folders(ctx: &Ctx) -> Folders {
        Folders {
            recordings: recorder::options::recordings_dir(&ctx.config.screen_record),
            clips: recorder::options::clips_dir(&ctx.config.screen_record),
            shots: crate::panels::gamepad::menu::actions::screenshot_dir(&ctx.config),
            busy: Vec::new(),
        }
    }

    /// Everything that captures, in the panel's order.
    fn lookers(&self, ctx: &Ctx) -> Vec<Looker> {
        let marks = if ctx.compositor.captures.is_empty() && self.casts.casts.is_empty() {
            Vec::new()
        } else {
            captures::marks(
                &ctx.compositor.captures,
                &self.casts,
                &ctx.compositor.windows,
                std::process::id() as i32,
                crate::services::capture_helpers::is_helper,
            )
        };
        model::lookers(&marks, &self.recorder, now_unix(), Instant::now())
    }

    /// The row in hand of `lookers`: the one that was chosen, wherever it is by now.
    fn who_at(&self, lookers: &[Looker]) -> usize {
        let chosen = self.who_is.as_ref();
        let at = lookers.iter().position(|l| Some(&l.stop) == chosen);
        at.unwrap_or(self.who.min(lookers.len().saturating_sub(1)))
    }

    /// Put the mark on row `at`, and keep it on that looker.
    fn choose_who(&mut self, at: usize, ctx: &Ctx) {
        self.who = at;
        self.who_is = self.lookers(ctx).get(at).map(|l| l.stop.clone());
    }

    fn sources(&self, ctx: &Ctx) -> Vec<Source> {
        model::sources(&ctx.compositor.outputs, &self.window)
    }

    fn items(&self) -> Vec<&Item> {
        model::filtered(&self.items, &self.filter)
    }

    fn show(&mut self, ctx: &Ctx) -> Task<Message> {
        let opening = !self.open;
        self.open = true;
        self.mapped = true;
        if opening {
            self.arm.start();
            self.generation += 1;
            self.section = Section::Record;
            self.picking = None;
            self.filter.clear();
            self.filtering = false;
            self.status = None;
            self.tile = 0;
            self.previews.clear();
            // what is running now, read at once: the watch below only sends changes
            self.casts = Lease::<Casts>::get().state();
            self.recorder = Lease::<Recorder>::get().state();
            self.choose_who(0, ctx);
            self.saved_seen = self.recorder.saved.last().map(|s| s.path.clone());
            self.error_baseline = self.recorder.error.as_ref().map(|(n, _)| *n);
            // the screen the pointer is on is the one that is recorded unless said otherwise
            let sources = self.sources(ctx);
            self.source = ctx
                .compositor
                .focused_output
                .as_ref()
                .and_then(|f| {
                    sources
                        .iter()
                        .position(|s| matches!(s, Source::Screen(n) if n == f))
                })
                .unwrap_or(0);
        }
        self.rescan(ctx)
    }

    /// Open on the "who is looking" window (the bar's capture mark was clicked).
    fn show_who(&mut self, ctx: &Ctx) -> Task<Message> {
        let task = self.show(ctx);
        self.section = Section::Who;
        task
    }

    fn toggle(&mut self, ctx: &Ctx) -> Task<Message> {
        if self.open { self.close() } else { self.show(ctx) }
    }

    fn close(&mut self) -> Task<Message> {
        self.open = false;
        // the filter and the window list don't wait for the next time
        self.filter.clear();
        self.filtering = false;
        self.picking = None;
        Task::none()
    }

    /// The session locked, or the panel was switched off: nothing of the library, the previews
    /// or the thumbnails stays.
    fn hide_now(&mut self) {
        self.open = false;
        self.mapped = false;
        self.picking = None;
        self.filter.clear();
        self.filtering = false;
        self.previews.clear();
        self.items.clear();
        self.scanned = false;
        self.thumbs.clear();
        self.decoding.clear();
        self.status = None;
    }

    /// Read the three folders off the UI's thread.
    fn rescan(&mut self, ctx: &Ctx) -> Task<Message> {
        let mut folders = Self::folders(ctx);
        folders.busy = self
            .recorder
            .recording
            .iter()
            .filter_map(|r| r.path.as_ref().map(PathBuf::from))
            .collect();
        Task::perform(
            async move {
                crate::services::hub::runtime()
                    .spawn_blocking(move || model::scan(&folders))
                    .await
                    .unwrap_or_default()
            },
            Message::Scanned,
        )
    }

    /// Make the first thumbnails that have none yet.
    fn load_thumbs(&mut self) -> Task<Message> {
        if !self.open {
            return Task::none();
        }
        let wanted: Vec<(PathBuf, bool)> = self
            .items()
            .iter()
            .take(THUMBS_AT_ONCE)
            .filter(|i| !self.thumbs.contains_key(&i.path) && !self.decoding.contains(&i.path))
            .map(|i| (i.path.clone(), i.kind.video()))
            .collect();
        let mut tasks = Vec::new();
        for (path, video) in wanted {
            self.decoding.insert(path.clone());
            let key = path.clone();
            tasks.push(Task::perform(library::thumbnail(path, video), move |h| {
                Message::Thumb(key.clone(), h)
            }));
        }
        Task::batch(tasks)
    }

    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some((text.into(), error));
    }

    // ---- selection -----------------------------------------------------------------------------

    fn step(&mut self, dx: i32, dy: i32, ctx: &Ctx) -> Task<Message> {
        match self.section {
            Section::Record => {
                if let Some((list, sel)) = &mut self.picking {
                    *sel = index(*sel as i32 + dx + dy, list.len());
                    return Task::none();
                }
                let n = self.sources(ctx).len();
                self.source = index(self.source as i32 + dx + dy * COLUMNS as i32, n);
                Task::none()
            }
            Section::Who => {
                let lookers = self.lookers(ctx);
                let to = index(self.who_at(&lookers) as i32 + dx + dy, lookers.len());
                self.choose_who(to, ctx);
                self.ensure_visible(Section::Who)
            }
            Section::Library => {
                let n = self.items().len();
                self.tile = index(self.tile as i32 + dx + dy * COLUMNS as i32, n);
                self.ensure_visible(Section::Library)
            }
        }
    }

    fn ensure_visible(&self, section: Section) -> Task<Message> {
        let (id, y, h, (offset, height)) = match section {
            Section::Who => (
                WHO_LIST,
                self.who as f32 * view::WHO_ROW,
                view::WHO_ROW,
                self.who_scroll,
            ),
            Section::Library => (
                LIBRARY_LIST,
                (self.tile / COLUMNS) as f32 * view::TILE_ROW,
                view::TILE_ROW,
                self.lib_scroll,
            ),
            Section::Record => return Task::none(),
        };
        let to = if y < offset {
            y
        } else if height > 0. && y + h > offset + height {
            y + h - height
        } else {
            return Task::none();
        };
        iced::widget::operation::scroll_to(
            iced::widget::Id::new(id),
            iced::widget::scrollable::AbsoluteOffset { x: 0., y: to },
        )
    }

    // ---- what the panel does ---------------------------------------------------------------------

    /// The record button: stop what records, else start the selected source.
    fn record(&mut self, ctx: &Ctx) -> Task<Message> {
        if self.recorder.recording.is_some() {
            Lease::<Recorder>::get().send(recorder::Command::Stop);
            return Task::none();
        }
        let sources = self.sources(ctx);
        let Some(source) = sources.get(self.source).cloned() else {
            self.say("there is no screen to record", true);
            return Task::none();
        };
        match source {
            Source::Screen(name) => {
                Lease::<Recorder>::get().send(recorder::Command::Start(recorder::Request::output(&name)));
            }
            Source::Window(Some((id, label))) => {
                Lease::<Recorder>::get().send(recorder::Command::Start(recorder::Request {
                    target: hecate_memento_model::Target::Window(id),
                    label,
                    system_audio: None,
                    microphone: None,
                }));
            }
            Source::Window(None) => return self.pick_window(ctx),
            Source::Region => {
                // the region tool takes over: Lens gets out of its way
                shell_call("region", "recordRegion");
                return self.close();
            }
        }
        Task::none()
    }

    fn pick_window(&mut self, ctx: &Ctx) -> Task<Message> {
        let list = model::windows(&ctx.compositor.windows);
        if list.is_empty() {
            self.say("no window to record", true);
        } else {
            self.picking = Some((list, 0));
        }
        Task::none()
    }

    fn stop_looker(&mut self, index: usize, ctx: &Ctx) -> Task<Message> {
        let Some(l) = self.lookers(ctx).get(index).cloned() else {
            return Task::none();
        };
        stop(&l.stop)
    }

    fn stop_all(&mut self, ctx: &Ctx) -> Task<Message> {
        let all = self.lookers(ctx);
        // the same program twice (a client with two sessions) is one stop each
        Task::batch(all.iter().map(|l| stop(&l.stop)))
    }

    fn selected_item(&self) -> Option<Item> {
        self.items().get(self.tile).map(|i| (*i).clone())
    }

    fn act_on_item(&mut self, intent: Intent, ctx: &Ctx) -> Task<Message> {
        let Some(item) = self.selected_item() else {
            return Task::none();
        };
        let folders = Self::folders(ctx);
        match intent {
            Intent::Enter => match library::open(&folders, &item.path) {
                Ok(()) => self.say(format!("opened {}", item.name()), false),
                Err(e) => self.say(e, true),
            },
            Intent::Show => {
                let path = item.path.clone();
                return Task::perform(
                    async move {
                        library::show(folders, path)
                            .await
                            .map(|()| "shown in the files".to_owned())
                    },
                    Message::Done,
                );
            }
            Intent::Copy => match library::copy(&folders, &item.path) {
                Ok(()) => self.say(format!("copied {}", item.name()), false),
                Err(e) => self.say(e, true),
            },
            Intent::Trash => {
                let path = item.path.clone();
                let name = item.name();
                return Task::perform(
                    async move {
                        library::trash(folders, path)
                            .await
                            .map(|()| format!("{name} is in the trash"))
                    },
                    Message::Done,
                );
            }
            _ => {}
        }
        Task::none()
    }

    fn set_filter(&mut self, text: String) -> Task<Message> {
        self.filter = text;
        self.tile = 0;
        self.load_thumbs()
    }

    fn do_intent(&mut self, intent: Intent, ctx: &Ctx) -> Task<Message> {
        let sources = self.sources(ctx);
        let rec = &ctx.config.screen_record;
        match intent {
            Intent::Close => {
                if self.filtering || !self.filter.is_empty() {
                    self.filtering = false;
                    self.filter.clear();
                    self.tile = 0;
                    return self.load_thumbs();
                }
                if self.picking.take().is_some() {
                    return Task::none();
                }
                self.close()
            }
            Intent::Section(by) => {
                self.section = self.section.next(by);
                self.filtering = false;
                self.picking = None;
                Task::none()
            }
            Intent::Left => self.step(-1, 0, ctx),
            Intent::Right => self.step(1, 0, ctx),
            Intent::Up => self.step(0, -1, ctx),
            Intent::Down => self.step(0, 1, ctx),
            Intent::Enter => match self.section {
                Section::Record => {
                    if let Some((list, sel)) = self.picking.take() {
                        if let Some((id, label)) = list.get(sel).cloned() {
                            self.window = Some((id, label));
                            let at = sources.iter().position(|s| matches!(s, Source::Window(_)));
                            self.source = at.unwrap_or(self.source);
                        }
                        return Task::none();
                    }
                    self.record(ctx)
                }
                Section::Library => self.act_on_item(Intent::Enter, ctx),
                Section::Who => Task::none(),
            },
            Intent::Pause => {
                if self.recorder.recording.is_some() {
                    Lease::<Recorder>::get().send(recorder::Command::TogglePause);
                }
                Task::none()
            }
            Intent::SaveClip => {
                if self.recorder.replay.armed() {
                    Lease::<Recorder>::get().send(recorder::Command::SaveClip);
                } else {
                    self.say("the replay buffer is off", true);
                }
                Task::none()
            }
            Intent::Hear => {
                common::set_config("screenRecord.systemAudio", Value::Bool(!rec.system_audio));
                Task::none()
            }
            Intent::Mic => {
                common::set_config("screenRecord.microphone", Value::Bool(!rec.microphone));
                Task::none()
            }
            Intent::Replay => {
                common::set_config("screenRecord.replay.enable", Value::Bool(!rec.replay.enable));
                Task::none()
            }
            Intent::Settings => {
                shell_call_args("settings", "open", &["recording"]);
                self.close()
            }
            Intent::StopOne => self.stop_looker(self.who_at(&self.lookers(ctx)), ctx),
            Intent::StopAll => self.stop_all(ctx),
            Intent::Show | Intent::Copy | Intent::Trash => self.act_on_item(intent, ctx),
            Intent::Filter => {
                self.filtering = true;
                common::focus(FILTER)
            }
        }
    }

    /// What a key does now: the intent it stands for, once the panel's own rules (the filter
    /// field, the window list, the arm delay) have had their say. `None`: nothing, or the
    /// panel dealt with it itself (typing into the filter).
    fn decide(
        &mut self,
        key: &Key,
        mods: Modifiers,
        physical: &Physical,
        repeat: bool,
        captured: bool,
    ) -> Decision {
        // Every press, so that a key held from the filter or the list is known.
        let may = self.arm.press(physical, repeat);
        if !self.open {
            return Decision::Nothing;
        }
        // typing in the filter: the field has the key; Enter and Escape leave it
        if self.filtering {
            return match key.as_ref() {
                Key::Named(Named::Escape) => Decision::Do(Intent::Close),
                Key::Named(Named::Enter) => Decision::LeaveFilter,
                Key::Named(Named::ArrowDown) => Decision::Do(Intent::Down),
                Key::Named(Named::ArrowUp) => Decision::Do(Intent::Up),
                _ if captured => Decision::Nothing,
                // the field missed its focus (its surface came up after the last try): it takes
                // the key that slipped past it, and the focus
                Key::Character(c) if !mods.control() && !mods.alt() && !mods.logo() => {
                    Decision::Type(format!("{}{c}", self.filter))
                }
                _ => Decision::Nothing,
            };
        }
        // a field (clicked into, without `/`) or a button took it: no key of the list
        if captured && !matches!(key, Key::Named(Named::Escape)) {
            return Decision::Nothing;
        }
        let found = if self.picking.is_some() {
            // the window list: up and down, Enter picks, Escape goes back
            match key.as_ref() {
                Key::Named(Named::Enter) => Some(Intent::Enter),
                _ => intent(Section::Who, key, mods).filter(|i| {
                    matches!(
                        i,
                        Intent::Close | Intent::Up | Intent::Down | Intent::Left | Intent::Right
                    )
                }),
            }
        } else {
            intent(self.section, key, mods)
        };
        let Some(found) = found else {
            return Decision::Nothing;
        };
        if found.acts() && !may {
            return Decision::Nothing;
        }
        Decision::Do(found)
    }

    fn key(
        &mut self,
        key: Key,
        mods: Modifiers,
        physical: Physical,
        repeat: bool,
        captured: bool,
        ctx: &Ctx,
    ) -> Task<Message> {
        match self.decide(&key, mods, &physical, repeat, captured) {
            Decision::Nothing => Task::none(),
            Decision::Do(i) => self.do_intent(i, ctx),
            Decision::LeaveFilter => {
                self.filtering = false;
                iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
            }
            Decision::Type(text) => Task::batch([self.set_filter(text), common::focus(FILTER)]),
        }
    }

    /// The Settings key a switch click sets, and to what; nothing while the panel is still
    /// arming (a click that lands as it opens could turn the replay buffer, a capture, on).
    fn switch(&self, m: &Message) -> Option<(&'static str, bool)> {
        if !self.may_click() {
            return None;
        }
        match m {
            Message::Hear(on) => Some(("screenRecord.systemAudio", *on)),
            Message::Mic(on) => Some(("screenRecord.microphone", *on)),
            Message::ReplaySwitch(on) => Some(("screenRecord.replay.enable", *on)),
            _ => None,
        }
    }

    /// Whether a button may act now (a click right after the panel opened is ignored too).
    fn may_click(&self) -> bool {
        self.arm.may_click()
    }
}

/// `value` as an index into `len` things (0 when there are none).
fn index(value: i32, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        value.clamp(0, len as i32 - 1) as usize
    }
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// End one capture.
fn stop(what: &Stop) -> Task<Message> {
    match what {
        Stop::Recording => {
            Lease::<Recorder>::get().send(recorder::Command::Stop);
            Task::none()
        }
        // the buffer is Settings' switch: off keeps nothing in memory
        Stop::Replay => {
            common::set_config("screenRecord.replay.enable", Value::Bool(false));
            Task::none()
        }
        Stop::Mark(captures::Stop::Portal(session)) => {
            Lease::<Casts>::get().send(casts::Command::Stop(session.clone()));
            Task::none()
        }
        Stop::Mark(captures::Stop::Compositor(ids)) => {
            let ids = ids.clone();
            Task::perform(
                async move {
                    for id in ids {
                        if let Err(e) =
                            crate::ipc::compositor::request(hecate_ipc::Request::StopCapture { id }).await
                        {
                            tracing::warn!("lens: stop capture {id}: {e}");
                        }
                    }
                },
                |_| Message::Tick,
            )
        }
    }
}

/// `hecate-shell msg <target> <function>`, from the services' runtime.
fn shell_call(target: &str, function: &str) {
    shell_call_args(target, function, &[]);
}

fn shell_call_args(target: &str, function: &str, args: &[&str]) {
    let call = crate::ipc::Call::new(target, function, args);
    crate::services::hub::runtime().spawn_blocking(move || {
        match crate::ipc::client::request(&crate::ipc::Request::Call(call.clone())) {
            Some(Ok(crate::ipc::Response::Ok(_))) => {}
            other => tracing::warn!("lens: {}.{}: {other:?}", call.target, call.function),
        }
    });
}

/// What the previews subscription is keyed on: a new opening restarts every preview.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Previews {
    generation: u64,
    screens: Vec<String>,
}

/// Live pictures of the screens, for as long as the subscription lives. Each runs on Lens's own
/// thread with its own Wayland connection; frames that come faster than the panel takes them
/// are dropped.
fn previews(p: &Previews) -> impl iced::futures::Stream<Item = Message> + use<> {
    let screens = p.screens.clone();
    iced::stream::channel(
        16,
        async move |mut out: iced::futures::channel::mpsc::Sender<Message>| {
            use iced::futures::SinkExt;
            let (tx, mut rx) =
                tokio::sync::mpsc::channel::<(String, hecate_lens::Image)>(2 * screens.len().max(1));
            let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
            std::thread::Builder::new()
                .name("lens previews".into())
                .spawn(move || {
                    let mut running = Vec::new();
                    for name in screens {
                        let mut opts =
                            hecate_lens::PreviewOptions::new(hecate_lens::Source::Output(name.clone()));
                        opts.fps = 4;
                        opts.max_size = Some((320, 180));
                        let tx = tx.clone();
                        let key = name.clone();
                        match hecate_lens::Preview::start(opts, move |e| {
                            if let hecate_lens::PreviewEvent::Frame(image) = e {
                                let _ = tx.try_send((key.clone(), image));
                            }
                        }) {
                            Ok(p) => running.push(p),
                            Err(e) => tracing::debug!("lens: no preview of {name}: {e}"),
                        }
                    }
                    drop(tx);
                    let _ = stop_rx.recv();
                    drop(running);
                })
                .ok();
            while let Some((key, image)) = rx.recv().await {
                let handle = Handle::from_rgba(image.width, image.height, image.rgba);
                if out.send(Message::Frame(key, handle)).await.is_err() {
                    break;
                }
            }
            drop(stop_tx);
            std::future::pending::<()>().await;
        },
    )
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            physical_key,
            repeat,
            ..
        }) => Some(Message::Key(
            key,
            modifiers,
            physical_key,
            repeat,
            status == event::Status::Captured,
        )),
        iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyUp(physical_key))
        }
        _ => None,
    }
}

impl Panel for Lens {
    type Message = Message;

    fn name(&self) -> &'static str {
        "lens"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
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

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        view::view(self, surface, ctx)
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Casts(s) => {
                self.casts = s;
                self.choose_who(self.who_at(&self.lookers(ctx)), ctx);
                Task::none()
            }
            Message::Recorder(s) => {
                self.recorder = s;
                // a new file shows in the library
                if self.open {
                    self.rescan_if_saved(ctx)
                } else {
                    Task::none()
                }
            }
            Message::Tick => Task::none(),
            Message::Drawn => {
                self.arm.drawn();
                Task::none()
            }
            Message::Frame(name, handle) => {
                if self.open {
                    self.previews.insert(name, handle);
                }
                Task::none()
            }
            Message::Scanned(items) => {
                if !self.open {
                    return Task::none();
                }
                // a new file goes on top: the mark stays on the one it was on
                let on = self.selected_item().map(|i| i.path);
                let live: HashSet<&PathBuf> = items.iter().map(|i| &i.path).collect();
                self.thumbs.retain(|p, _| live.contains(p));
                self.items = items;
                self.scanned = true;
                let items = self.items();
                let at = items.iter().position(|i| Some(&i.path) == on.as_ref());
                self.tile = at.unwrap_or(self.tile.min(items.len().saturating_sub(1)));
                self.load_thumbs()
            }
            Message::Thumb(path, handle) => {
                self.decoding.remove(&path);
                if self.open {
                    self.thumbs.insert(path, handle);
                }
                Task::none()
            }
            Message::Key(key, mods, physical, repeat, captured) => {
                self.key(key, mods, physical, repeat, captured, ctx)
            }
            Message::KeyUp(physical) => {
                self.arm.release(&physical);
                Task::none()
            }
            Message::Focus(section) => {
                self.section = section;
                self.filtering = false;
                Task::none()
            }
            Message::Source(i) => {
                self.section = Section::Record;
                self.picking = None;
                self.source = i.min(self.sources(ctx).len().saturating_sub(1));
                // a window tile asks which window; a region tile starts the region tool
                match self.sources(ctx).get(self.source) {
                    Some(Source::Window(_)) => self.pick_window(ctx),
                    _ => Task::none(),
                }
            }
            Message::Window(i) => {
                if let Some((list, _)) = self.picking.take()
                    && let Some((id, label)) = list.get(i).cloned()
                {
                    self.window = Some((id, label));
                    if let Some(at) = self
                        .sources(ctx)
                        .iter()
                        .position(|s| matches!(s, Source::Window(_)))
                    {
                        self.source = at;
                    }
                }
                Task::none()
            }
            Message::Record if self.may_click() => self.record(ctx),
            Message::Pause if self.may_click() => self.do_intent(Intent::Pause, ctx),
            Message::SaveClip if self.may_click() => self.do_intent(Intent::SaveClip, ctx),
            m @ (Message::Hear(_) | Message::Mic(_) | Message::ReplaySwitch(_)) => {
                if let Some((key, on)) = self.switch(&m) {
                    common::set_config(key, Value::Bool(on));
                }
                Task::none()
            }
            Message::Settings => self.do_intent(Intent::Settings, ctx),
            Message::Stop(i) if self.may_click() => self.stop_looker(i, ctx),
            Message::StopAll if self.may_click() => self.stop_all(ctx),
            Message::Record | Message::Pause | Message::SaveClip | Message::Stop(_) | Message::StopAll => {
                Task::none()
            }
            Message::Looker(i) => {
                self.section = Section::Who;
                self.choose_who(i, ctx);
                Task::none()
            }
            Message::Tile(i) => {
                self.section = Section::Library;
                self.tile = i;
                Task::none()
            }
            Message::OpenTile(i) => {
                self.section = Section::Library;
                self.tile = i;
                if self.may_click() {
                    self.act_on_item(Intent::Enter, ctx)
                } else {
                    Task::none()
                }
            }
            Message::Filter(text) => {
                self.filtering = true;
                self.set_filter(text)
            }
            Message::Scrolled(section, offset, height) => {
                match section {
                    Section::Who => self.who_scroll = (offset, height),
                    Section::Library => self.lib_scroll = (offset, height),
                    Section::Record => {}
                }
                Task::none()
            }
            Message::Done(result) => {
                match result {
                    Ok(words) if words.is_empty() => {}
                    Ok(words) => self.say(words, false),
                    Err(e) => self.say(e, true),
                }
                // a trashed file leaves the list
                if self.open { self.rescan(ctx) } else { Task::none() }
            }
            Message::Close => self.close(),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                    // nothing of the library is kept while the panel is away
                    self.items.clear();
                    self.scanned = false;
                    self.thumbs.clear();
                    self.decoding.clear();
                    self.previews.clear();
                    self.status = None;
                }
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(false) => self.hide_now(),
            // The lock comes up: the library and the pictures are off screen before the lock
            // surface is.
            _ if ctx.locking => self.hide_now(),
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if !(self.open && self.shown(ctx)) {
            return Subscription::none();
        }
        let mut subs = vec![
            watch::<Casts>(ctx).map(Message::Casts),
            watch::<Recorder>(ctx).map(Message::Recorder),
        ];
        // the clock of a recording ticks once a second; "14 min" needs no more than a half minute
        let tick = if self.recorder.recording.is_some() {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(30)
        };
        subs.push(iced::time::every(tick).map(|_| Message::Tick));
        let screens: Vec<String> = ctx
            .compositor
            .outputs
            .values()
            .filter(|o| o.mirror.is_none())
            .map(|o| o.name.clone())
            .collect();
        if !screens.is_empty() {
            subs.push(Subscription::run_with(
                Previews {
                    generation: self.generation,
                    screens,
                },
                previews,
            ));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, ctx: &Ctx) -> Subscription<Message> {
        if self.open && self.shown(ctx) {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["lens"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        if ctx.locking {
            return Answer::Done(Err("the session is locked".into()), Task::none());
        }
        let task = match call.function() {
            "toggle" => self.toggle(ctx),
            "open" => self.show(ctx),
            // the bar's capture mark: open on who is looking
            "capturing" => self.show_who(ctx),
            "close" => self.close(),
            _ => return Answer::Pass,
        };
        Answer::ok(task)
    }
}

impl Lens {
    /// The recorder finished a file: look in the folders again.
    fn rescan_if_saved(&mut self, ctx: &Ctx) -> Task<Message> {
        let last = self.recorder.saved.last().map(|s| s.path.clone());
        if last != self.saved_seen {
            self.saved_seen = last;
            return self.rescan(ctx);
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests;
