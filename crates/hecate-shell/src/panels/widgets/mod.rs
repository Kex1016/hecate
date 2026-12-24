//! `background`: the desktop's own layer on every output (`modules/ii/background/`): the
//! wallpaper in wallpaper mode, and the desktop widgets, free (straight on the background, the
//! default) or in windows, each where it was dropped.
//!
//! Which widgets are on, their forms and their places are `desktop-widgets.json`, shared with
//! the QML shell's settings ([`state`]). Drag a free widget by its prompt line, a window by its
//! top edge, the display clock by all of it: it snaps to the 8px grid and stays where it is
//! dropped. Right-click the desktop to add or remove one; right-click a widget's handle to show
//! just that one in the other form. With `background.widgets.screens` "one" they are on one
//! output only.
//!
//! Not ported here: the Claude widgets (N11, which builds their services; they stay off while
//! `background` is listed), the Apple widgets (AirPods, iCloud Drive, Lyrics, Up next), the
//! weather by position (the city is used, else the sun's times fall back to 06:00 and 18:00) and the wallpaper picker's live preview.
//!
//! While the session is locked ([`Ctx::locking`]) only the clock shows, as in QML
//! (`WidgetsLoader.qml`): this layer is drawn under the translucent lock screen, and a todo, the
//! next event or the clipboard must not be readable through it (R4 #4). The clock drops its
//! narration line too, which can name the next event.

pub mod apple;
mod apple_views;
pub mod art;
pub mod claude;
mod claude_views;
pub mod desk;
pub mod files;
pub mod narration;
pub mod photos;
pub mod sampler;
pub mod sky;
pub mod sources;
pub mod state;
pub mod time;
mod views;
pub mod wallpaper;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced;
use iced::advanced::image::Handle;
use iced::widget::{Space, image, stack};
use iced::{Element, Length, Point, Subscription, Task, keyboard};

use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::panels::common;
use crate::services::{self, mpris, upower};
use desk::{Desk, Grab, Item};
use sources::{Disk, Machine, NextEvent, Pomodoro, Profiles, Repo, Todo, Updates, Weather};
use state::{CATALOG, Form, Saved};
use time::{Local, Ms};

/// Which text field has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Todo,
    Note,
    Prompt,
}

/// An open menu.
#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    pub output: Option<String>,
    pub at: Point,
    /// `None`: the add-or-remove menu; `Some(i)`: catalog entry `i`'s form menu.
    pub widget: Option<usize>,
}

#[derive(Debug, Clone)]
pub enum Message {
    File(files::Changed),
    // placement
    Drop(usize, f32, f32),
    Raise(usize),
    OpenMenu(Option<String>, Option<usize>, Point),
    CloseMenu,
    Toggle(&'static str),
    SetForm(&'static str, Form),
    Settled(&'static str, u64),
    Gone(&'static str),
    SaveState(u64),
    // time
    Tick,
    // data
    Machine(Machine),
    Sample(Box<sampler::Reading>),
    FetchWeather,
    Weather(Option<Weather>),
    FetchRepos,
    Repos(Vec<Repo>),
    CheckUpdates,
    Updates(Updates),
    Profiles(Option<Profiles>),
    SetProfile(String),
    RefreshProfiles,
    UPower(Arc<upower::State>),
    Mpris(Arc<mpris::State>),
    Transport(mpris::Command),
    Claude(claude::Msg),
    Apple(apple::Msg),
    Photos(photos::Msg),
    AppleTick,
    Notifs(Arc<crate::services::notifications::State>),
    /// Reliquary's history changed (or the clipboard card just came in).
    ClipState(Arc<crate::services::clipboard::State>),
    ClearDigest(Vec<u32>),
    CopyText(String),
    Art(String, Option<Handle>),
    Wallpaper(String, (u32, u32), Option<Handle>),
    Dithered(String, (u32, u32), Result<String, String>),
    // widgets
    /// The line `.0`, whose words are `.1`: the file may have changed.
    TodoToggle(usize, String),
    TodoDelete(usize, String),
    TodoInput(String),
    TodoSubmit,
    PomodoroToggle,
    PomodoroReset,
    NoteInput(String),
    NoteSave(u64),
    OpenRepo(String),
    OpenUpdater,
    HoverField(bool),
    Edit(Option<Field>),
    Escape,
    Nothing,
}

/// One widget's transition.
#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    /// Wanted on the desk now.
    shown: bool,
    /// Drawn: true until its close frames have played.
    present: bool,
    /// Sharp: its clearing has moved to the shared layer.
    settled: bool,
    serial: u64,
}

/// What the widgets read.
#[derive(Debug, Default)]
pub struct Data {
    pub todo: Vec<Todo>,
    pub states: serde_json::Value,
    pub pomodoro: Pomodoro,
    /// What a paused timer shows (`pomodoroSecondsLeft`).
    pub paused_left: Option<i64>,
    pub next_event: Option<NextEvent>,
    pub note: String,
    pub note_loaded: bool,
    pub machine: Machine,
    pub cpu: f32,
    pub mem: f32,
    pub gpu: Option<f32>,
    pub iface: String,
    pub rx: f64,
    pub tx: f64,
    pub rx_hist: Vec<f64>,
    pub tx_hist: Vec<f64>,
    pub disks: Option<Vec<Disk>>,
    pub weather: Option<Weather>,
    pub repos: Option<Vec<Repo>>,
    pub repos_loading: bool,
    last_fetch: Option<Ms>,
    pub updates: Option<Updates>,
    pub updates_checking: bool,
    pub profiles: Option<Profiles>,
    pub upower: Option<Arc<upower::State>>,
    pub mpris: Option<Arc<mpris::State>>,
    pub art: HashMap<String, Option<Handle>>,
    pub notifications: Option<Arc<crate::services::notifications::State>>,
}

#[derive(Default)]
pub struct Widgets {
    enabled: bool,
    saved: Saved,
    loaded: bool,
    slots: BTreeMap<&'static str, Slot>,
    serial: u64,
    menu: Option<Menu>,
    editing: Option<Field>,
    hover_field: bool,
    todo_input: String,
    note_serial: u64,
    save_serial: u64,
    /// Raised this session and not dropped yet (`slot.z`).
    raised: BTreeMap<&'static str, i64>,
    now: Local,
    data: Data,
    /// Per output: the picture it shows, at its size in device pixels.
    walls: HashMap<String, Wall>,
    /// Dithered copies made (or failed) this session: (picture, size) to file.
    dithered: HashMap<(String, (u32, u32)), Result<String, String>>,
    told: Option<(bool, bool)>,
    claude: claude::State,
    apple: apple::State,
    pub(crate) photos: photos::State,
}

#[derive(Debug, Clone, Default)]
struct Wall {
    path: String,
    size: (u32, u32),
    handle: Option<Handle>,
    /// Asked for and not back yet.
    loading: bool,
}

/// The widgets this port draws.
pub const PORTED: &[&str] = &[
    "clock",
    "vgaClock",
    "sheet",
    "sky",
    "countdown",
    "todo",
    "timer",
    "note",
    "narrator",
    "power",
    "weather",
    "nowPlaying",
    "meters",
    "network",
    "disks",
    "repos",
    "updates",
    "claudeUsage",
    "claudeSessions",
    "claudeBrief",
    "claudeUpdates",
    "claudeDigest",
    "claudeSettings",
    "claudeClipboard",
    "airpods",
    "icloudDrive",
    "lyrics",
    "queue",
    "applePhotos",
];

fn ported(key: &str) -> bool {
    PORTED.contains(&key)
}

/// The prompt line's strip, a free widget's handle.
fn free_handle() -> f32 {
    haiiro_iced::Role::Caption.line_box()
}

/// A window's top edge, its handle (`WidgetsLoader`'s 22px).
const WINDOW_HANDLE: f32 = 22.;

impl Widgets {
    fn style(&self, ctx: &Ctx) -> Form {
        state::style(&ctx.config)
    }

    fn claude(ctx: &Ctx) -> bool {
        ctx.config.claude.enable
    }

    fn wanted(&self, key: &str, ctx: &Ctx) -> bool {
        self.loaded && ported(key) && self.saved.is_enabled(key, self.style(ctx), Self::claude(ctx))
    }

    fn form(&self, key: &str, ctx: &Ctx) -> Form {
        self.saved.form_of(key, self.style(ctx))
    }

    fn shown(&self, key: &str) -> bool {
        self.slots.get(key).is_some_and(|s| s.shown)
    }

    /// Any of `keys` on the desk.
    fn any(&self, keys: &[&str]) -> bool {
        keys.iter().any(|k| self.shown(k))
    }

    /// Brings the slots in line with what is wanted: widgets coming in start their transition,
    /// widgets going out start theirs.
    fn sync(&mut self, ctx: &Ctx) -> Task<Message> {
        let mut tasks = Vec::new();
        let reduced = common::reduced_motion(ctx);
        for e in CATALOG {
            let want = self.enabled && self.wanted(e.key, ctx);
            let slot = self.slots.entry(e.key).or_default();
            if want == slot.shown {
                continue;
            }
            self.serial += 1;
            slot.serial = self.serial;
            slot.shown = want;
            slot.settled = false;
            if want {
                slot.present = true;
                if reduced {
                    slot.settled = true;
                } else {
                    let (key, serial) = (e.key, self.serial);
                    tasks.push(Task::perform(
                        common::sleep(Duration::from_millis(
                            haiiro_iced::tokens::PIXELATE_MS + 60 * 4 + 40,
                        )),
                        move |_| Message::Settled(key, serial),
                    ));
                }
            } else if reduced {
                slot.present = false;
            }
        }
        tasks.push(self.fetch_for_new(ctx));
        Task::batch(tasks)
    }

    /// Data a widget that just came in needs at once.
    fn fetch_for_new(&mut self, ctx: &Ctx) -> Task<Message> {
        let mut t = Vec::new();
        if self.shown("claudeBrief") && !self.claude.brief.loaded {
            t.push(Task::done(Message::Claude(claude::Msg::Load)));
        }
        if self.shown("claudeSettings") && self.claude.flat.is_empty() {
            self.claude.reload_flat();
        }
        if self.shown("claudeClipboard") {
            use crate::services::{Handle, clipboard::Clipboard};
            if Handle::<Clipboard>::is_running() {
                t.push(Task::done(Message::ClipState(Handle::<Clipboard>::get().state())));
            }
        }
        if self.any(&["weather", "sky", "narrator", "clock"])
            && self.data.weather.is_none()
            && weather_on(ctx)
        {
            t.push(Task::done(Message::FetchWeather));
        }
        if self.shown("repos") && self.data.repos.is_none() && !self.data.repos_loading {
            t.push(Task::done(Message::FetchRepos));
        }
        if self.shown("updates") && self.data.updates.is_none() && !self.data.updates_checking {
            t.push(Task::done(Message::CheckUpdates));
        }
        if self.shown("power") && self.data.profiles.is_none() {
            t.push(Task::perform(sources::profiles(), Message::Profiles));
        }
        Task::batch(t)
    }

    fn save(&mut self) -> Task<Message> {
        // like DesktopWidgets.save: gathered for 400 ms, then written once
        self.save_serial += 1;
        let serial = self.save_serial;
        Task::perform(common::sleep(Duration::from_millis(400)), move |_| {
            Message::SaveState(serial)
        })
    }

    fn z(&self, key: &str) -> i64 {
        self.raised.get(key).copied().unwrap_or_else(|| self.saved.z(key))
    }

    fn top_z(&self) -> i64 {
        self.raised.values().copied().fold(self.saved.top_z(), i64::max)
    }

    fn laps(ctx: &Ctx) -> sources::Laps {
        sources::Laps::from(&ctx.config)
    }

    fn pomodoro_left(&self, ctx: &Ctx) -> i64 {
        self.data
            .pomodoro
            .left(Self::laps(ctx), self.now.ms / 1000, self.data.paused_left)
    }

    fn write_pomodoro(&mut self) {
        self.data.pomodoro.write_into(&mut self.data.states);
        let text = serde_json::to_string_pretty(&self.data.states).unwrap_or_default();
        if let Err(e) = sources::write_file(&sources::states_file(), &text) {
            tracing::warn!("widgets: states.json: {e}");
        }
    }

    fn write_todo(&self) {
        if let Err(e) = sources::write_file(&sources::todo_file(), &sources::todo_text(&self.data.todo)) {
            tracing::warn!("widgets: todo.json: {e}");
        }
    }

    /// The outputs that get a layer: every output with a picture, and the widgets' outputs.
    fn outputs(&self, ctx: &Ctx) -> Vec<Option<String>> {
        if ctx.outputs.is_empty() {
            return vec![None];
        }
        let one = state::widget_output(&ctx.config, ctx.outputs.iter());
        ctx.outputs
            .iter()
            .filter(|o| wallpaper::path_for(&ctx.config, o).is_some() || one.as_ref().is_none_or(|w| w == *o))
            .cloned()
            .map(Some)
            .collect()
    }

    fn widgets_on(&self, output: Option<&str>, ctx: &Ctx) -> bool {
        match (state::widget_output(&ctx.config, ctx.outputs.iter()), output) {
            (None, _) | (_, None) => true,
            (Some(w), Some(o)) => w == o,
        }
    }

    /// Asks for the pictures the outputs need; tells hecate about the blobs when that changes.
    fn sync_walls(&mut self, ctx: &Ctx) -> Task<Message> {
        let mut tasks = Vec::new();
        let dither = ctx.config.background.dither;
        let mut seen = BTreeSet::new();
        for (name, out) in &ctx.compositor.outputs {
            let Some(path) = (self.enabled)
                .then(|| wallpaper::path_for(&ctx.config, name))
                .flatten()
            else {
                continue;
            };
            seen.insert(name.clone());
            let Some(l) = out.logical.as_ref() else {
                continue;
            };
            let size = (
                (l.width as f64 * l.scale).ceil() as u32,
                (l.height as f64 * l.scale).ceil() as u32,
            );
            // what to load: the dithered copy once it is made, else the picture itself
            let source = if dither {
                match self.dithered.get(&(path.clone(), size)) {
                    Some(Ok(file)) => file.clone(),
                    Some(Err(_)) => path.clone(),
                    None => {
                        self.dithered.insert((path.clone(), size), Err("making".into()));
                        let p = path.clone();
                        tasks.push(Task::perform(
                            wallpaper::dither(p.clone(), size.0, size.1),
                            move |r| Message::Dithered(p.clone(), size, r),
                        ));
                        continue;
                    }
                }
            } else {
                path.clone()
            };
            let wall = self.walls.entry(name.clone()).or_default();
            if wall.path == source && wall.size == size {
                continue;
            }
            // the old picture stays until the new one is there
            wall.path = source.clone();
            wall.size = size;
            wall.loading = true;
            let exact = dither && source != path;
            let output = name.clone();
            tasks.push(Task::perform(
                async move {
                    if exact {
                        art::load(source, size.0, size.1, true).await
                    } else {
                        art::picture(source, size.0, size.1).await
                    }
                },
                move |h| Message::Wallpaper(output.clone(), size, h),
            ));
        }
        self.walls.retain(|o, _| seen.contains(o));
        // blobs off once every output shows its picture
        let covered = self.enabled
            && !ctx.compositor.outputs.is_empty()
            && ctx
                .compositor
                .outputs
                .keys()
                .all(|o| self.walls.get(o).is_some_and(|w| w.handle.is_some()));
        let still = ctx.config.motion.reduced;
        if self.enabled && self.told != Some((!covered, still)) {
            self.told = Some((!covered, still));
            tasks.push(Task::perform(wallpaper::tell_compositor(!covered, still), |_| {
                Message::Nothing
            }));
        }
        Task::batch(tasks)
    }

    fn files(&self) -> Vec<PathBuf> {
        let mut paths = vec![state::state_file()];
        if self.shown("todo") {
            paths.push(sources::todo_file());
        }
        if self.shown("timer") {
            paths.push(sources::states_file());
        }
        if self.any(&["countdown", "narrator", "clock"]) {
            paths.push(sources::next_event_file());
        }
        if self.shown("note") {
            paths.push(sources::note_file());
        }
        paths
    }

    fn file_changed(&mut self, c: files::Changed, ctx: &Ctx) -> Task<Message> {
        let text = c.text.unwrap_or_default();
        if c.path == state::state_file() {
            self.saved = Saved::parse(&text);
            self.loaded = true;
            return self.sync(ctx);
        }
        if c.path == sources::todo_file() {
            self.data.todo = sources::parse_todo(&text);
        } else if c.path == sources::states_file() {
            self.data.states = serde_json::from_str(&text).unwrap_or_else(|_| serde_json::json!({}));
            let p = Pomodoro::parse(&self.data.states);
            if p != self.data.pomodoro {
                // another shell started or paused it: show the whole lap unless it says more
                if !p.running && self.data.pomodoro.running {
                    self.data.paused_left = Some(self.pomodoro_left(ctx));
                }
                self.data.pomodoro = p;
            }
        } else if c.path == sources::next_event_file() {
            self.data.next_event = sources::parse_next_event(&text);
        } else if c.path == sources::note_file() {
            // what is being typed wins over the file
            if self.editing != Some(Field::Note) {
                self.data.note = text;
            }
            self.data.note_loaded = true;
        }
        Task::none()
    }
}

pub(crate) fn weather_on(ctx: &Ctx) -> bool {
    ctx.config.bar.weather.enable && !ctx.config.bar.weather.city.trim().is_empty()
}

/// Whether the widget `key` may show now: while the session is locked only the clock does
/// (QML's `WidgetsLoader.qml`: `!GlobalStates.screenLocked || key === "clock"`).
fn shows_now(key: &str, ctx: &Ctx) -> bool {
    !ctx.locking || key == "clock"
}

impl Panel for Widgets {
    type Message = Message;

    fn name(&self) -> &'static str {
        "background"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        if !self.enabled {
            return Vec::new();
        }
        let keyboard = if self.editing.is_some() || self.hover_field {
            KeyboardInteractivity::OnDemand
        } else {
            KeyboardInteractivity::None
        };
        let spec = common::fullscreen(Layer::Bottom, keyboard, 0);
        self.outputs(ctx)
            .into_iter()
            .map(|o| {
                let on = match o {
                    Some(name) => On::Named(name),
                    None => On::Each,
                };
                Surface::layer("desk", on, spec.clone())
            })
            .collect()
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let output = surface.output.clone();
        let wall: Element<'a, Message> = match output.as_ref().and_then(|o| self.walls.get(o)) {
            Some(Wall { handle: Some(h), .. }) => image(h.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(iced::ContentFit::Cover)
                .filter_method(iced::widget::image::FilterMethod::Nearest)
                .into(),
            // Fill: `stack!` takes its size from its first child, and a bare `Space` shrinks
            // to nothing, which laid the desk out 0x0 over the blobs (N16 bug 1).
            _ => Space::new().width(Length::Fill).height(Length::Fill).into(),
        };
        if !self.widgets_on(output.as_deref(), ctx) {
            return wall;
        }
        let v = views::V {
            w: self,
            ctx,
            now: self.now,
        };
        let reduced = common::reduced_motion(ctx);
        let items: Vec<Item<'a, Message>> = CATALOG
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let slot = self.slots.get(e.key).copied().unwrap_or_default();
                if !slot.present || !shows_now(e.key, ctx) {
                    return Item {
                        content: Space::new().into(),
                        place: state::Place::At(0., 0.),
                        z: 0,
                        grab: Grab::No,
                        clearing: false,
                    };
                }
                let form = self.form(e.key, ctx);
                let free = form == Form::Free;
                let shared = free && slot.settled && slot.shown;
                let body =
                    views::view(&v, e.key, free, free && !shared).unwrap_or_else(|| Space::new().into());
                let content = haiiro_iced::Pixelate::new(body, slot.shown)
                    .index(i % 4)
                    .reduced_motion(reduced)
                    .on_closed(Message::Gone(e.key));
                let grab = if !slot.shown {
                    Grab::No
                } else if e.key == "clock" {
                    Grab::All
                } else if free {
                    Grab::Top(free_handle())
                } else {
                    Grab::Top(WINDOW_HANDLE)
                };
                // dropped places are kept in the screen's units, whatever the text size
                let place = match self.saved.place(e.key, form) {
                    state::Place::At(x, y) => {
                        use haiiro_iced::access::px;
                        state::Place::At(px(x), px(y))
                    }
                    board => board,
                };
                Item {
                    content: content.into(),
                    place,
                    z: self.z(e.key),
                    grab,
                    clearing: shared,
                }
            })
            .collect();
        let out = output.clone();
        let mut d = Desk::new(items, Message::Drop, Message::Raise)
            .tight(haiiro_iced::access::scale() != 1.)
            .on_menu(move |w, p| Message::OpenMenu(out.clone(), w, p));
        if let Some(m) = self.menu.as_ref().filter(|m| m.output == output && !ctx.locking) {
            d = d.menu(m.at, views::menu(&v, m), Message::CloseMenu);
        }
        stack![wall, d].into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        let task = match message {
            Message::File(c) => self.file_changed(c, ctx),
            Message::Drop(i, x, y) => {
                let key = CATALOG[i].key;
                let z = self.z(key);
                let k = haiiro_iced::access::scale();
                self.saved.set_pos(key, x * k, y * k, z);
                self.save()
            }
            Message::Raise(i) => {
                // like the QML desk: on top for the session at once, saved with the drop
                self.menu = None;
                let key = CATALOG[i].key;
                let top = self.top_z();
                if self.z(key) < top || top == 0 {
                    self.raised.insert(key, top + 1);
                }
                Task::none()
            }
            Message::OpenMenu(output, widget, at) => {
                // a widget's menu only when it has another form to show
                if let Some(i) = widget
                    && self.form(CATALOG[i].key, ctx) == Form::Window
                    && !CATALOG[i].free
                {
                    self.menu = None;
                    return Task::none();
                }
                self.menu = Some(Menu { output, at, widget });
                Task::none()
            }
            Message::CloseMenu => {
                self.menu = None;
                Task::none()
            }
            Message::Toggle(key) => {
                let on = self.saved.is_enabled(key, self.style(ctx), Self::claude(ctx));
                self.saved.set_enabled(key, !on);
                Task::batch([self.sync(ctx), self.save()])
            }
            Message::SetForm(key, form) => {
                self.menu = None;
                self.saved.set_form(key, form, self.style(ctx));
                if let Some(s) = self.slots.get_mut(key) {
                    s.settled = common::reduced_motion(ctx);
                }
                let serial = self.slots.get(key).map(|s| s.serial).unwrap_or(0);
                Task::batch([
                    self.save(),
                    Task::perform(common::sleep(Duration::from_millis(50)), move |_| {
                        Message::Settled(key, serial)
                    }),
                ])
            }
            Message::Settled(key, serial) => {
                if let Some(s) = self.slots.get_mut(key)
                    && s.serial == serial
                    && s.shown
                {
                    s.settled = true;
                }
                Task::none()
            }
            Message::Gone(key) => {
                if let Some(s) = self.slots.get_mut(key)
                    && !s.shown
                {
                    s.present = false;
                }
                Task::none()
            }
            Message::SaveState(serial) => {
                if serial != self.save_serial {
                    return Task::none();
                }
                if let Err(e) = sources::write_file(&state::state_file(), &self.saved.to_text()) {
                    tracing::warn!("widgets: {e}");
                }
                Task::none()
            }
            Message::Tick => self.tick(ctx),
            Message::Machine(m) => {
                self.data.machine = m;
                Task::none()
            }
            Message::Sample(r) => {
                let d = &mut self.data;
                let r = *r;
                (d.cpu, d.mem, d.gpu, d.iface, d.rx, d.tx) = (r.cpu, r.mem, r.gpu, r.iface, r.rx, r.tx);
                (d.rx_hist, d.tx_hist) = (r.rx_hist, r.tx_hist);
                if r.disks.is_some() {
                    d.disks = r.disks;
                }
                Task::none()
            }
            Message::FetchWeather => {
                let w = &ctx.config.bar.weather;
                Task::perform(
                    sources::weather(w.city.clone(), None, w.use_uscs),
                    Message::Weather,
                )
            }
            Message::Weather(w) => {
                if w.is_some() {
                    self.data.weather = w;
                }
                Task::none()
            }
            Message::FetchRepos => {
                self.data.repos_loading = true;
                let now = self.now.ms;
                let fetch =
                    ctx.config.repos.fetch && self.data.last_fetch.is_none_or(|t| now - t >= 30 * 60 * 1000);
                if fetch {
                    self.data.last_fetch = Some(now);
                }
                Task::perform(
                    sources::repos(sources::repos_dir(&ctx.config), fetch),
                    Message::Repos,
                )
            }
            Message::Repos(r) => {
                self.data.repos = Some(r);
                self.data.repos_loading = false;
                Task::none()
            }
            Message::CheckUpdates => {
                self.data.updates_checking = true;
                Task::perform(sources::check_updates(), Message::Updates)
            }
            Message::Updates(u) => {
                self.data.updates = Some(u);
                self.data.updates_checking = false;
                Task::none()
            }
            Message::Profiles(p) => {
                self.data.profiles = p;
                Task::none()
            }
            Message::RefreshProfiles => Task::perform(sources::profiles(), Message::Profiles),
            Message::SetProfile(p) => Task::perform(sources::set_profile(p), Message::Profiles),
            Message::UPower(s) => {
                self.data.upower = Some(s);
                Task::none()
            }
            Message::Mpris(s) => {
                let url = s.active().map(|p| p.track.art_url.clone()).unwrap_or_default();
                self.data.mpris = Some(s);
                if !url.is_empty() && !self.data.art.contains_key(&url) {
                    if self.data.art.len() > 16 {
                        self.data.art.clear();
                    }
                    self.data.art.insert(url.clone(), None);
                    return Task::perform(art::load(url.clone(), 112, 112, false), move |h| {
                        Message::Art(url.clone(), h)
                    });
                }
                Task::none()
            }
            Message::Claude(claude::Msg::Write(which)) => {
                let task = self.written_from(which);
                self.update(Message::Claude(task), ctx)
            }
            Message::Claude(m) => {
                if matches!(m, claude::Msg::Prompt(_)) {
                    self.editing = Some(Field::Prompt);
                }
                let on = Self::claude(ctx);
                self.claude.update(m, on, time::now_ms()).map(Message::Claude)
            }
            Message::Apple(m) => self.apple.update(m, time::now_ms()).map(Message::Apple),
            Message::Photos(m) => self.photos.update(m, ctx).map(Message::Photos),
            Message::AppleTick => self
                .apple
                .update(apple::Msg::Tick, time::now_ms())
                .map(Message::Apple),
            Message::Notifs(n) => {
                self.data.notifications = Some(n);
                Task::none()
            }
            Message::ClearDigest(ids) => {
                services::hub::Handle::<crate::services::notifications::Notifications>::get()
                    .send(crate::services::notifications::Command::Discard(ids.clone()));
                self.claude
                    .update(claude::Msg::ClearRest(ids), true, 0)
                    .map(Message::Claude)
            }
            Message::CopyText(t) => {
                common::copy_text(&t);
                Task::none()
            }
            Message::ClipState(state) => {
                let newest = claude::newest(&state);
                let id = newest.map(|e| e.id);
                if id == self.claude.clip_id {
                    return Task::none();
                }
                self.claude.clip_id = id;
                match newest {
                    Some(e) => Task::perform(claude::clip_read(e.clone()), |e| {
                        Message::Claude(claude::Msg::ClipEntry(e))
                    }),
                    None => Task::done(Message::Claude(claude::Msg::ClipEntry(None))),
                }
            }
            Message::Transport(c) => {
                services::hub::Handle::<mpris::Mpris>::get().send(c);
                Task::none()
            }
            Message::Art(url, h) => {
                self.data.art.insert(url, h);
                Task::none()
            }
            Message::Wallpaper(output, size, h) => {
                if let Some(w) = self.walls.get_mut(&output)
                    && w.size == size
                {
                    w.loading = false;
                    if h.is_some() {
                        w.handle = h;
                    } else {
                        tracing::warn!("widgets: could not load the wallpaper {}", w.path);
                    }
                }
                self.sync_walls(ctx)
            }
            Message::Dithered(path, size, r) => {
                if let Err(e) = &r {
                    tracing::warn!("widgets: could not dither {path}: {e}");
                }
                self.dithered.insert((path, size), r);
                self.sync_walls(ctx)
            }
            Message::TodoToggle(i, words) => {
                if let Some(t) = self.data.todo.get_mut(i).filter(|t| t.content == words) {
                    t.done = !t.done;
                    self.write_todo();
                }
                Task::none()
            }
            Message::TodoDelete(i, words) => {
                if self.data.todo.get(i).is_some_and(|t| t.content == words) {
                    self.data.todo.remove(i);
                    self.write_todo();
                }
                Task::none()
            }
            Message::TodoInput(s) => {
                self.todo_input = s;
                self.editing = Some(Field::Todo);
                Task::none()
            }
            Message::TodoSubmit => {
                let t = self.todo_input.trim().to_owned();
                if !t.is_empty() {
                    self.data.todo.push(Todo {
                        content: t,
                        done: false,
                    });
                    self.write_todo();
                }
                self.todo_input.clear();
                Task::none()
            }
            Message::PomodoroToggle => {
                let left = self.pomodoro_left(ctx);
                let now = self.now.ms / 1000;
                if self.data.pomodoro.running {
                    self.data.paused_left = Some(left);
                }
                self.data.pomodoro.toggle(Self::laps(ctx), now, left);
                self.write_pomodoro();
                Task::none()
            }
            Message::PomodoroReset => {
                self.data.pomodoro.reset(self.now.ms / 1000);
                self.data.paused_left = None;
                self.write_pomodoro();
                Task::none()
            }
            Message::NoteInput(s) => {
                self.data.note = s;
                self.editing = Some(Field::Note);
                self.note_serial += 1;
                let serial = self.note_serial;
                Task::perform(common::sleep(Duration::from_millis(600)), move |_| {
                    Message::NoteSave(serial)
                })
            }
            Message::NoteSave(serial) => {
                if serial == self.note_serial && self.data.note_loaded {
                    self.save_note();
                }
                Task::none()
            }
            Message::OpenRepo(path) => {
                sources::open_terminal(&ctx.config.apps.terminal, &path);
                Task::none()
            }
            Message::OpenUpdater => {
                let _ = std::process::Command::new("hecate-shell")
                    .args(["msg", "cakeosUpdater", "open"])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                Task::none()
            }
            Message::HoverField(on) => {
                self.hover_field = on;
                Task::none()
            }
            Message::Edit(field) => {
                if self.editing == Some(Field::Note) && field != Some(Field::Note) {
                    self.save_note();
                }
                self.editing = field;
                Task::none()
            }
            Message::Escape => {
                if self.editing == Some(Field::Todo) {
                    self.todo_input.clear();
                }
                if self.editing == Some(Field::Note) {
                    self.save_note();
                }
                self.editing = None;
                self.menu = None;
                iced::widget::operation::focus(iced::widget::Id::new("widgets-none"))
            }
            Message::Nothing => Task::none(),
        };
        Task::batch([task, self.sync_walls(ctx)])
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(on) => {
                self.enabled = *on;
                if !on {
                    if self.editing == Some(Field::Note) {
                        self.save_note();
                    }
                    self.menu = None;
                    self.editing = None;
                    self.told = None;
                    self.walls.clear();
                    self.slots.clear();
                    return Task::none();
                }
                self.now = Local::now();
                Task::batch([
                    self.sync(ctx),
                    self.sync_walls(ctx),
                    Task::perform(sources::machine(), Message::Machine),
                ])
            }
            Event::Config | Event::Outputs | Event::Compositor(_) => {
                Task::batch([self.sync(ctx), self.sync_walls(ctx)])
            }
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if !self.enabled {
            return Subscription::none();
        }
        let mut subs = vec![
            Subscription::run_with(self.files(), |paths| files::watch(paths.clone())).map(Message::File),
        ];
        // seconds while something shows them, else whole minutes
        let seconds = self.shown("vgaClock")
            || (self.shown("timer") && self.data.pomodoro.running)
            || (self.shown("nowPlaying") && self.playing());
        let every = if seconds { 1 } else { 60 };
        subs.push(Subscription::run_with(every, |s| ticks(*s)).map(|_| Message::Tick));
        if self.any(&["meters", "network", "disks"]) {
            // a reading only when what they draw changes: every message redraws the desk
            let probe = sampler::Probe {
                ms: ctx.config.resources.update_interval.max(500) as u64,
                meters: self.shown("meters"),
                network: self.shown("network"),
                disks: self.shown("disks"),
            };
            subs.push(Subscription::run_with(probe, sampler::run).map(|r| Message::Sample(Box::new(r))));
        }
        if self.any(&["weather", "sky", "narrator", "clock"]) && weather_on(ctx) {
            let min = ctx.config.bar.weather.fetch_interval.max(1) as u64;
            subs.push(iced::time::every(Duration::from_secs(min * 60)).map(|_| Message::FetchWeather));
        }
        if self.shown("repos") {
            // every minute, but a message (and so a redraw) only when a repo changed
            let key = (sources::repos_dir(&ctx.config), ctx.config.repos.fetch);
            subs.push(
                Subscription::run_with(key, |(dir, fetch)| sources::repos_watch(dir.clone(), *fetch))
                    .map(Message::Repos),
            );
        }
        if self.shown("updates") && ctx.config.updates.enable_check {
            let min = ctx.config.updates.check_interval.max(1) as u64;
            subs.push(iced::time::every(Duration::from_secs(min * 60)).map(|_| Message::CheckUpdates));
        }
        if self.any(&["power", "narrator", "clock"]) {
            subs.push(services::watch::<upower::UPower>(ctx).map(Message::UPower));
        }
        if self.shown("power") {
            subs.push(iced::time::every(Duration::from_secs(30)).map(|_| Message::RefreshProfiles));
        }
        if self.shown("nowPlaying") {
            subs.push(services::watch::<mpris::Mpris>(ctx).map(Message::Mpris));
        }
        if self.any(&["claudeSessions", "claudeUsage"]) {
            subs.push(
                services::watch::<crate::services::claude::Bridge>(ctx)
                    .map(|s| Message::Claude(claude::Msg::Bridge(s))),
            );
        }
        if self.any(&["claudeUsage", "claudeSessions"]) {
            subs.push(
                services::watch::<crate::services::claude::Usage>(ctx)
                    .map(|s| Message::Claude(claude::Msg::Usage(s))),
            );
        }
        if self.any(&["claudeDigest", "claudeBrief"]) {
            subs.push(
                services::watch::<crate::services::idle::Idle>(ctx)
                    .map(|s| Message::Claude(claude::Msg::Locked(s.idled.lock))),
            );
        }
        if self.shown("claudeDigest") {
            subs.push(
                services::watch::<crate::services::notifications::Notifications>(ctx).map(Message::Notifs),
            );
        }
        // The clipboard card follows Reliquary's history. The service is only joined once it
        // runs (Reliquary starts it after the lock state is known), never started here.
        if self.shown("claudeClipboard")
            && crate::core::services_may_start(&ctx.compositor)
            && services::hub::Handle::<crate::services::clipboard::Clipboard>::is_running()
        {
            subs.push(services::watch::<crate::services::clipboard::Clipboard>(ctx).map(Message::ClipState));
        }
        if self.shown("applePhotos") {
            subs.push(self.photos.subscription(ctx).map(Message::Photos));
        }
        if self.shown("airpods") {
            subs.push(
                services::watch::<crate::services::apple::AirPods>(ctx)
                    .map(|s| Message::Apple(apple::Msg::AirPods(s))),
            );
        }
        if self.shown("icloudDrive") {
            subs.push(
                services::watch::<crate::services::apple::Drive>(ctx)
                    .map(|s| Message::Apple(apple::Msg::Drive(s))),
            );
            let syncing = self.apple.drive.as_ref().is_some_and(|d| d.uploading > 0);
            if syncing {
                subs.push(
                    iced::time::every(Duration::from_millis(500)).map(|_| Message::Apple(apple::Msg::Step)),
                );
            }
        }
        if self.any(&["lyrics", "queue"]) {
            subs.push(
                services::watch::<crate::services::apple::Cider>(ctx)
                    .map(|s| Message::Apple(apple::Msg::Cider(s))),
            );
        }
        if self.shown("lyrics") {
            // a tick only when the picture moves (a line, a character of it, a second)
            if let Some(c) = &self.apple.cider
                && c.open
            {
                subs.push(
                    Subscription::run_with(apple::Timing(c.clone()), apple::timing_ticks)
                        .map(|_| Message::AppleTick),
                );
            }
            if self.apple.lyrics_missing() && !self.apple.gone {
                subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::AppleTick));
            }
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.enabled {
            iced::event::listen_with(escape)
        } else {
            Subscription::none()
        }
    }
}

fn escape(event: iced::Event, _: iced::event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) => Some(Message::Escape),
        _ => None,
    }
}

/// A tick every `secs` seconds, on the second (or minute) boundary.
fn ticks(secs: u64) -> impl futures::Stream<Item = ()> {
    iced::stream::channel(1, async move |mut out: futures::channel::mpsc::Sender<()>| {
        use futures::SinkExt;
        loop {
            let ms = time::now_ms() as u64;
            let period = secs * 1000;
            let wait = period - ms % period + 5;
            tokio::time::sleep(Duration::from_millis(wait)).await;
            if out.send(()).await.is_err() {
                return;
            }
        }
    })
}

impl Widgets {
    /// What the brief sends: now, the weather, the next event, repos that need you, updates.
    pub fn brief_lines(&self) -> Vec<String> {
        let d = &self.data;
        let now = format!("{} {}", self.now.weekday_name(), self.now.hhmm(false));
        let event = d.next_event.as_ref().map(|e| {
            let t = Local::at(e.start);
            (
                e.title.as_str(),
                format!("{} {}", &t.weekday_name()[..3], t.hhmm(false)),
            )
        });
        claude::brief_context(
            &now,
            d.weather.as_ref().map(|w| (w.description.as_str(), w.temp)),
            event.as_ref().map(|(a, b)| (*a, b.as_str())),
            d.repos.as_deref().unwrap_or(&[]),
            d.updates.as_ref(),
        )
    }

    /// What the updates widget sends: the commits that wait.
    pub fn notes_lines(&self) -> Vec<String> {
        self.commits()
            .iter()
            .map(|c| format!("{} {}", c.sha.chars().take(7).collect::<String>(), c.subject))
            .collect()
    }

    /// The commits the updates widget lists.
    pub fn commits(&self) -> &[sources::Commit] {
        match &self.data.updates {
            Some(sources::Updates::CakeOs { commits, .. }) => &commits[..commits.len().min(30)],
            _ => &[],
        }
    }

    /// The notifications that came in while the screen was locked.
    pub fn missed(&self) -> Vec<&crate::services::notifications::Notification> {
        let all = self.data.notifications.as_ref();
        self.claude.missed(all.map_or(&[], |n| n.list.as_slice()))
    }

    /// The task a button asks for, with what there is to send now.
    fn written_from(&self, task: claude::Source) -> claude::Msg {
        match task {
            claude::Source::Brief => claude::Msg::Generate(self.brief_lines()),
            claude::Source::Notes => claude::Msg::Notes(self.notes_lines().join("\n")),
            claude::Source::Digest => claude::Msg::Digest(claude::digest_input(&self.missed())),
        }
    }

    /// A minute passed: write the brief again when it is due and nobody is away.
    fn claude_tick(&mut self, ctx: &Ctx) -> Task<Message> {
        let b = &self.claude.brief;
        let due = b.scheduled && !b.run.running && b.loaded && time::now_ms() >= b.next_at();
        if due && !self.claude.locked && Self::claude(ctx) {
            let lines = self.brief_lines();
            return self
                .claude
                .update(claude::Msg::Generate(lines), true, time::now_ms())
                .map(Message::Claude);
        }
        Task::none()
    }

    fn playing(&self) -> bool {
        self.data
            .mpris
            .as_ref()
            .and_then(|m| m.active())
            .is_some_and(|p| p.is_playing())
    }

    fn tick(&mut self, ctx: &Ctx) -> Task<Message> {
        let before = self.now;
        self.now = Local::now();
        let mut tasks = Vec::new();
        // the pomodoro's lap runs out: switch, tell, and write it for the other shell. A
        // second's grace lets the QML TimerService (if it runs) switch first.
        let laps = Self::laps(ctx);
        let now = self.now.ms / 1000;
        let p = self.data.pomodoro;
        if p.running && now > p.start + p.lap(laps) {
            let fresh = Pomodoro::parse(&sources::read_states());
            if fresh == p {
                let mut next = p;
                if let Some(words) = next.advance(laps, now) {
                    self.data.pomodoro = next;
                    self.write_pomodoro();
                    if ctx.config.sounds.pomodoro {
                        services::sounds::play("alarm-clock-elapsed", &ctx.config);
                    }
                    tasks.push(Task::perform(
                        async move {
                            let _ = services::notify::send("Shell", "Pomodoro", &words, false, false).await;
                        },
                        |_| Message::Nothing,
                    ));
                }
            } else {
                self.data.pomodoro = fresh;
            }
        }
        if before.hour != self.now.hour {
            tasks.push(Task::perform(sources::machine(), Message::Machine));
        }
        // on the desk's own tick: a timer of its own would redraw the desk a second time a minute
        if self.shown("claudeBrief") && before.minute != self.now.minute {
            tasks.push(self.claude_tick(ctx));
        }
        if self.shown("nowPlaying") && self.playing() && self.now.second.is_multiple_of(5) {
            services::hub::Handle::<mpris::Mpris>::get().send(mpris::Command::RefreshPositions);
        }
        Task::batch(tasks)
    }

    fn save_note(&mut self) {
        if !self.data.note_loaded {
            return;
        }
        self.note_serial += 1;
        if let Err(e) = sources::write_file(&sources::note_file(), &self.data.note) {
            tracing::warn!("widgets: note: {e}");
        }
    }
}

#[cfg(test)]
mod lock_tests {
    use std::sync::Arc;

    use super::{CATALOG, shows_now};
    use crate::config::Config;
    use crate::core::panel::Ctx;

    /// R4 #4: nothing but the clock is drawn under the lock screen.
    #[test]
    fn while_locked_only_the_clock_shows() {
        let mut ctx = Ctx::new(Arc::new(Config::default()));
        assert!(CATALOG.iter().all(|e| shows_now(e.key, &ctx)));
        ctx.locking = true;
        let shown: Vec<&str> = CATALOG
            .iter()
            .map(|e| e.key)
            .filter(|k| shows_now(k, &ctx))
            .collect();
        assert_eq!(shown, ["clock"]);
    }
}

#[cfg(test)]
mod tests;
