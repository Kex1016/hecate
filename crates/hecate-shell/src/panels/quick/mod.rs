//! `quick`: the quick panel (`modules/ii/sidebarRight/`), Mod+N. One window on the right under
//! the bar: who and how long, nine toggle chips, volume, mic and brightness, the notification
//! list, then calendar, to-do and timer tabs. A chip's list (wifi, bluetooth, VPN, night light,
//! output, input) opens in place of the sliders and the notifications; Esc or « back returns.
//!
//! The panel also owns Game Mode (`gameMode` target) and the pomodoro, stopwatch and countdown,
//! which keep running while it is closed.
//!
//! It reads the notification list from the native notification server: list `notify` as well,
//! or the QML shell keeps the bus name and this list stays empty. (Chips with a list open it
//! on a right click or Shift+Enter, where the QML shell used a long press.)

pub mod alarm;
mod lists;
pub mod pad;
pub mod support;
pub mod timer;
pub mod todo;
pub mod toggles;
mod view;

use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced;
use iced::keyboard::{self, Key, key::Named};
use iced::{Element, Subscription, Task, event};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::bar::fmt::Now;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::services::network::tailscale;
use crate::services::sunset;
use crate::services::{self, Handle, audio, bluetooth, brightness, idle, network, notifications};
use haiiro_iced::pad as kit;
use std::time::Instant;
use timer::Timers;
use todo::Item;

/// The id of the new-task field.
pub const TODO_FIELD: &str = "quick-todo";
/// The id of the Wi-Fi password field.
pub const WIFI_FIELD: &str = "quick-wifi-password";

/// The list a chip opens in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Wifi,
    Bluetooth,
    Vpn,
    NightLight,
    Sink,
    Source,
}

impl ListKind {
    /// The names `quickPanel list` takes.
    pub fn parse(name: &str) -> Option<ListKind> {
        Some(match name {
            "wifi" => ListKind::Wifi,
            "bluetooth" => ListKind::Bluetooth,
            "vpn" => ListKind::Vpn,
            "nightLight" => ListKind::NightLight,
            "sink" => ListKind::Sink,
            "source" => ListKind::Source,
            _ => return None,
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            ListKind::Wifi => "wifi",
            ListKind::Bluetooth => "bluetooth",
            ListKind::Vpn => "vpn",
            ListKind::NightLight => "night light",
            ListKind::Sink => "output",
            ListKind::Source => "input",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Calendar,
    Todo,
    Timer,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Calendar, Tab::Todo, Tab::Timer];

    pub fn name(self) -> &'static str {
        match self {
            Tab::Calendar => "calendar",
            Tab::Todo => "todo",
            Tab::Timer => "timer",
        }
    }

    pub fn parse(name: &str) -> Option<Tab> {
        Tab::ALL.into_iter().find(|t| t.name() == name)
    }
}

/// The timer tab's mode after pomodoro, stopwatch and countdown.
pub const ALARM_MODE: usize = 3;

/// The toggle chips, in the grid's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    Wifi,
    Bluetooth,
    Vpn,
    NightLight,
    Dnd,
    IdleInhibit,
    GameMode,
    EasyEffects,
    Mic,
}

/// A slider being dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Knob {
    Volume,
    Mic,
    Brightness,
    Warmth,
    Dim,
    SinkApp(u32),
    SourceApp(u32),
}

/// What a header button does once the panel is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Lock,
    Settings,
    Power,
}

#[derive(Debug, Clone)]
pub enum Message {
    Nop,
    Key(Key, keyboard::Modifiers, bool),
    Close,
    Closed,
    Notes(Arc<notifications::State>),
    Audio(Arc<audio::State>),
    Bright(Arc<brightness::State>),
    Net(Arc<network::State>),
    Bt(Arc<bluetooth::State>),
    Idle(Arc<idle::State>),
    /// Every 30 s while open: ages, uptime, the clock.
    Tick,
    TimerTick,
    StopwatchTick,
    Toggle(Chip),
    Open(ListKind),
    Back,
    Slide(Knob, f32),
    SlideEnd,
    Then(Then),
    Tab(Tab),
    // notifications
    NoteClick(u32),
    NoteDiscard(u32),
    NoteInvoke(u32, String),
    NoteDismiss(u32, String),
    ClearAll,
    // lists
    Rescan,
    Settings(&'static str),
    WifiTap(String),
    WifiPassword(haiiro_iced::Typed),
    WifiSubmit,
    BtTap(String),
    BtForget(String),
    BtScan,
    SetDefault(ListKind, String),
    AppMute(ListKind, u32, bool),
    MixerSettings,
    /// Tailscale, for the VPN list.
    Ts(Arc<tailscale::State>),
    TsTap,
    VpnTap(String),
    VpnDelete(String),
    VpnImport,
    VpnPicked(Option<std::path::PathBuf>),
    NightToggle,
    NightAuto,
    /// The night light's hours, at each of them and after a set clock or a new time zone: the
    /// schedule looks again (with what `night_active` says).
    NightTimes(Arc<sunset::State>),
    NightCheck(bool),
    // probes
    GameModeIs(bool),
    NightIs(bool),
    EasyIs(bool, bool),
    // tabs
    CalShift(i32),
    CalReset,
    TodoInput(String),
    TodoAdd,
    TodoToggle(usize),
    TodoDelete(usize),
    TimerMode(usize),
    TimerToggle,
    TimerLap,
    TimerAdd(i64),
    TimerReset,
    Alarm(alarm::Message),
    // pad mode (plan part 5)
    Pad(kit::Input),
    PadTick(Instant),
    PadEvent(kit::Event),
    /// LT/RT on a focused slider: set it and let go.
    PadSlide(Knob, f32),
    Gamepad(Arc<services::gamepad::State>),
}

pub struct Quick {
    pub(crate) open: bool,
    mapped: bool,
    pub(crate) list: Option<ListKind>,
    pub(crate) tab: Tab,
    pub(crate) notes: Arc<notifications::State>,
    pub(crate) audio: Arc<audio::State>,
    pub(crate) bright: Arc<brightness::State>,
    pub(crate) net: Arc<network::State>,
    pub(crate) bt: Arc<bluetooth::State>,
    pub(crate) idle: Arc<idle::State>,
    pub(crate) game_mode: bool,
    pub(crate) night: bool,
    pub(crate) night_schedule: toggles::Schedule,
    /// Empty until the sunset service has worked them out.
    pub(crate) night_times: Arc<sunset::State>,
    pub(crate) gamma: i64,
    /// `None` until probed.
    pub(crate) easy_available: bool,
    pub(crate) easy_active: bool,
    pub(crate) vpn: toggles::Vpn,
    pub(crate) vpn_confirm: String,
    pub(crate) ts: Arc<tailscale::State>,
    pub(crate) todo: Vec<Item>,
    pub(crate) todo_input: String,
    pub(crate) timers: Timers,
    pub(crate) timer_mode: usize,
    /// The timer tab's alarm mode.
    pub(crate) alarms: alarm::Alarms,
    /// The day a reminder's "open" asked the calendar to show.
    pub(crate) asked_day: Option<(i32, u32, u32)>,
    pub(crate) cal: (i32, u32),
    pub(crate) now: Now,
    pub(crate) now_ms: i64,
    pub(crate) wifi_password: haiiro_iced::Typed,
    pub(crate) drag: Option<(Knob, f32)>,
    pub(crate) user: String,
    pub(crate) host: String,
    pub(crate) uptime: String,
    /// Keeps the notification server running while the panel is up.
    notes_handle: Option<Handle<notifications::Notifications>>,
    pub(crate) pad: kit::Pad,
}

impl Default for Quick {
    fn default() -> Self {
        let now = Now::local();
        Quick {
            open: false,
            mapped: false,
            list: None,
            tab: Tab::Calendar,
            notes: Default::default(),
            audio: Default::default(),
            bright: Default::default(),
            net: Default::default(),
            bt: Default::default(),
            idle: Default::default(),
            game_mode: false,
            night: false,
            night_schedule: toggles::Schedule::default(),
            night_times: Default::default(),
            gamma: 100,
            easy_available: false,
            easy_active: false,
            vpn: Default::default(),
            vpn_confirm: String::new(),
            ts: Default::default(),
            todo: Vec::new(),
            todo_input: String::new(),
            timers: Timers::new(&Default::default()),
            timer_mode: 0,
            alarms: Default::default(),
            asked_day: None,
            cal: (now.year, now.month),
            now,
            now_ms: support::now_ms(),
            wifi_password: Default::default(),
            drag: None,
            user: String::new(),
            host: String::new(),
            uptime: String::new(),
            notes_handle: None,
            pad: kit::Pad::default(),
        }
    }
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_owned())
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "localhost".into())
}

/// `/proc/uptime` as the panel shows it: `1d 3h 12m`, `3h 12m`, `12m`.
pub fn uptime_text(seconds: u64) -> String {
    let (d, h, m) = (seconds / 86_400, (seconds % 86_400) / 3600, (seconds % 3600) / 60);
    let mut parts = Vec::new();
    if d > 0 {
        parts.push(format!("{d}d"));
    }
    if d > 0 || h > 0 {
        parts.push(format!("{h}h"));
    }
    parts.push(format!("{m}m"));
    parts.join(" ")
}

fn read_uptime() -> String {
    let secs = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|t| t.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()))
        .unwrap_or(0.0);
    uptime_text(secs as u64)
}

impl Quick {
    /// Brings the shared state in line with the config (timer lengths, who the user is).
    fn sync_config(&mut self, ctx: &Ctx) {
        let cfg = &ctx.config.time.pomodoro;
        if !self.timers.pomodoro.running {
            self.timers.pomodoro.left = self.timers.pomodoro.lap(cfg);
        }
        self.user = if ctx.config.profile.display_name.is_empty() {
            common::user()
        } else {
            ctx.config.profile.display_name.clone()
        };
        self.gamma = self.gamma.clamp(25, 100);
    }

    /// Turns the calendar to the day a reminder's "open" asked for.
    fn show_asked_day(&mut self) {
        let Some(at) = crate::services::schedule::face::take_asked_day() else {
            return;
        };
        let day = crate::panels::widgets::time::Local::at(at);
        self.asked_day = Some((day.year, day.month, day.day));
        self.cal = (day.year, day.month);
    }

    fn set_open(&mut self, open: bool, ctx: &Ctx) -> Task<Message> {
        if open == self.open {
            return Task::none();
        }
        self.open = open;
        crate::services::schedule::face::quick_panel(open);
        if !open {
            let leaving = self.list;
            self.list = None;
            self.drag = None;
            self.asked_day = None;
            self.alarms.form = None;
            self.wifi_password.clear();
            let mut tasks = vec![];
            if let Some(h) = &self.notes_handle {
                h.send(notifications::Command::InhibitPopups(false));
            }
            if leaving == Some(ListKind::Bluetooth) {
                Handle::<bluetooth::Bluetooth>::get().send(bluetooth::Command::StopDiscovery);
            }
            tasks.push(Task::none());
            return Task::batch(tasks);
        }
        self.mapped = true;
        self.now = Now::local();
        self.now_ms = support::now_ms();
        self.cal = (self.now.year, self.now.month);
        self.host = hostname();
        self.uptime = read_uptime();
        self.todo = todo::load();
        self.sync_config(ctx);
        let handle = self.notes_handle.get_or_insert_with(Handle::get);
        handle.send(notifications::Command::TimeoutAll);
        handle.send(notifications::Command::MarkAllRead);
        handle.send(notifications::Command::InhibitPopups(true));
        Task::batch([
            Task::perform(toggles::night_active(), Message::NightIs),
            Task::perform(
                async {
                    (
                        toggles::easyeffects_available().await,
                        toggles::easyeffects_active().await,
                    )
                },
                |(a, b)| Message::EasyIs(a, b),
            ),
            self.pad_open(),
        ])
    }

    /// The panel just opened: its surface has no widget tree yet for a focus operation to
    /// walk, so the focus starts on the top row by name.
    fn pad_open(&mut self) -> Task<Message> {
        self.pad.release_all();
        self.pad.set_focus(Some(pad::WIFI.into()));
        Task::none()
    }

    /// Opening (or a list opening in place) starts the pad focus at the top.
    fn pad_reset(&mut self) -> Task<Message> {
        self.pad.release_all();
        self.pad.set_focus(None);
        kit::focus_first(Message::PadEvent)
    }

    /// The pad's commands: B leaves the password field, then the list, then the panel.
    fn pad_cmds(&self, cmds: Vec<kit::Cmd>) -> Task<Message> {
        let (typing, list) = (pad::typing(self), self.list.is_some());
        pp::handle(&self.pad, cmds, Message::PadEvent, move |cmd| match cmd {
            kit::Cmd::B if typing => Some(Message::Key(Key::Named(Named::Escape), Default::default(), false)),
            kit::Cmd::B if list => Some(Message::Back),
            kit::Cmd::B => Some(Message::Close),
            _ => None,
        })
    }

    fn open_list(&mut self, kind: ListKind) -> Task<Message> {
        if self.list == Some(ListKind::Bluetooth) && kind != ListKind::Bluetooth {
            Handle::<bluetooth::Bluetooth>::get().send(bluetooth::Command::StopDiscovery);
        }
        self.list = Some(kind);
        self.vpn_confirm.clear();
        match kind {
            ListKind::Wifi => {
                let h = Handle::<network::Network>::get();
                h.send(network::Command::SetWifiEnabled(true));
                h.send(network::Command::Rescan);
            }
            ListKind::Bluetooth => {
                let h = Handle::<bluetooth::Bluetooth>::get();
                h.send(bluetooth::Command::SetPowered(true));
                h.send(bluetooth::Command::StartDiscovery);
            }
            ListKind::Vpn => Handle::<tailscale::Tailscale>::get().send(tailscale::Command::Refresh),
            _ => {}
        }
        self.pad_reset()
    }

    fn back(&mut self) {
        if self.list == Some(ListKind::Bluetooth) {
            Handle::<bluetooth::Bluetooth>::get().send(bluetooth::Command::StopDiscovery);
        }
        if self.net.asking_password.is_some() {
            Handle::<network::Network>::get().send(network::Command::CancelPassword);
        }
        self.list = None;
    }

    /// The output the sliders and brightness belong to.
    pub(crate) fn output(&self, ctx: &Ctx) -> Option<String> {
        ctx.compositor
            .focused_output
            .clone()
            .or_else(|| self.bright.monitors.first().map(|m| m.output.clone()))
    }

    pub(crate) fn brightness(&self, ctx: &Ctx) -> Option<f64> {
        let out = self.output(ctx)?;
        self.bright.monitor(&out).map(|m| m.brightness)
    }

    fn toggle(&mut self, chip: Chip, _ctx: &Ctx) -> Task<Message> {
        match chip {
            Chip::Wifi => Handle::<network::Network>::get().send(network::Command::ToggleWifi),
            Chip::Bluetooth => Handle::<bluetooth::Bluetooth>::get().send(bluetooth::Command::TogglePower),
            Chip::Vpn => {
                let net = Handle::<network::Network>::get();
                if let Some(active) = self.vpn.active_profile() {
                    net.send(network::Command::Deactivate(active.uuid.clone()));
                } else if let Some(first) = self.vpn.profiles.first() {
                    net.send(network::Command::Activate(first.uuid.clone()));
                } else if toggles::tailscale_present(&self.ts) && self.ts.can_change {
                    // no profile of NetworkManager's: the chip is Tailscale's
                    Handle::<tailscale::Tailscale>::get().send(tailscale::Command::ToggleRunning);
                } else {
                    // nothing to bring up yet: the list says how to add one
                    return self.open_list(ListKind::Vpn);
                }
            }
            Chip::NightLight => {
                let on = !self.night;
                self.night = on;
                let now = Now::local();
                self.night_schedule.manual(now.hour * 60 + now.minute);
                let kelvin = _ctx.config.light.night.color_temperature;
                return Task::perform(toggles::set_night(on, kelvin), |_| Message::Nop);
            }
            Chip::Dnd => {
                let silent = !self.notes.silent;
                self.notes_handle
                    .get_or_insert_with(Handle::get)
                    .send(notifications::Command::SetSilent(silent));
            }
            Chip::IdleInhibit => Handle::<idle::Idle>::get().send(idle::Command::Inhibit(None)),
            Chip::GameMode => return self.set_game_mode(!self.game_mode),
            Chip::EasyEffects => {
                if !self.easy_available {
                    return Task::none();
                }
                let on = !self.easy_active;
                self.easy_active = on;
                return Task::perform(toggles::set_easyeffects(on), |_| Message::Nop);
            }
            Chip::Mic => Handle::<audio::Audio>::get()
                .send(audio::Command::SetMute(audio::Target::DefaultSource, None)),
        }
        Task::none()
    }

    fn set_game_mode(&mut self, on: bool) -> Task<Message> {
        self.game_mode = on;
        // Game Mode holds lock and screen-off (plan part 3).
        crate::services::idle::hold(crate::services::idle::Source::GameMode, on);
        common::GAME_MODE.store(on, std::sync::atomic::Ordering::Relaxed);
        Task::perform(toggles::set_game_mode(on), |_| Message::Nop)
    }

    fn slide(&mut self, knob: Knob, v: f32, ctx: &Ctx) {
        self.drag = Some((knob, v));
        let frac = (v / 100.).clamp(0., 1.) as f64;
        match knob {
            Knob::Volume => Handle::<audio::Audio>::get()
                .send(audio::Command::SetVolume(audio::Target::DefaultSink, frac)),
            Knob::Mic => Handle::<audio::Audio>::get()
                .send(audio::Command::SetVolume(audio::Target::DefaultSource, frac)),
            Knob::Brightness => {
                if let Some(output) = self.output(ctx) {
                    Handle::<brightness::Brightness>::get()
                        .send(brightness::Command::Set { output, value: frac });
                }
            }
            Knob::SinkApp(i) => Handle::<audio::Audio>::get()
                .send(audio::Command::SetVolume(audio::Target::SinkInput(i), frac)),
            Knob::SourceApp(i) => Handle::<audio::Audio>::get()
                .send(audio::Command::SetVolume(audio::Target::SourceOutput(i), frac)),
            // applied on release
            Knob::Warmth | Knob::Dim => {}
        }
    }

    fn slide_end(&mut self) -> Task<Message> {
        let Some((knob, v)) = self.drag.take() else {
            return Task::none();
        };
        match knob {
            Knob::Warmth => {
                let kelvin = (v / 100.).round() as i64 * 100;
                common::set_config("light.night.colorTemperature", kelvin.into());
                if self.night {
                    return Task::perform(toggles::set_night(true, kelvin), |_| Message::Nop);
                }
                Task::none()
            }
            Knob::Dim => {
                self.gamma = (v.round() as i64).clamp(25, 100);
                let g = self.gamma;
                Task::perform(toggles::set_gamma(g), |_| Message::Nop)
            }
            _ => Task::none(),
        }
    }

    fn key(&mut self, key: Key, modifiers: keyboard::Modifiers, captured: bool, ctx: &Ctx) -> Task<Message> {
        if !self.open {
            return Task::none();
        }
        match key.as_ref() {
            Key::Named(Named::Escape) => {
                if self.alarm_shown() && self.alarms.form.is_some() {
                    self.alarms.form = None;
                } else if self.net.asking_password.is_some() {
                    Handle::<network::Network>::get().send(network::Command::CancelPassword);
                    self.wifi_password.clear();
                } else if self.list.is_some() {
                    self.back();
                } else {
                    return self.set_open(false, ctx);
                }
            }
            Key::Named(Named::Enter) if !captured && modifiers.shift() => {
                // handled by the focused chip (Shift+Enter opens its list)
            }
            _ if !captured && modifiers.is_empty() && self.alarm_shown() => {
                if let Some(message) = self.alarms.key(&key) {
                    return self.alarm(message, ctx);
                }
            }
            _ => {}
        }
        Task::none()
    }

    /// Whether the timer tab shows the alarms.
    fn alarm_shown(&self) -> bool {
        self.tab == Tab::Timer && self.timer_mode == ALARM_MODE && self.list.is_none()
    }

    fn alarm(&mut self, message: alarm::Message, ctx: &Ctx) -> Task<Message> {
        match self.alarms.update(message, &ctx.config) {
            alarm::Then::FocusLabel => common::focus(alarm::LABEL_FIELD),
            alarm::Then::Nothing => Task::none(),
        }
    }

    fn timer_cfg<'a>(&self, ctx: &'a Ctx) -> &'a crate::config::schema::Pomodoro {
        &ctx.config.time.pomodoro
    }

    fn alert(&self, alert: Option<timer::Alert>, ctx: &Ctx) {
        let Some(a) = alert else { return };
        let message = a.message;
        let title = a.title;
        crate::panels::launcher::apps::sh_args("notify-send \"$1\" \"$2\" -a Shell", &[title, &message]);
        if ctx.config.sounds.pomodoro {
            crate::services::sounds::play("alarm-clock-elapsed", &ctx.config);
        }
    }
}

/// What the mixer button runs: Settings › sound, unless the config names a program.
fn mixer(program: &str) -> String {
    if !program.trim().is_empty() {
        return program.to_owned();
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| "hecate-shell".into());
    format!("{} msg settings open sound", support::q(&exe.to_string_lossy()))
}

fn keys(event: iced::Event, status: event::Status, id: iced::window::Id) -> Option<Message> {
    support::keys(event, status, id).map(|(k, m, c)| Message::Key(k, m, c))
}

impl Panel for Quick {
    type Message = Message;

    fn name(&self) -> &'static str {
        "quick"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        // pad mode bookkeeping (the core asks for surfaces after every message): the pad
        // bar's crumb, and part 9's text field that keeps gamepad mode on
        pp::set_open("quick", kit::Icon::Quick, self.open);
        pp::set_typing("quick", pad::typing(self) && pp::on(ctx));
        if !self.mapped {
            return vec![];
        }
        let keyboard = if self.open && pp::on(ctx) {
            // no pointer to click into it: the keys come here (the Wi-Fi password, part 9)
            KeyboardInteractivity::Exclusive
        } else if self.open {
            KeyboardInteractivity::OnDemand
        } else {
            KeyboardInteractivity::None
        };
        vec![
            Surface::layer(
                "main",
                On::Focused,
                common::fullscreen(Layer::Top, keyboard, pp::bar_height(ctx) as i32),
            )
            .namespace("sidebarRight"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        haiiro_iced::focus::walk(if pp::on(ctx) {
            pad::view(self, ctx)
        } else {
            view::view(self, ctx)
        })
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Nop => {}
            Message::Key(key, modifiers, captured) => return self.key(key, modifiers, captured, ctx),
            Message::Close => return self.set_open(false, ctx),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                    self.notes_handle = None;
                }
            }
            Message::Notes(s) => self.notes = s,
            Message::Audio(s) => self.audio = s,
            Message::Bright(s) => self.bright = s,
            Message::Net(s) => {
                let asking = s.asking_password.clone();
                let was = self.net.asking_password.clone();
                self.vpn = toggles::Vpn::from_state(&s, self.vpn.busy);
                self.net = s;
                if asking.is_some() && asking != was {
                    self.wifi_password.clear();
                    return common::focus(WIFI_FIELD);
                }
            }
            Message::Bt(s) => self.bt = s,
            Message::Idle(s) => self.idle = s,
            Message::Tick => {
                self.now = Now::local();
                self.now_ms = support::now_ms();
                self.uptime = read_uptime();
            }
            Message::TimerTick => {
                let cfg = self.timer_cfg(ctx).clone();
                let now_s = self.now_ms_secs();
                let a = if self.timers.pomodoro.running {
                    self.timers.refresh_pomodoro(now_s, &cfg)
                } else {
                    None
                };
                self.alert(a, ctx);
                let a = self.timers.refresh_countdown(now_s);
                self.alert(a, ctx);
            }
            Message::StopwatchTick => self.timers.refresh_stopwatch(support::now_ms() / 10),
            Message::Toggle(chip) => return self.toggle(chip, ctx),
            Message::Open(kind) => return self.open_list(kind),
            Message::Back => {
                self.back();
                return self.pad_reset();
            }
            Message::Slide(knob, v) => self.slide(knob, v, ctx),
            Message::SlideEnd => return self.slide_end(),
            Message::PadSlide(knob, v) => {
                self.slide(knob, v, ctx);
                return self.slide_end();
            }
            Message::Pad(input) => {
                if !self.open {
                    return Task::none();
                }
                let cmds = self.pad.input(input, Instant::now());
                return self.pad_cmds(cmds);
            }
            Message::PadTick(now) => {
                let cmds = self.pad.tick(now);
                return self.pad_cmds(cmds);
            }
            Message::PadEvent(e) => self.pad.apply(e, Instant::now()),
            Message::Gamepad(_) => {
                if self.open && pp::on(ctx) {
                    return kit::ensure_focus(&self.pad, Message::PadEvent);
                }
                self.pad.release_all();
            }
            Message::Then(then) => {
                let t = self.set_open(false, ctx);
                let after = match then {
                    Then::Lock => Task::perform(lock(), |_| Message::Nop),
                    Then::Settings => Task::perform(support::shell_msg("settings", "open"), |_| Message::Nop),
                    Then::Power => Task::perform(support::shell_msg("session", "open"), |_| Message::Nop),
                };
                return Task::batch([t, after]);
            }
            Message::Tab(tab) => {
                self.tab = tab;
                if tab == Tab::Todo {
                    return common::focus(TODO_FIELD);
                }
            }
            Message::NoteClick(id) => {
                let has_default = self
                    .notes
                    .list
                    .iter()
                    .find(|n| n.id == id)
                    .is_some_and(|n| n.has_default_action);
                if has_default {
                    self.send_note(notifications::Command::Invoke {
                        id,
                        action: "default".into(),
                        activation_token: None,
                    });
                    return self.set_open(false, ctx);
                }
            }
            Message::NoteDiscard(id) => self.send_note(notifications::Command::Discard(vec![id])),
            Message::NoteInvoke(id, action) => self.send_note(notifications::Command::Invoke {
                id,
                action,
                activation_token: None,
            }),
            Message::NoteDismiss(id, action) => {
                for command in dismissal(id, action) {
                    self.send_note(command);
                }
            }
            Message::ClearAll => self.send_note(notifications::Command::DiscardAll),
            Message::Rescan => Handle::<network::Network>::get().send(network::Command::Rescan),
            Message::Settings(which) => {
                let apps = &ctx.config.apps;
                let qml = crate::config::Config::default().apps;
                let (cmd, default, page) = match which {
                    "bluetooth" => (&apps.bluetooth, qml.bluetooth, "bluetooth"),
                    "ethernet" => (&apps.network_ethernet, qml.network_ethernet, "ethernet"),
                    "vpn" => (&apps.network, qml.network, "vpn"),
                    _ => (&apps.network, qml.network, "wi-fi"),
                };
                // Ley's page, unless the config names another program than the QML default
                let cmd = if *cmd == default {
                    let exe = std::env::current_exe().unwrap_or_else(|_| "hecate-shell".into());
                    format!("{} msg settings open {page}", support::q(&exe.to_string_lossy()))
                } else {
                    cmd.clone()
                };
                let t = self.set_open(false, ctx);
                crate::panels::launcher::apps::user_sh(&cmd);
                return t;
            }
            Message::MixerSettings => {
                let cmd = mixer(&ctx.config.apps.volume_mixer);
                let t = self.set_open(false, ctx);
                crate::panels::launcher::apps::user_sh(&cmd);
                return t;
            }
            Message::WifiTap(ssid) => {
                let net = Handle::<network::Network>::get();
                let active = self.net.access_points.iter().any(|a| a.ssid == ssid && a.active);
                if active {
                    net.send(network::Command::Disconnect);
                } else {
                    net.send(network::Command::Connect { ssid, password: None });
                }
            }
            Message::WifiPassword(p) => self.wifi_password = p,
            Message::WifiSubmit => {
                if let Some(ssid) = self.net.asking_password.clone() {
                    let password = std::mem::take(&mut self.wifi_password);
                    Handle::<network::Network>::get()
                        .send(network::Command::ChangePassword { ssid, password });
                }
            }
            Message::BtTap(path) => {
                let h = Handle::<bluetooth::Bluetooth>::get();
                match self.bt.device(&path) {
                    Some(d) if d.is_connected() => h.send(bluetooth::Command::Disconnect(path)),
                    Some(d) if d.paired => h.send(bluetooth::Command::Connect(path)),
                    Some(_) => h.send(bluetooth::Command::Pair(path)),
                    None => {}
                }
            }
            Message::BtForget(path) => {
                Handle::<bluetooth::Bluetooth>::get().send(bluetooth::Command::Forget(path))
            }
            Message::BtScan => {
                let h = Handle::<bluetooth::Bluetooth>::get();
                if self.bt.adapter().is_some_and(|a| a.discovering) {
                    h.send(bluetooth::Command::StopDiscovery);
                } else {
                    h.send(bluetooth::Command::StartDiscovery);
                }
            }
            Message::SetDefault(kind, name) => {
                let h = Handle::<audio::Audio>::get();
                h.send(if kind == ListKind::Sink {
                    audio::Command::SetDefaultSink(name)
                } else {
                    audio::Command::SetDefaultSource(name)
                });
            }
            Message::AppMute(kind, index, mute) => {
                let target = if kind == ListKind::Sink {
                    audio::Target::SinkInput(index)
                } else {
                    audio::Target::SourceOutput(index)
                };
                Handle::<audio::Audio>::get().send(audio::Command::SetMute(target, Some(mute)));
            }
            Message::Ts(ts) => {
                self.ts = ts;
            }
            Message::TsTap => {
                if self.ts.can_change {
                    Handle::<tailscale::Tailscale>::get().send(tailscale::Command::ToggleRunning);
                }
            }
            Message::VpnTap(uuid) => {
                self.vpn_confirm.clear();
                let net = Handle::<network::Network>::get();
                if self.vpn.active.contains(&uuid) {
                    net.send(network::Command::Deactivate(uuid));
                } else {
                    // switch: down the current one, then up the new one
                    if let Some(active) = self.vpn.active_profile() {
                        net.send(network::Command::Deactivate(active.uuid.clone()));
                    }
                    net.send(network::Command::Activate(uuid));
                }
            }
            Message::VpnDelete(uuid) => {
                if self.vpn_confirm != uuid {
                    self.vpn_confirm = uuid;
                } else {
                    self.vpn_confirm.clear();
                    Handle::<network::Network>::get().send(network::Command::Forget(uuid));
                }
            }
            Message::VpnImport => {
                if !self.vpn.busy {
                    self.vpn.busy = true;
                    return Task::perform(toggles::vpn_pick(), Message::VpnPicked);
                }
            }
            Message::VpnPicked(file) => {
                self.vpn.busy = false;
                if let Some(file) = file {
                    Handle::<network::Network>::get().send(network::Command::ImportVpn(file));
                }
            }
            Message::NightToggle => return self.toggle(Chip::NightLight, ctx),
            Message::NightAuto => {
                let on = !ctx.config.light.night.automatic;
                common::set_config("light.night.automatic", on.into());
                self.night_schedule.reset();
                if on {
                    return Task::perform(toggles::night_active(), Message::NightCheck);
                }
            }
            Message::NightTimes(times) => {
                let known = !times.from.is_empty();
                self.night_times = times;
                if known {
                    return Task::perform(toggles::night_active(), Message::NightCheck);
                }
            }
            Message::NightCheck(active) => {
                self.night = active;
                let night = &ctx.config.light.night;
                let now = Now::local();
                let times = &self.night_times;
                let (from, to) = if times.from.is_empty() {
                    (&night.from, &night.to)
                } else {
                    (&times.from, &times.to)
                };
                if let Some(on) =
                    self.night_schedule
                        .tick(now.hour * 60 + now.minute, active, night.automatic, from, to)
                {
                    self.night = on;
                    return Task::perform(toggles::set_night(on, night.color_temperature), |_| Message::Nop);
                }
            }
            Message::GameModeIs(on) => {
                self.game_mode = on;
                crate::services::idle::hold(crate::services::idle::Source::GameMode, on);
                common::GAME_MODE.store(on, std::sync::atomic::Ordering::Relaxed);
            }
            Message::NightIs(on) => self.night = on,
            Message::EasyIs(available, active) => {
                self.easy_available = available;
                self.easy_active = active;
            }
            Message::CalShift(n) => {
                let total = self.cal.0 * 12 + self.cal.1 as i32 + n;
                self.cal = (total.div_euclid(12), total.rem_euclid(12) as u32);
            }
            Message::CalReset => self.cal = (self.now.year, self.now.month),
            Message::TodoInput(s) => self.todo_input = s,
            Message::TodoAdd => {
                let t = self.todo_input.trim().to_owned();
                if !t.is_empty() {
                    self.todo.push(Item {
                        content: t,
                        done: false,
                    });
                    todo::save(&self.todo);
                }
                self.todo_input.clear();
            }
            Message::TodoToggle(i) => {
                if let Some(t) = self.todo.get_mut(i) {
                    t.done = !t.done;
                    todo::save(&self.todo);
                }
            }
            Message::TodoDelete(i) => {
                if i < self.todo.len() {
                    self.todo.remove(i);
                    todo::save(&self.todo);
                }
            }
            Message::TimerMode(i) => self.timer_mode = i,
            Message::Alarm(message) => return self.alarm(message, ctx),
            Message::TimerToggle => {
                let (s, cs) = (self.now_ms_secs(), support::now_ms() / 10);
                let cfg = self.timer_cfg(ctx).clone();
                match self.timer_mode {
                    0 => self.timers.toggle_pomodoro(s, &cfg),
                    1 => self.timers.toggle_stopwatch(cs),
                    2 => self.timers.toggle_countdown(s),
                    _ => {}
                }
            }
            Message::TimerLap => self.timers.lap(),
            Message::TimerAdd(m) => self.timers.add_countdown_minutes(m),
            Message::TimerReset => {
                let s = self.now_ms_secs();
                let cfg = self.timer_cfg(ctx).clone();
                match self.timer_mode {
                    0 => self.timers.reset_pomodoro(s, &cfg),
                    1 => self.timers.reset_stopwatch(),
                    2 => self.timers.reset_countdown(),
                    _ => {}
                }
            }
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(true) => {
                self.sync_config(ctx);
                // Game Mode can outlive a shell restart
                return Task::perform(toggles::game_mode_active(), Message::GameModeIs);
            }
            Event::Enabled(false) => {
                self.open = false;
                self.mapped = false;
                self.list = None;
                self.notes_handle = None;
            }
            Event::Config => self.sync_config(ctx),
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![];
        if self.mapped {
            subs.push(services::watch::<notifications::Notifications>(ctx).map(Message::Notes));
            subs.push(services::watch::<audio::Audio>(ctx).map(Message::Audio));
            subs.push(services::watch::<brightness::Brightness>(ctx).map(Message::Bright));
            subs.push(services::watch::<network::Network>(ctx).map(Message::Net));
            subs.push(services::watch::<bluetooth::Bluetooth>(ctx).map(Message::Bt));
            subs.push(services::watch::<idle::Idle>(ctx).map(Message::Idle));
            subs.push(iced::time::every(Duration::from_secs(30)).map(|_| Message::Tick));
            // Tailscale only while the panel is up: the VPN chip and list
            if self.open {
                subs.push(services::watch::<tailscale::Tailscale>(ctx).map(Message::Ts));
                // never starts the scheduler: the alarm tab says when it is switched off
                if alarm::running() {
                    subs.push(
                        services::watch::<crate::services::schedule::Schedule>(ctx)
                            .map(|s| Message::Alarm(alarm::Message::State(s))),
                    );
                    if !self.alarms.state.ringing.is_empty() {
                        subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick));
                    }
                }
                if self.tab == Tab::Timer && self.timers.stopwatch.running {
                    subs.push(iced::time::every(Duration::from_millis(50)).map(|_| Message::StopwatchTick));
                }
            }
        }
        if self.timers.ticking() {
            subs.push(iced::time::every(Duration::from_millis(500)).map(|_| Message::TimerTick));
        }
        // the night-light schedule, whether the panel was opened or not
        if ctx.config.light.night.automatic {
            subs.push(services::watch::<sunset::Sunset>(ctx).map(Message::NightTimes));
        }
        subs.push(Subscription::batch([
            pp::watch(ctx).map(Message::Gamepad),
            pp::input(ctx, self.open).map(Message::Pad),
        ]));
        if self.open {
            subs.push(self.pad.subscription().map(Message::PadTick));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.mapped && self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["sidebarRight", "quickPanel", "gameMode"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        match (call.target(), call.function()) {
            ("sidebarRight", "toggle") => Answer::ok(self.set_open(!self.open, ctx)),
            ("sidebarRight", "open") => Answer::ok(self.set_open(true, ctx)),
            ("sidebarRight", "close") => Answer::ok(self.set_open(false, ctx)),
            ("quickPanel", "list") => {
                let Some(kind) = ListKind::parse(call.str_arg(0)) else {
                    return Answer::Done(Err(format!("no list named {:?}", call.str_arg(0))), Task::none());
                };
                let opened = self.set_open(true, ctx);
                Answer::ok(Task::batch([opened, self.open_list(kind)]))
            }
            ("quickPanel", "tab") => {
                // `alarm` is the timer tab's fourth mode: the bar's bell opens it
                let alarm = call.str_arg(0) == "alarm";
                let Some(tab) = Tab::parse(if alarm { "timer" } else { call.str_arg(0) }) else {
                    return Answer::Done(Err(format!("no tab named {:?}", call.str_arg(0))), Task::none());
                };
                if alarm {
                    self.timer_mode = ALARM_MODE;
                }
                self.tab = tab;
                let opened = self.set_open(true, ctx);
                // here and not on opening: the panel may be up already
                self.show_asked_day();
                Answer::ok(opened)
            }
            ("gameMode", "toggle") => Answer::ok(self.set_game_mode(!self.game_mode)),
            ("gameMode", "enable") => Answer::ok(self.set_game_mode(true)),
            ("gameMode", "disable") => Answer::ok(self.set_game_mode(false)),
            ("gameMode", "isOn") => Answer::value(self.game_mode),
            _ => Answer::Pass,
        }
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["sidebarRightToggle", "sidebarRightOpen", "sidebarRightClose"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        match name {
            "sidebarRightToggle" => self.set_open(!self.open, ctx),
            "sidebarRightOpen" => self.set_open(true, ctx),
            "sidebarRightClose" => self.set_open(false, ctx),
            _ => Task::none(),
        }
    }
}

impl Quick {
    fn now_ms_secs(&self) -> i64 {
        support::now_ms() / 1000
    }

    fn send_note(&mut self, c: notifications::Command) {
        self.notes_handle.get_or_insert_with(Handle::get).send(c);
    }
}

/// What a press of a note's own "dismiss" sends.
fn dismissal(id: u32, action: String) -> [notifications::Command; 2] {
    [
        notifications::Command::Invoke {
            id,
            action,
            activation_token: None,
        },
        // a resident note would stay after its action
        notifications::Command::Discard(vec![id]),
    ]
}

async fn lock() {
    support::shell_msg("lock", "activate").await;
}

#[cfg(test)]
mod tests;
