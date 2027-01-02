//! `bar`: the 40px bar at the top of every output (`modules/ii/bar/`), on the haiiro kit.
//!
//! Left: the ☼ mark, the workspaces, the focused window or the window list ([`crate::panels::windows`]).
//! Centre: the clock and the date.
//! Right: now playing, the tray, the updates count, what senses you, the keyboard layout, Claude,
//! volume, AirPods, network, battery, unread notifications. Resting the pointer on a segment opens its window under it after 250 ms
//! (an xdg_popup on the bar); once one is open, moving along the bar swaps it at once; it closes
//! 200 ms after the pointer leaves both. A click closes it and does the segment's action.
//!
//! IPC: the `bar` target (`toggle`, `open`, `close`) and the `barToggle`, `barOpen`, `barClose`
//! and `workspaceNumber` (held Super spells out each workspace) shortcuts.
//!
//! The updates count (`UpdatesCount.qml`) shows while updates wait; the Claude segment
//! (`ClaudeSegment.qml`) while `claude.enable` and `claude.bridge.enable` are on; the AirPods
//! segment (`AirPodsSegment.qml`) while AirPods are connected through librepods.
//!
//! The battery window ends with power-profiles-daemon's chips (saver, balanced, and perf where
//! it is offered); a click sets the profile. Without the daemon the row is left out.
//!
//! What senses you ([`senses`]: microphone, camera, screen) shows for as long as it does, and no
//! setting hides it. Where the bar is out of sight, closed or behind a fullscreen window, it sits
//! in the screen's corner.
//!
//! Not ported (dropped, see `decisions.md`): the weather window and the gamma OSD.

pub mod captures;
pub mod fmt;
mod held;
pub mod pad;
pub mod resources;
pub mod senses;
pub mod tray;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::shell as kit;
use haiiro_iced::slider::{Job, Slider, progress};
use haiiro_iced::{Frame, Ink, ListRow, Role, text};
use iced::widget::{Column, Row, Space, column, container, image, mouse_area, row};
use iced::{Element, Length, Point, Subscription, Task, mouse};

use self::fmt::Now;
use self::resources::Usage;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{Anchor, Layer, LayerSize, LayerSpec, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::ipc::compositor;
use crate::panels::pad as pp;
use crate::panels::widgets::sources::{self as widget_sources, Profiles};
use crate::panels::windows;
use crate::services::apple::{AirPods, airpods};
use crate::services::casts::{self, Casts};
use crate::services::cava;
use crate::services::claude::{Bridge, bridge};
use crate::services::gamepad;
use crate::services::privacy::{self, Privacy};
use crate::services::recorder;
use crate::services::updates::{self, Updates};
use crate::services::{self, Handle, audio, mpris, network, notifications, tray as tray_svc, upower};

/// The bar's height and the 3px seam's.
const HEIGHT: u32 = 40;
/// The gap between the bar and a hover window's frame, and the room around it.
const GAP: f32 = 24.;
const NOTCH: f32 = 12.;

/// The media hover's visualiser bars: 8 px each, across its 320 px.
const HOVER_BARS: usize = 40;

/// One segment with a hover window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seg {
    Logo,
    Clock,
    Media,
    Tray(String),
    /// A tray item's menu (right click).
    Menu(String),
    Kbd,
    /// Updates waiting (`UpdatesCount.qml`).
    Updates,
    /// Claude's sessions (`ClaudeSegment.qml`).
    Claude,
    Volume,
    /// AirPods (`AirPodsSegment.qml`).
    Pods,
    Network,
    Battery,
    Notify,
    /// The next alarm, next to the tray.
    Alarm,
    /// Who hears you, sees you or sees the screen (board BarSenses).
    Senses,
    /// Memento: your recording, or the replay buffer armed (board CaptureMarks).
    Memento,
    /// An app in the window list, by its entry's key.
    App(String),
    /// Its menu (right click).
    AppMenu(String),
    /// The window list's `+N`.
    MoreApps,
}

#[derive(Debug, Clone, PartialEq)]
struct Open {
    output: Option<String>,
    seg: Seg,
    /// The pointer's x on the bar when it opened.
    x: f32,
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    Audio(Arc<audio::State>),
    Network(Arc<network::State>),
    Power(Arc<upower::State>),
    Notes(Arc<notifications::State>),
    Mpris(Arc<mpris::State>),
    Tray(Arc<tray_svc::State>),
    Updates(Arc<updates::State>),
    Bridge(Arc<bridge::State>),
    Pods(Arc<airpods::State>),
    Casts(Arc<casts::State>),
    Recorder(Arc<recorder::State>),
    Senses(Arc<privacy::State>),
    /// A button in the senses window.
    Sense(senses::Act),
    /// Its last line: Settings › privacy.
    PrivacyPage,
    /// The quiet mark's window: "end it now" and "show them".
    EndQuiet,
    ShowHeld,
    /// Memento's mark: stop, pause or save.
    Memento(MementoAct),
    /// The scheduler's next alarm.
    Schedule(crate::services::schedule::face::Face),
    /// An AirPods noise mode chip.
    Noise(String),
    /// power-profiles-daemon's state, read when the battery window opens and after a set.
    Profiles(Option<Profiles>),
    /// A power-profile chip (`power-saver`, `balanced`, `performance`).
    SetProfile(String),
    Usage(Usage),
    /// The pointer moved on the bar of this output.
    Pointer(Option<String>, f32),
    Enter(Option<String>, Seg),
    /// Left a segment (it is named: the next one's enter can come first).
    Exit(Seg),
    PopupEnter,
    PopupExit,
    OpenAfter(u64),
    CloseAfter(u64),
    Spell(u64),
    Click(Seg, mouse::Button),
    Wheel(Seg, bool),
    /// Scrolled over an app in the window list, in steps.
    Turn(Seg, f32),
    List(windows::Message),
    /// From an app's menu, which closes.
    ListMenu(windows::Message),
    Workspace(u64, Option<String>),
    WorkspaceStep(bool),
    Layout(usize),
    SetVolume(audio::Target, f32),
    Transport(mpris::Command),
    MenuClick(String, i32),
    /// Show an entry's submenu in place of the menu.
    MenuInto(String, i32),
    /// Back to the menu it is in.
    MenuBack,
    Done,
    // the pad bar (plan part 5)
    Gamepad(Arc<gamepad::State>),
    Crumb(Option<pp::Crumb>),
    /// The 4 s of a new notification in the middle are over.
    FlashEnd,
    /// A frame of the media hover's visualiser.
    Bars(cava::Frame),
}

pub struct Bar {
    open: bool,
    /// Held Super, after `bar.workspaces.showNumberDelay`.
    spelled: bool,
    super_down: bool,
    now: Now,
    audio: Arc<audio::State>,
    network: Arc<network::State>,
    power: Arc<upower::State>,
    notes: Arc<notifications::State>,
    mpris: Arc<mpris::State>,
    tray: Arc<tray_svc::State>,
    /// When the next alarm rings, and its label.
    next_alarm: Option<(i64, String)>,
    updates: Arc<updates::State>,
    bridge: Arc<bridge::State>,
    pods: Arc<airpods::State>,
    casts: Arc<casts::State>,
    recorder: Arc<recorder::State>,
    senses: Arc<privacy::State>,
    /// The programs whose "quit" was pressed once, and when.
    quitting: Option<(Vec<privacy::Process>, std::time::Instant)>,
    icons: std::cell::RefCell<tray::Icons>,
    layouts: Option<hecate_ipc::KeyboardLayouts>,
    usage: Option<Usage>,
    /// None until read, or without power-profiles-daemon.
    profiles: Option<Profiles>,
    pointer: BTreeMap<Option<String>, f32>,
    hovered: Option<(Option<String>, Seg)>,
    popup_hovered: bool,
    popup: Option<Open>,
    /// The entries whose submenus the tray menu is in, outermost first.
    submenus: Vec<i32>,
    hover_gen: u64,
    spell_gen: u64,
    /// Service handles held for commands (the subscriptions hold their own).
    handles: Option<Handles>,
    /// The pads, for the pad bar.
    pads: Arc<gamepad::State>,
    pad_crumb: Option<pp::Crumb>,
    /// The newest notification and when it came, while it shows in place of the clock.
    pad_flash: Option<(u32, std::time::Instant)>,
    /// cava's last frame for the media hover.
    bars: cava::Frame,
    /// The senses window's height, as last drawn.
    sense_height: std::cell::Cell<f32>,
    /// When a new line last made the open hover window taller.
    grew: std::cell::Cell<Option<std::time::Instant>>,
    /// The window list.
    list: windows::List,
}

struct Handles {
    audio: Handle<audio::Audio>,
    /// Holds the battery warnings on (see `Battery.qml`'s `nativeAlerts`).
    power: Handle<upower::UPower>,
    mpris: Handle<mpris::Mpris>,
    tray: Handle<tray_svc::Tray>,
}

impl Default for Bar {
    fn default() -> Self {
        Bar {
            open: true,
            spelled: false,
            super_down: false,
            now: Now::local(),
            audio: Default::default(),
            network: Default::default(),
            power: Default::default(),
            notes: Default::default(),
            mpris: Default::default(),
            tray: Default::default(),
            next_alarm: None,
            updates: Default::default(),
            bridge: Default::default(),
            pods: Default::default(),
            casts: Default::default(),
            recorder: Default::default(),
            senses: Default::default(),
            quitting: None,
            icons: Default::default(),
            layouts: None,
            usage: None,
            profiles: None,
            pointer: BTreeMap::new(),
            hovered: None,
            popup_hovered: false,
            popup: None,
            submenus: Vec::new(),
            hover_gen: 0,
            spell_gen: 0,
            handles: None,
            bars: Default::default(),
            pads: Default::default(),
            pad_crumb: pp::crumb(),
            pad_flash: None,
            sense_height: Default::default(),
            grew: Default::default(),
            list: Default::default(),
        }
    }
}

fn later(ms: u64, m: Message) -> Task<Message> {
    Task::perform(
        async move { tokio::time::sleep(Duration::from_millis(ms)).await },
        move |_| m.clone(),
    )
}

/// Call a target the way a bind does (`hecate-shell msg`: the native shell first, then QML).
/// What Memento's mark does when pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MementoAct {
    Stop,
    Save,
}

impl MementoAct {
    fn command(self) -> recorder::Command {
        match self {
            MementoAct::Stop => recorder::Command::Stop,
            MementoAct::Save => recorder::Command::SaveClip,
        }
    }
}

/// Memento's mark in the bar (board CaptureMarks): the dot, the words and their ink. A love dot
/// and the time while recording; hollow and muted while paused; a hollow foam dot and the
/// length while only the replay buffer is armed.
pub fn memento_mark(s: &recorder::State, now: std::time::Instant) -> Option<(&'static str, String, Ink)> {
    if let Some(r) = &s.recording {
        let t = hecate_memento_model::clock(r.elapsed(now).as_secs());
        return Some(match (r.phase, r.paused()) {
            (recorder::Phase::Starting, _) => ("■", "rec".into(), Ink::Love),
            (_, true) => ("□", format!("{t} paused"), Ink::Muted),
            (recorder::Phase::Stopping, _) => ("■", format!("{t} saving"), Ink::Love),
            _ => ("■", t, Ink::Love),
        });
    }
    if s.replay.armed() {
        let words = if s.replay.saving {
            "saving".to_owned()
        } else {
            hecate_memento_model::human_seconds(s.replay.seconds)
        };
        return Some(("□", words, Ink::Foam));
    }
    None
}

/// Memento's hover window: its title, lines and the button.
pub fn memento_popup(
    s: &recorder::State,
    now: std::time::Instant,
) -> (String, Vec<String>, Option<(&'static str, MementoAct)>) {
    if let Some(r) = &s.recording {
        let mut lines = vec![format!(
            "{} {}",
            if r.paused() { "paused:" } else { "recording" },
            r.request.label
        )];
        lines.push(format!(
            "{} · {}",
            hecate_memento_model::clock(r.elapsed(now).as_secs()),
            match (r.system_audio, r.microphone) {
                (true, true) => "what you hear and the microphone",
                (true, false) => "what you hear, no microphone",
                (false, true) => "the microphone only",
                (false, false) => "no sound",
            }
        ));
        if !r.encoder.is_empty() {
            let codec = r.codec.map_or("", |c| c.label());
            lines.push(format!("{codec} · {}", r.encoder));
        }
        if let Some(p) = &r.path {
            lines.push(p.clone());
        }
        return ("memento: rec".into(), lines, Some(("stop", MementoAct::Stop)));
    }
    let lines = vec![
        format!(
            "keeping the last {} of {}",
            hecate_memento_model::human_seconds(s.replay.seconds),
            s.replay.output.as_deref().unwrap_or("the screen")
        ),
        format!(
            "{} in memory now",
            hecate_memento_model::human_bytes(s.replay.held_bytes)
        ),
        "the record key or View + Menu + LB saves it".into(),
    ];
    (
        "memento: replay".into(),
        lines,
        Some(("save the clip", MementoAct::Save)),
    )
}

/// `07:00`, with the weekday when that is more than a day away.
fn alarm_words(at: i64, now: i64) -> String {
    let l = crate::panels::widgets::time::Local::at(at);
    if at - now < crate::panels::widgets::time::DAY {
        l.hhmm(false)
    } else {
        format!("{} {}", &l.weekday_name()[..2], l.hhmm(false))
    }
}

/// `hecate-shell msg target function args…`.
fn call_shell(target: &str, function: &str, args: &[&str]) -> Task<Message> {
    let exe = std::env::current_exe().unwrap_or_else(|_| "hecate-shell".into());
    let (t, f) = (target.to_owned(), function.to_owned());
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    Task::perform(
        async move {
            let r = tokio::process::Command::new(exe)
                .args(["msg", &t, &f])
                .args(args)
                .stdout(std::process::Stdio::null())
                .status()
                .await;
            if let Err(e) = r {
                tracing::warn!("bar: hecate-shell msg {t} {f}: {e}");
            }
        },
        |_| Message::Done,
    )
}

fn hecate_action(action: serde_json::Value) -> Task<Message> {
    Task::perform(
        async move {
            if let Err(e) = compositor::action(action).await {
                tracing::warn!("bar: {e}");
            }
        },
        |_| Message::Done,
    )
}

/// Workspaces as the bar shows them: on this output (or global), in order, at most `shown`.
pub fn workspace_cells(
    c: &compositor::State,
    output: Option<&str>,
    shown: usize,
    spelled: bool,
) -> Vec<(u64, u8, String, kit::Ws)> {
    let mut list: Vec<&hecate_ipc::Workspace> = c
        .workspaces
        .iter()
        .filter(|w| w.output.is_none() || output.is_none() || w.output.as_deref() == output)
        .collect();
    list.sort_by_key(|w| (w.idx, w.id));
    list.truncate(shown);
    list.into_iter()
        .map(|w| {
            let here: Vec<&hecate_ipc::Window> = c
                .windows
                .iter()
                .filter(|x| x.workspace_id == Some(w.id))
                .collect();
            let top = here
                .iter()
                .find(|x| x.is_focused)
                .or_else(|| here.iter().find(|x| Some(x.id) == w.active_window_id))
                .or_else(|| {
                    here.iter()
                        .max_by_key(|x| x.geometry.width as i64 * x.geometry.height as i64)
                });
            let ws = if w.is_active {
                kit::Ws::On
            } else if w.is_urgent {
                kit::Ws::Urgent
            } else if here.is_empty() {
                kit::Ws::Empty
            } else {
                kit::Ws::Busy
            };
            let mut label = w.idx.to_string();
            if spelled {
                match top {
                    Some(t) => {
                        let app = fmt::app_name(t.app_id.as_deref().unwrap_or(""));
                        let same = here
                            .iter()
                            .filter(|x| fmt::app_name(x.app_id.as_deref().unwrap_or("")) == app)
                            .count();
                        label.push(' ');
                        label.push_str(&app);
                        if same > 1 {
                            label.push_str(&format!(" ×{same}"));
                        }
                    }
                    None => label.push_str(" —"),
                }
            }
            (w.id, w.idx, label, ws)
        })
        .collect()
}

/// The network segment's two words and whether it is up (`NetworkIndicator.qml`).
pub fn net_words(n: &network::State) -> (&'static str, String, bool) {
    use network::WifiStatus as W;
    let wifi_up = n.wifi_enabled && matches!(n.wifi_status, W::Connected | W::Limited);
    if n.ethernet {
        ("eth", "up".into(), true)
    } else if wifi_up {
        ("wlan", n.strength.to_string(), true)
    } else if n.wifi_status == W::Connecting {
        ("wlan", "…".into(), false)
    } else if n.wifi_status == W::Disabled {
        ("net", "off".into(), false)
    } else {
        ("net", "—".into(), false)
    }
}

/// The battery's state word (`charging`, `full`, `plugged in`, `discharging`).
pub fn charge_word(d: &upower::Device, on_battery: bool) -> &'static str {
    match d.state {
        upower::Charge::Charging => "charging",
        upower::Charge::FullyCharged => "full",
        _ if !on_battery => "plugged in",
        _ => "discharging",
    }
}

/// How long a first "quit" has to be up before the second counts.
const ARM: Duration = Duration::from_millis(500);
/// The surface key of the marks in a screen's corner.
const CORNER: &str = "corner";

fn sense_scale(ctx: &Ctx) -> senses::Scale {
    if pp::on(ctx) {
        senses::Scale::PAD
    } else {
        senses::Scale::BAR
    }
}

fn stop_capture(stop: captures::Stop) -> Task<Message> {
    match stop {
        captures::Stop::Portal(session) => {
            Handle::<Casts>::get().send(casts::Command::Stop(session));
            Task::none()
        }
        captures::Stop::Compositor(ids) => Task::perform(
            async move {
                for id in ids {
                    if let Err(e) = compositor::request(hecate_ipc::Request::StopCapture { id }).await {
                        tracing::warn!("bar: stop capture {id}: {e}");
                    }
                }
            },
            |_| Message::Done,
        ),
    }
}

/// How wide the bar of `output` is.
fn screen_width(output: &Option<String>, ctx: &Ctx) -> Option<f32> {
    let logical = ctx.compositor.outputs.get(output.as_ref()?)?.logical.as_ref()?;
    Some(haiiro_iced::access::px(logical.width as f32))
}

/// A tray menu's row.
const MENU_ROW: f32 = 26.;

/// How high a menu under the bar of `output` can be.
fn menu_room(output: &Option<String>, ctx: &Ctx) -> f32 {
    let screen = output.as_ref().and_then(|o| ctx.compositor.outputs.get(o));
    let logical = screen.and_then(|o| o.logical.as_ref());
    logical.map_or(f32::INFINITY, |l| {
        haiiro_iced::access::px(l.height as f32) - HEIGHT as f32 - GAP - NOTCH
    })
}

/// Leaves out empty workspaces, from the end, until the strip is at most `width` wide: on a small
/// screen with larger text the window list had no room left at all.
fn make_room(cells: &mut Vec<(u64, u8, String, kit::Ws)>, width: f32) {
    let wide = |cells: &[(u64, u8, String, kit::Ws)]| -> f32 {
        cells.iter().map(|c| 8. * (c.2.chars().count() + 2) as f32).sum()
    };
    while wide(cells) > width
        && let Some(empty) = cells.iter().rposition(|c| c.3 == kit::Ws::Empty)
    {
        cells.remove(empty);
    }
}

/// Where a hover window `full_w` wide (its notch margins included) starts on a bar `screen` wide:
/// centred under the pointer, with the usual gap kept at both ends.
fn popup_x(at: f32, full_w: f32, screen: Option<f32>) -> i32 {
    let edge = GAP - NOTCH;
    let right = screen.map_or(f32::MAX, |w| w - full_w - edge);
    (at - full_w / 2.).min(right).max(edge).round() as i32
}

impl Bar {
    /// Who sees the screen, the shell's own captures left out.
    pub fn capture_marks(&self, ctx: &Ctx) -> Vec<captures::Mark> {
        if ctx.compositor.captures.is_empty() && self.casts.casts.is_empty() {
            return Vec::new();
        }
        captures::marks(
            &ctx.compositor.captures,
            &self.casts,
            &ctx.compositor.windows,
            std::process::id() as i32,
            crate::services::capture_helpers::is_helper,
        )
    }

    /// What senses you now.
    pub fn sense_entries(&self, ctx: &Ctx) -> Vec<senses::Entry> {
        senses::entries(
            &self.senses.uses,
            &self.capture_marks(ctx),
            &self.casts,
            &self.recorder,
            std::time::Instant::now(),
        )
    }

    fn sense_window(&self, ctx: &Ctx) -> Vec<senses::Line> {
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        senses::lines(
            &self.senses.uses,
            &self.capture_marks(ctx),
            &self.recorder,
            std::time::Instant::now(),
            unix,
            &ctx.config.time.format,
        )
    }

    /// The marks where the bar is out of sight: closed, or behind a fullscreen window.
    fn corners(&self, ctx: &Ctx) -> Vec<Surface> {
        let entries = senses::corner(self.sense_entries(ctx));
        if entries.is_empty() {
            return vec![];
        }
        let (w, h) = senses::tag_size(&entries, sense_scale(ctx));
        let at = if self.open {
            ctx.compositor
                .outputs
                .keys()
                .filter(|o| crate::panels::notify::fullscreen_on(&ctx.compositor, Some(o)))
                .map(|o| On::Named(o.clone()))
                .collect()
        } else {
            vec![On::Each]
        };
        at.into_iter()
            .map(|on| {
                Surface::layer(
                    CORNER,
                    on,
                    LayerSpec {
                        layer: Layer::Overlay,
                        anchor: Anchor::Top | Anchor::Right,
                        size: LayerSize::px(w, h),
                        // at the very edge, whatever a bar behind the window keeps free
                        exclusive_zone: Some(-1),
                        events_transparent: true,
                        ..Default::default()
                    },
                )
                .namespace("senses")
            })
            .collect()
    }

    fn sense(&mut self, act: senses::Act) -> Task<Message> {
        if let Some(who) = act.quits() {
            match &self.quitting {
                Some((asked, at)) if asked == who => {
                    // a double click is one answer, not two
                    if at.elapsed() < ARM {
                        return Task::none();
                    }
                }
                _ => {
                    self.quitting = Some((who.to_vec(), std::time::Instant::now()));
                    return Task::none();
                }
            }
        }
        self.quitting = None;
        match act {
            senses::Act::Capture(stop) => return stop_capture(stop),
            senses::Act::StopRecording => {
                Handle::<recorder::Recorder>::get().send(recorder::Command::Stop);
            }
            act => {
                if let Some(c) = senses::command(act) {
                    Handle::<Privacy>::get().send(c);
                }
            }
        }
        Task::none()
    }

    /// The senses window's height for these lines. A popup of another size is a new surface, and
    /// the pointer resting on the old one leaves it: while the window is open it only grows.
    fn fit_senses(&self, lines: &[senses::Line]) {
        let mut h = senses::window_height(lines);
        if matches!(self.popup, Some(Open { seg: Seg::Senses, .. })) {
            let was = self.sense_height.get();
            if h > was {
                self.grew.set(Some(std::time::Instant::now()));
            }
            h = h.max(was);
        }
        self.sense_height.set(h);
    }

    /// How long a hover window outlives the pointer, in ms. One that just grew stays for the
    /// pointer's next move, which finds the new surface under it.
    fn linger(&self) -> u64 {
        let growing = matches!(
            self.popup,
            Some(Open {
                seg: Seg::Senses | Seg::App(_) | Seg::MoreApps,
                ..
            })
        );
        let grew = growing
            && self
                .grew
                .get()
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        if grew { 5000 } else { 200 }
    }

    /// The senses window closes with the last thing in it, and fits what is left.
    fn senses_changed(&mut self, ctx: &Ctx) {
        let lines = self.sense_window(ctx);
        if matches!(self.popup, Some(Open { seg: Seg::Senses, .. })) && lines.is_empty() {
            self.close_popup();
        }
        // before the surfaces are asked for: a view would be one change late
        self.fit_senses(&lines);
    }

    /// The rows of a hover window of the window list. None when what it is about has left.
    fn list_rows(&self, seg: &Seg, output: &Option<String>, ctx: &Ctx) -> Option<usize> {
        match seg {
            Seg::App(key) | Seg::AppMenu(key) => {
                let e = self.list.entry(ctx, output.as_deref(), key)?;
                Some(e.windows.len())
            }
            _ => {
                let rows = |e: &windows::model::Entry| e.windows.len().max(1);
                let folded = self.list.folded(ctx, output);
                (!folded.is_empty()).then(|| folded.iter().map(rows).sum())
            }
        }
    }

    /// The window list's open window follows the windows: it closes with its app, and only grows
    /// (see [`Self::fit_senses`]).
    fn list_changed(&mut self, ctx: &Ctx) {
        let Some(open) = &self.popup else {
            return;
        };
        if !matches!(open.seg, Seg::App(_) | Seg::AppMenu(_) | Seg::MoreApps) {
            return;
        }
        match self.list_rows(&open.seg, &open.output, ctx) {
            Some(rows) if ctx.config.window_list.enable => {
                if rows > self.list.rows.get() {
                    self.list.rows.set(rows);
                    self.grew.set(Some(std::time::Instant::now()));
                }
            }
            _ => self.close_popup(),
        }
    }

    fn list_view<'a>(&'a self, output: &Option<String>, ctx: &'a Ctx) -> Element<'a, Message> {
        let entries = self.list.entries(ctx, output.as_deref());
        let unread = windows::List::unread(&entries, &self.notes);
        let on = |o: &Option<String>| o == output;
        let menu = self.popup.as_ref().filter(|p| on(&p.output)).map(|p| &p.seg);
        let hot = menu
            .filter(|s| matches!(s, Seg::AppMenu(_)))
            .or_else(|| self.hovered.as_ref().filter(|(o, _)| on(o)).map(|(_, s)| s))
            .cloned();
        let o = output.clone();
        self.list.bar(
            entries,
            unread,
            ctx.config.window_list.title,
            output.clone(),
            hot,
            Box::new(move |seg, content| self.segment(&o, seg, content)),
        )
    }

    fn is_low(&self, d: &upower::Device, cfg: &crate::config::Config) -> bool {
        d.state != upower::Charge::Charging && d.percentage <= cfg.battery.low as f64
    }

    fn segment<'a>(
        &self,
        output: &Option<String>,
        seg: Seg,
        content: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let s1 = seg.clone();
        let s2 = seg.clone();
        let s3 = seg.clone();
        let s4 = seg.clone();
        let s5 = seg.clone();
        mouse_area(
            container(content.into())
                .height(Length::Fill)
                .center_y(Length::Fill),
        )
        .on_enter(Message::Enter(output.clone(), seg))
        .on_exit(Message::Exit(s5))
        .on_press(Message::Click(s1, mouse::Button::Left))
        .on_right_press(Message::Click(s2, mouse::Button::Right))
        .on_middle_press(Message::Click(s3, mouse::Button::Middle))
        .on_scroll(move |d| {
            let (y, steps) = match d {
                mouse::ScrollDelta::Lines { y, .. } => (y, y),
                mouse::ScrollDelta::Pixels { y, .. } => (y, y / 40.),
            };
            match &s4 {
                Seg::App(_) => Message::Turn(s4.clone(), steps),
                _ => Message::Wheel(s4.clone(), y > 0.),
            }
        })
        .interaction(mouse::Interaction::Pointer)
        .into()
    }

    fn bar_view<'a>(&'a self, output: &Option<String>, ctx: &'a Ctx) -> Element<'a, Message> {
        let cfg = &ctx.config;
        // left
        let format = fmt::clock_format(&cfg.time.format, cfg.time.second_precision);
        let time = fmt::qt_format(&self.now, &format).to_lowercase();
        let date = fmt::qt_format(&self.now, "ddd d MMM").to_lowercase();
        let mut cells = workspace_cells(
            &ctx.compositor,
            output.as_deref(),
            cfg.bar.workspaces.shown.max(1) as usize,
            self.spelled,
        );
        if cfg.window_list.enable
            && let Some(screen) = screen_width(output, ctx)
        {
            let centre = 16. + 8. * (time.chars().count() + date.chars().count()) as f32;
            // both ends of the bar, the gaps round the centre, and the mark's room
            let left = (screen - 2. * 16. - 2. * 24. - centre) / 2. - 8. - 2. * 16.;
            make_room(&mut cells, left - windows::view::LEAST);
        }
        let ids: Vec<(u64, Option<String>)> = cells
            .iter()
            .map(|(id, ..)| {
                let o = ctx
                    .compositor
                    .workspaces
                    .iter()
                    .find(|w| w.id == *id)
                    .and_then(|w| w.output.clone());
                (*id, o)
            })
            .collect();
        let strip = kit::workspaces(cells.into_iter().map(|(_, _, l, ws)| (l, ws)), move |i| {
            let (id, o) = ids[i].clone();
            Message::Workspace(id, o)
        });
        let strip = mouse_area(strip).on_scroll(|d| {
            let y = match d {
                mouse::ScrollDelta::Lines { y, .. } | mouse::ScrollDelta::Pixels { y, .. } => y,
            };
            Message::WorkspaceStep(y < 0.)
        });
        let title = ctx
            .compositor
            .focused_window()
            .map(|w| {
                fmt::window_label(
                    w.app_id.as_deref().unwrap_or(""),
                    w.title.as_deref().unwrap_or(""),
                )
            })
            .unwrap_or_default();
        let mut left: Vec<Element<'a, Message>> =
            vec![self.segment(output, Seg::Logo, kit::bar_mark()), strip.into()];
        if cfg.window_list.enable {
            left.push(self.list_view(output, ctx));
        } else if !title.is_empty() {
            left.push(kit::bar_title(title));
        }

        // centre
        let mut centre = vec![self.segment(
            output,
            Seg::Clock,
            Row::with_children(kit::bar_clock(time, date)).spacing(16),
        )];
        // right of the clock: the replay buffer; a recording is with what senses you
        if self.recorder.recording.is_none()
            && let Some((dot, words, ink)) = memento_mark(&self.recorder, std::time::Instant::now())
        {
            let r = Row::new()
                .spacing(8)
                .align_y(iced::Alignment::Center)
                .push(text(Role::Body, dot).ink(ink))
                .push(text(Role::Body, words).ink(ink));
            centre.push(self.segment(output, Seg::Memento, r));
        }

        // right
        let mut right: Vec<Element<'a, Message>> = Vec::new();
        if let Some(p) = self.mpris.active().filter(|p| !p.track.title.is_empty()) {
            let mut words = format!("♪ {}", p.track.title);
            if !p.track.artist.is_empty() {
                words.push_str(" — ");
                words.push_str(&p.track.artist);
            }
            right.push(self.segment(output, Seg::Media, kit::bar_playing(words)));
        }
        right.extend(held::view(&ctx.compositor.accessibility.modifiers));
        if cfg.schedule.bar_alarm
            && let Some((at, _)) = &self.next_alarm
        {
            let r = row![
                haiiro_iced::pixel::glyph_in(haiiro_iced::Glyph::Bell, 1., Ink::Gold.color()),
                text(
                    Role::Body,
                    alarm_words(*at, crate::panels::widgets::time::now_ms())
                )
                .ink(Ink::Gold),
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center);
            right.push(self.segment(output, Seg::Alarm, r));
        }
        let items = self.tray.pinned(&cfg.tray);
        if !items.is_empty() {
            let mut icons = self.icons.borrow_mut();
            let keys: Vec<&str> = self.tray.items.iter().map(|i| i.key.as_str()).collect();
            icons.retain(&keys);
            let slots: Vec<Element<'a, Message>> = items
                .iter()
                .map(|item| {
                    let icon: Option<Element<'a, Message>> = icons
                        .get(&item.key, item.shown_icon(), cfg.tray.monochrome_icons)
                        .map(|(h, filter)| image(h).width(16).height(16).filter_method(filter).into());
                    self.segment(
                        output,
                        Seg::Tray(item.key.clone()),
                        kit::tray_icon(icon, haiiro_iced::dither::Dith::Muted),
                    )
                })
                .collect();
            right.push(kit::tray(slots));
        }
        if let Some((mark, ink)) = updates_mark(&self.updates) {
            right.push(self.segment(output, Seg::Updates, text(Role::Body, mark).ink(ink)));
        }
        self.fit_senses(&self.sense_window(ctx));
        let entries = self.sense_entries(ctx);
        if let Some(counted) = senses::counts(&entries) {
            let r = Row::with_children(counted.into_iter().map(|p| p.view(senses::Scale::BAR)))
                .spacing(12)
                .align_y(iced::Alignment::Center);
            right.push(self.segment(output, Seg::Senses, r));
        } else {
            for e in &entries {
                // your recording keeps its own clicks and its own window
                let seg = if e.clock.is_some() {
                    Seg::Memento
                } else {
                    Seg::Senses
                };
                right.push(self.segment(output, seg, senses::Piece::of(e).view(senses::Scale::BAR)));
            }
        }
        if let Some(l) = &self.layouts
            && let Some(name) = l.names.get(l.current_idx as usize)
        {
            right.push(self.segment(output, Seg::Kbd, text(Role::Body, layout_code(name))));
        }
        if bridge::wanted(cfg) {
            let waiting = claude_waiting(&self.bridge);
            let mut r = Row::new()
                .spacing(8)
                .push(text(Role::Body, "claude").ink(if waiting > 0 { Ink::Text } else { Ink::Muted }));
            if waiting > 0 {
                r = r.push(text(Role::Body, waiting.to_string()).ink(Ink::Gold));
            }
            right.push(self.segment(output, Seg::Claude, r));
        }
        if let Some(sink) = self.audio.sink() {
            let v = if sink.mute {
                Row::with_children([
                    text(Role::Body, "vol").into(),
                    text(Role::Body, "mute").ink(Ink::Muted).into(),
                ])
                .spacing(8)
                .into()
            } else {
                kit::bar_value("vol", format!("{:.0}", sink.volume * 100.))
            };
            right.push(self.segment(output, Seg::Volume, v));
        }
        if self.pods.connected {
            let level = self.pods.lower_bud();
            right.push(
                self.segment(
                    output,
                    Seg::Pods,
                    row![
                        text(Role::Body, "pods"),
                        text(Role::Body, percent_or_dash(level, false)).ink(if (0..=20).contains(&level) {
                            Ink::Love
                        } else {
                            Ink::Foam
                        })
                    ]
                    .spacing(8),
                ),
            );
        }
        let (kind, value, up) = net_words(&self.network);
        right.push(
            self.segment(
                output,
                Seg::Network,
                row![
                    text(Role::Body, kind),
                    text(Role::Body, value).ink(if up { Ink::Foam } else { Ink::Muted })
                ]
                .spacing(8),
            ),
        );
        if let Some(b) = self.power.battery() {
            let low = self.is_low(b, cfg);
            let charging = b.state == upower::Charge::Charging;
            right.push(
                self.segment(
                    output,
                    Seg::Battery,
                    row![
                        text(Role::Body, "bat"),
                        text(
                            Role::Body,
                            format!("{:.0}%{}", b.percentage, if charging { "+" } else { "" })
                        )
                        .ink(if low { Ink::Love } else { Ink::Foam })
                    ]
                    .spacing(8),
                ),
            );
        }
        if self.notes.unread > 0 || self.notes.quiet.is_some() {
            let n = self.notes.unread;
            let r: Element<'a, Message> = match self.notes.quiet {
                None => haiiro_iced::ink_block(n.to_string(), Ink::Love),
                Some(_) => quiet_mark(n),
            };
            right.push(self.segment(output, Seg::Notify, r));
        }

        let o = output.clone();
        mouse_area(kit::bar(left, centre, right))
            .on_move(move |p: Point| Message::Pointer(o.clone(), p.x))
            .into()
    }

    /// The hover window's width and an estimate of its height (the popup surface's size).
    fn popup_size(&self, open: &Open, ctx: &Ctx) -> (f32, f32) {
        let seg = &open.seg;
        let line = 18.;
        let lines = |n: usize| n as f32 * line;
        let (w, h) = match seg {
            Seg::Logo => (320., lines(0) + 3. * 32. + 20.),
            Seg::Clock => (300., 7. * 22. + 18.),
            // the track, the visualiser (12 + 40) and the transport
            Seg::Media => (360., lines(3) + 36. + 40. + 52.),
            Seg::Tray(_) => (260., lines(3)),
            Seg::Menu(key) => {
                let (within, entries) = self.tray_menu(key);
                let n = entries.iter().filter(|e| e.visible).count() + usize::from(within);
                let room = (menu_room(&open.output, ctx) - 40.).max(MENU_ROW);
                (260., (n.max(1) as f32 * MENU_ROW).min(room))
            }
            Seg::Kbd => {
                let n = self.layouts.as_ref().map(|l| l.names.len()).unwrap_or(1).max(1);
                (280., n as f32 * 26.)
            }
            Seg::Updates => {
                let n = updates_commits(&self.updates).len().min(6);
                let more = updates_sources(&self.updates).len();
                let n_lines = lines(n) + lines(more);
                (360., n_lines + if n + more > 0 { 8. } else { 0. } + 16.)
            }
            Seg::Claude => (320., claude_live(&self.bridge).count().clamp(1, 5) as f32 * 26.),
            Seg::Senses => (senses::WIDTH, self.sense_height.get()),
            Seg::Memento => (380., lines(4) + 30.),
            Seg::App(_) => (windows::view::WIDTH, self.list.window_height()),
            Seg::MoreApps => (300., self.list.window_height()),
            Seg::AppMenu(key) => {
                let e = self.list.entry(ctx, open.output.as_deref(), key);
                // no frame around it, so none of its 40 px
                let room = menu_room(&open.output, ctx);
                let h = e.map_or(0., |e| windows::view::menu_height(&e, room)) - 40.;
                (windows::view::MENU, h.max(0.))
            }
            Seg::Volume => (320., lines(2) + 2. * 24. + 16.),
            Seg::Pods => (340., 26. + 10. + 2. * 26.),
            Seg::Network => (320., 4. * 40.),
            Seg::Battery => (
                300.,
                30. + 46. + if self.profiles.is_some() { 8. + 26. } else { 0. },
            ),
            Seg::Notify if self.notes.quiet.is_some() => (360., 3. * 26. + 30.),
            Seg::Notify => {
                let n = self.notes.list.len().min(3);
                (360., n as f32 * 44. + line)
            }
            Seg::Alarm => (320., lines(2) + 4.),
        };
        // the frame's chrome: 2 x 20px
        (w, h + 40.)
    }

    fn popup_body<'a>(&'a self, open: &Open, ctx: &'a Ctx) -> (String, Ink, Element<'a, Message>) {
        match &open.seg {
            Seg::App(key) | Seg::AppMenu(key) => match self.list.entry(ctx, open.output.as_deref(), key) {
                Some(e) => {
                    let body = self.list.windows(&e);
                    (e.name, Ink::Pine, body)
                }
                None => (String::new(), Ink::Pine, Space::new().into()),
            },
            Seg::MoreApps => {
                let folded = self.list.folded(ctx, &open.output);
                (format!("+{}", folded.len()), Ink::Pine, self.list.more(&folded))
            }
            Seg::Alarm => {
                let now = crate::panels::widgets::time::now_ms();
                let body: Element<'a, Message> = match &self.next_alarm {
                    Some((at, label)) => {
                        use crate::services::schedule::alarms::{day_word, in_words};
                        let what = if label.is_empty() { "alarm" } else { label.as_str() };
                        column![
                            text(Role::Body, what.to_owned()).truncate().width(Length::Fill),
                            text(
                                Role::Caption,
                                format!("{}, {}", day_word(*at, now), in_words(now, *at))
                            )
                            .ink(Ink::InkMuted),
                        ]
                        .into()
                    }
                    None => Space::new().into(),
                };
                ("alarm".into(), Ink::Gold, body)
            }
            Seg::Logo => {
                let u = self.usage.unwrap_or_default();
                let warn = &ctx.config.bar.resources;
                let mut c = Column::new().spacing(10).push(resources::meter(
                    "cpu",
                    format!("{:.0}%", u.cpu * 100.),
                    u.cpu as f32,
                    warn.cpu_warning_threshold,
                ));
                let frac = |a: u64, b: u64| if b > 0 { a as f32 / b as f32 } else { 0. };
                c = c.push(resources::meter(
                    "ram",
                    format!(
                        "{} / {:.0} GiB",
                        resources::gib(u.mem_used),
                        u.mem_total as f64 / 1048576.
                    ),
                    frac(u.mem_used, u.mem_total),
                    warn.memory_warning_threshold,
                ));
                if u.swap_total > 1 {
                    c = c.push(resources::meter(
                        "swap",
                        format!(
                            "{} / {:.0} GiB",
                            resources::gib(u.swap_used),
                            u.swap_total as f64 / 1048576.
                        ),
                        frac(u.swap_used, u.swap_total),
                        warn.swap_warning_threshold,
                    ));
                }
                ("htop: ~".into(), Ink::Pine, c.into())
            }
            Seg::Clock => {
                let heads = ["mo", "tu", "we", "th", "fr", "sa", "su"];
                let days = fmt::month_grid(self.now.year, self.now.month)
                    .into_iter()
                    .map(|(d, this)| {
                        let kind = if !this {
                            kit::Day::Other
                        } else if d == self.now.day {
                            kit::Day::Today
                        } else {
                            kit::Day::Plain
                        };
                        (d.to_string(), kind)
                    })
                    .collect();
                ("cal".into(), Ink::Pine, kit::calendar(heads, days))
            }
            Seg::Media => {
                let Some(p) = self.mpris.active() else {
                    return ("mpris".into(), Ink::Pine, Space::new().into());
                };
                let name = fmt::app_name(if p.identity.is_empty() {
                    &p.desktop_entry
                } else {
                    &p.identity
                });
                let mut c = Column::new().push(
                    text(Role::Body, p.track.title.clone())
                        .truncate()
                        .width(Length::Fill),
                );
                if !p.track.artist.is_empty() {
                    c = c.push(
                        text(Role::Body, p.track.artist.clone())
                            .ink(Ink::Foam)
                            .truncate()
                            .width(Length::Fill),
                    );
                }
                if !p.track.album.is_empty() {
                    c = c.push(
                        text(Role::Caption, p.track.album.clone())
                            .ink(Ink::Muted)
                            .truncate()
                            .width(Length::Fill),
                    );
                }
                let playing = p.playback == mpris::Playback::Playing;
                let bus = Some(p.bus_name.clone());
                // the visualiser strip, as the QML hover had it: while cava runs
                if self.cava_on(ctx) && self.bars.len() == HOVER_BARS {
                    c = c
                        .push(Space::new().height(12))
                        .push(haiiro_iced::pixel::spark(self.bars.to_vec(), true));
                }
                c = c.push(Space::new().height(12)).push(kit::transport(
                    playing,
                    p.can_go_previous
                        .then(|| Message::Transport(mpris::Command::Previous(bus.clone()))),
                    (p.can_play || p.can_pause)
                        .then(|| Message::Transport(mpris::Command::PlayPause(bus.clone()))),
                    p.can_go_next
                        .then(|| Message::Transport(mpris::Command::Next(bus.clone()))),
                    true,
                ));
                (format!("mpris: {name}"), Ink::Pine, c.into())
            }
            Seg::Tray(key) => {
                let Some(item) = self.tray.item(key) else {
                    return ("tray".into(), Ink::Pine, Space::new().into());
                };
                let tip = fmt::one_line(&item.tooltip.description);
                let name = [&item.tooltip.title, &item.title, &item.id]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| "tray".into())
                    .to_lowercase();
                let body = if tip.is_empty() {
                    text(Role::Body, item.id.clone())
                        .ink(Ink::InkMuted)
                        .wrap()
                        .width(Length::Fill)
                } else {
                    text(Role::Body, tip).wrap().width(Length::Fill)
                };
                (name, Ink::Pine, body.into())
            }
            Seg::Menu(key) => {
                let name = self
                    .tray
                    .item(key)
                    .map(|i| {
                        if i.title.is_empty() {
                            i.id.to_lowercase()
                        } else {
                            i.title.to_lowercase()
                        }
                    })
                    .unwrap_or_default();
                let (within, entries) = self.tray_menu(key);
                let back = within.then(|| {
                    ListRow::new("back")
                        .marker("«", Ink::Muted)
                        .on_press(Message::MenuBack)
                        .into()
                });
                let entry = |e: &tray_svc::menu::Entry| {
                    if e.separator {
                        return haiiro_iced::list::hr();
                    }
                    let mut r = ListRow::new(e.label.clone()).disabled(!e.enabled);
                    if e.toggled == Some(true) {
                        r = r.marker("✓", Ink::Foam);
                    }
                    if e.submenu {
                        r = r.meta("»");
                    }
                    if e.enabled {
                        r = r.on_press(if e.submenu {
                            Message::MenuInto(key.clone(), e.id)
                        } else {
                            Message::MenuClick(key.clone(), e.id)
                        });
                    }
                    r.into()
                };
                let rows: Vec<Element<'a, Message>> = back
                    .into_iter()
                    .chain(entries.iter().filter(|e| e.visible).map(entry))
                    .collect();
                let (_, h) = self.popup_size(open, ctx);
                let body: Element<'a, Message> = if rows.is_empty() {
                    text(Role::Body, "…").ink(Ink::Muted).into()
                } else if rows.len() as f32 * MENU_ROW > h - 40. {
                    haiiro_iced::scroll(
                        Column::with_children(rows).padding(iced::Padding::default().right(12.)),
                    )
                    .height(h - 40.)
                    .into()
                } else {
                    Column::with_children(rows).into()
                };
                (name, Ink::Pine, body)
            }
            Seg::Kbd => {
                let l = self.layouts.as_ref();
                let rows: Vec<Element<'a, Message>> = l
                    .map(|l| {
                        l.names
                            .iter()
                            .enumerate()
                            .map(|(i, n)| {
                                ListRow::new(n.clone())
                                    .selected(i == l.current_idx as usize)
                                    .on_press(Message::Layout(i))
                                    .into()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ("kbd".into(), Ink::Pine, Column::with_children(rows).into())
            }
            Seg::Volume => {
                let mut c = Column::new().spacing(8);
                let name = |n: &audio::Node| n.description.to_lowercase();
                if let Some(s) = self.audio.sink() {
                    c = c
                        .push(
                            text(Role::Caption, name(s))
                                .ink(Ink::InkMuted)
                                .truncate()
                                .width(Length::Fill),
                        )
                        .push(slider_line(
                            "out",
                            s.volume as f32,
                            s.mute,
                            audio::Target::DefaultSink,
                        ));
                }
                if let Some(s) = self.audio.source() {
                    c = c
                        .push(
                            text(Role::Caption, name(s))
                                .ink(Ink::InkMuted)
                                .truncate()
                                .width(Length::Fill),
                        )
                        .push(slider_line(
                            "mic",
                            s.volume as f32,
                            s.mute,
                            audio::Target::DefaultSource,
                        ));
                }
                ("vol".into(), Ink::Pine, c.into())
            }
            Seg::Updates => {
                let u = &self.updates;
                let mut c = Column::new();
                let commits = updates_commits(u);
                for commit in commits.iter().take(6) {
                    c = c.push(
                        row![
                            text(Role::Body, commit.sha.chars().take(7).collect::<String>()).ink(Ink::Gold),
                            text(Role::Body, commit.subject.clone())
                                .truncate()
                                .width(Length::Fill),
                        ]
                        .spacing(8),
                    );
                }
                let sources = updates_sources(u);
                for (line, ink) in &sources {
                    c = c.push(
                        text(Role::Body, line.clone())
                            .ink(*ink)
                            .truncate()
                            .width(Length::Fill),
                    );
                }
                if !commits.is_empty() || !sources.is_empty() {
                    c = c.push(Space::new().height(8));
                }
                c = c.push(
                    text(Role::Caption, updates_caption(u))
                        .ink(Ink::InkMuted)
                        .width(Length::Fill),
                );
                let label = if commits.is_empty() { "updates" } else { "git log" };
                (label.into(), Ink::Gold, c.into())
            }
            Seg::Claude => {
                let live: Vec<&bridge::Session> = claude_live(&self.bridge).collect();
                let mut c = Column::new().spacing(8);
                if live.is_empty() {
                    c = c.push(text(Role::Body, "no sessions running").ink(Ink::Muted));
                }
                for s in live.into_iter().take(5) {
                    let name = [&s.dir, &s.name]
                        .into_iter()
                        .find(|n| !n.is_empty())
                        .cloned()
                        .unwrap_or_else(|| "claude".into());
                    let ink = match s.state.as_str() {
                        "waiting" => Ink::Gold,
                        "working" => Ink::Iris,
                        _ => Ink::Muted,
                    };
                    c = c.push(
                        row![
                            text(Role::Body, fmt::elide_left(&name, 28))
                                .ink(Ink::Foam)
                                .width(Length::Fill),
                            text(Role::Body, s.state.clone()).ink(ink),
                        ]
                        .spacing(8),
                    );
                }
                let tone = if claude_waiting(&self.bridge) > 0 {
                    Ink::Gold
                } else {
                    Ink::Pine
                };
                ("claude: ~/sessions".into(), tone, c.into())
            }
            Seg::Memento => {
                let (label, lines, button) = memento_popup(&self.recorder, std::time::Instant::now());
                let mut c = Column::new().spacing(6);
                for (i, l) in lines.into_iter().enumerate() {
                    c = c.push(
                        text(Role::Body, l)
                            .ink(if i == 0 { Ink::Text } else { Ink::Muted })
                            .truncate()
                            .width(Length::Fill),
                    );
                }
                if let Some((word, command)) = button {
                    c = c.push(
                        haiiro_iced::InkButton::new(word)
                            .love()
                            .on_press(Message::Memento(command)),
                    );
                }
                (label, Ink::Love, c.into())
            }
            Seg::Senses => {
                let lines = self.sense_window(ctx);
                self.fit_senses(&lines);
                let control = senses::controls(&lines);
                let more = lines.len().saturating_sub(senses::LINES);
                let mut c = Column::new();
                if lines.is_empty() {
                    c = c.push(text(Role::Body, "nothing senses you now").ink(Ink::Muted));
                } else {
                    // programs come and go while a button is held down
                    c = c.push(haiiro_iced::by_id(lines.into_iter().take(senses::LINES).map(
                        |l| {
                            let sure = l
                                .act
                                .as_ref()
                                .and_then(senses::Act::quits)
                                .is_some_and(|p| self.quitting.as_ref().is_some_and(|(q, _)| q == p));
                            (l.id(), l.view(sure, Message::Sense))
                        },
                    )));
                }
                if more > 0 {
                    c = c.push(text(Role::Caption, format!("and {more} more")).ink(Ink::Muted));
                }
                if control {
                    c = c.push(
                        text(
                            Role::Caption,
                            "gold controls this pc · mod esc takes the keyboard and pointer back",
                        )
                        .ink(Ink::Muted),
                    );
                }
                c = c.push(haiiro_iced::list::hr()).push(
                    haiiro_iced::InkButton::new("settings › privacy")
                        .flat()
                        .show_focus(false)
                        .on_press(Message::PrivacyPage),
                );
                (
                    "senses".into(),
                    if control { Ink::Gold } else { Ink::Pine },
                    c.into(),
                )
            }
            Seg::Pods => {
                let p = &self.pods;
                let mut c = Column::new().spacing(10);
                if p.is_headset() {
                    c = c.push(
                        row![
                            text(Role::Body, "battery"),
                            text(Role::Body, percent_or_dash(p.headset, true)).ink(Ink::Foam),
                        ]
                        .spacing(8),
                    );
                } else {
                    let side = |name: &'static str, v: i32, state: &str| {
                        row![
                            text(Role::Body, name).ink(if state == "out" { Ink::Muted } else { Ink::Text }),
                            text(Role::Body, percent_or_dash(v, true)).ink(Ink::Foam),
                        ]
                        .spacing(8)
                    };
                    c = c.push(row![
                        side("left", p.left, &p.left_state),
                        Space::new().width(Length::Fill),
                        side("right", p.right, &p.right_state),
                        Space::new().width(Length::Fill),
                        text(Role::Body, "case"),
                        Space::new().width(8),
                        text(Role::Body, percent_or_dash(p.case_level, true)).ink(Ink::Gold),
                    ]);
                }
                let chips = airpods::MODES.iter().map(|(id, label, _)| {
                    mouse_area(haiiro_iced::chip(*label, p.noise_mode == *id))
                        .on_press(Message::Noise((*id).to_owned()))
                        .interaction(mouse::Interaction::Pointer)
                        .into()
                });
                c = c.push(Row::with_children(chips).spacing(8).wrap());
                let label = if p.name.is_empty() {
                    "airpods".to_owned()
                } else {
                    format!("airpods: {}", p.name.to_lowercase())
                };
                (label, Ink::Pine, c.into())
            }
            Seg::Network => {
                let n = &self.network;
                let (kind, _, _) = net_words(n);
                let wifi_up = !n.ethernet && net_words(n).2;
                let rows = [
                    (
                        "network",
                        if n.ethernet {
                            "wired".to_owned()
                        } else if n.network_name.is_empty() {
                            "none".into()
                        } else {
                            n.network_name.clone()
                        },
                    ),
                    (
                        "signal",
                        if wifi_up {
                            format!("{}%", n.strength)
                        } else {
                            String::new()
                        },
                    ),
                    ("address", n.ip_address.clone()),
                    ("gateway", n.gateway.clone()),
                ];
                let c =
                    Column::with_children(rows.into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| {
                        kit::kv(k, text(Role::Body, v).size(18.).truncate().width(Length::Fill))
                    }))
                    .spacing(8);
                let iface = if n.interface.is_empty() {
                    kind.to_owned()
                } else {
                    n.interface.clone()
                };
                (format!("net: {iface}"), Ink::Pine, c.into())
            }
            Seg::Battery => {
                let Some(b) = self.power.battery() else {
                    return ("bat".into(), Ink::Pine, Space::new().into());
                };
                let low = self.is_low(b, &ctx.config);
                let mut c = Column::new().spacing(8).push(progress(
                    charge_word(b, self.power.on_battery),
                    format!("{:.0}%", b.percentage),
                    Job::Running((b.percentage / 100.) as f32),
                ));
                let charging = b.state == upower::Charge::Charging;
                let secs = if charging { b.time_to_full } else { b.time_to_empty };
                if secs > 0 {
                    c = c.push(kit::kv(
                        if charging { "until full" } else { "time left" },
                        text(Role::Body, fmt::duration(secs)).size(18.),
                    ));
                }
                if let Some(p) = &self.profiles {
                    let chips = profile_chips(p).into_iter().map(|(id, label, on)| {
                        mouse_area(haiiro_iced::chip(label, on))
                            .on_press(Message::SetProfile(id.to_owned()))
                            .interaction(mouse::Interaction::Pointer)
                            .into()
                    });
                    c = c.push(Row::with_children(chips).spacing(8));
                }
                ("bat".into(), if low { Ink::Love } else { Ink::Pine }, c.into())
            }
            Seg::Notify if self.notes.quiet.is_some() => ("quiet".into(), Ink::Pine, quiet_body(&self.notes)),
            Seg::Notify => {
                let latest: Vec<&notifications::Notification> =
                    self.notes.list.iter().rev().take(3).collect();
                let mut c = Column::new().spacing(8);
                for n in &latest {
                    let app = fmt::app_name(&n.app_name);
                    c = c.push(column![
                        text(Role::Body, if app.is_empty() { "notify".into() } else { app })
                            .ink(Ink::Foam)
                            .truncate()
                            .width(Length::Fill),
                        text(Role::Body, fmt::one_line(&n.summary))
                            .truncate()
                            .width(Length::Fill),
                    ]);
                }
                let unread = self.notes.unread as usize;
                if unread > latest.len() {
                    let words = if latest.is_empty() {
                        format!("{unread} unread")
                    } else {
                        format!("and {} more", unread - latest.len())
                    };
                    c = c.push(text(Role::Caption, words).ink(Ink::InkMuted));
                }
                ("notify".into(), Ink::Pine, c.into())
            }
        }
    }

    /// Whether cava runs for the media hover: while it is open on a playing player, and not
    /// with reduced motion or in Game Mode.
    fn cava_on(&self, ctx: &Ctx) -> bool {
        matches!(self.popup, Some(Open { seg: Seg::Media, .. }))
            && self
                .mpris
                .active()
                .is_some_and(|p| p.playback == mpris::Playback::Playing)
            && !crate::panels::common::reduced_motion(ctx)
    }

    fn popup_view<'a>(&'a self, ctx: &'a Ctx) -> Element<'a, Message> {
        let Some(open) = &self.popup else {
            return Space::new().into();
        };
        let menu = match &open.seg {
            Seg::AppMenu(key) => self.list.entry(ctx, open.output.as_deref(), key),
            _ => None,
        };
        let frame: Element<'a, Message> = if let Some(e) = menu {
            self.list.menu(&e, menu_room(&open.output, ctx))
        } else {
            let (w, _) = self.popup_size(open, ctx);
            let (label, tone, body) = self.popup_body(open, ctx);
            Frame::new().label(label).tone(tone).width(w).push(body).into()
        };
        mouse_area(container(frame).padding(iced::Padding {
            top: GAP,
            right: NOTCH,
            bottom: NOTCH,
            left: NOTCH,
        }))
        .on_enter(Message::PopupEnter)
        .on_exit(Message::PopupExit)
        .into()
    }

    fn handles(&mut self) -> &Handles {
        self.handles.get_or_insert_with(|| Handles {
            audio: Handle::get(),
            power: Handle::get(),
            mpris: Handle::get(),
            tray: Handle::get(),
        })
    }

    /// What the open tray menu shows: whether it is a submenu, and its entries. An app can take
    /// an entry out while its submenu is open; the menu it was in shows then.
    fn tray_menu(&self, key: &str) -> (bool, &[tray_svc::menu::Entry]) {
        let mut shown = self.tray.menus.get(key).map_or(&[][..], |m| &m.entries);
        let mut within = false;
        for id in &self.submenus {
            let Some(e) = shown.iter().find(|e| e.id == *id && e.submenu) else {
                break;
            };
            (within, shown) = (true, &e.children);
        }
        (within, shown)
    }

    fn close_popup(&mut self) {
        self.hover_gen += 1;
        self.submenus.clear();
        self.quitting = None;
        if let Some(Open {
            seg: Seg::Menu(key), ..
        }) = self.popup.take()
        {
            self.handles().tray.send(tray_svc::Command::CloseMenu(key));
        }
    }

    fn open_popup(&mut self, output: Option<String>, seg: Seg) -> Task<Message> {
        self.quitting = None;
        let x = self.pointer.get(&output).copied().unwrap_or(0.);
        if let Some(Open {
            seg: Seg::Menu(key), ..
        }) = &self.popup
            && seg != Seg::Menu(key.clone())
        {
            let key = key.clone();
            self.handles().tray.send(tray_svc::Command::CloseMenu(key));
        }
        let first_logo = seg == Seg::Logo && !matches!(self.popup, Some(Open { seg: Seg::Logo, .. }));
        let first_battery = seg == Seg::Battery
            && !matches!(
                self.popup,
                Some(Open {
                    seg: Seg::Battery,
                    ..
                })
            );
        self.bars = Default::default();
        self.submenus.clear();
        self.popup = Some(Open { output, seg, x });
        if first_battery {
            return Task::perform(widget_sources::profiles(), Message::Profiles);
        }
        if first_logo {
            let last = self.usage.map(|u| u.counters).unwrap_or_default();
            return Task::perform(resources::sample(last), Message::Usage);
        }
        Task::none()
    }

    fn spell_delay(&self, ctx: &Ctx) -> u64 {
        ctx.config.bar.workspaces.show_number_delay.max(0) as u64
    }
}

/// The power-profile chips in the battery window: (profile, label, on). `perf` only where the
/// daemon offers it, as in `BatteryIndicator.qml`.
pub fn profile_chips(p: &Profiles) -> Vec<(&'static str, &'static str, bool)> {
    [
        ("power-saver", "saver"),
        ("balanced", "balanced"),
        ("performance", "perf"),
    ]
    .into_iter()
    .filter(|(id, _)| *id != "performance" || p.performance)
    .map(|(id, label)| (id, label, p.active == id))
    .collect()
}

/// The layout's short code (`English (US)` -> `us`).
pub fn layout_code(name: &str) -> String {
    let lower = name.to_lowercase();
    if let Some(inner) = lower.split('(').nth(1).and_then(|s| s.split(')').next())
        && (2..=3).contains(&inner.trim().len())
    {
        return inner.trim().to_owned();
    }
    lower.chars().take(2).collect()
}

/// `81`, or `81%` in a hover window; `—` for unknown (-1).
pub fn percent_or_dash(v: i32, sign: bool) -> String {
    match (v >= 0, sign) {
        (true, true) => format!("{v}%"),
        (true, false) => v.to_string(),
        (false, _) => "—".into(),
    }
}

/// The sessions the Claude segment counts (`Sessions.qml`): an ended one stays while it has a
/// result to show.
fn claude_listed(b: &bridge::State) -> impl Iterator<Item = &bridge::Session> {
    b.sessions.iter().filter(|s| !s.ended || s.state == "done")
}

/// Sessions waiting for an answer: the segment's gold count.
pub fn claude_waiting(b: &bridge::State) -> usize {
    claude_listed(b).filter(|s| s.state == "waiting").count()
}

/// The sessions the hover window lists: those still running.
fn claude_live(b: &bridge::State) -> impl Iterator<Item = &bridge::Session> {
    b.sessions.iter().filter(|s| !s.ended)
}

/// The mode a click on the AirPods segment moves to: the next chip, `off` from an unknown one.
pub fn next_noise_mode(current: &str) -> &'static str {
    let i = airpods::MODES.iter().position(|(id, ..)| *id == current);
    airpods::MODES[i.map_or(0, |i| (i + 1) % airpods::MODES.len())].0
}

/// The updates window's last line: `3 commits to install`.
pub fn updates_words(count: i64, cakeos: bool) -> String {
    let unit = match (cakeos, count == 1) {
        (true, true) => "commit",
        (true, false) => "commits",
        (false, true) => "package",
        (false, false) => "packages",
    };
    format!("{count} {unit} to install")
}

/// The updates segment: how many wait, how far an install is, or `!` when a check failed.
pub fn updates_mark(u: &updates::State) -> Option<(String, Ink)> {
    if let Some(at) = u.installing {
        Some((format!("↑{:.0}%", at.clamp(0., 1.) * 100.), Ink::Foam))
    } else if u.failed() {
        Some(("↑!".into(), Ink::Love))
    } else {
        (u.count > 0).then(|| (format!("↑{}", u.count), Ink::Gold))
    }
}

/// The commits of the last check that worked.
fn updates_commits(u: &updates::State) -> &[crate::panels::updater::Commit] {
    u.system.found.as_ref().map_or(&[], |s| &s.commits)
}

/// The hover window's lines beside the commits: the other sources, and what couldn't be checked.
fn updates_sources(u: &updates::State) -> Vec<(String, Ink)> {
    let mut lines = Vec::new();
    for (name, n) in [("apps", u.apps()), ("firmware", u.devices())] {
        if n > 0 {
            lines.push((format!("{name} {n}"), Ink::Text));
        }
    }
    let errors = [
        ("cakeos", &u.system.error),
        ("packages", &u.packages.error),
        ("apps", &u.flatpak.error),
        ("firmware", &u.firmware.error),
    ];
    for (name, error) in errors {
        if let Some(e) = error {
            lines.push((format!("couldn't check {name} · {e}"), Ink::Love));
        }
    }
    lines
}

fn updates_caption(u: &updates::State) -> String {
    if u.count == u.commits() && u.cakeos() {
        updates_words(u.count, true)
    } else if u.packages.found == Some(u.count) {
        updates_words(u.count, false)
    } else {
        format!(
            "{} update{} to install",
            u.count,
            if u.count == 1 { "" } else { "s" }
        )
    }
}

fn slider_line<'a>(name: &str, v: f32, muted: bool, target: audio::Target) -> Element<'a, Message> {
    let number = if muted {
        "mute".to_owned()
    } else {
        format!("{:.0}", v * 100.)
    };
    row![
        text(Role::Body, name.to_owned()).width(4. * 8.),
        Slider::new(0.0..=1.0, v.min(1.0), move |x| Message::SetVolume(
            target.clone(),
            x
        ))
        .step(0.01),
        text(Role::Body, number).right().width(4. * 8.),
    ]
    .spacing(12)
    .align_y(iced::Alignment::Center)
    .into()
}

impl Panel for Bar {
    type Message = Message;

    fn name(&self) -> &'static str {
        "bar"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        let mut out = self.corners(ctx);
        if !self.open {
            return out;
        }
        if pp::on(ctx) {
            // the pad bar: taller, no hover windows (no pointer)
            let h = pp::BAR as u32;
            out.push(Surface::layer(
                "main",
                On::Each,
                LayerSpec {
                    anchor: Anchor::Top | Anchor::Left | Anchor::Right,
                    size: LayerSize::fill_width(h),
                    exclusive_zone: Some(h as i32),
                    ..Default::default()
                },
            ));
            return out;
        }
        out.push(Surface::layer(
            "main",
            On::Each,
            LayerSpec {
                anchor: Anchor::Top | Anchor::Left | Anchor::Right,
                size: LayerSize::fill_width(HEIGHT),
                exclusive_zone: Some(HEIGHT as i32),
                ..Default::default()
            },
        ));
        if let Some(open) = &self.popup {
            let (w, h) = self.popup_size(open, ctx);
            let full_w = w + 2. * NOTCH;
            let x = popup_x(open.x, full_w, screen_width(&open.output, ctx));
            let mut s = Surface::popup(
                "hover",
                "main",
                (full_w.ceil() as u32, (h + GAP + NOTCH).ceil() as u32),
                (x, HEIGHT as i32 - 1, 1, 1),
            );
            // only on the output it was opened on
            if let Some(o) = &open.output {
                s.on = On::Named(o.clone());
            }
            out.push(s);
        }
        out
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        match surface.key.as_str() {
            CORNER => {
                let s = sense_scale(ctx);
                senses::tag(senses::strip(&senses::corner(self.sense_entries(ctx)), s), s)
            }
            _ if pp::on(ctx) => self.pad_view(ctx),
            "hover" => self.popup_view(ctx),
            _ => self.bar_view(&surface.output, ctx),
        }
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Tick => self.now = Now::local(),
            Message::Audio(s) => self.audio = s,
            Message::Network(s) => self.network = s,
            Message::Power(s) => self.power = s,
            Message::List(m) => {
                if matches!(m, windows::Message::Focus(_) | windows::Message::Start(..)) {
                    self.close_popup();
                }
                return self.list.update(m, ctx).map(Message::List);
            }
            Message::ListMenu(m) => {
                self.close_popup();
                return self.list.update(m, ctx).map(Message::List);
            }
            Message::Turn(Seg::App(key), steps) => {
                let output = self.hovered.as_ref().and_then(|(o, _)| o.clone());
                if let Some(e) = self.list.entry(ctx, output.as_deref(), &key)
                    && let Some(m) = self.list.turn(&e, steps)
                {
                    return self.list.update(m, ctx).map(Message::List);
                }
            }
            Message::Turn(..) => {}
            Message::Notes(s) => {
                let empty = |s: &notifications::State| s.unread == 0 && s.quiet.is_none();
                if empty(&self.notes)
                    && empty(&s)
                    && matches!(self.popup, Some(Open { seg: Seg::Notify, .. }))
                {
                    self.close_popup();
                }
                // pad mode: a new notification takes the clock's place for 4 s
                let newest =
                    |st: &notifications::State| st.list.iter().max_by_key(|n| n.time).map(|n| (n.id, n.time));
                let flash = match (newest(&self.notes), newest(&s)) {
                    (old, Some((id, t)))
                        if pp::on(ctx)
                            && old.is_none_or(|(_, ot)| t > ot)
                            && s.popups().any(|n| n.id == id) =>
                    {
                        Some(id)
                    }
                    _ => None,
                };
                self.notes = s;
                if let Some(id) = flash {
                    self.pad_flash = Some((id, std::time::Instant::now()));
                    return later(pad::FLASH.as_millis() as u64 + 50, Message::FlashEnd);
                }
            }
            Message::Bars(f) => self.bars = f,
            Message::Gamepad(s) => {
                if s.mode != gamepad::Mode::Pad {
                    self.pad_flash = None;
                }
                self.pads = s;
            }
            Message::Crumb(c) => self.pad_crumb = c,
            Message::FlashEnd => {
                if self.flash(std::time::Instant::now()).is_none() {
                    self.pad_flash = None;
                }
            }
            Message::Mpris(s) => self.mpris = s,
            Message::Tray(s) => self.tray = s,
            Message::Schedule(face) => self.next_alarm = face.next,
            Message::Updates(s) => {
                if s.count == 0
                    && matches!(
                        self.popup,
                        Some(Open {
                            seg: Seg::Updates,
                            ..
                        })
                    )
                {
                    self.close_popup();
                }
                self.updates = s
            }
            Message::Bridge(s) => self.bridge = s,
            Message::Casts(s) => {
                self.casts = s;
                self.senses_changed(ctx);
            }
            Message::Recorder(s) => {
                self.recorder = s;
                self.senses_changed(ctx);
            }
            Message::Senses(s) => {
                self.senses = s;
                self.senses_changed(ctx);
            }
            Message::Sense(act) => return self.sense(act),
            Message::PrivacyPage => {
                self.close_popup();
                return call_shell("settings", "open", &["privacy"]);
            }
            Message::Memento(c) => {
                Handle::<recorder::Recorder>::get().send(c.command());
            }
            Message::EndQuiet => {
                Handle::<notifications::Notifications>::get().send(notifications::Command::EndQuiet);
                self.close_popup();
            }
            Message::ShowHeld => {
                self.close_popup();
                return call_shell("sidebarRight", "open", &[]);
            }
            Message::Pods(s) => {
                if !s.connected && matches!(self.popup, Some(Open { seg: Seg::Pods, .. })) {
                    self.close_popup();
                }
                self.pods = s
            }
            Message::Noise(id) => Handle::<AirPods>::get().send(airpods::Command::SetNoise(id)),
            Message::Profiles(p) => self.profiles = p,
            Message::SetProfile(id) => {
                if self.profiles.as_ref().is_some_and(|p| p.active == id) {
                    return Task::none();
                }
                // show the choice at once; the daemon's answer corrects it
                if let Some(p) = &mut self.profiles {
                    p.active = id.clone();
                }
                return Task::perform(widget_sources::set_profile(id), Message::Profiles);
            }
            Message::Usage(u) => {
                self.usage = Some(u);
                if matches!(self.popup, Some(Open { seg: Seg::Logo, .. })) {
                    let last = u.counters;
                    return Task::perform(
                        async move {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            resources::sample(last).await
                        },
                        Message::Usage,
                    );
                }
            }
            Message::Pointer(o, x) => {
                self.pointer.insert(o, x);
            }
            Message::Enter(o, seg) => {
                if seg == Seg::Notify && self.notes.unread == 0 && self.notes.quiet.is_none() {
                    return Task::none();
                }
                self.hover_gen += 1;
                self.hovered = Some((o.clone(), seg.clone()));
                // a menu stays until it is used or left
                if matches!(
                    self.popup,
                    Some(Open {
                        seg: Seg::Menu(_) | Seg::AppMenu(_),
                        ..
                    })
                ) {
                    return Task::none();
                }
                if self.popup.is_some() {
                    if self.popup.as_ref().map(|p| &p.seg) != Some(&seg) {
                        // at once, but after this frame's pointer move: the
                        // window goes under the new x
                        return Task::done(Message::OpenAfter(self.hover_gen));
                    }
                    return Task::none();
                }
                return later(250, Message::OpenAfter(self.hover_gen));
            }
            Message::Exit(seg) => {
                // iced delivers the next segment's enter before this exit
                if self.hovered.as_ref().map(|(_, s)| s) != Some(&seg) {
                    return Task::none();
                }
                self.hovered = None;
                self.hover_gen += 1;
                return later(self.linger(), Message::CloseAfter(self.hover_gen));
            }
            Message::PopupEnter => {
                self.popup_hovered = true;
                self.hover_gen += 1;
            }
            Message::PopupExit => {
                self.popup_hovered = false;
                self.hover_gen += 1;
                return later(self.linger(), Message::CloseAfter(self.hover_gen));
            }
            Message::OpenAfter(g) => {
                if g == self.hover_gen
                    && let Some((o, seg)) = self.hovered.clone()
                {
                    if matches!(seg, Seg::App(_) | Seg::MoreApps) {
                        let Some(rows) = self.list_rows(&seg, &o, ctx) else {
                            return Task::none();
                        };
                        self.list.rows.set(rows);
                    }
                    return self.open_popup(o, seg);
                }
            }
            Message::CloseAfter(g) => {
                if g == self.hover_gen && self.hovered.is_none() && !self.popup_hovered {
                    self.close_popup();
                }
            }
            Message::Spell(g) => {
                if g == self.spell_gen && self.super_down {
                    self.spelled = true;
                }
            }
            Message::Click(seg, button) => {
                self.close_popup();
                return self.click(seg, button, ctx);
            }
            Message::Wheel(seg, up) => match seg {
                Seg::Volume => {
                    let h = &self.handles().audio;
                    h.send(if up {
                        audio::Command::Increment
                    } else {
                        audio::Command::Decrement
                    });
                }
                Seg::Kbd => {
                    return hecate_action(
                        serde_json::json!({ "switch_keyboard_layout": if up { "prev" } else { "next" } }),
                    );
                }
                Seg::Tray(key) => self.handles().tray.send(tray_svc::Command::Scroll {
                    key,
                    delta: if up { 120 } else { -120 },
                    orientation: tray_svc::Orientation::Vertical,
                }),
                _ => {}
            },
            Message::Workspace(id, output) => {
                let Some(ws) = ctx.compositor.workspaces.iter().find(|w| w.id == id) else {
                    return Task::none();
                };
                let idx = ws.idx;
                let focus_first = output.filter(|o| ctx.compositor.focused_output.as_ref() != Some(o));
                return Task::perform(
                    async move {
                        if let Some(o) = focus_first {
                            let _ = compositor::action(serde_json::json!({ "focus_output": o })).await;
                        }
                        if let Err(e) = compositor::action(serde_json::json!({ "workspace": idx })).await {
                            tracing::warn!("bar: workspace {idx}: {e}");
                        }
                    },
                    |_| Message::Done,
                );
            }
            Message::WorkspaceStep(next) => {
                return hecate_action(serde_json::json!({ "workspace": if next { "next" } else { "prev" } }));
            }
            Message::Layout(i) => {
                self.close_popup();
                return hecate_action(serde_json::json!({ "switch_keyboard_layout": i }));
            }
            Message::SetVolume(target, v) => {
                self.handles()
                    .audio
                    .send(audio::Command::SetVolume(target, v as f64));
            }
            Message::Transport(cmd) => self.handles().mpris.send(cmd),
            Message::MenuClick(key, id) => {
                self.handles().tray.send(tray_svc::Command::MenuClick { key, id });
                self.close_popup();
            }
            Message::MenuInto(key, id) => {
                self.submenus.push(id);
                self.handles()
                    .tray
                    .send(tray_svc::Command::MenuAboutToShow { key, id });
            }
            Message::MenuBack => {
                self.submenus.pop();
            }
            Message::Done => {}
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Config => {
                self.list_changed(ctx);
                return self
                    .list
                    .sync(ctx, ctx.config.window_list.enable)
                    .map(Message::List);
            }
            Event::Enabled(on) => {
                // The battery warnings move with the bar: Battery.qml stops sending them while
                // `bar` is native.
                if *on {
                    self.handles().power.send(upower::Command::Alerts(true));
                } else {
                    if let Some(h) = self.handles.take() {
                        h.power.send(upower::Command::Alerts(false));
                    }
                    self.popup = None;
                    self.hovered = None;
                }
                return self
                    .list
                    .sync(ctx, ctx.config.window_list.enable)
                    .map(Message::List);
            }
            Event::Compositor(e) => match &**e {
                hecate_ipc::Event::WindowsChanged { .. }
                | hecate_ipc::Event::WindowFocusChanged { .. }
                | hecate_ipc::Event::WorkspacesChanged { .. }
                | hecate_ipc::Event::WorkspaceActivated { .. } => {
                    self.list_changed(ctx);
                    return self
                        .list
                        .sync(ctx, ctx.config.window_list.enable)
                        .map(Message::List);
                }
                hecate_ipc::Event::KeyboardLayoutsChanged { keyboard_layouts } => {
                    self.layouts = Some(keyboard_layouts.clone());
                }
                hecate_ipc::Event::KeyboardLayoutSwitched { idx } => {
                    if let Some(l) = &mut self.layouts {
                        l.current_idx = *idx;
                    }
                }
                _ => {}
            },
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let tick = if ctx.config.time.second_precision {
            Duration::from_secs(1)
        } else {
            // the minute turns over within a second of this
            let left = 60 - self.now.second.min(59) as u64;
            Duration::from_secs(left.max(1))
        };
        let mut subs = vec![
            iced::time::every(tick).map(|_| Message::Tick),
            services::watch::<audio::Audio>(ctx).map(Message::Audio),
            services::watch::<network::Network>(ctx).map(Message::Network),
            services::watch::<upower::UPower>(ctx).map(Message::Power),
            services::watch::<notifications::Notifications>(ctx).map(Message::Notes),
            services::watch::<mpris::Mpris>(ctx).map(Message::Mpris),
            services::watch::<tray_svc::Tray>(ctx).map(Message::Tray),
            // the scheduler's face only: the bar doesn't start it
            crate::services::schedule::face::watch().map(Message::Schedule),
            services::watch::<gamepad::Gamepad>(ctx).map(Message::Gamepad),
            pp::crumbs().map(Message::Crumb),
        ];
        if ctx.config.updates.enable_check {
            subs.push(services::watch::<Updates>(ctx).map(Message::Updates));
        }
        if bridge::wanted(&ctx.config) {
            subs.push(services::watch::<Bridge>(ctx).map(Message::Bridge));
        }
        if ctx.config.apple.airpods.enable {
            subs.push(services::watch::<AirPods>(ctx).map(Message::Pods));
        }
        subs.push(services::watch::<Casts>(ctx).map(Message::Casts));
        subs.push(services::watch::<recorder::Recorder>(ctx).map(Message::Recorder));
        subs.push(services::watch::<Privacy>(ctx).map(Message::Senses));
        if !ctx.config.time.second_precision
            && self
                .recorder
                .recording
                .as_ref()
                .is_some_and(|r| r.started.is_some() && !r.paused())
        {
            // the recording's clock
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick));
        }
        if self.cava_on(ctx) {
            subs.push(cava::frames(HOVER_BARS).map(Message::Bars));
        }
        Subscription::batch(subs)
    }

    fn targets(&self) -> &'static [&'static str] {
        &["bar"]
    }

    fn ipc(&mut self, call: &Checked, _ctx: &Ctx) -> Answer<Message> {
        match call.function() {
            "toggle" => self.open = !self.open,
            "open" => self.open = true,
            "close" => self.open = false,
            _ => return Answer::Pass,
        }
        if !self.open {
            self.close_popup();
        }
        Answer::ok(Task::none())
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["barToggle", "barOpen", "barClose", "workspaceNumber"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        match (name, pressed) {
            ("workspaceNumber", true) => {
                self.super_down = true;
                self.spell_gen += 1;
                return later(self.spell_delay(ctx), Message::Spell(self.spell_gen));
            }
            ("workspaceNumber", false) => {
                self.super_down = false;
                self.spelled = false;
                self.spell_gen += 1;
            }
            ("barToggle", true) => self.open = !self.open,
            ("barOpen", true) => self.open = true,
            ("barClose", true) => self.open = false,
            _ => {}
        }
        Task::none()
    }
}

/// The count without its fill while nothing pops up (board NotifyToasts, 5).
fn quiet_mark<'a>(unread: u32) -> Element<'a, Message> {
    let words = if unread > 0 {
        format!("quiet {unread}")
    } else {
        "quiet".to_owned()
    };
    haiiro_iced::deco(text(Role::Body, words).ink(Ink::Muted))
        .padding([0., 8.])
        .under(|r, b| haiiro_iced::draw::dashed(r, b, 1., 2., Ink::InkMuted.color()))
        .into()
}

/// "discord 2, calendar 1": the most first.
fn held_words(notes: &notifications::State) -> String {
    let mut apps: Vec<(String, usize)> = Vec::new();
    for n in notes.held() {
        let key = n.key();
        match apps.iter_mut().find(|(k, _)| *k == key) {
            Some((_, count)) => *count += 1,
            None => apps.push((key, 1)),
        }
    }
    apps.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let words: Vec<String> = apps.iter().map(|(app, count)| format!("{app} {count}")).collect();
    words.join(", ")
}

/// Why it is quiet, until when, and what waits.
fn quiet_body<'a>(notes: &notifications::State) -> Element<'a, Message> {
    use notifications::rules::{Why, clock};
    let Some(hush) = notes.quiet else {
        return Space::new().into();
    };
    let why = match hush.why {
        Why::On => "you switched it on",
        Why::Clock => "by the clock",
        Why::Shared => "the screen is shared or recorded",
        Why::Fullscreen => "something is fullscreen",
    };
    let line = |name: &'static str, value: String, more: String| {
        row![
            text(Role::Body, name).ink(Ink::Muted).width(88),
            text(Role::Body, value).ink(Ink::Text),
            text(Role::Body, more)
                .ink(Ink::Subtle)
                .truncate()
                .width(Length::Fill),
        ]
        .spacing(8)
    };
    let held = notes.held().count();
    let mut c = Column::new().spacing(8).push(match hush.until {
        Some(t) => line("until", clock(t), why.to_owned()),
        None => line("while", why.to_owned(), String::new()),
    });
    c = c.push(line("held back", held.to_string(), held_words(notes)));
    let before = (notes.unread as usize).saturating_sub(held);
    if before > 0 {
        c = c.push(line("unread", before.to_string(), "from before".into()));
    }
    let button = |words: &'static str, m: Message| {
        haiiro_iced::InkButton::new(words)
            .muted()
            .show_focus(false)
            .on_press(m)
    };
    c.push(
        row![
            button("show them", Message::ShowHeld),
            button("end it now", Message::EndQuiet)
        ]
        .spacing(8),
    )
    .into()
}

impl Bar {
    fn click(&mut self, seg: Seg, button: mouse::Button, ctx: &Ctx) -> Task<Message> {
        let output = self.hovered.as_ref().and_then(|(o, _)| o.clone());
        let quick = || call_shell("sidebarRight", "toggle", &[]);
        match (seg, button) {
            (Seg::Logo, mouse::Button::Left) => call_shell("search", "toggle", &[]),
            (Seg::Clock | Seg::Network | Seg::Battery | Seg::Notify, mouse::Button::Left) => quick(),
            (Seg::Volume, mouse::Button::Middle) => {
                self.handles()
                    .audio
                    .send(audio::Command::SetMute(audio::Target::DefaultSink, None));
                Task::none()
            }
            (Seg::Volume, mouse::Button::Left) => call_shell("settings", "open", &["sound"]),
            (Seg::Alarm, mouse::Button::Left) => call_shell("quickPanel", "tab", &["alarm"]),
            (Seg::Media, mouse::Button::Middle) => {
                self.handles().mpris.send(mpris::Command::PlayPause(None));
                Task::none()
            }
            (Seg::Media, mouse::Button::Left) => call_shell("mediaControls", "toggle", &[]),
            (Seg::Updates, mouse::Button::Left) => call_shell("cakeosUpdater", "open", &[]),
            (Seg::Claude, mouse::Button::Left) => call_shell("claudeSessions", "toggle", &[]),
            // board CaptureMarks: a click stops your recording, a right click pauses it; on
            // the armed replay buffer a click saves the last moments
            (Seg::Memento, mouse::Button::Left) => {
                let act = if self.recorder.recording.is_some() {
                    MementoAct::Stop
                } else {
                    MementoAct::Save
                };
                Handle::<recorder::Recorder>::get().send(act.command());
                Task::none()
            }
            (Seg::Memento, mouse::Button::Right) => {
                if self.recorder.recording.is_some() {
                    Handle::<recorder::Recorder>::get().send(recorder::Command::TogglePause);
                }
                Task::none()
            }
            // board BarSenses: a click opens the window without the wait. Lens has more on who
            // sees the screen
            (Seg::Senses, mouse::Button::Left) => self.open_popup(output, Seg::Senses),
            (Seg::App(key), button) => {
                let Some(e) = self.list.entry(ctx, output.as_deref(), &key) else {
                    return Task::none();
                };
                let message = match button {
                    mouse::Button::Left => self.list.clicked(&e),
                    mouse::Button::Middle => windows::List::middle_clicked(&e),
                    // nothing to say about a window that names no app, but it can be closed
                    _ => return self.open_popup(output, Seg::AppMenu(key)),
                };
                match message {
                    Some(m) => self.list.update(m, ctx).map(Message::List),
                    None => Task::none(),
                }
            }
            (Seg::MoreApps, mouse::Button::Left) => {
                let Some(rows) = self.list_rows(&Seg::MoreApps, &output, ctx) else {
                    return Task::none();
                };
                self.list.rows.set(rows);
                self.open_popup(output, Seg::MoreApps)
            }
            (Seg::Senses, mouse::Button::Right) => call_shell("lens", "capturing", &[]),
            (Seg::Pods, mouse::Button::Left) => {
                let next = next_noise_mode(&self.pods.noise_mode);
                Handle::<AirPods>::get().send(airpods::Command::SetNoise(next.to_owned()));
                Task::none()
            }
            (Seg::Kbd, mouse::Button::Left) => {
                hecate_action(serde_json::json!({ "switch_keyboard_layout": "next" }))
            }
            (Seg::Tray(key), b) => {
                let x = self.pointer.get(&output).copied().unwrap_or(0.) as i32;
                let has_menu = self.tray.item(&key).is_some_and(|i| i.menu.is_some());
                let menu_only = self.tray.item(&key).is_some_and(|i| i.item_is_menu);
                match b {
                    mouse::Button::Left if !menu_only => {
                        self.handles().tray.send(tray_svc::Command::Activate {
                            key,
                            x,
                            y: HEIGHT as i32,
                        })
                    }
                    mouse::Button::Middle => self.handles().tray.send(tray_svc::Command::SecondaryActivate {
                        key,
                        x,
                        y: HEIGHT as i32,
                    }),
                    _ if has_menu => {
                        self.handles().tray.send(tray_svc::Command::OpenMenu(key.clone()));
                        return self.open_popup(output, Seg::Menu(key));
                    }
                    _ => self.handles().tray.send(tray_svc::Command::ContextMenu {
                        key,
                        x,
                        y: HEIGHT as i32,
                    }),
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }
}

#[cfg(test)]
mod tests;
