//! `padMenu`: the shell button, its chords, and the shell menu over a game (plan parts 7, 8
//! and 10's `gamepad.button`).
//!
//! The panel reads every pad ([`evdev`]) and runs [`button::ShellButton`] on what they send:
//! - a tap of the shell button opens the controller home, or over a game the action bound to
//!   the shell button alone (`gamepad.binds["View+Menu"]`, `menu` by default): this menu;
//! - a hold opens the square menu (not over a game: its pointing would reach the game);
//! - a chord runs its action anywhere and shows a small toast top right.
//!
//! While the menu is open the shell holds every pad with `EVIOCGRAB`, so the game sees no
//! presses, and reads them itself; closing gives them back (see [`evdev`] for every path that
//! releases a grab). Where the game can still see them (a grab that failed, a game reading the
//! pad's hidraw node) the menu says so under its title. It never takes the keyboard (that would take focus from the game). Up
//! and down move, A does it (held 1 s for quit game and the session
//! choices that end things), left and right change the volume, X dismisses a notification,
//! B goes back, and the shell button closes it again.
//!
//! "Over a game" is G1's answer ([`crate::services::gamepad`]: the owner isn't `Free`, or the
//! mode is `Game`), or a focused fullscreen window: a mouse-only game holds no pad, but View +
//! Menu still opens this menu over it (David, 2026-12-07). The pads are read here and not from
//! G1's gilrs stream because, while the menu holds them, gilrs sees nothing: the menu reads the
//! grabbed nodes itself, and reading them all the time keeps one source for the recognizer.

pub mod actions;
pub mod button;
pub mod evdev;
pub mod mapping;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use haiiro_iced::iced;
use haiiro_iced::tokens::Ink;
use haiiro_iced::{Frame, ListRow, Pixelate, hint, hr};
use iced::widget::{Column, Space, column, container, mouse_area, row, stack};
use iced::{Alignment, Element, Length, Subscription, Task, stream};

use self::actions::Action;
use self::button::{Binds, Button, Out, PadEvent, ShellButton, Which};
use self::evdev::{GRAB_FOR, Input, Node};
pub use self::mapping::Glyphs;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::panels::common;
use crate::panels::gamepad::{shut, square};
use crate::panels::session;
use crate::panels::wisp;
use crate::services::{self, audio, gamepad, hub::Handle, notifications};

/// Held this long, A does what can't be undone.
pub const HOLD_A: Duration = Duration::from_secs(1);
/// The most one tick adds to a held A: after a stall the release may still be waiting to be heard.
const STEP: Duration = Duration::from_millis(50);
/// How long a chord's toast stays.
pub const TOAST_FOR: Duration = Duration::from_millis(1500);
/// Gamepad mode that began this shortly before a tap was woken by the tap's own press.
const WOKEN: Duration = Duration::from_millis(500);
/// After the menu closed, wait this long before a screenshot, so it isn't in it.
const AFTER_CLOSE: Duration = Duration::from_millis(120);

/// Set while Settings › gamepad listens for a bind: pad input then does nothing here.
pub static REMAPPING: AtomicBool = AtomicBool::new(false);

/// Set while a question over the game has the pads ([`crate::panels::restart`]): the menu closes,
/// stays closed, and leaves the grab alone.
pub static ASKING: AtomicBool = AtomicBool::new(false);

/// The grab and [`ASKING`] are the process's: a test that opens the menu or a question holds this,
/// and starts with both let go.
#[cfg(test)]
pub fn test_pads() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    ASKING.store(false, Ordering::Relaxed);
    evdev::grab(None);
    one
}

/// The focused window the menu is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub window: u64,
    pub pid: Option<i32>,
    pub title: String,
    pub app_id: String,
}

fn listed(list: &[String], w: &hecate_ipc::Window) -> bool {
    let app = w.app_id.as_deref().unwrap_or("");
    let comm = w
        .pid
        .and_then(|p| std::fs::read_to_string(format!("/proc/{p}/comm")).ok())
        .unwrap_or_default();
    list.iter().any(|name| {
        let n = name.trim();
        !n.is_empty() && (n.eq_ignore_ascii_case(app) || n == comm.trim())
    })
}

/// The focused window, if it counts as a game: in `gamepad.games`, or fullscreen and not in
/// `gamepad.ignore` (the plan's fallback, until G1's owner check answers).
pub fn focused_game(ctx: &Ctx) -> Option<Game> {
    let c = &ctx.compositor;
    let w = c.windows.iter().find(|w| Some(w.id) == c.focused_window)?;
    let g = &ctx.config.gamepad;
    let game = listed(&g.games, w) || (w.is_fullscreen && !listed(&g.ignore, w));
    game.then(|| Game {
        window: w.id,
        pid: w.pid,
        title: w.title.clone().unwrap_or_default(),
        app_id: w.app_id.clone().unwrap_or_default(),
    })
}

/// A page of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Main,
    Session,
    Notifications,
    /// Only "quit game", for the held A: a square cell has no hold of its own.
    Quit,
    /// Wisp's overlay: pick an app, end it, change its priority.
    Wisp,
}

/// The session page's choices (boot windows and firmware need a keyboard, so not here).
pub const SESSION: &[session::Choice] = &[
    session::Choice::Lock,
    session::Choice::Sleep,
    session::Choice::Logout,
    session::Choice::Reboot,
    session::Choice::Shutdown,
];

/// Choices that end the session take a held A.
pub fn needs_hold(choice: session::Choice) -> bool {
    matches!(
        choice,
        session::Choice::Logout | session::Choice::Reboot | session::Choice::Shutdown
    )
}

#[derive(Debug, Clone)]
pub enum Message {
    Pad(Input),
    /// Pad events were missed: a release may be among them.
    Lagged,
    Tick,
    Hover(usize),
    Choose(usize),
    Close,
    Closed,
    /// Run this once the menu is off the screen.
    After(Action),
    Audio(Arc<audio::State>),
    Notes(Arc<notifications::State>),
    /// G1's pad service: owner, mode, pads, holders.
    Gamepad(Arc<gamepad::State>),
    /// The Wisp page's sampling clock.
    WispSample,
    WispSampled(Arc<hecate_sysinfo::Snapshot>, Option<f64>),
    /// What ending an app or changing its priority came to.
    WispDone(String),
    /// The programs reading a pad's hidraw node ([`hid_readers`]), looked for as the menu opened.
    HidReaders(Vec<String>),
}

/// A held A, and the row it went down on.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    pub row: usize,
    page: Page,
    /// The main page's rows follow the config: what the row was.
    action: Option<Action>,
    /// Counted by the ticks, and the last of them.
    held: Duration,
    last: Instant,
}

/// The chord toast.
#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub title: String,
    pub chord: String,
    pub until: Instant,
}

#[derive(Default)]
pub struct ShellMenu {
    pub button: ShellButton,
    /// `gamepad.button` and `gamepad.binds` as `button` was built from.
    built_from: Option<(String, BTreeMap<String, String>)>,
    /// The per-controller maps the reader was last given.
    controllers: Option<BTreeMap<String, crate::config::schema::GamepadController>>,
    pub pads: Vec<Node>,
    pub grabbed: bool,
    pub open: bool,
    mapped: bool,
    pub page: Page,
    pub current: usize,
    /// The row whose A is held.
    pub hold: Option<Held>,
    pub game: Option<Game>,
    /// The last pad input while open (the grab's deadline follows it).
    last_input: Option<Instant>,
    /// When the grab's deadline was last pushed on.
    grab_renewed: Option<Instant>,
    /// Open, but a pad button is still down: the grab waits until every one is up, so the game
    /// sees each release of a press it saw (the shell button's second release above all).
    grab_wait: bool,
    /// Pad events were missed: what is down is the reader's word until the next grab.
    lagged: bool,
    after_close: Option<Action>,
    pub toast: Option<Toast>,
    pub audio: Arc<audio::State>,
    pub notes: Arc<notifications::State>,
    pub service: Arc<gamepad::State>,
    /// What the last action said, shown under the rows ("nothing to quit", ...).
    pub note: Option<String>,
    /// The Wisp page's model and last sample, while that page is up.
    pub wisp: Option<Box<wisp::State>>,
    /// When the Wisp page was last ticked (a held X fills its ring by the time between).
    wisp_tick: Option<Instant>,
    /// Who reads a pad past the grab, through its hidraw node.
    pub hid_readers: Vec<String>,
    /// When gamepad mode last began.
    pad_mode_since: Option<Instant>,
}

impl ShellMenu {
    /// The menu's rows, from `gamepad.menu` (names nobody knows are left out).
    pub fn items(ctx: &Ctx) -> Vec<Action> {
        ctx.config
            .gamepad
            .menu
            .iter()
            .filter_map(|s| actions::parse(s))
            .collect()
    }

    /// The game the shell button is pressed over, if any: G1's owner, its mode, or the
    /// fullscreen fallback.
    pub fn game_now(&self, ctx: &Ctx) -> Option<Game> {
        let window = |id: u64| {
            ctx.compositor.windows.iter().find(|w| w.id == id).map(|w| Game {
                window: w.id,
                pid: w.pid,
                title: w.title.clone().unwrap_or_default(),
                app_id: w.app_id.clone().unwrap_or_default(),
            })
        };
        let focused = || ctx.compositor.focused_window.and_then(window);
        match &self.service.owner {
            gamepad::Owner::Game { window: Some(id), .. } | gamepad::Owner::Fullscreen { window: id } => {
                return window(*id).or_else(focused);
            }
            gamepad::Owner::Game { .. } => return focused(),
            gamepad::Owner::Free => {}
        }
        if self.service.mode == gamepad::Mode::Game {
            return focused();
        }
        focused_game(ctx)
    }

    fn rows(&self, ctx: &Ctx) -> usize {
        match self.page {
            Page::Main => Self::items(ctx).len(),
            Page::Session => SESSION.len(),
            Page::Notifications => self.notes.list.len().min(6),
            Page::Quit => 1,
            Page::Wisp => 0,
        }
    }

    /// Rebuild the recognizer when `gamepad.button` or `gamepad.binds` changed.
    fn configure(&mut self, ctx: &Ctx) {
        let g = &ctx.config.gamepad;
        evdev::set_deadzone(g.deadzone);
        if self.controllers.as_ref() != Some(&g.controllers) {
            evdev::set_controllers(&g.controllers);
            self.controllers = Some(g.controllers.clone());
            // The same press may now be another button: nothing half-seen carries over.
            self.forget_presses(ShellButton::reset);
        }
        let now = (g.button.clone(), g.binds.clone());
        if self.built_from.as_ref() == Some(&now) {
            return;
        }
        let which = Which::parse(&g.button);
        let binds = Binds::parse(&g.binds, which);
        for bad in &binds.bad {
            tracing::warn!("gamepad.binds: \"{bad}\" doesn't name the shell button and known buttons");
        }
        self.forget_presses(|b| *b = ShellButton::new(which, binds));
        self.built_from = Some(now);
    }

    /// Drop what the recognizer saw. A hold it forgets ends nowhere else: the square menu is
    /// told.
    fn forget_presses(&mut self, how: impl FnOnce(&mut ShellButton)) {
        let held = self.button.holding();
        how(&mut self.button);
        if held && !self.button.holding() {
            square::post(square::Input::Cancel);
        }
    }

    fn set_open(&mut self, open: bool, ctx: &Ctx) -> Task<Message> {
        if open == self.open || (open && (ASKING.load(Ordering::Relaxed) || shut(ctx))) {
            return Task::none();
        }
        if self.open != open {
            tracing::debug!("gamepad: shell menu {}", if open { "open" } else { "closed" });
        }
        self.open = open;
        self.hold = None;
        if open {
            self.mapped = true;
            self.page = Page::Main;
            self.current = 0;
            self.note = None;
            self.game = self.game_now(ctx);
            let now = Instant::now();
            self.last_input = Some(now);
            self.grab_wait = true;
            self.try_grab(now);
            self.hid_readers.clear();
            return Task::perform(find_hid_readers(), Message::HidReaders);
        } else {
            if !ASKING.load(Ordering::Relaxed) {
                evdev::grab(None);
            }
            self.last_input = None;
            self.grab_renewed = None;
            self.grab_wait = false;
            self.leave_wisp();
        }
        Task::none()
    }

    /// The Wisp page goes away: its corner stays, the resting overlay may show again.
    fn leave_wisp(&mut self) {
        if let Some(w) = self.wisp.take() {
            wisp::set_corner(w.overlay.corner);
        }
        self.wisp_tick = None;
        wisp::INTERACTIVE.store(false, Ordering::Relaxed);
    }

    /// Show the Wisp page (the menu is open).
    fn enter_wisp(&mut self, ctx: &Ctx) -> Task<Message> {
        let mut state = wisp::State::new();
        state.overlay.open();
        self.wisp = Some(Box::new(state));
        self.wisp_tick = Some(Instant::now());
        self.page = Page::Wisp;
        self.current = 0;
        self.hold = None;
        wisp::INTERACTIVE.store(true, Ordering::Relaxed);
        let focused = ctx.compositor.focused_window;
        Task::perform(wisp::gather(focused), |(s, f)| Message::WispSampled(s, f))
    }

    /// A button on the Wisp page.
    fn wisp_nav(&mut self, ev: PadEvent, ctx: &Ctx) -> Task<Message> {
        use hecate_wisp::overlay::Key;
        let key = match ev.button {
            Button::Up => Key::Up,
            Button::Down => Key::Down,
            Button::Left => Key::Left,
            Button::Right => Key::Right,
            Button::A => Key::A,
            Button::B => Key::B,
            Button::X => Key::X,
            Button::Y => Key::Y,
            Button::LB => Key::Prev,
            Button::RB => Key::Next,
            _ => return Task::none(),
        };
        let Some(w) = self.wisp.as_mut() else {
            return Task::none();
        };
        if !ev.pressed {
            w.overlay.release(key);
            return Task::none();
        }
        let effect = w.overlay.press(key);
        self.wisp_effect(effect, ctx)
    }

    fn wisp_effect(&mut self, effect: hecate_wisp::overlay::Effect, ctx: &Ctx) -> Task<Message> {
        use hecate_wisp::overlay::Effect;
        match effect {
            Effect::None => Task::none(),
            // back to the game: the overlay stays in its corner, at rest
            Effect::Rest => {
                actions::shell_call(crate::ipc::Call::new("wisp", "open", &[]));
                self.set_open(false, ctx)
            }
            Effect::Corner(c) => {
                wisp::set_corner(c);
                Task::none()
            }
            Effect::Run(request, ok) => {
                if ctx.config.gamepad.rumble && Handle::<gamepad::Gamepad>::is_running() {
                    Handle::<gamepad::Gamepad>::get().send(gamepad::Command::Rumble { pad: None, ms: 120 });
                }
                Task::perform(wisp::run(request), move |report| {
                    Message::WispDone(if report.ok() {
                        ok.clone()
                    } else {
                        report.summary("not done")
                    })
                })
            }
        }
    }
    /// Take the grab the open menu waits for, once no pad button is down.
    fn try_grab(&mut self, now: Instant) {
        if !self.open || !self.grab_wait || self.button.any_down() {
            return;
        }
        if self.lagged && evdev::any_down() {
            return;
        }
        self.lagged = false;
        self.grab_wait = false;
        self.grab_renewed = Some(now);
        evdev::grab(Some(now + GRAB_FOR));
    }

    /// Close, then run `action` once the menu has left the screen.
    fn close_then(&mut self, action: Action, ctx: &Ctx) -> Task<Message> {
        self.after_close = Some(action);
        self.set_open(false, ctx)
    }

    fn toast(&mut self, action: &Action, ctx: &Ctx) {
        let name = actions::NAMES
            .iter()
            .find(|n| actions::parse(n).as_ref() == Some(action))
            .copied();
        let chord = ctx
            .config
            .gamepad
            .binds
            .iter()
            .find(|(_, a)| Some(a.trim()) == name || actions::parse(a).as_ref() == Some(action))
            .map(|(k, _)| k.clone())
            .unwrap_or_default();
        self.toast = Some(Toast {
            title: actions::label(action),
            chord,
            until: Instant::now() + TOAST_FOR,
        });
    }

    /// An action from a chord, a tap or a row.
    fn act(&mut self, action: Action, ctx: &Ctx) -> Task<Message> {
        match action {
            Action::Menu => {
                if self.open {
                    self.set_open(false, ctx)
                } else {
                    self.set_open(true, ctx)
                }
            }
            Action::Wisp => {
                let opened = if self.open {
                    Task::none()
                } else {
                    self.set_open(true, ctx)
                };
                Task::batch([opened, self.enter_wisp(ctx)])
            }
            Action::QuitGame => {
                // the game kept from the last open is no use once the menu is closed
                let over = self.game.clone().filter(|_| self.open);
                self.note = quit_game(over.or_else(|| self.game_now(ctx)), ctx).err();
                if self.note.is_none() {
                    return self.set_open(false, ctx);
                }
                Task::none()
            }
            Action::Session if self.open => {
                self.page = Page::Session;
                self.current = 0;
                self.hold = None;
                Task::none()
            }
            Action::Notifications if self.open => {
                self.page = Page::Notifications;
                self.current = 0;
                self.hold = None;
                Task::none()
            }
            // Stay open: the row shows the new value.
            Action::MicMute if self.open => {
                Handle::<audio::Audio>::get()
                    .send(audio::Command::SetMute(audio::Target::DefaultSource, None));
                Task::none()
            }
            Action::GameMode | Action::Volume | Action::VolumeBy(_) if self.open => {
                actions::run(&action, &ctx.config, ctx.compositor.focused_output.as_deref());
                Task::none()
            }
            a if self.open => self.close_then(a, ctx),
            a => {
                actions::run(&a, &ctx.config, ctx.compositor.focused_output.as_deref());
                Task::none()
            }
        }
    }

    /// What the recognizer said.
    fn out(&mut self, out: Out, ctx: &Ctx) -> Task<Message> {
        let over_game = self.open || self.game_now(ctx).is_some();
        match out {
            Out::Pass(ev) => {
                if self.open {
                    return self.nav(ev, ctx);
                }
                // Not the shell's: gamepad mode's kit takes it (G1/G3).
                Task::none()
            }
            Out::Tap { .. } => {
                if self.open {
                    return self.set_open(false, ctx);
                }
                if over_game {
                    match self.button.binds.tap().and_then(actions::parse) {
                        Some(a) => self.act(a, ctx),
                        None => Task::none(),
                    }
                } else {
                    actions::shortcut(self.home_shortcut(Instant::now()));
                    Task::none()
                }
            }
            // The square menu (G5) is the desktop's only: over a game its pointing would reach
            // the game, which holds the pad. Posted in-process, in order, so a direction held
            // when the hold starts (HoldStart then HoldMove at once) isn't lost to the open.
            Out::HoldStart { .. } if !over_game => {
                square::post(square::Input::Open);
                Task::none()
            }
            Out::HoldMove { dir, .. } if !over_game => {
                square::post(square::Input::Point(square_dir(dir)));
                Task::none()
            }
            Out::HoldEnd { .. } if !over_game => {
                square::post(square::Input::Release);
                Task::none()
            }
            Out::HoldCancel { .. } => {
                square::post(square::Input::Cancel);
                Task::none()
            }
            Out::HoldStart { .. } | Out::HoldEnd { .. } | Out::HoldMove { .. } => Task::none(),
            Out::Chord { action, .. } => match actions::parse(&action) {
                Some(a) => {
                    if !matches!(a, Action::Menu) {
                        self.toast(&a, ctx);
                    }
                    self.act(a, ctx)
                }
                None => {
                    tracing::warn!("gamepad.binds: unknown action \"{action}\"");
                    Task::none()
                }
            },
        }
    }

    /// What a tap does to the controller home. Its first press may itself have woken gamepad mode,
    /// which opens the home: the tap must not close it again.
    fn home_shortcut(&self, now: Instant) -> &'static str {
        match self.pad_mode_since {
            Some(t) if now.saturating_duration_since(t) < WOKEN => "padHomeOpen",
            _ => "padHome",
        }
    }

    /// The line under the menu's title: the game, and who sees the pad now.
    pub fn pad_line(&self, leaking: bool) -> (String, bool) {
        let (pad, warn) = if leaking {
            ("the game still sees the pad".to_owned(), true)
        } else if let Some(who) = self.hid_readers.first() {
            (format!("{who} still sees the pad"), true)
        } else if self.grabbed {
            ("pad held by the shell".to_owned(), false)
        } else {
            (String::new(), false)
        };
        let game = self
            .game
            .as_ref()
            .map(|g| if g.title.is_empty() { &g.app_id } else { &g.title })
            .cloned()
            .unwrap_or_default();
        let line = [game, pad]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        (line, warn)
    }

    /// A button inside the open menu.
    fn nav(&mut self, ev: PadEvent, ctx: &Ctx) -> Task<Message> {
        if self.page == Page::Wisp {
            return self.wisp_nav(ev, ctx);
        }
        let n = self.rows(ctx);
        if !ev.pressed {
            if ev.button == Button::A && self.hold.take().is_some() {
                // let go too early: nothing happens
            }
            return Task::none();
        }
        match ev.button {
            Button::Up => {
                if n > 0 {
                    self.current = (self.current + n - 1) % n;
                }
                self.hold = None;
                Task::none()
            }
            Button::Down => {
                if n > 0 {
                    self.current = (self.current + 1) % n;
                }
                self.hold = None;
                Task::none()
            }
            Button::Left | Button::Right if self.page == Page::Main => {
                let items = Self::items(ctx);
                if items.get(self.current) == Some(&Action::Volume) {
                    let by = if ev.button == Button::Left { -0.05 } else { 0.05 };
                    let v = (self.audio.value() + by).clamp(0.0, 1.0);
                    Handle::<audio::Audio>::get()
                        .send(audio::Command::SetVolume(audio::Target::DefaultSink, v));
                }
                Task::none()
            }
            Button::A => self.press(self.current, ctx, true),
            Button::B => {
                if self.page == Page::Main {
                    self.set_open(false, ctx)
                } else {
                    self.page = Page::Main;
                    self.current = 0;
                    self.hold = None;
                    Task::none()
                }
            }
            Button::X if self.page == Page::Notifications => {
                if let Some(id) = self.note_at(self.current) {
                    Handle::<notifications::Notifications>::get()
                        .send(notifications::Command::Discard(vec![id]));
                }
                Task::none()
            }
            Button::Y if self.page == Page::Notifications => {
                Handle::<notifications::Notifications>::get().send(notifications::Command::DiscardAll);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// The notifications page's rows, newest first.
    fn note_at(&self, i: usize) -> Option<u32> {
        self.notes.list.iter().rev().nth(i).map(|n| n.id)
    }

    /// Whether row `i` of this page takes a held A.
    pub fn row_needs_hold(&self, i: usize, ctx: &Ctx) -> bool {
        match self.page {
            Page::Main => Self::items(ctx).get(i) == Some(&Action::QuitGame),
            Page::Session => SESSION.get(i).is_some_and(|c| needs_hold(*c)),
            Page::Quit => i == 0,
            Page::Notifications | Page::Wisp => false,
        }
    }

    /// A on row `i` (`pad`: from a pad, which can hold; a click or Enter can't, so it acts at
    /// once).
    fn press(&mut self, i: usize, ctx: &Ctx, pad: bool) -> Task<Message> {
        self.current = i;
        if pad && self.row_needs_hold(i, ctx) {
            self.hold = Some(Held {
                row: i,
                page: self.page,
                action: self.row_action(i, ctx),
                held: Duration::ZERO,
                last: Instant::now(),
            });
            return Task::none();
        }
        self.activate(i, ctx)
    }

    fn row_action(&self, i: usize, ctx: &Ctx) -> Option<Action> {
        (self.page == Page::Main)
            .then(|| Self::items(ctx).get(i).cloned())
            .flatten()
    }

    /// The held A, once it has been held long enough on the row it went down on.
    fn held_long_enough(&mut self, now: Instant, ctx: &Ctx) -> Option<usize> {
        let hold = self.hold.as_mut()?;
        hold.held += now.saturating_duration_since(hold.last).min(STEP);
        hold.last = now;
        if hold.held < HOLD_A {
            return None;
        }
        let hold = self.hold.take()?;
        (hold.page == self.page && hold.action == self.row_action(hold.row, ctx)).then_some(hold.row)
    }

    fn activate(&mut self, i: usize, ctx: &Ctx) -> Task<Message> {
        self.hold = None;
        match self.page {
            Page::Main => match Self::items(ctx).get(i).cloned() {
                Some(a) => self.act(a, ctx),
                None => Task::none(),
            },
            Page::Session => {
                if let Some(choice) = SESSION.get(i).copied() {
                    session::run(choice, ctx);
                    return self.set_open(false, ctx);
                }
                Task::none()
            }
            Page::Quit => self.act(Action::QuitGame, ctx),
            Page::Notifications | Page::Wisp => Task::none(),
        }
    }

    fn tick(&mut self, ctx: &Ctx) -> Task<Message> {
        let now = Instant::now();
        let mut task = Task::none();
        if shut(ctx) {
            // a hold that runs out behind the lock or a question opens nothing
            self.forget_presses(ShellButton::reset);
        }
        if self.open && (ASKING.load(Ordering::Relaxed) || shut(ctx)) {
            return self.set_open(false, ctx);
        }
        if let (Some(w), Some(last)) = (self.wisp.as_mut(), self.wisp_tick)
            && w.overlay.ticking()
        {
            let effect = w.overlay.tick(now.saturating_duration_since(last).as_secs_f32());
            task = self.wisp_effect(effect, ctx);
        }
        self.wisp_tick = Some(now);
        for out in self.button.tick(now) {
            task = Task::batch([task, self.out(out, ctx)]);
        }
        if let Some(i) = self.held_long_enough(now, ctx) {
            if ctx.config.gamepad.rumble && Handle::<gamepad::Gamepad>::is_running() {
                Handle::<gamepad::Gamepad>::get().send(gamepad::Command::Rumble { pad: None, ms: 120 });
            }
            task = Task::batch([task, self.activate(i, ctx)]);
        }
        self.try_grab(now);
        if self.toast.as_ref().is_some_and(|t| now >= t.until) {
            self.toast = None;
        }
        // The UI-side watchdog: nobody touched the pad for the grab's whole span.
        if self.open && self.last_input.is_some_and(|t| now >= t + GRAB_FOR) {
            tracing::debug!("gamepad: no pad input for {GRAB_FOR:?}, closing the shell menu");
            task = Task::batch([task, self.set_open(false, ctx)]);
        }
        task
    }

    fn pad(&mut self, input: Input, ctx: &Ctx) -> Task<Message> {
        match input {
            Input::Pads(pads) => {
                let gone: Vec<u32> = self
                    .pads
                    .iter()
                    .filter(|p| !pads.iter().any(|n| n.id == p.id))
                    .map(|p| p.id)
                    .collect();
                for id in gone {
                    self.forget_presses(|b| b.forget(id));
                }
                // a pad came or went: nothing held counts on
                self.hold = None;
                self.pads = pads;
                if self.open && self.pads.is_empty() {
                    return self.set_open(false, ctx);
                }
                Task::none()
            }
            Input::Key { .. } => Task::none(),
            Input::Grabbed(g) => {
                self.grabbed = g;
                if !g {
                    self.hold = None;
                }
                // The reader let go on its own (the deadline): the menu goes too.
                if !g && self.open {
                    return self.set_open(false, ctx);
                }
                Task::none()
            }
            Input::Event(ev) => {
                if REMAPPING.load(Ordering::Relaxed)
                    || ASKING.load(Ordering::Relaxed)
                    || shut(ctx)
                    || !ctx.config.gamepad.enable
                {
                    self.forget_presses(ShellButton::reset);
                    if self.open && shut(ctx) {
                        return self.set_open(false, ctx);
                    }
                    return Task::none();
                }
                let now = Instant::now();
                if self.open {
                    self.last_input = Some(now);
                    if !self.grab_wait
                        && self
                            .grab_renewed
                            .is_none_or(|t| now >= t + Duration::from_secs(1))
                    {
                        self.grab_renewed = Some(now);
                        evdev::grab(Some(now + GRAB_FOR));
                    }
                }
                let outs = self.button.feed(ev, now);
                let task = Task::batch(outs.into_iter().map(|o| self.out(o, ctx)).collect::<Vec<_>>());
                self.try_grab(now);
                task
            }
        }
    }
}

/// The recognizer's direction as the square menu's.
pub fn square_dir(dir: button::Dir) -> square::Dir {
    match dir {
        button::Dir::Up => square::Dir::Up,
        button::Dir::Down => square::Dir::Down,
        button::Dir::Left => square::Dir::Left,
        button::Dir::Right => square::Dir::Right,
        button::Dir::UpLeft => square::Dir::UpLeft,
        button::Dir::UpRight => square::Dir::UpRight,
        button::Dir::DownLeft => square::Dir::DownLeft,
        button::Dir::DownRight => square::Dir::DownRight,
        button::Dir::Centre => square::Dir::Centre,
    }
}

/// Close the game the menu is over: a gamescope window's game is the process in it that holds
/// a pad (never Steam itself, which would end the session); any other window is asked to close.
pub fn quit_game(game: Option<Game>, ctx: &Ctx) -> Result<(), String> {
    let Some(game) = game else {
        return Err("no game is focused".into());
    };
    if game.app_id == "gamescope" {
        let pids = game.pid.map(|p| game_in_gamescope(p as u32)).unwrap_or_default();
        if pids.is_empty() {
            return Err("quit it from Steam's own menu".into());
        }
        for pid in pids {
            // SAFETY: a plain kill(2).
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        }
        return Ok(());
    }
    let _ = ctx;
    let id = game.window;
    crate::services::hub::runtime().spawn(async move {
        let _ = crate::ipc::compositor::request(hecate_ipc::Request::Action {
            action: serde_json::json!("close"),
            target: Some(hecate_ipc::Selector::Id(id)),
        })
        .await;
    });
    Ok(())
}

/// The parent of every process, from `/proc/<pid>/stat`.
fn parents(proc_: &Path) -> BTreeMap<u32, u32> {
    let mut out = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(proc_) else {
        return out;
    };
    for e in entries.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else {
            continue;
        };
        // "pid (comm) state ppid ...": comm may hold spaces and parentheses.
        if let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r)
            && let Some(ppid) = rest.split_whitespace().nth(1).and_then(|p| p.parse().ok())
        {
            out.insert(pid, ppid);
        }
    }
    out
}

/// Every descendant of `root`.
pub fn descendants(parents: &BTreeMap<u32, u32>, root: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for (&child, &parent) in parents {
            if parent == p && !out.contains(&child) {
                out.push(child);
                frontier.push(child);
            }
        }
    }
    out
}

/// The processes under a gamescope that hold a pad node, Steam's client left out.
fn game_in_gamescope(gamescope: u32) -> Vec<u32> {
    let under = descendants(&parents(Path::new("/proc")), gamescope);
    let mut out = Vec::new();
    for node in evdev::pad_nodes() {
        for (pid, comm) in evdev::holders(&node.path) {
            if under.contains(&pid) && comm != "steam" && comm != "steamwebhelper" && !out.contains(&pid) {
                out.push(pid);
            }
        }
    }
    out
}

/// Programs that read a pad through its `hidrawN` node, which the grab doesn't cover. Steam's
/// client is left out: it reads every pad this way, and games get its virtual pad, which the
/// shell holds.
pub fn hid_readers(holders: &[gamepad::Holder]) -> Vec<String> {
    let mut out: Vec<String> = holders
        .iter()
        .filter(|h| {
            h.node
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("hidraw"))
        })
        .filter(|h| h.pid != std::process::id() as i32 && h.name != "steam")
        .map(|h| h.name.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// [`hid_readers`] now. It reads every process's descriptors, so not on the UI thread.
async fn find_hid_readers() -> Vec<String> {
    services::hub::runtime()
        .spawn_blocking(|| hid_readers(&gamepad::holders(&gamepad::Paths::default())))
        .await
        .unwrap_or_default()
}

/// The pads, as a stream for the subscription. The reader runs while it is subscribed.
pub fn pads() -> impl futures::Stream<Item = Input> {
    heard().filter_map(|i| async { i })
}

/// [`pads`], with `None` where events were missed.
fn heard() -> impl futures::Stream<Item = Option<Input>> {
    stream::channel(64, async move |mut out| {
        let mut rx = evdev::subscribe();
        loop {
            match rx.recv().await {
                Ok(i) => {
                    if out.send(Some(i)).await.is_err() {
                        break;
                    }
                }
                // a release may be among what was missed: nothing held counts on
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if out.send(None).await.is_err()
                        || out.send(Some(Input::Pads(evdev::nodes()))).await.is_err()
                    {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

impl Panel for ShellMenu {
    type Message = Message;

    fn name(&self) -> &'static str {
        "padMenu"
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
        let mut out = Vec::new();
        if self.mapped {
            // Never the keyboard: an exclusive layer takes the focus from the game's window,
            // which hecate reports as "no window focused" (and the owner check would let go).
            // The menu is the pad's; the keyboard stays the game's.
            out.push(
                Surface::layer(
                    "main",
                    On::Focused,
                    common::fullscreen(Layer::Overlay, KeyboardInteractivity::None, 0),
                )
                .namespace("pad-menu"),
            );
        }
        if self.toast.is_some() {
            out.push(
                Surface::layer(
                    "toast",
                    On::Focused,
                    LayerSpec {
                        layer: Layer::Overlay,
                        anchor: Anchor::Top | Anchor::Right,
                        size: LayerSize::px(460, 96),
                        exclusive_zone: Some(-1),
                        margin: Some(Margin {
                            top: 64,
                            right: 64,
                            ..Margin::default()
                        }),
                        keyboard: KeyboardInteractivity::None,
                        events_transparent: true,
                    },
                )
                .namespace("pad-toast"),
            );
        }
        out
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        if surface.key == "toast" {
            return view_toast(self, ctx);
        }
        view(self, ctx)
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Pad(input) => self.pad(input, ctx),
            // nothing held counts on
            Message::Lagged => {
                self.hold = None;
                self.lagged = true;
                self.forget_presses(ShellButton::reset);
                Task::none()
            }
            Message::Tick => self.tick(ctx),
            Message::Hover(i) => {
                if self.hold.is_none() {
                    self.current = i;
                }
                Task::none()
            }
            Message::Choose(i) => self.press(i, ctx, false),
            Message::Close => self.set_open(false, ctx),
            Message::Closed => {
                if self.open {
                    return Task::none();
                }
                self.mapped = false;
                match self.after_close.take() {
                    Some(a) => {
                        Task::perform(common::sleep(AFTER_CLOSE), move |_| a.clone()).map(Message::After)
                    }
                    None => Task::none(),
                }
            }
            Message::After(a) => {
                actions::run(&a, &ctx.config, ctx.compositor.focused_output.as_deref());
                Task::none()
            }
            Message::Audio(a) => {
                self.audio = a;
                Task::none()
            }
            Message::Gamepad(g) => {
                if g.mode == gamepad::Mode::Pad && self.service.mode != gamepad::Mode::Pad {
                    self.pad_mode_since = Some(Instant::now());
                }
                self.service = g;
                Task::none()
            }
            Message::WispSample => {
                if self.wisp.is_none() {
                    return Task::none();
                }
                let focused = ctx.compositor.focused_window;
                Task::perform(wisp::gather(focused), |(s, f)| Message::WispSampled(s, f))
            }
            Message::WispSampled(snap, fps) => {
                if let Some(w) = self.wisp.as_mut() {
                    w.feed(snap, fps);
                }
                Task::none()
            }
            Message::WispDone(note) => {
                if let Some(w) = self.wisp.as_mut() {
                    w.overlay.notice = Some(note);
                }
                Task::none()
            }
            Message::HidReaders(who) => {
                if !who.is_empty() {
                    tracing::debug!("gamepad: the shell menu can't hide the pad from {who:?} (hidraw)");
                }
                self.hid_readers = who;
                Task::none()
            }
            Message::Notes(n) => {
                // a new one moves the rows down: the cursor stays with its notification
                let on = self.note_at(self.current);
                self.notes = n;
                if self.page == Page::Notifications
                    && let Some(i) = self.notes.list.iter().rev().position(|n| Some(n.id) == on)
                {
                    self.current = i;
                }
                let rows = self.rows(ctx);
                if self.page == Page::Notifications && self.current >= rows {
                    self.current = rows.saturating_sub(1);
                }
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(on) => {
                self.configure(ctx);
                if !on {
                    self.open = false;
                    self.mapped = false;
                    self.toast = None;
                    self.hold = None;
                    self.grab_wait = false;
                    self.forget_presses(ShellButton::reset);
                    self.leave_wisp();
                    evdev::grab(None);
                }
                Task::none()
            }
            Event::Config => {
                self.configure(ctx);
                if !ctx.config.gamepad.enable && self.open {
                    return self.set_open(false, ctx);
                }
                Task::none()
            }
            Event::Compositor(_) => {
                // The game went away or lost focus: give the pad back.
                if self.open
                    && let Some(g) = &self.game
                    && (!ctx.compositor.windows.iter().any(|w| w.id == g.window)
                        || ctx.compositor.focused_window.is_some_and(|f| f != g.window))
                {
                    return self.set_open(false, ctx);
                }
                if self.open && ctx.locking {
                    return self.set_open(false, ctx);
                }
                Task::none()
            }
            Event::Outputs => Task::none(),
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if !ctx.config.gamepad.enable {
            return Subscription::none();
        }
        let mut subs = vec![
            Subscription::run(heard).map(|i| i.map_or(Message::Lagged, Message::Pad)),
            services::watch::<gamepad::Gamepad>(ctx).map(Message::Gamepad),
        ];
        let wisp_ticking = self.wisp.as_ref().is_some_and(|w| w.overlay.ticking());
        if self.button.deadline().is_some() || self.hold.is_some() || wisp_ticking {
            subs.push(iced::time::every(Duration::from_millis(20)).map(|_| Message::Tick));
        } else if self.open || self.toast.is_some() {
            subs.push(iced::time::every(Duration::from_millis(250)).map(|_| Message::Tick));
        }
        if self.open && self.wisp.is_some() {
            subs.push(iced::time::every(wisp::EVERY).map(|_| Message::WispSample));
        }
        if self.open {
            subs.push(services::watch::<audio::Audio>(ctx).map(Message::Audio));
            if self.page == Page::Notifications {
                subs.push(services::watch::<notifications::Notifications>(ctx).map(Message::Notes));
            }
        }
        Subscription::batch(subs)
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &[
            "padMenu",
            "padMenuOpen",
            "padMenuClose",
            "padWisp",
            "padQuitGame",
            "padCapture",
        ]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        // under the lock or a question only closing is left
        if shut(ctx) {
            return match name {
                "padMenu" | "padMenuClose" => self.set_open(false, ctx),
                _ => Task::none(),
            };
        }
        match name {
            "padMenu" => self.set_open(!self.open, ctx),
            "padMenuOpen" => self.set_open(true, ctx),
            "padMenuClose" => self.set_open(false, ctx),
            // the page that is Wisp's overlay, from a bind, a chord or the IPC
            "padWisp" => self.act(Action::Wisp, ctx),
            // "quit game" in a square cell
            "padQuitGame" => {
                let opened = self.set_open(true, ctx);
                if self.open {
                    self.leave_wisp();
                    self.page = Page::Quit;
                    self.current = 0;
                    self.hold = None;
                }
                opened
            }
            // A pad's Capture button that its dongle sends as Super+Print (GameSir's, in
            // XInput mode): a whole-output screenshot, like Capture on a Switch.
            "padCapture" => {
                actions::run(
                    &Action::Screenshot,
                    &ctx.config,
                    ctx.compositor.focused_output.as_deref(),
                );
                Task::none()
            }
            _ => Task::none(),
        }
    }
}

// ── drawing ──

/// The chord of an action as `gamepad.binds` writes it, for the row's right side.
fn chord_for(action: &Action, ctx: &Ctx) -> Option<String> {
    let binds = &ctx.config.gamepad.binds;
    let find = |want: &Action| {
        binds
            .iter()
            .find(|(_, a)| actions::parse(a).as_ref() == Some(want))
            .map(|(k, _)| k.clone())
    };
    match action {
        Action::Volume => {
            let up = binds
                .iter()
                .find(|(_, a)| matches!(actions::parse(a), Some(Action::VolumeBy(n)) if n > 0));
            let down = binds
                .iter()
                .find(|(_, a)| matches!(actions::parse(a), Some(Action::VolumeBy(n)) if n < 0));
            match (up, down) {
                (Some((u, _)), Some((d, _))) => {
                    let last = |k: &str| k.rsplit('+').next().unwrap_or("").to_owned();
                    let prefix = u.rsplit_once('+').map(|(p, _)| p).unwrap_or("");
                    Some(format!("{prefix}+{}/{}", last(u), last(d)))
                }
                (Some((k, _)), None) | (None, Some((k, _))) => Some(k.clone()),
                _ => None,
            }
        }
        a => find(a),
    }
}

/// The chord as shown: the shell button and the rest as the pad in use names them
/// ("Minus+Plus+R" on a Nintendo pad, "Back+Start+RB" on a 360).
pub fn chord_text(key: &str, which: Which, glyphs: Glyphs) -> String {
    let shell = match which {
        Which::One(b) => glyphs.label(b).to_owned(),
        Which::ViewMenu => format!("{}+{}", glyphs.label(Button::View), glyphs.label(Button::Menu)),
    };
    let Some(rest) = button::chord_of(key, which) else {
        return key.to_owned();
    };
    let mut out = shell;
    for b in rest {
        out.push('+');
        out.push_str(glyphs.label(b));
    }
    out
}

/// The glyphs of the pad in use: the map of the first real pad node read here, else G1's kind
/// of its first pad.
fn glyphs(s: &ShellMenu) -> Glyphs {
    if let Some(n) = s.pads.iter().find(|n| !n.virtual_) {
        return evdev::map_of(n).glyphs;
    }
    let layout = match s.service.pads.iter().find(|p| !p.steam_virtual) {
        Some(p) if p.kind == gamepad::Kind::X360 => mapping::Layout::X360,
        Some(_) => mapping::Layout::Xbox,
        None if s.pads.first().is_some_and(Node::is_360) => mapping::Layout::X360,
        None => mapping::Layout::Xbox,
    };
    Glyphs {
        layout,
        labels: false,
    }
}

/// A row's value: volume, mic, game mode, unread notifications.
fn value(s: &ShellMenu, action: &Action) -> Option<String> {
    match action {
        Action::Volume => Some(format!("{}", (s.audio.value() * 100.0).round() as i64)),
        Action::MicMute => s
            .audio
            .source()
            .map(|n| if n.mute { "muted".into() } else { "on".into() }),
        Action::Notifications => (s.notes.unread > 0).then(|| s.notes.unread.to_string()),
        _ => None,
    }
}

/// The hold ring stand-in: eight cells that fill over [`HOLD_A`] (G3's `pad::hold_ring` takes
/// over at the merge).
pub fn ring(progress: f32) -> String {
    let filled = (progress.clamp(0.0, 1.0) * 8.0).round() as usize;
    format!("[{}{}]", "#".repeat(filled), ".".repeat(8 - filled))
}

fn hold_progress(s: &ShellMenu, i: usize) -> f32 {
    match &s.hold {
        Some(h) if h.row == i => h.held.as_secs_f32() / HOLD_A.as_secs_f32(),
        _ => 0.0,
    }
}

fn menu<'a>(s: &'a ShellMenu, ctx: &'a Ctx) -> Element<'a, Message> {
    let which = Which::parse(&ctx.config.gamepad.button);
    let glyphs = glyphs(s);
    let mut rows = Column::new().width(Length::Fill).spacing(4.);
    let label;
    match s.page {
        Page::Main => {
            label = "shell menu";
            for (i, a) in ShellMenu::items(ctx).into_iter().enumerate() {
                let mut text = actions::label(&a);
                if let Some(v) = value(s, &a) {
                    text = format!("{text}  {v}");
                }
                let ink = match a {
                    Action::QuitGame => Ink::Love,
                    Action::Record | Action::GameMode | Action::Notifications => Ink::Gold,
                    _ => Ink::Text,
                };
                let mut r = ListRow::new(text)
                    .label_ink(ink)
                    .selected(s.current == i)
                    .tab_stop(false)
                    .on_press(Message::Choose(i));
                if a == Action::QuitGame {
                    r = r
                        .meta("hold")
                        .push(haiiro_iced::body(ring(hold_progress(s, i))).ink(Ink::Love));
                } else if let Some(c) = chord_for(&a, ctx) {
                    r = r.push(haiiro_iced::body(chord_text(&c, which, glyphs)).ink(Ink::Muted));
                }
                rows = rows.push(mouse_area(Element::from(r)).on_enter(Message::Hover(i)));
            }
        }
        Page::Session => {
            label = "shell menu: session";
            for (i, c) in SESSION.iter().enumerate() {
                let it = session::ITEMS.iter().find(|it| it.choice == *c);
                let text = it.map_or("", |it| it.text);
                let ink = it.map_or(Ink::Text, |it| it.ink);
                let mut r = ListRow::new(text)
                    .label_ink(ink)
                    .selected(s.current == i)
                    .tab_stop(false)
                    .on_press(Message::Choose(i));
                if needs_hold(*c) {
                    r = r
                        .meta("hold")
                        .push(haiiro_iced::body(ring(hold_progress(s, i))).ink(ink));
                }
                rows = rows.push(mouse_area(Element::from(r)).on_enter(Message::Hover(i)));
            }
        }
        Page::Quit => {
            label = "shell menu: quit game";
            let r = ListRow::new(actions::label(&Action::QuitGame))
                .label_ink(Ink::Love)
                .selected(true)
                .tab_stop(false)
                .on_press(Message::Choose(0))
                .meta("hold")
                .push(haiiro_iced::body(ring(hold_progress(s, 0))).ink(Ink::Love));
            rows = rows.push(Element::from(r));
        }
        // drawn by `wisp_page`, never here
        Page::Wisp => label = "shell menu: wisp",
        Page::Notifications => {
            label = "shell menu: notifications";
            if s.notes.list.is_empty() {
                rows = rows.push(haiiro_iced::body("nothing new").ink(Ink::Muted));
            }
            for (i, n) in s.notes.list.iter().rev().take(6).enumerate() {
                let r = ListRow::new(format!("{}: {}", n.app_name, n.summary))
                    .selected(s.current == i)
                    .tab_stop(false);
                rows = rows.push(mouse_area(Element::from(r)).on_enter(Message::Hover(i)));
            }
        }
    }
    let (sub, warn) = s.pad_line(evdev::leaking());
    let sub_ink = if warn { Ink::Gold } else { Ink::Muted };
    let mut f = Frame::new()
        .label(label)
        .width(560.)
        .gap(4.)
        .push(haiiro_iced::body(sub).ink(sub_ink))
        .push(Space::new().height(8.))
        .push(rows);
    if let Some(note) = &s.note {
        f = f.push(haiiro_iced::body(note.clone()).ink(Ink::Gold));
    }
    let (a, b) = match s.page {
        Page::Main => ("do it", "back to game"),
        _ => ("do it", "back"),
    };
    f = f
        .push(hr())
        .push(haiiro_iced::body("your picks, in your order · Settings › gamepad").ink(Ink::Muted))
        .foot(hint("A", a))
        .foot(hint("B", b));
    if s.page == Page::Main {
        f = f.foot(hint("←→", "volume"));
    }
    if s.page == Page::Notifications {
        f = f.foot(hint("X", "dismiss")).foot(hint("Y", "clear all"));
    }
    f.into()
}

/// Wisp's page: the overlay itself, in its corner, rather than a list in the menu's frame.
fn wisp_page<'a>(s: &'a ShellMenu, w: &'a wisp::State, ctx: &'a Ctx) -> Element<'a, Message> {
    use hecate_wisp::config::Corner;
    let reduced = common::reduced_motion(ctx);
    let body = Pixelate::new(
        hecate_wisp::overlay::view(
            &w.overlay,
            &w.snap,
            &w.history,
            w.fps,
            crate::panels::pad::kind(ctx),
        ),
        s.open,
    )
    .reduced_motion(reduced)
    .on_closed(Message::Closed);
    let (x, y) = match w.overlay.corner {
        Corner::TopLeft => (Alignment::Start, Alignment::Start),
        Corner::TopRight => (Alignment::End, Alignment::Start),
        Corner::BottomLeft => (Alignment::Start, Alignment::End),
        Corner::BottomRight => (Alignment::End, Alignment::End),
    };
    container(body)
        .padding(24.)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(x)
        .align_y(y)
        .into()
}

fn view<'a>(s: &'a ShellMenu, ctx: &'a Ctx) -> Element<'a, Message> {
    if let (Page::Wisp, Some(w)) = (s.page, s.wisp.as_deref()) {
        return wisp_page(s, w, ctx);
    }
    let reduced = common::reduced_motion(ctx);
    let body = Pixelate::new(menu(s, ctx), s.open)
        .reduced_motion(reduced)
        .on_closed(Message::Closed);
    let clickable =
        mouse_area(container(Space::new()).width(Length::Fill).height(Length::Fill)).on_press(Message::Close);
    stack([
        clickable.into(),
        container(column![body].align_x(Alignment::Start))
            .padding(64.)
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    ])
    .into()
}

fn view_toast<'a>(s: &'a ShellMenu, ctx: &Ctx) -> Element<'a, Message> {
    let Some(t) = &s.toast else {
        return Space::new().into();
    };
    let which = Which::parse(&ctx.config.gamepad.button);
    let chord = if t.chord.is_empty() {
        String::new()
    } else {
        chord_text(&t.chord, which, glyphs(s))
    };
    Frame::new()
        .label("done")
        .foam()
        .width(Length::Fill)
        .gap(4.)
        .push(row![haiiro_iced::body(t.title.clone())].align_y(Alignment::Center))
        .push(haiiro_iced::body(chord).ink(Ink::Muted))
        .into()
}
