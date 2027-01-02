//! `settings`: the dashboard (Mod+Esc), `modules/ii/settings` of the QML shell. One full-screen
//! panel on the focused output, a heavy veil over the blobs, and the home and settings pages
//! with the nav at the bottom. The settings page is a `grep` prompt, the `ls` rail of pages
//! and the open page as `cat <page>.toml`.
//!
//! Every row writes the same key as the QML page did: `key:` rows to the shell's config file
//! (the QML shell sees the change through its watch), `hecateKey:` rows to
//! `~/.config/hecate/shell.json` and `shell.toml`, and the calendar accounts to
//! `calendars.toml`. See [`model`] for the pages, [`items`] for what they show now.
//!
//! Keys, as in the QML: ↑ ↓ move, → or Enter goes into a page, ← or Esc comes back to the
//! rail, Tab swaps home and settings, typing anywhere searches.

pub(crate) mod about;
pub mod accessibility;
mod bluetooth;
pub(crate) mod calendars;
pub mod defaults;
mod gamepad;
mod hecate;
mod home;
mod items;
pub mod keybinds;
// `keyboard` in this module is iced's
#[path = "keyboard.rs"]
pub mod keyboard_page;
pub mod model;
pub mod network;
pub mod notifications;
pub(crate) mod orrery;
pub mod pointer;
pub mod power;
pub mod privacy;
pub mod region;
mod search;
mod shortcuts;
pub mod slot;
pub mod sound;
pub(crate) mod source;
pub mod startup;
pub mod terminal;
pub mod user;
mod view;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use haiiro_iced::iced;
use iced::keyboard::{self, Key, key::Named};
use iced::{Element, Subscription, Task, event};
use serde_json::{Value, json};

use crate::config::Config;
use crate::core::arm::Held;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::panels::windows;
use items::{Control, Field, Op, Setting};
use model::{Act, Body, Page};
use network::{LeyMsg, LeyPage, Outcome};
use slot::{Keyed, SlotId, SlotMsg, Slots, Use};

pub use items::fmt_num;

/// The one text field of the page being edited, and the grep prompt.
pub const EDIT_ID: &str = "settings-edit";
pub const GREP_ID: &str = "settings-grep";
/// No widget has this id, so focusing it takes the focus from whatever has it.
const NO_FIELD: &str = "settings-none";
pub const PAGE_SCROLL: &str = "settings-page";
/// The home page, where it scrolls (a small screen).
pub const HOME_SCROLL: &str = "settings-home";

/// Scrolls the page by `y`.
fn scroll_page(y: f32) -> Task<Message> {
    iced::widget::operation::scroll_by(
        iced::widget::Id::new(PAGE_SCROLL),
        iced::widget::scrollable::AbsoluteOffset { x: 0., y },
    )
}
pub const RAIL_SCROLL: &str = "settings-rail";

/// What [`Settings::stroke`] says of a key that no keyboard sent.
const NO_STROKE: (keyboard::key::Physical, bool) = (
    keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
    false,
);

/// Where the keys go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Zone {
    #[default]
    Rail,
    Page,
    Search,
}

/// Which sign-in form is open on the calendars page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormKind {
    Icloud,
    Caldav,
    Ics,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    pub kind: FormKind,
    /// The account being signed in again, or empty.
    pub editing: String,
    pub name: String,
    pub url: String,
    pub user: String,
    pub password: String,
    pub error: String,
    pub busy: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// The icons of the pinned apps.
    Pins(windows::Message),
    Key(Key, keyboard::Modifiers, bool),
    /// A key went down: a [`Message::Key`], unless it is a held D.
    KeyDown(Key, keyboard::Modifiers, bool, keyboard::key::Physical, bool),
    KeyUp(keyboard::key::Physical),
    Close,
    Closed,
    Go(bool),
    Select(String),
    Query(String),
    Hit(usize),
    HoverHit(usize),
    /// A control of a row was used with the mouse.
    Toggle(String),
    Pick(String, usize),
    Step(String, u8, i32),
    /// "hear it" beside a sound.
    Hear(String),
    Press(String, usize),
    Input(String, String),
    Commit(String),
    /// A button outside the ↑ ↓ walk.
    Action(Op),
    OpenPanel(&'static str),
    /// A page of the settings, from a tile.
    Open(&'static str),
    FlipTodo(usize, home::TodoItem),
    Tick,
    /// The home's weather, fetched as the widgets fetch theirs.
    Weather(Option<crate::panels::widgets::sources::Weather>),
    Mpris(Arc<crate::services::mpris::State>),
    Notifications(Arc<crate::services::notifications::State>),
    Scrolled(f32, f32),
    Loaded(Value, Vec<hecate::Display>),
    ReloadDue(u64),
    SystemInfo(about::SystemInfo),
    Cakeos(Option<Value>),
    Account(Result<Option<calendars::Account>, String>, String),
    Form(Result<calendars::Account, String>),
    Rechecked(String, Result<Option<calendars::Account>, String>),
    /// Settings › gamepad: the pads read live, and G1's service.
    Pad(crate::panels::gamepad::menu::evdev::Input),
    PadService(Arc<crate::services::gamepad::State>),
    /// Settings › shortcuts: Crossroads' list, and the answer to a change.
    Shortcuts(Result<Vec<shortcuts::App>, String>),
    ShortcutSet(Result<String, String>),
    /// Ley: Settings › network and bluetooth (and the pad, on every page).
    Ley(LeyMsg),
    /// Settings › displays (Orrery).
    Orrery(orrery::Msg),
    /// A page that lives in its own module.
    Slot(SlotMsg),
    Nothing,
}

pub struct Settings {
    pub open: bool,
    mapped: bool,
    /// 0 home, 1 settings; kept across openings.
    pub home: bool,
    pub page: String,
    pub zone: Zone,
    /// The width a page's columns get ([`view::page_width`]), for finding a row on it.
    page_width: f32,
    /// The id of the row under the cursor, on the page.
    pub cursor: String,
    /// Which button of a row of buttons.
    pub sub: usize,
    pub query: String,
    pub hit: usize,
    /// The text field being edited: the row's id and what is in it.
    pub edit: Option<(String, String)>,
    cfg_arc: Arc<Config>,
    cfg: Value,
    shadow: BTreeMap<String, Value>,
    /// The file the rows write.
    config_path: PathBuf,
    pub hecate: hecate::Settings,
    pub displays: Vec<hecate::Display>,
    reload_gen: u64,
    pub accounts: Vec<calendars::Account>,
    pub cal_status: BTreeMap<String, Value>,
    pub form: Option<Form>,
    pub info: about::SystemInfo,
    /// The facts, and CakeOS's update check, are being asked for.
    info_out: bool,
    cakeos_out: bool,
    pub cakeos: Option<Value>,
    pub cakeos_installed: bool,
    pub race: String,
    pub klass: String,
    outputs: Vec<String>,
    pub is_hecate: bool,
    /// The slot that was on screen when last looked (see [`Settings::slot_follow`]).
    slot_up: Option<SlotId>,
    started: bool,
    scroll: (f32, f32),
    pub home_data: home::Data,
    /// Settings › gamepad's live state.
    pub pads: gamepad::Pads,
    /// Settings › shortcuts.
    pub clients: shortcuts::Clients,
    /// Ley: Settings › network and bluetooth.
    pub ley: network::Ley,
    /// The keys that are down, for D twice.
    held: Held,
    /// The key being handled and whether it was held already. A pad's or a test's is unidentified.
    stroke: (keyboard::key::Physical, bool),
    /// `y` and Enter on rows only the Nix config can change.
    pub options: source::Options,
    /// Settings › displays.
    pub orrery: orrery::Orrery,
    /// The pages that live in their own modules.
    pub slots: Slots,
    /// The icons of the pinned apps, while the bar's page is up.
    pub pins: windows::List,
    /// Work a slot asked for where there was no task to add it to.
    pending: Vec<Task<Message>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings::new(Arc::new(Config::default()))
    }
}

/// Says that a change was not written. Each failure takes the place of the last one's
/// notification, so trying again doesn't stack them.
fn say_unsaved(why: String) -> Task<Message> {
    static SHOWN: AtomicU32 = AtomicU32::new(0);
    Task::future(async move {
        let sent = crate::services::notify::send_replacing(
            SHOWN.load(Ordering::Relaxed),
            "Shell",
            "Setting not saved",
            &why,
            true,
            false,
        )
        .await;
        match sent {
            Ok(id) => SHOWN.store(id, Ordering::Relaxed),
            Err(e) => tracing::warn!("settings: notification: {e}"),
        }
    })
    .discard()
}

/// Puts the profile in the widgets' state, and leaves the rest of it as it is.
fn write_profile(path: &std::path::Path, race: &str, klass: &str) -> Result<(), String> {
    let words = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let mut st: serde_json::Map<String, Value> = match std::fs::read(path) {
        Ok(text) => serde_json::from_slice(&text).map_err(|e| words(&e))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(words(&e)),
    };
    st.insert("profile".into(), json!({ "race": race, "klass": klass }));
    let text = serde_json::to_string_pretty(&st).map_err(|e| words(&e))?;
    crate::config::replace(path, text.as_bytes()).map_err(|e| words(&e))
}

/// Whether two values say the same: a row writes 80 where the config reads 80.0.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

impl Settings {
    pub fn new(config: Arc<Config>) -> Settings {
        let cfg = serde_json::to_value(&*config).unwrap_or(Value::Null);
        Settings {
            open: false,
            mapped: false,
            home: true,
            page: "general".into(),
            page_width: f32::INFINITY,
            zone: Zone::Rail,
            cursor: String::new(),
            sub: 0,
            query: String::new(),
            hit: 0,
            edit: None,
            cfg_arc: config,
            cfg,
            shadow: BTreeMap::new(),
            config_path: crate::config::path(),
            hecate: hecate::Settings::new(hecate::dir()),
            displays: Vec::new(),
            reload_gen: 0,
            accounts: Vec::new(),
            cal_status: BTreeMap::new(),
            form: None,
            info: about::SystemInfo::default(),
            info_out: false,
            cakeos_out: false,
            cakeos: None,
            cakeos_installed: false,
            race: "human".into(),
            klass: "nix tinkerer".into(),
            outputs: Vec::new(),
            is_hecate: false,
            slot_up: None,
            started: false,
            scroll: (0.0, 600.0),
            home_data: home::Data::default(),
            pads: gamepad::Pads::default(),
            clients: shortcuts::Clients::default(),
            ley: network::Ley::default(),
            held: Held::default(),
            stroke: NO_STROKE,
            options: source::Options::default(),
            orrery: orrery::Orrery::default(),
            slots: Slots::default(),
            pins: windows::List::default(),
            pending: Vec::new(),
        }
    }

    // ── what the config says ─────────────────────────────────────────────────────────

    /// A dotted key of the config, with what was just written over it.
    pub fn get(&self, key: &str) -> Value {
        if let Some(v) = self.shadow.get(key) {
            return v.clone();
        }
        hecate::lookup(&self.cfg, key).cloned().unwrap_or(Value::Null)
    }

    fn sync(&mut self, ctx: &Ctx) {
        if !Arc::ptr_eq(&self.cfg_arc, &ctx.config) {
            self.cfg_arc = ctx.config.clone();
            self.cfg = serde_json::to_value(&*self.cfg_arc).unwrap_or(Value::Null);
            let cfg = &self.cfg;
            self.shadow
                .retain(|k, v| !hecate::lookup(cfg, k).is_some_and(|now| same(now, v)));
        }
        self.outputs = ctx.outputs.iter().cloned().collect();
        self.is_hecate = crate::ipc::compositor::socket().is_some();
        self.page_width = view::page_width(ctx);
    }

    /// Writes one key of the config file. The row shows the value only once the file took it;
    /// else it stays as it was and a notification says why.
    fn write_cfg(&mut self, key: &str, value: Value) {
        let written = crate::config::Store::load(&self.config_path)
            .and_then(|mut store| store.set_exact(key, value.clone()));
        match written {
            Ok(()) => {
                self.shadow.insert(key.to_owned(), value);
            }
            Err(e) => {
                tracing::warn!("config: {key}: {e}");
                self.pending.push(say_unsaved(e.to_string()));
            }
        }
    }

    pub fn aliases(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = self
            .get("launcher.aliases")
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    pub fn monitor_names(&self) -> Vec<String> {
        self.outputs.clone()
    }

    pub fn monitor_shown(&self) -> String {
        let names = self.monitor_names();
        let want = self.get("background.widgets.monitor");
        match want.as_str() {
            Some(w) if names.iter().any(|n| n == w) => w.to_owned(),
            _ => names.first().cloned().unwrap_or_default(),
        }
    }

    fn widgets_state_path() -> std::path::PathBuf {
        calendars::state_dir()
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default()
            .join("desktop-widgets.json")
    }

    fn load_profile(&mut self) {
        let st: Value = std::fs::read_to_string(Self::widgets_state_path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let p = st.get("profile");
        self.race = p
            .and_then(|p| p.get("race"))
            .and_then(Value::as_str)
            .unwrap_or("human")
            .to_owned();
        self.klass = p
            .and_then(|p| p.get("klass"))
            .and_then(Value::as_str)
            .unwrap_or("nix tinkerer")
            .to_owned();
    }

    /// `DesktopWidgets.setProfile`, into the file the widgets keep their state in.
    fn save_profile(&mut self, race: &str, klass: &str) {
        match write_profile(&Self::widgets_state_path(), race, klass) {
            Ok(()) => {
                self.race = race.to_owned();
                self.klass = klass.to_owned();
            }
            Err(e) => self.pending.push(say_unsaved(e)),
        }
    }

    // ── what is open ─────────────────────────────────────────────────────────────────

    pub fn pages(&self) -> Vec<&'static Page> {
        model::pages(self.is_hecate)
    }

    pub fn current_page(&self) -> &'static Page {
        #[cfg(test)]
        if self.page == tests::PROBE.id {
            return &tests::PROBE;
        }
        let pages = self.pages();
        pages
            .iter()
            .find(|p| p.id == self.page)
            .copied()
            .unwrap_or(pages[0])
    }

    pub fn columns(&self) -> Vec<items::Column> {
        self.columns_of(self.current_page())
    }

    /// The rail's quiet text after a page: how many settings it has, or what is worth knowing.
    pub fn meta(&self, page: &Page) -> String {
        if let Body::Slot(id) = page.body
            && let Some(meta) = self.slots.meta(id, self)
        {
            return meta;
        }
        match page.id {
            "calendars" => {
                let mut kinds: Vec<&str> = Vec::new();
                for a in &self.accounts {
                    if !kinds.contains(&a.kind.as_str()) {
                        kinds.push(&a.kind);
                    }
                }
                if kinds.is_empty() {
                    "none".into()
                } else {
                    kinds.join(" · ")
                }
            }
            "recording" => {
                let codec = self.get("screenRecord.codec");
                hecate_memento_model::Codec::from_id(codec.as_str().unwrap_or_default())
                    .unwrap_or(hecate_memento_model::Codec::H264)
                    .label()
                    .to_owned()
            }
            "displays" => {
                let n = if self.orrery.loaded {
                    self.orrery.screens.len()
                } else {
                    self.displays.len()
                };
                if n == 1 {
                    "1 screen".into()
                } else {
                    format!("{n} screens")
                }
            }
            _ if matches!(page.body, Body::Ley(_)) => self.ley.meta(page.id),
            "about" => {
                let b = self.behind();
                if b > 0 { format!("↑{b}") } else { String::new() }
            }
            _ => match search::count(page) {
                0 => String::new(),
                n => n.to_string(),
            },
        }
    }

    pub fn results(&self) -> Vec<search::Hit> {
        if self.query.trim().is_empty() {
            Vec::new()
        } else {
            search::search(&self.query, self.is_hecate, 40)
        }
    }

    /// The rows ↑ ↓ stop on, in order.
    fn walk_ids(&self) -> Vec<String> {
        let cols = self.columns();
        items::walk(&cols)
            .into_iter()
            .filter(|s| s.focusable())
            .map(|s| s.id.clone())
            .collect()
    }

    fn setting(&self, id: &str) -> Option<Setting> {
        let cols = self.columns();
        items::walk(&cols).into_iter().find(|s| s.id == id).cloned()
    }

    // ── opening, closing, moving ─────────────────────────────────────────────────────

    fn start(&mut self, ctx: &Ctx) -> Task<Message> {
        self.sync(ctx);
        if self.started {
            return Task::none();
        }
        self.started = true;
        self.hecate.load();
        self.accounts = calendars::load();
        self.cal_status = calendars::load_status();
        self.load_profile();
        self.cakeos_installed = about::cakeos_updater().is_some();
        let mut tasks = vec![self.fetch_hecate(), self.fetch_info(), self.fetch_cakeos()];
        // an apply the shell died before anyone answered goes back now
        if crate::ipc::compositor::socket().is_some() {
            tasks.push(orrery::recover_task().map(Message::Orrery));
        }
        Task::batch(tasks)
    }

    fn fetch_hecate(&self) -> Task<Message> {
        if self.is_hecate || crate::ipc::compositor::socket().is_some() {
            Task::perform(hecate::fetch_in_runtime(), |(c, d)| Message::Loaded(c, d))
        } else {
            Task::none()
        }
    }

    fn fetch_info(&mut self) -> Task<Message> {
        if std::mem::replace(&mut self.info_out, true) {
            return Task::none();
        }
        Task::perform(
            async {
                crate::services::hub::runtime()
                    .spawn_blocking(about::gather)
                    .await
                    .unwrap_or_default()
            },
            Message::SystemInfo,
        )
    }

    fn fetch_cakeos(&mut self) -> Task<Message> {
        if std::mem::replace(&mut self.cakeos_out, true) {
            return Task::none();
        }
        Task::perform(
            async {
                crate::services::hub::runtime()
                    .spawn_blocking(about::cakeos_status)
                    .await
                    .ok()
                    .flatten()
            },
            Message::Cakeos,
        )
    }

    fn set_open(&mut self, open: bool, ctx: &Ctx) -> Task<Message> {
        if open == self.open {
            return Task::none();
        }
        let start = self.start(ctx);
        self.open = open;
        if !open {
            self.finish_edit(ctx);
            return Task::none();
        }
        self.mapped = true;
        self.zone = Zone::Rail;
        self.query.clear();
        self.edit = None;
        self.accounts = calendars::load();
        self.cal_status = calendars::load_status();
        self.load_profile();
        self.clients.listen = None;
        let displays = if self.page == "displays" && crate::ipc::compositor::socket().is_some() {
            self.orrery.load().map(Message::Orrery)
        } else {
            Task::none()
        };
        let home = if self.home {
            self.home_data.refresh(&self.accounts);
            self.fetch_weather(ctx)
        } else {
            Task::none()
        };
        let slot = if self.home {
            Task::none()
        } else {
            self.slot_came_up(ctx)
        };
        Task::batch([
            start,
            home,
            slot,
            self.fetch_hecate(),
            self.fetch_info(),
            shortcuts::fetch(),
            displays,
        ])
    }

    fn open_page(&mut self, id: &str, ctx: &Ctx) -> Task<Message> {
        let was_open = self.open;
        self.home = false;
        // Settings › network is its first page
        let id = if id == "network" { LeyPage::Wifi.id() } else { id };
        if model::page_by_id(id).is_some() {
            self.page = id.to_owned();
        }
        // opening brings a slot's page up itself
        let t = self.set_open(true, ctx);
        let t = if was_open {
            Task::batch([t, self.slot_came_up(ctx)])
        } else {
            t
        };
        let t = Task::batch([t, self.follow_rail()]);
        self.query.clear();
        // Ley's pages and the keybinds, which the cheat sheet leads to, take the keys straight
        // away: what was asked for is on them
        self.zone = if self.ley_page().is_some() || self.slot_page() == Some(SlotId::Keybinds) {
            Zone::Page
        } else {
            Zone::Rail
        };
        t
    }

    /// The Ley page being shown, if one is.
    pub fn ley_page(&self) -> Option<LeyPage> {
        match self.current_page().body {
            Body::Ley(p) => Some(p),
            _ => None,
        }
    }

    /// The slot of the page being shown, if it is one.
    pub fn slot_page(&self) -> Option<SlotId> {
        match self.current_page().body {
            Body::Slot(id) => Some(id),
            _ => None,
        }
    }

    /// The slot on screen: open, on the settings side, not searching.
    fn slot_shown_now(&self) -> Option<SlotId> {
        if self.open && !self.home && self.zone != Zone::Search {
            self.slot_page()
        } else {
            None
        }
    }

    fn slot_came_up(&mut self, ctx: &Ctx) -> Task<Message> {
        match self.slot_page() {
            Some(id) => self.slot_shown(id, ctx).map(Message::Slot),
            None => Task::none(),
        }
    }

    /// The Ley page on screen: open, on the settings side, not searching.
    fn ley_shown(&self) -> Option<LeyPage> {
        if self.open && !self.home && self.zone != Zone::Search {
            self.ley_page()
        } else {
            None
        }
    }

    /// The Ley page that has the keys.
    fn ley_keys(&self) -> Option<LeyPage> {
        if self.open && !self.home && self.zone == Zone::Page {
            self.ley_page()
        } else {
            None
        }
    }

    /// After every change: Ley knows the pad mode and which of its pages is up.
    fn ley_follow(&mut self, ctx: &Ctx) {
        self.ley.pad_mode = pp::on(ctx);
        if self.ley.terminal != ctx.config.apps.terminal {
            self.ley.terminal = ctx.config.apps.terminal.clone();
        }
        // a Ley field with the keyboard: typed keys don't leave pad mode (part 9)
        pp::set_typing("settings", self.open && self.ley.typing.is_some());
        let shown = self.ley_shown();
        self.ley.shown(shown);
        self.slot_follow(ctx);
    }

    /// Tells the slot that was on screen when it no longer is.
    fn slot_follow(&mut self, ctx: &Ctx) {
        let now = self.slot_shown_now();
        if let Some(was) = std::mem::replace(&mut self.slot_up, now)
            && Some(was) != now
        {
            self.slot_hidden(was, ctx);
        }
        // what waits for a press ends with its page, however the page was left
        self.pad_holders();
        if !(self.open && !self.home && self.zone == Zone::Page && self.page == "shortcuts") {
            self.clients.listen = None;
        }
        let pins = self.open && !self.home && self.page == "bar";
        let task = self.pins.sync(ctx, pins).map(Message::Pins);
        self.pending.push(task);
    }

    fn ley(&mut self, msg: LeyMsg, ctx: &Ctx) -> Task<Message> {
        match msg {
            LeyMsg::Back => self.back_to_rail(ctx),
            LeyMsg::Pad(input) => {
                if let Some(page) = self.ley_keys()
                    && self.ley.keyboard.is_open()
                {
                    return self.ley.update(Some(page), LeyMsg::Pad(input)).map(Message::Ley);
                }
                let cmds = self.ley.pad.input(input, std::time::Instant::now());
                self.pad_cmds(cmds, ctx)
            }
            LeyMsg::PadTick(now) => {
                let cmds = self.ley.pad.tick(now);
                self.pad_cmds(cmds, ctx)
            }
            msg @ (LeyMsg::Net(_)
            | LeyMsg::Ts(_)
            | LeyMsg::Bt(_)
            | LeyMsg::Audio(_)
            | LeyMsg::Secrets(..)
            | LeyMsg::Nothing) => self.ley.update(self.ley_shown(), msg).map(Message::Ley),
            // the mouse on a page: the page has the keys from now on
            msg => {
                self.finish_edit(ctx);
                if self.ley_page().is_some() && !self.home {
                    self.zone = Zone::Page;
                }
                self.ley.update(self.ley_keys(), msg).map(Message::Ley)
            }
        }
    }

    /// The pad on the settings page. On a Ley page it is the page's; elsewhere it walks the
    /// rail and the rows as the arrows, Enter and Esc do.
    fn pad_cmds(&mut self, cmds: Vec<haiiro_iced::pad::Cmd>, ctx: &Ctx) -> Task<Message> {
        use haiiro_iced::pad::{Cmd, Dir};
        let mut tasks = Vec::new();
        for cmd in cmds {
            if let Some(page) = self.ley_keys() {
                tasks.push(self.ley.pad_cmd(page, cmd).map(Message::Ley));
                continue;
            }
            self.stroke = NO_STROKE;
            self.options.held = false;
            let key = match cmd {
                Cmd::Move(Dir::Up) => Named::ArrowUp,
                Cmd::Move(Dir::Down) => Named::ArrowDown,
                Cmd::Move(Dir::Left) | Cmd::Step(-1) => Named::ArrowLeft,
                Cmd::Move(Dir::Right) | Cmd::Step(1) => Named::ArrowRight,
                Cmd::A => Named::Enter,
                Cmd::B => Named::Escape,
                Cmd::Tab(_) => Named::Tab,
                _ => continue,
            };
            tasks.push(self.key(Key::Named(key), keyboard::Modifiers::empty(), false, ctx));
        }
        Task::batch(tasks)
    }

    fn go(&mut self, home: bool, ctx: &Ctx) -> Task<Message> {
        self.finish_edit(ctx);
        self.home = home;
        self.zone = Zone::Rail;
        self.query.clear();
        if home {
            self.home_data.refresh(&self.accounts);
            return self.fetch_weather(ctx);
        }
        self.slot_came_up(ctx)
    }

    /// The home's weather, behind the widgets' switch (`bar.weather.enable` and a city), at
    /// most every [`home::WEATHER_EVERY`].
    fn fetch_weather(&mut self, ctx: &Ctx) -> Task<Message> {
        if !self
            .home_data
            .weather_due(crate::panels::widgets::weather_on(ctx))
        {
            return Task::none();
        }
        let w = &ctx.config.bar.weather;
        Task::perform(
            crate::panels::widgets::sources::weather(w.city.clone(), None, w.use_uscs),
            Message::Weather,
        )
    }

    fn select(&mut self, id: &str, ctx: &Ctx) -> Task<Message> {
        self.finish_edit(ctx);
        self.page = id.to_owned();
        self.cursor.clear();
        self.sub = 0;
        let mut tasks = vec![iced::widget::operation::scroll_to(
            iced::widget::Id::new(PAGE_SCROLL),
            iced::widget::scrollable::AbsoluteOffset { x: 0., y: 0. },
        )];
        match id {
            "about" => {
                tasks.push(self.fetch_info());
                tasks.push(self.fetch_cakeos());
            }
            "displays" => {
                tasks.push(self.fetch_hecate());
                if crate::ipc::compositor::socket().is_some() {
                    tasks.push(self.orrery.load().map(Message::Orrery));
                }
            }
            "recording" => tasks.push(self.fetch_hecate()),
            "calendars" => {
                self.accounts = calendars::load();
                self.cal_status = calendars::load_status();
            }
            _ => {}
        }
        tasks.push(self.slot_came_up(ctx));
        Task::batch(tasks)
    }

    fn move_rail(&mut self, dir: i32, ctx: &Ctx) -> Task<Message> {
        let pages = self.pages();
        let i = pages.iter().position(|p| p.id == self.page).unwrap_or(0) as i32;
        let next = (i + dir).clamp(0, pages.len() as i32 - 1) as usize;
        let id = pages[next].id;
        let select = self.select(id, ctx);
        Task::batch([self.follow_rail(), select])
    }

    /// Scrolls the rail as far down its lines as the page is among them, which keeps it
    /// in view.
    fn follow_rail(&self) -> Task<Message> {
        let current = self.current_page().id;
        let lines = model::rail(self.is_hecate, current);
        let at = lines
            .iter()
            .position(|l| matches!(l, model::Line::Page { id, .. } if *id == current))
            .unwrap_or(0);
        iced::widget::operation::snap_to(
            iced::widget::Id::new(RAIL_SCROLL),
            iced::widget::scrollable::RelativeOffset {
                x: 0.,
                y: at as f32 / (lines.len() - 1).max(1) as f32,
            },
        )
    }

    fn enter_page(&mut self, ctx: &Ctx) -> Task<Message> {
        if self.ley_page().is_some() || self.slot_page().is_some_and(|id| self.slots.draws(id)) {
            self.zone = Zone::Page;
            // the page was put at its top; the row it kept may be further down
            return common::reveal(PAGE_SCROLL, view::PAGE_CURSOR);
        }
        let ids = self.walk_ids();
        let Some(first) = ids.first().cloned() else {
            return Task::none();
        };
        self.zone = Zone::Page;
        self.focus_row(&first, ctx)
    }

    fn back_to_rail(&mut self, ctx: &Ctx) -> Task<Message> {
        let left = self.leave_field();
        self.finish_edit(ctx);
        self.zone = Zone::Rail;
        left
    }

    /// Takes the keys back from the text field of the row the cursor is leaving: iced keeps a
    /// field focused, and typing into it, until something else takes the focus.
    fn leave_field(&self) -> Task<Message> {
        match self.setting(&self.cursor) {
            Some(s) if matches!(s.ctl, Control::Text { .. }) => {
                iced::widget::operation::focus(iced::widget::Id::new(NO_FIELD))
            }
            _ => Task::none(),
        }
    }

    fn start_search(&mut self, text: &str, ctx: &Ctx) -> Task<Message> {
        self.finish_edit(ctx);
        self.home = false;
        self.zone = Zone::Search;
        self.query = text.to_owned();
        self.hit = 0;
        common::focus(GREP_ID)
    }

    fn end_search(&mut self, ctx: &Ctx) -> Task<Message> {
        self.query.clear();
        self.back_to_rail(ctx)
    }

    /// Opens a hit: its page, with the row lit.
    fn open_hit(&mut self, hit: Option<search::Hit>, ctx: &Ctx) -> Task<Message> {
        let Some(hit) = hit else {
            return Task::none();
        };
        self.query.clear();
        let mut tasks = vec![self.select(hit.page, ctx)];
        tasks.push(self.follow_rail());
        self.zone = Zone::Page;
        let ids = self.walk_ids();
        let target = if hit.is_page {
            ids.first().cloned()
        } else {
            let cols = self.columns();
            items::walk(&cols)
                .into_iter()
                .find(|s| s.name.eq_ignore_ascii_case(&hit.label))
                .map(|s| s.id.clone())
                .or_else(|| ids.first().cloned())
        };
        match target {
            Some(id) => tasks.push(self.focus_row(&id, ctx)),
            // a page that draws itself has no rows and still takes the keys
            None if !self.slot_page().is_some_and(|id| self.slots.draws(id)) => {
                self.zone = Zone::Rail;
            }
            None => {}
        }
        Task::batch(tasks)
    }

    /// Puts the cursor on a row, committing what the last one was typing, and brings it into
    /// view.
    fn focus_row(&mut self, id: &str, ctx: &Ctx) -> Task<Message> {
        let mut tasks = Vec::new();
        if self.cursor != id {
            tasks.push(self.leave_field());
            self.finish_edit(ctx);
            self.sub = 0;
        }
        self.cursor = id.to_owned();
        self.options.forget();
        tasks.push(self.ensure_visible(id));
        if let Some(s) = self.setting(id).filter(|s| s.enabled)
            && let Control::Text { value, .. } = &s.ctl
        {
            if !matches!(&self.edit, Some((e, _)) if e == id) {
                self.edit = Some((id.to_owned(), value.clone()));
            }
            tasks.push(common::focus(EDIT_ID));
        }
        Task::batch(tasks)
    }

    fn move_row(&mut self, dir: i32, ctx: &Ctx) -> Task<Message> {
        let ids = self.walk_ids();
        let at = ids.iter().position(|i| *i == self.cursor);
        let next = match at {
            Some(i) => i as i32 + dir,
            None => 0,
        };
        if next < 0 {
            return self.back_to_rail(ctx);
        }
        match ids.get(next as usize).cloned() {
            Some(id) => self.focus_row(&id, ctx),
            None => Task::none(),
        }
    }

    /// Writes what the text row under the cursor was given, as editingFinished did.
    fn finish_edit(&mut self, ctx: &Ctx) {
        let Some((id, text)) = self.edit.take() else {
            return;
        };
        let task = self.commit_text(&id, &text, ctx);
        // most callers have no task of their own to add it to: `update` runs it
        self.pending.push(task);
    }

    fn with_pending(&mut self, task: Task<Message>) -> Task<Message> {
        if let Some(why) = self.hecate.unsaved.take() {
            self.pending.push(say_unsaved(why));
        }
        if self.pending.is_empty() {
            return task;
        }
        self.pending.push(task);
        Task::batch(std::mem::take(&mut self.pending))
    }

    /// What was done to a row of the slot on screen.
    fn use_slot_row(&mut self, key: &str, what: Use, ctx: &Ctx) -> Task<Message> {
        let Some(id) = self.slot_page() else {
            return Task::none();
        };
        let before = self.hecate.edits.clone();
        let task = self.slot_used(id, key, what, ctx).map(Message::Slot);
        if self.hecate.edits == before {
            return task;
        }
        // The page changed hecate's settings: hecate reads them, as after any other row.
        Task::batch([task, self.schedule_reload()])
    }

    fn commit_text(&mut self, id: &str, text: &str, ctx: &Ctx) -> Task<Message> {
        self.sync(ctx);
        let Some(s) = self.setting(id) else {
            return Task::none();
        };
        let Control::Text { value, clear, .. } = &s.ctl else {
            return Task::none();
        };
        if text == value && !matches!(s.op, Op::NewAlias) {
            return Task::none();
        }
        let _ = clear;
        match &s.op {
            Op::Slot(key) => return self.use_slot_row(key, Use::Text(text.to_owned()), ctx),
            Op::Cfg(key) => {
                let key = key.clone();
                self.write_cfg(&key, json!(text));
            }
            Op::Profile(class) => {
                let t = text.trim();
                if *class {
                    let r = self.race.clone();
                    self.save_profile(&r, if t.is_empty() { "nix tinkerer" } else { t });
                } else {
                    let k = self.klass.clone();
                    self.save_profile(if t.is_empty() { "human" } else { t }, &k);
                }
            }
            Op::PadCsv(_) => {
                let op = s.op.clone();
                self.pad_text(&op, text);
            }
            Op::NewAlias => {
                if let Some((name, app)) = parse_alias(text) {
                    let mut map: serde_json::Map<String, Value> =
                        self.aliases().into_iter().map(|(k, v)| (k, json!(v))).collect();
                    map.insert(name, json!(app));
                    self.write_cfg("launcher.aliases", Value::Object(map));
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn ensure_visible(&self, id: &str) -> Task<Message> {
        let cols = self.columns();
        // rows that stack or wrap are measured, not guessed
        if haiiro_iced::access::scale() > 1.
            || crate::panels::common::stacks(self.page_width, cols.len(), view::COLUMN_GAP)
        {
            return common::reveal(PAGE_SCROLL, view::PAGE_CURSOR);
        }
        let width = (self.scroll.0.max(600.0) / cols.len().max(1) as f32 - 40.0).max(200.0);
        let Some((top, bottom)) = view::row_span(&cols, id, width) else {
            return Task::none();
        };
        let (offset, height) = (self.scroll.0, self.scroll.1);
        let want = if top < offset {
            Some((top - 8.0).max(0.0))
        } else if bottom > offset + height {
            Some(bottom - height + 8.0)
        } else {
            None
        };
        match want {
            Some(y) => iced::widget::operation::scroll_to(
                iced::widget::Id::new(PAGE_SCROLL),
                iced::widget::scrollable::AbsoluteOffset { x: 0., y },
            ),
            None => Task::none(),
        }
    }

    // ── changing a setting ───────────────────────────────────────────────────────────

    fn write(&mut self, s: &Setting, value: Value, ctx: &Ctx) -> Task<Message> {
        self.sync(ctx);
        match &s.op {
            Op::Cfg(key) => {
                let key = key.clone();
                self.write_cfg(&key, value);
                Task::none()
            }
            Op::Hecate(path) => {
                if self.hecate.set(path, value) {
                    self.schedule_reload()
                } else {
                    Task::none()
                }
            }
            Op::CalTarget => {
                self.write_cfg("calendars.newEventsTo", value);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn schedule_reload(&mut self) -> Task<Message> {
        self.reload_gen += 1;
        let gen_ = self.reload_gen;
        Task::perform(common::sleep(Duration::from_millis(300)), move |_| {
            Message::ReloadDue(gen_)
        })
    }

    fn toggle(&mut self, id: &str, ctx: &Ctx) -> Task<Message> {
        let Some(s) = self.setting(id) else {
            return Task::none();
        };
        if !s.enabled {
            return Task::none();
        }
        let tail = self.focus_row(id, ctx);
        if let Op::Orrery(f) = s.op {
            self.orrery.toggle(f);
            return tail;
        }
        if let Op::Slot(key) = &s.op {
            let on = match s.ctl {
                Control::Toggle { on, .. } | Control::Chip { on, .. } => on,
                _ => return tail,
            };
            return Task::batch([tail, self.use_slot_row(key, Use::Toggle(!on), ctx)]);
        }
        match &s.ctl {
            Control::Toggle { on, .. } => {
                // the model's `inverted` flag flips both sides, so the written value is simply
                // the opposite of what the key holds now
                let current = items::truthy(&s.fallback);
                let _ = current;
                let w = self.toggle_value(&s, *on);
                Task::batch([tail, self.write(&s, w, ctx)])
            }
            Control::Chip { on, .. } => {
                if let Op::CalShown(account, href) = &s.op {
                    self.set_shown(account, href, !on);
                }
                tail
            }
            _ => tail,
        }
    }

    fn toggle_value(&self, s: &Setting, on: bool) -> Value {
        // every toggle row of the pages is plain (no `inverted` one exists yet): flip the key
        let _ = s;
        json!(!on)
    }

    fn pick(&mut self, id: &str, index: usize, ctx: &Ctx) -> Task<Message> {
        let Some(s) = self.setting(id) else {
            return Task::none();
        };
        if !s.enabled {
            return Task::none();
        }
        let tail = self.focus_row(id, ctx);
        if let Op::Orrery(f) = s.op {
            self.orrery.pick(f, index);
            return tail;
        }
        if let Op::Slot(key) = &s.op {
            return Task::batch([tail, self.use_slot_row(key, Use::Pick(index), ctx)]);
        }
        match s.values.get(index).cloned() {
            Some(v) => Task::batch([tail, self.write(&s, v, ctx)]),
            None => tail,
        }
    }

    /// ← → on a spin, or a click on its arrow.
    fn step(&mut self, id: &str, sub: u8, dir: i32, ctx: &Ctx) -> Task<Message> {
        let Some(s) = self.setting(id) else {
            return Task::none();
        };
        if !s.enabled {
            return Task::none();
        }
        let tail = self.focus_row(id, ctx);
        if let Op::Orrery(f) = s.op {
            self.orrery.step(f, dir);
            return tail;
        }
        if let Op::Slot(key) = &s.op {
            return Task::batch([tail, self.use_slot_row(key, Use::Step(dir, sub), ctx)]);
        }
        let Some((from, to, _)) = s.range else {
            return tail;
        };
        let d = f64::from(dir);
        match &s.op {
            Op::Monitor => {
                let names = self.monitor_names();
                let at = s.fallback.as_u64().unwrap_or(0) as f64;
                let next = (at + d).clamp(from, to) as usize;
                if let Some(n) = names.get(next) {
                    let n = n.clone();
                    self.write_cfg("background.widgets.monitor", json!(n));
                }
                tail
            }
            // a spin over its own list of values
            Op::Cfg(_) if s.num.is_none() && !s.values.is_empty() => {
                let at = s.fallback.as_u64().unwrap_or(0) as f64;
                let next = (at + d).clamp(from, to) as usize;
                match s.values.get(next).cloned() {
                    Some(v) => Task::batch([tail, self.write(&s, v, ctx)]),
                    None => tail,
                }
            }
            Op::CalTarget => {
                let at = s.fallback.as_u64().unwrap_or(0) as f64;
                let next = (at + d).clamp(from, to) as usize;
                match s.values.get(next).cloned() {
                    Some(v) => Task::batch([tail, self.write(&s, v, ctx)]),
                    None => tail,
                }
            }
            Op::PadBind(_) | Op::PadList(..) => {
                self.pad_step(&s, dir);
                tail
            }
            _ => {
                let Some(n) = s.num else {
                    return tail;
                };
                let current = match &s.op {
                    Op::Cfg(k) => self.get(k),
                    Op::Hecate(p) => self.hecate.value(p, &s.fallback),
                    _ => Value::Null,
                };
                let shown = current.as_f64().unwrap_or(0.0) / n.divisor;
                let next = (shown + d * n.step).clamp(n.from, n.to);
                // as SetNumber: Math.round(v * divisor * 1000) / 1000
                let stored = (next * n.divisor * 1000.0).round() / 1000.0;
                let v = items::json_num(stored);
                Task::batch([tail, self.write(&s, v, ctx)])
            }
        }
    }

    fn press(&mut self, id: &str, button: usize, ctx: &Ctx) -> Task<Message> {
        let Some(s) = self.setting(id) else {
            return Task::none();
        };
        if !s.enabled {
            return Task::none();
        }
        let tail = self.focus_row(id, ctx);
        if matches!(s.ctl, Control::Apps(_)) {
            self.sub = button;
            return tail;
        }
        match s.op.clone() {
            Op::Slot(key) => Task::batch([tail, self.use_slot_row(&key, Use::Press(button), ctx)]),
            Op::Act(act) => {
                self.act(act, button, ctx);
                if matches!(act, Act::Wallpapers | Act::Updater) {
                    return Task::batch([tail, self.set_open(false, ctx)]);
                }
                tail
            }
            Op::Alias(name) => {
                let mut map: serde_json::Map<String, Value> =
                    self.aliases().into_iter().map(|(k, v)| (k, json!(v))).collect();
                map.remove(&name);
                self.write_cfg("launcher.aliases", Value::Object(map));
                tail
            }
            Op::PadRemap | Op::PadMenuAdd | Op::PadLearn(_) | Op::PadMapReset => {
                self.pad_press(&s.op);
                tail
            }
            Op::Shortcut(..) | Op::ShortcutForget(_) => {
                Task::batch([tail, self.shortcut_press(&s.op, button)])
            }
            Op::CalEdit(account) => {
                if self.account_has_edit(&account) && button == 0 {
                    self.start_form(None, Some(&account), ctx)
                } else {
                    self.remove_account(&account);
                    tail
                }
            }
            _ => tail,
        }
    }

    fn account_has_edit(&self, id: &str) -> bool {
        self.accounts.iter().any(|a| a.id == id && a.kind != "ics")
    }

    fn act(&mut self, act: Act, button: usize, ctx: &Ctx) {
        let terminal = ctx.config.apps.terminal.clone();
        match act {
            Act::Wallpapers => about::msg("wallpaperSelector", "toggle"),
            Act::Updater => about::msg("cakeosUpdater", "open"),
            Act::AppleSignIn => {
                let apple_id = self.apple_id();
                if button == 0 {
                    about::sign_in_photos(&apple_id, &terminal);
                } else {
                    let remote = self.get("apple.drive.remote");
                    about::sign_in_drive(remote.as_str().unwrap_or(""), &apple_id, &terminal);
                }
            }
        }
    }

    // ── calendars ────────────────────────────────────────────────────────────────────

    fn set_shown(&mut self, account: &str, href: &str, shown: bool) {
        if let Some(a) = self.accounts.iter_mut().find(|a| a.id == account) {
            for c in &mut a.calendars {
                if c.href == href {
                    c.shown = shown;
                }
            }
        }
        let _ = self.save_accounts();
    }

    /// Writes the accounts. Where that fails they are what the file says again, and the person is
    /// told.
    fn save_accounts(&mut self) -> Result<(), String> {
        calendars::save(&self.accounts).inspect_err(|e| {
            tracing::warn!("calendars: {e}");
            self.accounts = calendars::load();
            self.pending.push(say_unsaved(e.clone()));
        })
    }

    fn remove_account(&mut self, id: &str) {
        self.accounts.retain(|a| a.id != id);
        if self.save_accounts().is_err() {
            return;
        }
        calendars::drop_status(&mut self.cal_status, id);
        let id = id.to_owned();
        crate::services::hub::runtime().spawn(async move { calendars::clear_secret(&id).await });
    }

    fn start_form(&mut self, kind: Option<FormKind>, editing: Option<&str>, _ctx: &Ctx) -> Task<Message> {
        let (kind, a) = match editing {
            Some(id) => {
                let Some(a) = self.accounts.iter().find(|a| a.id == id).cloned() else {
                    return Task::none();
                };
                let k = if a.kind == "icloud" {
                    FormKind::Icloud
                } else {
                    FormKind::Caldav
                };
                (k, Some(a))
            }
            None => (kind.unwrap_or(FormKind::Icloud), None),
        };
        self.form = Some(Form {
            kind,
            editing: a.as_ref().map_or_else(String::new, |a| a.id.clone()),
            name: a.as_ref().map_or_else(String::new, |a| a.name.clone()),
            url: a.as_ref().map_or_else(String::new, |a| a.url.clone()),
            user: a.as_ref().map_or_else(String::new, |a| a.user.clone()),
            password: String::new(),
            error: String::new(),
            busy: false,
        });
        self.edit = None;
        // the first field takes the cursor
        let first = match kind {
            FormKind::Ics => "form:name",
            FormKind::Caldav => "form:url",
            FormKind::Icloud => "form:user",
        };
        self.zone = Zone::Page;
        self.focus_row(first, _ctx)
    }

    fn cancel_form(&mut self) {
        self.form = None;
        self.edit = None;
    }

    fn submit_form(&mut self) -> Task<Message> {
        let Some(f) = self.form.as_mut() else {
            return Task::none();
        };
        if f.busy {
            return Task::none();
        }
        // before the password goes to the keyring
        if let Err(e) = calendars::can_save() {
            f.error = e;
            return Task::none();
        }
        f.busy = true;
        f.error.clear();
        let f = f.clone();
        match f.kind {
            FormKind::Ics => Task::perform(calendars::add_ics(f.name, f.url), Message::Form),
            kind => {
                let (k, url) = if kind == FormKind::Icloud {
                    ("icloud", calendars::ICLOUD_URL.to_owned())
                } else {
                    ("caldav", f.url.trim().to_owned())
                };
                let existing = self.accounts.iter().find(|a| a.id == f.editing).cloned();
                Task::perform(
                    calendars::add_caldav(
                        k.to_owned(),
                        url,
                        f.user.trim().to_owned(),
                        f.password,
                        existing,
                        false,
                    ),
                    Message::Form,
                )
            }
        }
    }

    fn put_account(&mut self, acc: calendars::Account) -> Result<(), String> {
        let at = self.accounts.iter().position(|a| a.id == acc.id);
        match at {
            Some(i) => self.accounts[i] = acc.clone(),
            None => self.accounts.push(acc.clone()),
        }
        self.save_accounts()?;
        calendars::set_status(
            &mut self.cal_status,
            &acc.id,
            json!({ "state": "ok", "message": "", "checked": calendars::now_iso() }),
        );
        Ok(())
    }

    fn request_sync(&mut self) -> Task<Message> {
        calendars::request_sync(&mut self.cal_status);
        let tasks: Vec<Task<Message>> = self
            .accounts
            .iter()
            .map(|a| {
                calendars::set_status(&mut self.cal_status, &a.id, json!({ "state": "checking" }));
                let id = a.id.clone();
                Task::perform(calendars::recheck(a.clone()), move |r| {
                    Message::Rechecked(id.clone(), r)
                })
            })
            .collect();
        Task::batch(tasks)
    }

    fn field(&mut self, field: Field, text: String) {
        if let Some(f) = self.form.as_mut() {
            match field {
                Field::Name => f.name = text,
                Field::Url => f.url = text,
                Field::User => f.user = text,
                Field::Password => f.password = text,
            }
        }
    }

    // ── keys ─────────────────────────────────────────────────────────────────────────

    fn typed(key: &Key, mods: keyboard::Modifiers) -> Option<String> {
        if mods.control() || mods.alt() || mods.logo() {
            return None;
        }
        match key.as_ref() {
            Key::Character(c) if c.chars().count() == 1 && !c.chars().all(char::is_whitespace) => {
                Some(c.to_owned())
            }
            _ => None,
        }
    }

    /// Whether a key that went down counts. On a page a held key is one press, unless it only moves:
    /// the page never hears of the repeats. D twice forgets a network, a VPN or a device anywhere.
    fn new_press(
        &mut self,
        key: &Key,
        captured: bool,
        physical: &keyboard::key::Physical,
        repeat: bool,
    ) -> bool {
        let new = self.held.press(physical, repeat);
        self.options.held = !new;
        self.stroke = (*physical, !new);
        let once = matches!(key, Key::Character(c) if c.eq_ignore_ascii_case("d"))
            || (self.zone == Zone::Page && !self.home && !moves(key));
        // "keep these settings?" hears every key, to know who is typing
        new || captured || !once || self.orrery.pending.is_some()
    }

    fn key(&mut self, key: Key, mods: keyboard::Modifiers, captured: bool, ctx: &Ctx) -> Task<Message> {
        if !self.open {
            return Task::none();
        }
        self.sync(ctx);
        self.options.forget();
        // "keep these settings?" has every key until it is answered
        if self.orrery.pending.is_some() {
            let yes = self.orrery.may_keep_by(&key, self.stroke);
            return match key.as_ref() {
                Key::Named(Named::Enter) if yes => self.orrery.keep().map(Message::Orrery),
                Key::Named(Named::Escape) => self.orrery.back().map(Message::Orrery),
                _ => Task::none(),
            };
        }
        let esc = matches!(key, Key::Named(Named::Escape));
        let tab = matches!(key, Key::Named(Named::Tab));
        if esc && !captured_esc_is_ours(self.zone, captured) {
            return Task::none();
        }
        // Settings › shortcuts: the chord for the key being changed
        if self.clients.listen.is_some() {
            return self.shortcut_key(&key, mods);
        }
        if esc && (self.pads.listen.is_some() || self.pads.learn.is_some()) {
            self.pad_cancel();
            return Task::none();
        }
        if let Some(page) = self.ley_keys() {
            match self.ley.key(page, &key, mods, captured) {
                Outcome::Done(t) => return t.map(Message::Ley),
                Outcome::Back => return self.back_to_rail(ctx),
                Outcome::Pass => {}
            }
        }
        if let Some(id) = self.slot_page()
            && !self.home
            && self.zone == Zone::Page
            && self.slots.draws(id)
        {
            match self.slot_key(id, &key, mods, captured, ctx) {
                // with larger text the page follows the row with the keys, whatever the key did
                Keyed::Done(t) if !captured && haiiro_iced::access::scale() > 1. => {
                    return Task::batch([
                        t.map(Message::Slot),
                        common::reveal(PAGE_SCROLL, view::PAGE_CURSOR),
                    ]);
                }
                Keyed::Done(t) => return t.map(Message::Slot),
                Keyed::Back => return self.back_to_rail(ctx),
                Keyed::Pass => {}
            }
        }
        if esc {
            return match self.zone {
                Zone::Search => self.end_search(ctx),
                Zone::Page => {
                    // an edit is reverted
                    self.edit = None;
                    self.back_to_rail(ctx)
                }
                Zone::Rail => self.set_open(false, ctx),
            };
        }
        if tab {
            let home = !self.home;
            return self.go(home, ctx);
        }
        if self.home {
            if let Some(c) = Self::typed(&key, mods) {
                return self.start_search(&c, ctx);
            }
            if matches!(key.as_ref(), Key::Character("/")) {
                return self.start_search("", ctx);
            }
            // a compact home is longer than the screen
            let step = match key.as_ref() {
                Key::Named(Named::ArrowDown) => 96.,
                Key::Named(Named::ArrowUp) => -96.,
                _ => return Task::none(),
            };
            return iced::widget::operation::scroll_by(
                iced::widget::Id::new(HOME_SCROLL),
                iced::widget::scrollable::AbsoluteOffset { x: 0., y: step },
            );
        }
        match self.zone {
            Zone::Search => {
                let n = self.results().len();
                match key.as_ref() {
                    Key::Named(Named::ArrowDown) if n > 0 => {
                        self.hit = (self.hit + 1).min(n - 1);
                    }
                    Key::Named(Named::ArrowUp) => self.hit = self.hit.saturating_sub(1),
                    Key::Named(Named::Enter) if !captured => {
                        let hit = self.results().get(self.hit).cloned();
                        return self.open_hit(hit, ctx);
                    }
                    _ => {}
                }
                Task::none()
            }
            Zone::Rail => match key.as_ref() {
                // about has no rows to walk: the arrows that reach it go on to scroll it
                Key::Named(Named::ArrowUp) if self.page == "about" && self.scroll.0 > 0. => scroll_page(-96.),
                Key::Named(Named::ArrowDown) if self.page == "about" => scroll_page(96.),
                Key::Named(Named::ArrowUp) => self.move_rail(-1, ctx),
                Key::Named(Named::ArrowDown) => self.move_rail(1, ctx),
                Key::Named(Named::ArrowRight | Named::Enter) => self.enter_page(ctx),
                Key::Character("/") => self.start_search("", ctx),
                _ => match Self::typed(&key, mods) {
                    Some(c) => self.start_search(&c, ctx),
                    None => Task::none(),
                },
            },
            Zone::Page => self.page_key(key, mods, captured, ctx),
        }
    }

    /// Settings › displays: h j k l pick a screen, with Shift they move it, `m` mirrors, `i`
    /// identifies, Enter applies. None when the key is the page's usual business.
    fn orrery_key(&mut self, key: &Key, mods: keyboard::Modifiers) -> Option<Task<Message>> {
        if mods.control() || mods.alt() || mods.logo() {
            return None;
        }
        let o = &mut self.orrery;
        match key.as_ref() {
            Key::Named(Named::Enter) => Some(o.apply().map(Message::Orrery)),
            Key::Character(c) => {
                let lower = c.to_lowercase();
                let shift = mods.shift() || c != lower;
                let dir = match lower.as_str() {
                    "h" => (-1, 0),
                    "j" => (0, 1),
                    "k" => (0, -1),
                    "l" => (1, 0),
                    "m" if !shift => {
                        o.cycle_mirror();
                        return Some(Task::none());
                    }
                    "i" if !shift => return Some(o.identify().map(Message::Orrery)),
                    _ => return None,
                };
                if shift {
                    o.hop(dir);
                } else {
                    o.pick_dir(dir);
                }
                // the rows are the newly picked screen's: start at the top
                if let Some(first) = self.walk_ids().first().cloned()
                    && self.setting(&self.cursor).is_none()
                {
                    self.cursor = first;
                }
                Some(Task::none())
            }
            _ => None,
        }
    }

    fn page_key(&mut self, key: Key, mods: keyboard::Modifiers, captured: bool, ctx: &Ctx) -> Task<Message> {
        let on_text = self.edit.is_some();
        match key.as_ref() {
            Key::Named(Named::ArrowUp) => return self.move_row(-1, ctx),
            Key::Named(Named::ArrowDown) => return self.move_row(1, ctx),
            _ => {}
        }
        if captured {
            return Task::none();
        }
        if on_text {
            // the field has the keys; a slash is a slash
            return Task::none();
        }
        if matches!(key.as_ref(), Key::Character("/")) {
            return self.start_search("", ctx);
        }
        if self.current_page().id == "displays"
            && let Some(t) = self.orrery_key(&key, mods)
        {
            return t;
        }
        if matches!(key.as_ref(), Key::Character("r"))
            && !mods.control()
            && self.form.is_none()
            && self.current_page().id == "calendars"
        {
            return self.request_sync();
        }
        let Some(s) = self.setting(&self.cursor.clone()) else {
            return match key.as_ref() {
                Key::Named(Named::ArrowLeft) => self.back_to_rail(ctx),
                _ => Task::none(),
            };
        };
        // `x` takes a row's change back to what the Nix config says
        if matches!(key.as_ref(), Key::Character("x"))
            && !mods.control()
            && let Some(op) = s.reset.clone()
        {
            return self.update(Message::Action(op), ctx);
        }
        if let Some(option) = &s.option {
            if mods.control() || mods.alt() || mods.logo() || self.options.key(option, &key) {
                return Task::none();
            }
            // nothing here to turn, so ← leaves
            if matches!(key.as_ref(), Key::Named(Named::ArrowLeft)) {
                return self.back_to_rail(ctx);
            }
            return Task::none();
        }
        let id = s.id.clone();
        let space_or_enter = matches!(key.as_ref(), Key::Named(Named::Enter | Named::Space));
        match (&s.ctl, key.as_ref()) {
            (_, Key::Named(Named::ArrowLeft))
                if !matches!(
                    s.ctl,
                    Control::Segments { .. }
                        | Control::Spin { .. }
                        | Control::Sound { .. }
                        | Control::Pair { .. }
                        | Control::Buttons { .. }
                        | Control::Apps(_)
                ) =>
            {
                self.back_to_rail(ctx)
            }
            (Control::Toggle { .. } | Control::Chip { .. }, _) if space_or_enter => self.toggle(&id, ctx),
            (Control::Segments { selected, .. }, Key::Named(Named::ArrowLeft)) => {
                if *selected > 0 {
                    self.pick(&id, selected - 1, ctx)
                } else {
                    self.back_to_rail(ctx)
                }
            }
            (Control::Segments { selected, labels }, Key::Named(Named::ArrowRight)) => {
                if selected + 1 < labels.len() {
                    self.pick(&id, selected + 1, ctx)
                } else {
                    Task::none()
                }
            }
            // Settings › gamepad: Enter on a bind listens for its new chord
            (Control::Spin { .. }, _) if space_or_enter && matches!(s.op, Op::PadBind(_)) => {
                if let Op::PadBind(key) = &s.op {
                    self.pad_listen(Some(key.clone()));
                }
                Task::none()
            }
            (Control::Spin { .. } | Control::Sound { .. }, Key::Named(Named::ArrowLeft)) => {
                self.step(&id, 0, -1, ctx)
            }
            (Control::Spin { .. } | Control::Sound { .. }, Key::Named(Named::ArrowRight)) => {
                self.step(&id, 0, 1, ctx)
            }
            // Enter plays it, as "hear it" does
            (Control::Sound { name }, _) if space_or_enter => {
                crate::services::schedule::sound::play(name, &ctx.config);
                Task::none()
            }
            (Control::Pair { .. }, Key::Named(Named::ArrowLeft)) => {
                if self.sub == 0 {
                    self.step(&id, 0, -1, ctx)
                } else {
                    self.step(&id, 1, -1, ctx)
                }
            }
            (Control::Pair { .. }, Key::Named(Named::ArrowRight)) => {
                if self.sub == 0 {
                    self.step(&id, 0, 1, ctx)
                } else {
                    self.step(&id, 1, 1, ctx)
                }
            }
            (Control::Buttons { buttons, .. }, Key::Named(Named::ArrowLeft)) => {
                if self.sub > 0 {
                    self.sub -= 1;
                    Task::none()
                } else {
                    let _ = buttons;
                    self.back_to_rail(ctx)
                }
            }
            (Control::Buttons { buttons, .. }, Key::Named(Named::ArrowRight)) => {
                if self.sub + 1 < buttons.len() {
                    self.sub += 1;
                }
                Task::none()
            }
            (Control::Buttons { .. }, _) if space_or_enter => {
                let b = self.sub;
                self.press(&id, b, ctx)
            }
            (Control::Apps(ids), Key::Named(Named::Delete)) if s.enabled => {
                let mut ids = ids.clone();
                if self.sub < ids.len() {
                    ids.remove(self.sub);
                }
                self.sub = self.sub.min(ids.len().saturating_sub(1));
                self.write(&s, json!(ids), ctx)
            }
            (Control::Apps(ids), Key::Named(arrow @ (Named::ArrowLeft | Named::ArrowRight))) => {
                let at = self.sub.min(ids.len().saturating_sub(1));
                let to = if arrow == Named::ArrowLeft {
                    at.checked_sub(1)
                } else {
                    Some(at + 1).filter(|to| *to < ids.len())
                };
                match to {
                    Some(to) => {
                        self.sub = to;
                        if mods.shift() && s.enabled {
                            let mut ids = ids.clone();
                            ids.swap(at, to);
                            return self.write(&s, json!(ids), ctx);
                        }
                        Task::none()
                    }
                    None if arrow == Named::ArrowLeft && !mods.shift() => self.back_to_rail(ctx),
                    None => Task::none(),
                }
            }
            _ => Task::none(),
        }
    }
}

/// A key that only moves along a page or turns a value: held, it goes on.
fn moves(key: &Key) -> bool {
    match key.as_ref() {
        Key::Named(n) => matches!(
            n,
            Named::ArrowUp
                | Named::ArrowDown
                | Named::ArrowLeft
                | Named::ArrowRight
                | Named::PageUp
                | Named::PageDown
                | Named::Home
                | Named::End
                | Named::Tab
        ),
        Key::Character(c) => matches!(c, "h" | "j" | "k" | "l" | "H" | "J" | "K" | "L" | "+" | "=" | "-"),
        Key::Unidentified => false,
    }
}

/// Esc is the dashboard's even where a field has the keys, but a field that took it (an open
/// choice) says so with `captured`.
fn captured_esc_is_ours(zone: Zone, captured: bool) -> bool {
    !captured || matches!(zone, Zone::Search | Zone::Page)
}

/// `files = yazi`: the name and the app of an alias.
pub fn parse_alias(text: &str) -> Option<(String, String)> {
    let (name, app) = text.split_once('=')?;
    let name = name.trim();
    let app = app.trim();
    if name.is_empty() || name.contains(char::is_whitespace) || app.is_empty() {
        return None;
    }
    Some((name.to_owned(), app.to_owned()))
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            physical_key,
            repeat,
            ..
        }) => Some(Message::KeyDown(
            key,
            modifiers,
            status == event::Status::Captured,
            physical_key,
            repeat,
        )),
        iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyUp(physical_key))
        }
        _ => None,
    }
}

impl Panel for Settings {
    type Message = Message;

    fn name(&self) -> &'static str {
        "settings"
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
        let mut out = Vec::new();
        // Orrery's identify: a label on every screen
        if self.orrery.identify.is_some() {
            out.push(Surface::layer(
                "identify",
                On::Each,
                LayerSpec {
                    layer: Layer::Overlay,
                    anchor: Anchor::Top | Anchor::Left,
                    size: LayerSize::px(460, 150),
                    margin: Some(Margin {
                        top: 48,
                        left: 48,
                        ..Margin::default()
                    }),
                    events_transparent: true,
                    ..LayerSpec::default()
                },
            ));
        }
        if !self.mapped {
            return out;
        }
        let keyboard = if self.open {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        };
        // the main surface first: the identify labels go over it
        out.insert(
            0,
            Surface::layer(
                "main",
                On::Focused,
                common::fullscreen(Layer::Overlay, keyboard, 0),
            ),
        );
        out
    }

    fn view<'a>(&'a self, key: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        if key.key == "identify" {
            return orrery::view::identify(&self.orrery, key.output.as_deref());
        }
        view::view(self, ctx)
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        let task = self.route(message, ctx);
        self.ley_follow(ctx);
        self.with_pending(task)
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        if ctx.locking {
            self.pad_locked();
            self.slots.privacy.locked();
        }
        match event {
            Event::Enabled(true) => self.start(ctx),
            Event::Enabled(false) => {
                self.open = false;
                self.mapped = false;
                // the answers won't reach a panel that is off
                (self.info_out, self.cakeos_out) = (false, false);
                self.slot_follow(ctx);
                Task::none()
            }
            Event::Config => {
                self.sync(ctx);
                self.slot_follow(ctx);
                self.with_pending(Task::none())
            }
            Event::Outputs => {
                self.sync(ctx);
                // a monitor came or went, or someone else changed the layout
                if self.open
                    && self.page == "displays"
                    && self.orrery.loaded
                    && self.orrery.pending.is_none()
                    && self.orrery.drag.is_none()
                {
                    self.orrery.load().map(Message::Orrery)
                } else {
                    Task::none()
                }
            }
            Event::Compositor(_) => Task::none(),
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        // the countdown on "keep these settings?" runs whether the dashboard is open or not
        let countdown = if self.orrery.pending.is_some() {
            iced::time::every(Duration::from_millis(250)).map(|_| Message::Orrery(orrery::Msg::Tick))
        } else {
            Subscription::none()
        };
        if !self.open {
            return countdown;
        }
        let mut subs = vec![countdown];
        if self.pad_listens(ctx) {
            subs.push(Subscription::run(gamepad::pads).map(Message::Pad));
        }
        if self.pad_page_open() {
            subs.push(
                crate::services::watch::<crate::services::gamepad::Gamepad>(ctx).map(Message::PadService),
            );
        }
        // Ley: the rail's lines need the network and Bluetooth; Tailscale only for its page,
        // the sound cards only for Bluetooth's audio profiles
        subs.push(
            crate::services::watch::<crate::services::network::Network>(ctx)
                .map(|s| Message::Ley(LeyMsg::Net(s))),
        );
        subs.push(
            crate::services::watch::<crate::services::bluetooth::Bluetooth>(ctx)
                .map(|s| Message::Ley(LeyMsg::Bt(s))),
        );
        match self.ley_shown() {
            Some(LeyPage::Vpn) => subs.push(
                crate::services::watch::<crate::services::network::tailscale::Tailscale>(ctx)
                    .map(|s| Message::Ley(LeyMsg::Ts(s))),
            ),
            Some(LeyPage::Bluetooth) => subs.push(
                crate::services::watch::<crate::services::audio::Audio>(ctx)
                    .map(|s| Message::Ley(LeyMsg::Audio(s))),
            ),
            _ => {}
        }
        // the pad walks the settings too
        subs.push(pp::input(ctx, self.open).map(|i| Message::Ley(LeyMsg::Pad(i))));
        subs.push(
            self.ley
                .pad
                .subscription()
                .map(|t| Message::Ley(LeyMsg::PadTick(t))),
        );
        if let Some(id) = self.slot_shown_now() {
            subs.push(self.slots.subscription(id, ctx).map(Message::Slot));
        }
        if self.home {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick));
            subs.push(crate::services::watch::<crate::services::mpris::Mpris>(ctx).map(Message::Mpris));
            subs.push(
                crate::services::watch::<crate::services::notifications::Notifications>(ctx)
                    .map(Message::Notifications),
            );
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
        &["settings"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        let task = match call.function() {
            "toggle" => {
                let open = !self.open;
                self.set_open(open, ctx)
            }
            // `hecate-shell msg settings open network`: on one page, as `page` does
            "open" if !call.str_arg(0).is_empty() => {
                let id = call.str_arg(0).to_owned();
                self.open_page(&id, ctx)
            }
            "open" => self.set_open(true, ctx),
            "close" => self.set_open(false, ctx),
            // `hecate-shell msg settings page calendars`: open the dashboard on one page
            "page" => {
                let id = call.str_arg(0).to_owned();
                self.open_page(&id, ctx)
            }
            _ => return Answer::Pass,
        };
        self.ley_follow(ctx);
        Answer::ok(self.with_pending(task))
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["settingsToggle", "tailscaleToggle"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if pressed && name == "settingsToggle" {
            let open = !self.open;
            let t = self.set_open(open, ctx);
            self.ley_follow(ctx);
            return self.with_pending(t);
        }
        // Mod+T: Ley's VPN page (Tailscale), or closed when it is the page on screen
        if pressed && name == "tailscaleToggle" {
            let t = if self.open && self.ley_page() == Some(network::LeyPage::Vpn) {
                self.set_open(false, ctx)
            } else {
                self.open_page(network::LeyPage::Vpn.id(), ctx)
            };
            self.ley_follow(ctx);
            return self.with_pending(t);
        }
        Task::none()
    }
}

impl Settings {
    fn route(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        self.sync(ctx);
        if ctx.locking {
            self.pad_locked();
            self.slots.privacy.locked();
        }
        match message {
            Message::Pins(m) => self.pins.update(m, ctx).map(Message::Pins),
            // The forget button, focused, with Enter held: one press, not two.
            Message::Ley(LeyMsg::Act('D')) if self.held.presses_buttons() => Task::none(),
            Message::Ley(msg) => self.ley(msg, ctx),
            Message::Slot(msg) => {
                // the mouse on a page that draws itself: the page has the keys from now on
                if msg.from_pointer() && self.slot_shown_now().is_some() {
                    self.finish_edit(ctx);
                    self.zone = Zone::Page;
                }
                self.slot_update(msg, ctx).map(Message::Slot)
            }
            Message::Pad(input) => self.pad_input(input, ctx),
            Message::PadService(s) => {
                self.pads.service = s;
                Task::none()
            }
            Message::Shortcuts(r) => {
                self.shortcuts_listed(r);
                Task::none()
            }
            Message::ShortcutSet(r) => self.shortcut_set(r),
            // the button, focused, with Enter held
            Message::Orrery(orrery::Msg::Keep) if self.held.presses_buttons() => Task::none(),
            Message::Orrery(msg) => {
                if matches!(msg, orrery::Msg::Press | orrery::Msg::Select(_)) {
                    self.zone = Zone::Page;
                    self.finish_edit(ctx);
                }
                let t = self.orrery.update(msg, &mut self.hecate).map(Message::Orrery);
                // a row the new screen doesn't have isn't under the cursor any more
                if self.zone == Zone::Page && self.setting(&self.cursor).is_none() {
                    self.cursor = self.walk_ids().first().cloned().unwrap_or_default();
                }
                t
            }
            Message::Key(key, mods, captured) => {
                self.stroke = NO_STROKE;
                self.options.held = false;
                self.key(key, mods, captured, ctx)
            }
            Message::KeyDown(key, mods, captured, physical, repeat) => {
                if !self.new_press(&key, captured, &physical, repeat) {
                    return Task::none();
                }
                self.key(key, mods, captured, ctx)
            }
            Message::KeyUp(physical) => {
                self.held.release(&physical);
                Task::none()
            }
            Message::Close => self.set_open(false, ctx),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
                Task::none()
            }
            Message::Go(home) => self.go(home, ctx),
            Message::Select(id) => {
                self.zone = Zone::Rail;
                self.select(&id, ctx)
            }
            Message::Query(q) => {
                self.query = q;
                self.hit = 0;
                Task::none()
            }
            Message::Hit(i) => {
                let hit = self.results().get(i).cloned();
                self.open_hit(hit, ctx)
            }
            Message::HoverHit(i) => {
                self.hit = i;
                Task::none()
            }
            Message::Toggle(id) => {
                self.zone = Zone::Page;
                self.toggle(&id, ctx)
            }
            Message::Pick(id, i) => {
                self.zone = Zone::Page;
                self.pick(&id, i, ctx)
            }
            Message::Hear(name) => {
                crate::services::schedule::sound::play(&name, &ctx.config);
                Task::none()
            }
            Message::Step(id, sub, dir) => {
                self.zone = Zone::Page;
                self.step(&id, sub, dir, ctx)
            }
            Message::Press(id, b) => {
                self.zone = Zone::Page;
                self.press(&id, b, ctx)
            }
            Message::Input(id, text) => {
                self.zone = Zone::Page;
                // form fields are read when the form is sent
                if let Some(s) = self.setting(&id)
                    && let Op::CalField(f) = s.op
                {
                    self.field(f, text.clone());
                }
                if !matches!(&self.edit, Some((e, _)) if *e == id) {
                    self.finish_edit(ctx);
                }
                self.edit = Some((id, text));
                Task::none()
            }
            Message::Commit(id) => {
                self.zone = Zone::Page;
                let text = match &self.edit {
                    Some((e, t)) if *e == id => t.clone(),
                    _ => return Task::none(),
                };
                let Some(s) = self.setting(&id) else {
                    return Task::none();
                };
                match s.op {
                    Op::CalField(_) => {
                        // enter in the last field sends the form (the url of an .ics, the password)
                        let last = matches!(&s.op, Op::CalField(Field::Password))
                            || self.form.as_ref().is_some_and(|f| {
                                f.kind == FormKind::Ics && matches!(&s.op, Op::CalField(Field::Url))
                            });
                        if last { self.submit_form() } else { Task::none() }
                    }
                    Op::NewAlias => {
                        let t = self.commit_text(&id, &text, ctx);
                        self.edit = Some((id, String::new()));
                        t
                    }
                    // the page says what the field holds now; keeping the edit would send
                    // the text again on leaving the row
                    Op::Slot(_) => {
                        self.edit = None;
                        self.commit_text(&id, &text, ctx)
                    }
                    _ => {
                        let t = self.commit_text(&id, &text, ctx);
                        self.edit = Some((id, text));
                        t
                    }
                }
            }
            Message::Action(op) => {
                self.zone = Zone::Page;
                match op {
                    Op::CalStart(kind) => self.start_form(Some(kind), None, ctx),
                    Op::CalCancel => {
                        self.cancel_form();
                        Task::none()
                    }
                    Op::CalSubmit => self.submit_form(),
                    Op::Slot(key) => self.use_slot_row(&key, Use::Press(0), ctx),
                    _ => Task::none(),
                }
            }
            Message::OpenPanel(name) => {
                match name {
                    "media" => about::msg("mediaControls", "toggle"),
                    "wallpapers" => about::msg("wallpaperSelector", "toggle"),
                    "updater" => about::msg("cakeosUpdater", "open"),
                    _ => {}
                }
                self.set_open(false, ctx)
            }
            Message::Open(page) => {
                self.home = false;
                self.zone = Zone::Rail;
                self.select(page, ctx)
            }
            Message::FlipTodo(i, item) => {
                if let Err(e) = self.home_data.flip_todo(i, &item) {
                    self.pending.push(say_unsaved(e));
                }
                Task::none()
            }
            Message::Tick => {
                if self.open && self.home {
                    self.home_data.tick();
                    return self.fetch_weather(ctx);
                }
                Task::none()
            }
            Message::Mpris(state) => {
                self.home_data.player = state.active().cloned();
                Task::none()
            }
            Message::Weather(w) => {
                if w.is_some() {
                    self.home_data.weather = w;
                }
                Task::none()
            }
            Message::Notifications(state) => {
                self.home_data.notifications = state.list.len();
                Task::none()
            }
            Message::Scrolled(y, h) => {
                self.scroll = (y, h);
                Task::none()
            }
            Message::Loaded(config, displays) => {
                self.hecate.effective = config;
                self.hecate.read_nix();
                self.displays = displays;
                Task::none()
            }
            Message::ReloadDue(gen_) => {
                if gen_ != self.reload_gen {
                    return Task::none();
                }
                Task::perform(hecate::reload_in_runtime(), |(c, d)| Message::Loaded(c, d))
            }
            Message::SystemInfo(i) => {
                self.info_out = false;
                self.info = i;
                Task::none()
            }
            Message::Cakeos(c) => {
                self.cakeos_out = false;
                self.cakeos = c;
                Task::none()
            }
            Message::Account(..) | Message::Nothing => Task::none(),
            Message::Form(result) => {
                match result.and_then(|acc| self.put_account(acc)) {
                    Ok(()) => self.cancel_form(),
                    Err(e) => {
                        if let Some(f) = self.form.as_mut() {
                            f.busy = false;
                            f.error = e;
                            f.password.clear();
                        }
                    }
                }
                Task::none()
            }
            Message::Rechecked(id, result) => {
                match result {
                    Ok(Some(acc)) => {
                        let _ = self.put_account(acc);
                    }
                    Ok(None) => calendars::set_status(
                        &mut self.cal_status,
                        &id,
                        json!({ "state": "ok", "message": "", "checked": calendars::now_iso() }),
                    ),
                    Err(e) => calendars::set_status(
                        &mut self.cal_status,
                        &id,
                        json!({ "state": "error", "message": e }),
                    ),
                }
                Task::none()
            }
        }
    }
}
