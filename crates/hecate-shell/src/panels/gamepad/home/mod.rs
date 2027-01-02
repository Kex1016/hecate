//! `padHome`: the controller home (plan part 6, the "controller home, interactive" board). A
//! full-screen overlay below the pad bar with pages on LB/RB: home (the focused game's hero
//! band over the continue row of the six most recent games), games (the whole library in rows
//! of six, Menu filters by source, X sorts), and apps, toggles and media, which hand over to
//! those panels' pad layouts (G6). A starts or resumes the focused game ([`launch`]), Y shows
//! its details, B closes.
//!
//! Only the focused cover keeps its own colours; every other cover shows the haiiro dither
//! (`gamepad.art.dither`, default on). The art comes from the games service (G4) at tile size
//! and stays in memory for the visible tiles plus one row each way.
//!
//! How it is reached: the shell button's tap (G7) and entering pad mode (G1) call [`post`];
//! `hecate-shell msg shortcut trigger padHome` toggles it from outside, and the `padHome*`
//! shortcuts stand in for pad buttons (tests, and until the pad service drives it).

pub mod launch;
pub mod model;
mod view;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use haiiro_iced::iced;
use haiiro_iced::pad;
use iced::keyboard::key::{Named, Physical};
use iced::keyboard::{self, Key};
use iced::{Element, Subscription, Task, event};

use crate::core::arm::Arm;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::panels::common;
use crate::panels::gamepad::bus::Bus;
use crate::panels::gamepad::shut;
use crate::panels::launcher::apps;
use crate::services::gamepad::{self, Mode};
use crate::services::games::art::{self, Art, ArtKind};
use crate::services::games::{self as games, Game, GameId, Launch};

use launch::{Launches, Owner, TileState};
use model::{Dir, Model, Page};

/// The pad bar's height: the home sits below it.
pub const PAD_BAR: i32 = 64;
/// Cover tile and hero band sizes, in logical pixels (the board's).
pub const COVER: (u32, u32) = (192, 288);
/// The games page's covers: smaller, so two rows fit with their names.
pub const SMALL_COVER: (u32, u32) = (144, 216);
pub const HERO: (u32, u32) = (1520, 200);

/// What the home does, from the pad layer's commands ([`pad::Cmd`]), the keyboard or the
/// `padHome*` shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Move(Dir),
    A,
    B,
    X,
    Y,
    Menu,
    /// LB (-1) / RB (+1).
    Tab(i8),
}

/// What other parts of the shell ask of the home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Open,
    Close,
    Toggle,
    Nav(Nav),
}

static BUS: Bus<Request> = Bus::new();

/// Ask the home something, from any thread.
pub fn post(request: Request) {
    BUS.post(request);
}

fn inbox() -> impl futures::Stream<Item = Request> {
    BUS.stream()
}

#[derive(Debug, Clone)]
pub enum Message {
    Request(Request),
    /// A press: the key, where it is on the keyboard, whether it repeats, whether a widget
    /// took it.
    Key(Key, Physical, bool, bool),
    KeyUp(Physical),
    /// A home that opened itself is on screen.
    Drawn,
    Games(Arc<games::State>),
    /// The pad service: mode, owner, pads.
    Gamepad(Arc<gamepad::State>),
    /// Raw input from a pad.
    Pad(gamepad::PadEvent),
    Art(GameId, ArtKey, Option<Art>),
    Tick,
    PadTick(Instant),
    Closed,
    /// A mouse click on the veil: leaving pad mode is G1's, but the home closes.
    Close,
}

#[derive(Default)]
pub struct PadHome {
    pub open: bool,
    mapped: bool,
    pub model: Model,
    pub library: Arc<games::State>,
    /// Art in memory, by game and kind.
    art: BTreeMap<(GameId, ArtKey), Art>,
    /// Art asked for and not back yet.
    loading: BTreeSet<(GameId, ArtKey)>,
    pub launches: Launches,
    pub owner: Owner,
    /// A line at the bottom for a few seconds ("starting Saltwind…").
    pub toast: Option<(String, Instant)>,
    /// The kit's pad layer: repeat, dead zone and the glyph set of the pad in use.
    pub pad: pad::Pad,
    /// The pad service's mode, as last heard.
    pub mode: Mode,
    /// The windows there were at the last compositor event (None before the first): a new one
    /// while the home is open makes it step aside, or its exclusive keyboard would keep the
    /// window from ever getting the focus.
    known: Option<BTreeSet<u64>>,
    /// Set while a home that opened itself doesn't take keys yet.
    pub wait: Option<Wait>,
    /// How often it has opened itself, so each time is drawn anew.
    opened: u64,
}

/// A bumped pad opens the home over whatever had the keyboard, and what is typed there lands
/// on it. So it takes no key until it has been on screen a moment with none arriving, as the
/// consent dialogs do ([`Arm`]).
#[derive(Debug, Default)]
pub struct Wait {
    pub arm: Arm,
    drawn: bool,
}

impl Wait {
    /// A key went down: is the home taking keys now?
    fn press(&mut self, key: &Physical, repeat: bool) -> bool {
        if self.arm.press(key, repeat) {
            return true;
        }
        // still being typed on: the wait starts again
        if self.drawn {
            self.arm.start();
            self.arm.drawn();
        }
        false
    }
}

/// Which piece of art at which size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ArtKey {
    /// The continue row's cover.
    Cover,
    /// The games page's cover.
    SmallCover,
    Hero,
}

impl ArtKey {
    fn kind(self) -> ArtKind {
        match self {
            ArtKey::Cover | ArtKey::SmallCover => ArtKind::Cover,
            ArtKey::Hero => ArtKind::Hero,
        }
    }

    pub fn size(self) -> (u32, u32) {
        match self {
            ArtKey::Cover => COVER,
            ArtKey::SmallCover => SMALL_COVER,
            ArtKey::Hero => HERO,
        }
    }
}

const TOAST_FOR: Duration = Duration::from_secs(4);

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `gamepad.art.dither` (default on): every cover but the focused one in the haiiro dither.
pub fn dither_on(ctx: &Ctx) -> bool {
    ctx.config.gamepad.art.dither
}

/// The pad service's raw input as the kit's pad layer takes it (the same names).
pub fn kit_input(input: gamepad::Input) -> pad::Input {
    use gamepad::{Axis as A, Button as B, Input as I};
    use pad::{Axis as KA, Button as KB, Input as KI};
    let button = |b: B| match b {
        B::A => KB::A,
        B::B => KB::B,
        B::X => KB::X,
        B::Y => KB::Y,
        B::LB => KB::LB,
        B::RB => KB::RB,
        B::LT => KB::LT,
        B::RT => KB::RT,
        B::View => KB::View,
        B::Menu => KB::Menu,
        B::Guide => KB::Guide,
        B::LStick => KB::LStick,
        B::RStick => KB::RStick,
        B::Up => KB::Up,
        B::Down => KB::Down,
        B::Left => KB::Left,
        B::Right => KB::Right,
    };
    match input {
        I::Pressed(b) => KI::Pressed(button(b)),
        I::Released(b) => KI::Released(button(b)),
        I::Axis(a, v) => KI::Axis(
            match a {
                A::LeftX => KA::LeftX,
                A::LeftY => KA::LeftY,
                A::RightX => KA::RightX,
                A::RightY => KA::RightY,
                A::LT => KA::LT,
                A::RT => KA::RT,
            },
            v,
        ),
    }
}

pub fn kit_kind(kind: gamepad::Kind) -> pad::Kind {
    match kind {
        gamepad::Kind::One => pad::Kind::One,
        gamepad::Kind::X360 => pad::Kind::X360,
    }
}

impl PadHome {
    fn games(&self) -> &[Game] {
        &self.library.games
    }

    pub fn tile_state(&self, game: &Game, ctx: &Ctx) -> TileState {
        self.launches
            .state(game, &ctx.compositor.windows, &launch::proc_parent)
    }

    /// The cover at the size the page shows.
    pub fn cover(&self, id: &GameId) -> Option<&Art> {
        self.art.get(&(id.clone(), self.cover_key()))
    }

    /// The cover in the details window (always the big one).
    pub fn big_cover(&self, id: &GameId) -> Option<&Art> {
        self.art.get(&(id.clone(), ArtKey::Cover))
    }

    pub fn cover_key(&self) -> ArtKey {
        if self.model.page == Page::Games {
            ArtKey::SmallCover
        } else {
            ArtKey::Cover
        }
    }

    pub fn hero(&self, id: &GameId) -> Option<&Art> {
        self.art.get(&(id.clone(), ArtKey::Hero))
    }

    fn set_open(&mut self, open: bool) -> Task<Message> {
        if open == self.open {
            return Task::none();
        }
        self.open = open;
        self.wait = None;
        // a press held across opening or closing must not repeat into the other state
        self.pad.release_all();
        if open {
            self.mapped = true;
            self.model.details = false;
            return self.want_art();
        }
        Task::none()
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    /// Asks for the art the page shows (plus a row each way) and forgets the rest.
    fn want_art(&mut self) -> Task<Message> {
        if !self.open {
            return Task::none();
        }
        let games = self.games();
        let window = self.model.art_window(games);
        let cover = self.cover_key();
        let mut want: Vec<(Game, ArtKey)> = window.iter().map(|&i| (games[i].clone(), cover)).collect();
        if let Some(g) = self.model.focused(games) {
            if self.model.page == Page::Home {
                want.push((g.clone(), ArtKey::Hero));
            }
            if self.model.details {
                want.push((g.clone(), ArtKey::Cover));
            }
        }
        let keep: BTreeSet<(GameId, ArtKey)> = want.iter().map(|(g, k)| (g.id.clone(), *k)).collect();
        // the heroes of the continue row stay too: moving along it must not flash
        let heroes: BTreeSet<GameId> = if self.model.page == Page::Home {
            window.iter().map(|&i| games[i].id.clone()).collect()
        } else {
            BTreeSet::new()
        };
        self.art
            .retain(|k, _| keep.contains(k) || (k.1 == ArtKey::Hero && heroes.contains(&k.0)));
        let mut tasks = Vec::new();
        for (game, kind) in want {
            let key = (game.id.clone(), kind);
            if self.art.contains_key(&key) || self.loading.contains(&key) {
                continue;
            }
            self.loading.insert(key);
            let (w, h) = kind.size();
            let id = game.id.clone();
            tasks.push(Task::perform(art::load(game, kind.kind(), w, h), move |a| {
                Message::Art(id.clone(), kind, a)
            }));
        }
        Task::batch(tasks)
    }

    fn play(&mut self, ctx: &Ctx) -> Task<Message> {
        let Some(game) = self.model.focused(&self.library.games).cloned() else {
            return Task::none();
        };
        match self.tile_state(&game, ctx) {
            TileState::Starting => Task::none(),
            TileState::Running(window) => {
                self.toast(format!("back to {}", game.title));
                self.open = false;
                focus_window(window)
            }
            TileState::Idle | TileState::Failed => {
                let argv = launch::argv(&game);
                let name = argv.first().map_or("game", |p| p.rsplit('/').next().unwrap_or(p));
                let pid = apps::launch(&argv, name, None);
                if pid.is_none() {
                    self.toast(format!("couldn't run {}", argv.first().map_or("", |s| s)));
                    return Task::none();
                }
                let pid = matches!(game.launch, Launch::Desktop { .. })
                    .then_some(pid)
                    .flatten();
                self.launches
                    .start(&game, &ctx.compositor.windows, pid, Instant::now());
                self.toast(format!("starting {}…", game.title));
                Task::none()
            }
        }
    }

    /// X in the details window: Steam's properties for a Steam game.
    fn properties(&mut self) -> Task<Message> {
        let Some(game) = self.model.focused(&self.library.games) else {
            return Task::none();
        };
        if let Launch::Steam { appid } = game.launch {
            // in its own scope too: this may be what starts Steam
            let _ = apps::launch(
                &["steam".into(), format!("steam://gameproperties/{appid}")],
                "steam",
                None,
            );
        }
        Task::none()
    }

    pub fn nav(&mut self, nav: Nav, ctx: &Ctx) -> Task<Message> {
        if !self.open {
            return Task::none();
        }
        let before_focus = self.model.focused(&self.library.games).map(|g| g.id.clone());
        let task = match nav {
            Nav::Move(dir) => {
                let games = self.library.clone();
                self.model.move_focus(&games.games, dir);
                Task::none()
            }
            Nav::Tab(by) => {
                self.model.tab(by);
                Task::none()
            }
            Nav::A => match self.model.page.hands_over() {
                Some((_, call)) => {
                    let mut argv = vec!["hecate-shell".to_owned(), "msg".into()];
                    argv.extend(call.iter().map(|s| (*s).to_owned()));
                    apps::spawn(&argv);
                    self.set_open(false)
                }
                None => self.play(ctx),
            },
            Nav::B => {
                if self.model.details {
                    self.model.details = false;
                    Task::none()
                } else {
                    self.set_open(false)
                }
            }
            Nav::Y => {
                if self.model.focused(&self.library.games).is_some() {
                    self.model.details = !self.model.details;
                }
                Task::none()
            }
            Nav::X => {
                if self.model.details {
                    self.properties()
                } else if self.model.page == Page::Games {
                    let games = self.library.clone();
                    self.model.cycle_sort(&games.games);
                    Task::none()
                } else {
                    Task::none()
                }
            }
            Nav::Menu => {
                if self.model.page == Page::Games && !self.model.details {
                    self.model.cycle_filter();
                }
                Task::none()
            }
        };
        let after_focus = self.model.focused(&self.library.games).map(|g| g.id.clone());
        if before_focus != after_focus || matches!(nav, Nav::Tab(_) | Nav::X | Nav::Menu | Nav::Y) {
            return Task::batch([task, self.want_art()]);
        }
        task
    }

    /// The keyboard while the home has it: arrows, Enter, Esc, PageUp/PageDown for the pages.
    /// Typing on the keyboard leaves pad mode (G1 decides); these keys are here because the
    /// home has the keyboard focus anyway and the harness drives it this way.
    fn key(&mut self, key: Key, ctx: &Ctx) -> Task<Message> {
        let nav = match key.as_ref() {
            Key::Named(Named::ArrowLeft) => Nav::Move(Dir::Left),
            Key::Named(Named::ArrowRight) => Nav::Move(Dir::Right),
            Key::Named(Named::ArrowUp) => Nav::Move(Dir::Up),
            Key::Named(Named::ArrowDown) => Nav::Move(Dir::Down),
            Key::Named(Named::Enter) => Nav::A,
            Key::Named(Named::Escape) => Nav::B,
            Key::Named(Named::PageUp) => Nav::Tab(-1),
            Key::Named(Named::PageDown) => Nav::Tab(1),
            Key::Character("y") => Nav::Y,
            Key::Character("x") => Nav::X,
            Key::Character("m") => Nav::Menu,
            _ => return Task::none(),
        };
        self.nav(nav, ctx)
    }

    fn cmds(&mut self, cmds: Vec<pad::Cmd>, ctx: &Ctx) -> Task<Message> {
        let mut tasks = Vec::new();
        for cmd in cmds {
            let nav = match cmd {
                pad::Cmd::Move(d) => Nav::Move(d),
                pad::Cmd::A => Nav::A,
                pad::Cmd::B => Nav::B,
                pad::Cmd::X => Nav::X,
                pad::Cmd::Y => Nav::Y,
                pad::Cmd::Menu => Nav::Menu,
                pad::Cmd::Tab(by) => Nav::Tab(by),
                // no sliders, no scrolling list and no hold parts on the home
                pad::Cmd::Step(_) | pad::Cmd::Scroll(_) | pad::Cmd::HoldDone(_) => continue,
            };
            tasks.push(self.nav(nav, ctx));
        }
        Task::batch(tasks)
    }

    fn settle(&mut self, ctx: &Ctx) {
        let started = self.launches.settle(
            &self.library.games,
            &ctx.compositor.windows,
            &self.owner,
            ctx.compositor.focused_window,
            Instant::now(),
            &launch::proc_parent,
        );
        for id in started {
            if let Some(g) = self.library.games.iter().find(|g| g.id == id) {
                self.toast(format!("{} is running", g.title));
            }
            // the game has the screen: the home steps aside
            self.open = false;
        }
        if let Some((_, at)) = &self.toast
            && at.elapsed() >= TOAST_FOR
        {
            self.toast = None;
        }
    }

    /// A window mapped while the home was open: it steps aside for it.
    fn windows_changed(&mut self, ctx: &Ctx) -> Task<Message> {
        let now: BTreeSet<u64> = ctx.compositor.windows.iter().map(|w| w.id).collect();
        let appeared = self
            .known
            .as_ref()
            .is_some_and(|known| now.iter().any(|id| !known.contains(id)));
        self.known = Some(now);
        if appeared && self.open {
            return self.set_open(false);
        }
        Task::none()
    }

    fn request(&mut self, r: Request, ctx: &Ctx) -> Task<Message> {
        if shut(ctx) && r != Request::Close {
            return Task::none();
        }
        match r {
            Request::Open => self.set_open(true),
            Request::Close => self.set_open(false),
            Request::Toggle => self.set_open(!self.open),
            Request::Nav(n) => self.nav(n, ctx),
        }
    }

    /// The pad service's state: entering gamepad mode opens the home (when nothing else of the
    /// shell is open), leaving it closes the home, and the owner answer settles launches.
    pub fn gamepad(&mut self, state: &gamepad::State, ctx: &Ctx) -> Task<Message> {
        let was = self.mode;
        self.mode = state.mode;
        if let Some(p) = state.pads.first() {
            self.pad.set_kind(kit_kind(p.kind));
        }
        self.pad.set_dead_zone(ctx.config.gamepad.deadzone as f32);
        if self.owner != state.owner {
            self.owner = state.owner.clone();
            self.settle(ctx);
        }
        match (was, state.mode) {
            (Mode::Pad, Mode::Pad) => Task::none(),
            (_, Mode::Pad) if !self.open && !shell_busy(ctx) && !shut(ctx) => {
                self.opened += 1;
                let task = self.set_open(true);
                self.wait = Some(Wait::default());
                task
            }
            (Mode::Pad, _) => self.set_open(false),
            _ => Task::none(),
        }
    }
}

/// Whether another shell overlay is up (the plan: entering pad mode opens the home only when
/// nothing else of the shell is open; the open panel switches to its pad layout in place). The
/// shell's own layers aren't in hecate's window list, so this asks the panels' shared flag.
// TODO(G1/G6): the pad mode service knows which panel is open; ask it instead.
fn shell_busy(_ctx: &Ctx) -> bool {
    false
}

fn focus_window(id: u64) -> Task<Message> {
    crate::services::hub::runtime().spawn(async move {
        let _ = crate::ipc::compositor::request(hecate_ipc::Request::Action {
            action: serde_json::json!("focus"),
            target: Some(hecate_ipc::Selector::Id(id)),
        })
        .await;
    });
    Task::none()
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            repeat,
            ..
        }) => Some(Message::Key(
            key,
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

const SHORTCUTS: &[&str] = &[
    "padHome",
    "padHomeOpen",
    "padHomeClose",
    "padHomeUp",
    "padHomeDown",
    "padHomeLeft",
    "padHomeRight",
    "padHomeA",
    "padHomeB",
    "padHomeX",
    "padHomeY",
    "padHomeMenu",
    "padHomeLB",
    "padHomeRB",
];

impl Panel for PadHome {
    type Message = Message;

    fn name(&self) -> &'static str {
        "padHome"
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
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
            common::fullscreen(Layer::Overlay, keyboard, PAD_BAR),
        )]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        // always: a root that comes and goes would start the window's animation over
        common::drawn(view::view(self, ctx), self.opened, Message::Drawn)
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Request(r) => self.request(r, ctx),
            Message::Key(key, physical, repeat, captured) => {
                if !self.open || captured {
                    return Task::none();
                }
                if let Some(wait) = self.wait.as_mut()
                    && !wait.press(&physical, repeat)
                {
                    return Task::none();
                }
                self.wait = None;
                self.key(key, ctx)
            }
            Message::KeyUp(physical) => {
                if let Some(wait) = self.wait.as_mut() {
                    wait.arm.release(&physical);
                }
                Task::none()
            }
            Message::Drawn => {
                if let Some(wait) = self.wait.as_mut() {
                    wait.drawn = true;
                    wait.arm.drawn();
                }
                Task::none()
            }
            Message::Gamepad(state) => self.gamepad(&state, ctx),
            Message::Pad(ev) => {
                // one already on its way as the lock came up is not played
                if !self.open || shut(ctx) {
                    return Task::none();
                }
                let cmds = self.pad.input(kit_input(ev.input), Instant::now());
                self.cmds(cmds, ctx)
            }
            Message::Games(state) => {
                let before = self.model.focused(&self.library.games).map(|g| g.id.clone());
                self.library = state;
                let games = self.library.clone();
                self.model.library_changed(before, &games.games);
                self.settle(ctx);
                self.want_art()
            }
            Message::Art(id, kind, art) => {
                let key = (id, kind);
                self.loading.remove(&key);
                if let Some(a) = art {
                    self.art.insert(key, a);
                }
                Task::none()
            }
            Message::Tick => {
                self.settle(ctx);
                Task::none()
            }
            Message::PadTick(now) => {
                if shut(ctx) {
                    return Task::none();
                }
                let cmds = self.pad.tick(now);
                self.cmds(cmds, ctx)
            }
            Message::Close => self.set_open(false),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                    self.art.clear();
                }
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(false) => {
                self.open = false;
                self.mapped = false;
                self.art.clear();
            }
            Event::Compositor(_) => {
                if self.launches.any() {
                    self.settle(ctx);
                }
                return self.windows_changed(ctx);
            }
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run(inbox).map(Message::Request),
            crate::services::watch::<gamepad::Gamepad>(ctx).map(Message::Gamepad),
        ];
        // never under the lock or the polkit dialog (N18 #2)
        if self.open && !shut(ctx) {
            subs.push(gamepad::events().map(Message::Pad));
        }
        // the library is loaded while the home is up or a launch is being watched
        if self.mapped || self.launches.any() {
            subs.push(crate::services::watch::<games::Games>(ctx).map(Message::Games));
        }
        if self.open {
            subs.push(self.pad.subscription().map(Message::PadTick));
        }
        if self.launches.any() || self.toast.is_some() {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick));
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

    fn shortcuts(&self) -> &'static [&'static str] {
        SHORTCUTS
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        // under the lock or a question the home only closes (N18 #2)
        if shut(ctx) {
            return match name {
                "padHome" | "padHomeClose" | "padHomeB" => self.set_open(false),
                _ => Task::none(),
            };
        }
        let nav = match name {
            "padHome" => return self.set_open(!self.open),
            "padHomeOpen" => return self.set_open(true),
            "padHomeClose" => return self.set_open(false),
            "padHomeUp" => Nav::Move(Dir::Up),
            "padHomeDown" => Nav::Move(Dir::Down),
            "padHomeLeft" => Nav::Move(Dir::Left),
            "padHomeRight" => Nav::Move(Dir::Right),
            "padHomeA" => Nav::A,
            "padHomeB" => Nav::B,
            "padHomeX" => Nav::X,
            "padHomeY" => Nav::Y,
            "padHomeMenu" => Nav::Menu,
            "padHomeLB" => Nav::Tab(-1),
            "padHomeRB" => Nav::Tab(1),
            _ => return Task::none(),
        };
        self.nav(nav, ctx)
    }
}
