//! `wisp`: Wisp's Game Mode overlay at rest (plan part 10b). A corner of the focused output,
//! click-through and without the keyboard: CPU and GPU load and temperature, RAM and VRAM,
//! the focused window's frame rate and the busiest apps. Off until `hecate-shell msg wisp
//! toggle` (or the pad menu's row) turns it on.
//!
//! The overlay's other half, the one you pick and end apps in, is a page of the pad shell
//! menu ([`crate::panels::gamepad::menu`]): the shell owns the pad while a game runs, and the
//! menu is what holds it and reads it. Both draw `hecate_wisp::overlay`, the same model and
//! view the `hecate-wisp` binary's tests run without a shell; both share the corner. While
//! the menu's page is up this panel hides, so there are never two.
//!
//! Sampling is `hecate-sysinfo`'s shared sampler, once a second, only while something shows.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

use haiiro_iced::iced;
use hecate_sysinfo::{Snapshot, Want, shared};
use hecate_wisp::act::{self, Report, Request};
use hecate_wisp::config::{self, Corner, Dirs};
use hecate_wisp::history::History;
use hecate_wisp::overlay::{self, Overlay};
use iced::{Element, Subscription, Task};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::ipc::Checked;
use crate::panels::pad as pp;

/// Seconds between samples while the overlay shows.
pub const EVERY: Duration = Duration::from_secs(1);
/// Gap to the screen's edge.
const EDGE: i32 = 24;

/// The pad menu's Wisp page is up: this panel hides.
pub static INTERACTIVE: AtomicBool = AtomicBool::new(false);
/// The corner the user moved it to (0: none yet, else 1 + the corner's place).
static CORNER: AtomicU8 = AtomicU8::new(0);

pub fn corner(default: Corner) -> Corner {
    match CORNER.load(Ordering::Relaxed) {
        1 => Corner::TopLeft,
        2 => Corner::TopRight,
        3 => Corner::BottomLeft,
        4 => Corner::BottomRight,
        _ => default,
    }
}

pub fn set_corner(c: Corner) {
    CORNER.store(
        match c {
            Corner::TopLeft => 1,
            Corner::TopRight => 2,
            Corner::BottomLeft => 3,
            Corner::BottomRight => 4,
        },
        Ordering::Relaxed,
    );
}

/// What the overlay holds: the model and the last sample. One for the resting panel, one for
/// the menu's page.
pub struct State {
    pub overlay: Overlay,
    pub snap: Arc<Snapshot>,
    pub history: History,
    pub fps: Option<f64>,
}

impl State {
    pub fn new() -> State {
        let (config, warning) = config::load_config(&Dirs::from_env());
        if let Some(w) = warning {
            tracing::warn!("wisp: {w}");
        }
        let mut overlay = Overlay::new(&config.overlay);
        overlay.corner = corner(overlay.corner);
        State {
            overlay,
            snap: Arc::default(),
            history: History::default(),
            fps: None,
        }
    }

    /// A sample came in.
    pub fn feed(&mut self, snap: Arc<Snapshot>, fps: Option<f64>) {
        self.history.push(&snap);
        if let Some(f) = fps {
            self.history.push_fps(f as f32);
        }
        self.fps = fps;
        self.overlay
            .set_entries(overlay::entries(&snap, std::process::id()));
        self.snap = snap;
    }
}

impl Default for State {
    fn default() -> Self {
        State::new()
    }
}

/// One sample and the focused window's frame rate (the compositor counts it on demand).
pub async fn gather(focused: Option<u64>) -> (Arc<Snapshot>, Option<f64>) {
    let snap = crate::services::hub::runtime()
        .spawn_blocking(|| shared().sample(Want::monitor(), Duration::ZERO))
        .await
        .unwrap_or_default();
    (snap, frame_rate(focused).await)
}

/// The frame rate of the focused window, else of the fullscreen one.
async fn frame_rate(focused: Option<u64>) -> Option<f64> {
    let hecate_ipc::Payload::Gaming(g) = crate::ipc::compositor::request(hecate_ipc::Request::Gaming)
        .await
        .ok()?
    else {
        return None;
    };
    g.windows
        .iter()
        .find(|w| Some(w.id) == focused)
        .or_else(|| g.windows.iter().find(|w| w.fullscreen))
        .and_then(|w| w.frame_rate)
}

/// Do what the overlay asked for, off the UI's runtime.
pub async fn run(request: Request) -> Report {
    crate::services::hub::runtime()
        // SAFETY: getuid cannot fail.
        .spawn(act::perform(request, unsafe { libc::getuid() }))
        .await
        .unwrap_or_default()
}

/// Where the resting overlay sits and how big its surface is.
fn spec(state: &State, corner: Corner) -> LayerSpec {
    let rows = state.overlay.rows().max(1) as u32;
    let meters = 2 + u32::from(!state.snap.gpus.is_empty()) * 2;
    let height = 24 + 40 + meters * 30 + rows * 36 + 30;
    let anchor = match corner {
        Corner::TopLeft => Anchor::Top | Anchor::Left,
        Corner::TopRight => Anchor::Top | Anchor::Right,
        Corner::BottomLeft => Anchor::Bottom | Anchor::Left,
        Corner::BottomRight => Anchor::Bottom | Anchor::Right,
    };
    LayerSpec {
        layer: Layer::Overlay,
        anchor,
        size: LayerSize::px(overlay::REST_WIDTH as u32, height),
        exclusive_zone: Some(-1),
        margin: Some(Margin {
            top: EDGE,
            right: EDGE,
            bottom: EDGE,
            left: EDGE,
        }),
        keyboard: KeyboardInteractivity::None,
        events_transparent: true,
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Sample,
    Sampled(Arc<Snapshot>, Option<f64>),
}

#[derive(Default)]
pub struct Wisp {
    shown: bool,
    state: State,
}

impl Wisp {
    fn visible(&self, ctx: &Ctx) -> bool {
        self.shown && !ctx.locking && !INTERACTIVE.load(Ordering::Relaxed)
    }
}

impl Panel for Wisp {
    type Message = Message;

    fn name(&self) -> &'static str {
        "wisp"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        if !self.visible(ctx) {
            return vec![];
        }
        vec![
            Surface::layer(
                "main",
                On::Focused,
                spec(&self.state, corner(self.state.overlay.corner)),
            )
            .namespace("wisp-overlay"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        overlay::view(
            &self.state.overlay,
            &self.state.snap,
            &self.state.history,
            self.state.fps,
            pp::kind(ctx),
        )
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Sample => {
                if !self.visible(ctx) {
                    return Task::none();
                }
                let focused = ctx.compositor.focused_window;
                Task::perform(gather(focused), |(s, f)| Message::Sampled(s, f))
            }
            Message::Sampled(snap, fps) => {
                self.state.feed(snap, fps);
                self.state.overlay.corner = corner(self.state.overlay.corner);
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.shown = false;
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if !self.visible(ctx) {
            return Subscription::none();
        }
        iced::time::every(EVERY).map(|_| Message::Sample)
    }

    fn targets(&self) -> &'static [&'static str] {
        &["wisp"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        match call.function() {
            "toggle" => self.shown = !self.shown,
            "close" => self.shown = false,
            "open" => self.shown = true,
            _ => return Answer::Pass,
        }
        // the first sample has no interval to measure against: two, close together
        Answer::ok(if self.shown {
            Task::done(Message::Sample)
        } else {
            Task::none()
        })
    }
}

/// The statics above are shared: the tests that touch them take turns.
#[cfg(test)]
pub static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests;
