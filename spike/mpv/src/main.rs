//! V0 spike: libmpv inside an iced window, three ways, with numbers.
//!
//!   mpv-spike --route sub|copy|sw --file <media> [--layout full|pane] [--scenario play|storm|scroll]
//!             [--duration <s>] [--size WxH] [--mpv key=value]... [--out result.json]
//!
//! Prints one JSON object with the measurements and exits when the scenario ends.

mod dmabuf;
mod gl;
mod mpv;
mod stats;
mod sub;
mod tex;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree, Widget};
use iced::futures::channel::mpsc as fmpsc;
use iced::widget::{column, container, row, scrollable, stack, text};
use iced::{Color, Element, Length, Rectangle, Size, Subscription, Task, mouse, window};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
use stats::{Stats, cpu_seconds, percentile, rss_mib, since_start_ms};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Route {
    Sub,
    Dmabuf,
    Copy,
    Sw,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Scenario {
    Play,
    Storm,
    Scroll,
}

#[derive(Clone, Debug)]
struct Args {
    route: Route,
    file: String,
    pane: bool,
    scenario: Scenario,
    duration: f64,
    size: Size,
    mpv: Vec<(String, String)>,
    out: Option<String>,
}

fn parse_args() -> Args {
    let mut a = Args {
        route: Route::Sub,
        file: String::new(),
        pane: false,
        scenario: Scenario::Play,
        duration: 12.0,
        size: Size::new(1280.0, 800.0),
        mpv: vec![],
        out: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().unwrap_or_else(|| panic!("{k} needs a value"));
        match k.as_str() {
            "--route" => {
                a.route = match v().as_str() {
                    "sub" => Route::Sub,
                    "dmabuf" => Route::Dmabuf,
                    "copy" => Route::Copy,
                    "sw" => Route::Sw,
                    r => panic!("unknown route {r}"),
                }
            }
            "--file" => a.file = v(),
            "--layout" => a.pane = v() == "pane",
            "--scenario" => {
                a.scenario = match v().as_str() {
                    "play" => Scenario::Play,
                    "storm" => Scenario::Storm,
                    "scroll" => Scenario::Scroll,
                    s => panic!("unknown scenario {s}"),
                }
            }
            "--duration" => a.duration = v().parse().unwrap(),
            "--size" => {
                let s = v();
                let (w, h) = s.split_once('x').expect("WxH");
                a.size = Size::new(w.parse().unwrap(), h.parse().unwrap());
            }
            "--mpv" => {
                let s = v();
                let (k, val) = s.split_once('=').expect("key=value");
                a.mpv.push((k.into(), val.into()));
            }
            "--out" => a.out = Some(v()),
            _ => panic!("unknown argument {k}"),
        }
    }
    if a.scenario == Scenario::Scroll {
        a.pane = true;
    }
    a
}

static ARGS: OnceLock<Args> = OnceLock::new();
static WAKE_RX: Mutex<Option<fmpsc::UnboundedReceiver<()>>> = Mutex::new(None);

#[derive(Clone)]
enum Backend {
    Sub(Arc<sub::Sub>),
    Tex(Arc<tex::Tex>),
    Dmabuf(Arc<dmabuf::Dmabuf>),
}

struct App {
    args: Args,
    stats: Arc<Stats>,
    mpv: Option<Arc<mpv::Mpv>>,
    backend: Option<Backend>,
    window: Option<window::Id>,
    loaded_at: Option<Instant>,
    /// CPU seconds and frame count at the start of the measuring window.
    measure_from: Option<(Instant, f64, u64)>,
    drops_at_measure: i64,
    result: Option<serde_like::Obj>,
    /// Storm/scroll animation state.
    anim_t0: Option<Instant>,
    pane_h: f32,
    pane_w: f32,
    scroll_y: f32,
    wake_tx: fmpsc::UnboundedSender<()>,
    error: Option<String>,
}

#[derive(Debug, Clone)]
enum Message {
    Opened(window::Id),
    Handles(Option<(usize, usize)>),
    Scale(f32),
    Tick(Instant),
    Frame(Instant),
    Wake,
}

const SCROLL_ID: &str = "pane";
const WARMUP: f64 = 3.0;
const ANIM: f64 = 5.0;

impl App {
    fn new() -> (Self, Task<Message>) {
        let args = ARGS.get().unwrap().clone();
        let (wake_tx, wake_rx) = fmpsc::unbounded();
        *WAKE_RX.lock().unwrap() = Some(wake_rx);
        (
            App {
                pane_h: 360.0,
                pane_w: 640.0,
                args,
                stats: Arc::new(Stats::default()),
                mpv: None,
                backend: None,
                window: None,
                loaded_at: None,
                measure_from: None,
                drops_at_measure: 0,
                result: None,
                anim_t0: None,
                scroll_y: 0.0,
                wake_tx,
                error: None,
            },
            window::oldest().map(|id| Message::Opened(id.expect("a window"))),
        )
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Opened(id) => {
                self.window = Some(id);
                window::run(id, |w| {
                    let d = w.display_handle().ok().map(|d| d.as_raw());
                    let h = w.window_handle().ok().map(|h| h.as_raw());
                    match (d, h) {
                        (Some(RawDisplayHandle::Wayland(d)), Some(RawWindowHandle::Wayland(h))) => {
                            Some((d.display.as_ptr() as usize, h.surface.as_ptr() as usize))
                        }
                        _ => None,
                    }
                })
                .map(Message::Handles)
                .chain(window::scale_factor(id).map(Message::Scale))
            }
            Message::Scale(f) => {
                SCALE.store(f.to_bits(), Relaxed);
                Task::none()
            }
            Message::Handles(h) => {
                if let Err(e) = self.start(h) {
                    eprintln!("start failed: {e:#}");
                    self.error = Some(format!("{e:#}"));
                    return iced::exit();
                }
                Task::none()
            }
            Message::Wake => Task::none(),
            Message::Tick(now) | Message::Frame(now) => self.tick(now),
        }
    }

    fn start(&mut self, handles: Option<(usize, usize)>) -> anyhow::Result<()> {
        let mut opts: Vec<(String, String)> = vec![
            ("loop-file".into(), "inf".into()),
            ("keep-open".into(), "yes".into()),
            ("terminal".into(), "yes".into()),
            ("msg-level".into(), "all=warn".into()),
        ];
        opts.extend(self.args.mpv.iter().cloned());
        let o: Vec<(&str, &str)> = opts.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let mpv = Arc::new(mpv::Mpv::new(&o)?);
        self.backend = Some(match self.args.route {
            Route::Sub => {
                let (d, s) = handles.ok_or_else(|| anyhow::anyhow!("not a Wayland window"))?;
                Backend::Sub(sub::Sub::new(d as *mut _, s as *mut _, mpv.clone(), self.stats.clone())?)
            }
            Route::Copy | Route::Sw => {
                let kind = if self.args.route == Route::Copy { tex::Kind::Copy } else { tex::Kind::Sw };
                let tx = self.wake_tx.clone();
                let wl = handles.map(|h| h.0).unwrap_or(0) as *mut std::ffi::c_void;
                Backend::Tex(tex::Tex::new(kind, mpv.clone(), wl, self.stats.clone(), move || {
                    let _ = tx.unbounded_send(());
                })?)
            }
            Route::Dmabuf => {
                let tx = self.wake_tx.clone();
                let wl = handles.map(|h| h.0).unwrap_or(0) as *mut std::ffi::c_void;
                Backend::Dmabuf(dmabuf::Dmabuf::new(mpv.clone(), wl, self.stats.clone(), move || {
                    let _ = tx.unbounded_send(());
                })?)
            }
        });
        *self.stats.load_ms.lock().unwrap() = Some(since_start_ms());
        {
            let (mpv, stats) = (mpv.clone(), self.stats.clone());
            std::thread::Builder::new().name("mpv-events".into()).spawn(move || {
                loop {
                    match mpv.wait_event(0.5) {
                        mpv::EVENT_PLAYBACK_RESTART => {
                            let mut r = stats.restart_ms.lock().unwrap();
                            if r.is_none() {
                                *r = Some(since_start_ms());
                            }
                            stats.started.store(true, Relaxed);
                        }
                        mpv::EVENT_SHUTDOWN => break,
                        _ => {}
                    }
                }
            })?;
        }
        mpv.command(&["loadfile", &self.args.file])?;
        self.loaded_at = Some(Instant::now());
        self.mpv = Some(mpv);
        Ok(())
    }

    fn tick(&mut self, now: Instant) -> Task<Message> {
        let Some(loaded) = self.loaded_at else { return Task::none() };
        let t = now.saturating_duration_since(loaded).as_secs_f64();
        if self.measure_from.is_none() && t >= WARMUP {
            self.measure_from = Some((now, cpu_seconds(), self.stats.frames.load(Relaxed)));
            self.drops_at_measure = self.mpv.as_ref().and_then(|m| m.get_i64("frame-drop-count")).unwrap_or(0);
            self.anim_t0 = Some(now);
            if self.args.scenario == Scenario::Storm && !self.args.pane && std::env::var("MPV_SPIKE_RESIZE").as_deref() != Ok("iced") {
                spawn_compositor_resizes(self.args.size);
            }
        }
        let mut task = Task::none();
        if let Some(a0) = self.anim_t0 {
            let at = now.saturating_duration_since(a0).as_secs_f64();
            if at < ANIM {
                let phase = (at * std::f64::consts::TAU * 0.7).sin() as f32;
                match self.args.scenario {
                    Scenario::Storm if self.args.pane => {
                        self.pane_w = 640.0 + 280.0 * phase;
                        self.pane_h = 360.0 + 160.0 * phase;
                    }
                    Scenario::Storm => {
                        if std::env::var("MPV_SPIKE_RESIZE").as_deref() == Ok("iced") {
                            let s = Size::new(self.args.size.width + 300.0 * phase, self.args.size.height + 180.0 * phase);
                            if let Some(id) = self.window {
                                task = window::resize(id, s);
                            }
                        }
                    }
                    Scenario::Scroll => {
                        // Moves the video from fully visible, through clipped at the top, to gone.
                        self.scroll_y = (900.0 * (0.5 - 0.5 * (at * std::f64::consts::TAU * 0.4).cos())) as f32;
                        task = iced::widget::operation::scroll_to(
                            SCROLL_ID,
                            scrollable::AbsoluteOffset { x: None, y: Some(self.scroll_y) },
                        );
                    }
                    Scenario::Play => {}
                }
            }
        }
        if t >= self.args.duration {
            self.finish(now);
            return iced::exit();
        }
        task
    }

    fn finish(&mut self, now: Instant) {
        let s = &self.stats;
        let (m0, cpu0, f0) = self.measure_from.unwrap_or((now, cpu_seconds(), 0));
        let wall = now.saturating_duration_since(m0).as_secs_f64().max(1e-6);
        let cpu = cpu_seconds() - cpu0;
        let frames = s.frames.load(Relaxed) - f0;
        let mpv = self.mpv.as_ref().unwrap();
        let first = *s.first_frame_ms.lock().unwrap();
        let load = *s.load_ms.lock().unwrap();
        let render = s.render_us.lock().unwrap().clone();
        let waits = s.sync_wait_us.lock().unwrap().clone();
        let mut o = serde_like::Obj::default();
        o.s("route", format!("{:?}", self.args.route).to_lowercase());
        o.s("file", self.args.file.clone());
        o.s("layout", if self.args.pane { "pane" } else { "full" }.into());
        o.s("scenario", format!("{:?}", self.args.scenario).to_lowercase());
        o.s("renderer", s.renderer.lock().unwrap().clone());
        o.s("hwdec_current", mpv.get_string("hwdec-current").unwrap_or_default());
        o.s("video", format!("{}x{}", mpv.get_i64("width").unwrap_or(0), mpv.get_i64("height").unwrap_or(0)));
        o.n("container_fps", mpv.get_f64("container-fps").unwrap_or(0.0));
        o.n("first_frame_ms", first.unwrap_or(-1.0));
        o.n("load_to_first_frame_ms", match (first, load) {
            (Some(f), Some(l)) => f - l,
            _ => -1.0,
        });
        o.n("window_ms_before_load", load.unwrap_or(-1.0));
        o.n("load_to_mpv_ready_ms", match (*s.restart_ms.lock().unwrap(), load) {
            (Some(r), Some(l)) => r - l,
            _ => -1.0,
        });
        o.n("measured_s", wall);
        o.n("fps", frames as f64 / wall);
        o.n("cpu_pct_one_core", 100.0 * cpu / wall);
        o.n("rss_mib", rss_mib());
        o.n("render_p50_ms", percentile(&render, 0.5) / 1000.0);
        o.n("render_p95_ms", percentile(&render, 0.95) / 1000.0);
        o.n("geometry_changes", s.geometry_changes.load(Relaxed) as f64);
        o.n("late_geometry_frames", s.late.load(Relaxed) as f64);
        o.n("stretched_frames", s.stretched.load(Relaxed) as f64);
        o.n("sync_wait_p50_ms", percentile(&waits, 0.5) / 1000.0);
        o.n("sync_wait_p95_ms", percentile(&waits, 0.95) / 1000.0);
        o.n("sync_wait_max_ms", percentile(&waits, 1.0) / 1000.0);
        o.n("mpv_frame_drop_count", mpv.get_i64("frame-drop-count").unwrap_or(-1) as f64);
        o.n("mpv_frame_drops_measured", (mpv.get_i64("frame-drop-count").unwrap_or(0) - self.drops_at_measure) as f64);
        let swaps = s.swap_us.lock().unwrap().clone();
        o.n("swap_p50_ms", percentile(&swaps, 0.5) / 1000.0);
        o.n("swap_p95_ms", percentile(&swaps, 0.95) / 1000.0);
        o.n("swap_max_ms", percentile(&swaps, 1.0) / 1000.0);
        o.n("swaps_over_20ms", swaps.iter().filter(|&&u| u > 20_000).count() as f64);
        o.n("held_frames", s.held.load(Relaxed) as f64);
        o.s("variant", std::env::var("MPV_SPIKE_SUB").unwrap_or_default());
        o.n("mpv_decoder_frame_drop_count", mpv.get_i64("decoder-frame-drop-count").unwrap_or(-1) as f64);
        o.n("mpv_vo_delayed_frame_count", mpv.get_i64("vo-delayed-frame-count").unwrap_or(-1) as f64);
        o.n("mpv_estimated_vf_fps", mpv.get_f64("estimated-vf-fps").unwrap_or(0.0));
        self.result = Some(o);
        let json = self.result.as_ref().unwrap().to_string();
        println!("{json}");
        if let Some(p) = &self.args.out {
            let _ = std::fs::write(p, &json);
        }
        match self.backend.take() {
            Some(Backend::Sub(s)) => s.quit(),
            Some(Backend::Tex(t)) => t.quit(),
            Some(Backend::Dmabuf(d)) => d.quit(),
            None => {}
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let content = self.content();
        match &self.backend {
            Some(Backend::Sub(s)) => stack![HoleFrame { sub: s.clone() }, content].into(),
            _ => content,
        }
    }

    fn content(&self) -> Element<'_, Message> {
        let video: Element<'_, Message> = match &self.backend {
            Some(Backend::Sub(s)) => Hole { sub: s.clone() }.into(),
            Some(Backend::Tex(t)) => iced::widget::shader(tex::Program { tex: t.clone() })
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            Some(Backend::Dmabuf(d)) => iced::widget::shader(dmabuf::Program { dmabuf: d.clone() })
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            None => container(text("starting…")).width(Length::Fill).height(Length::Fill).into(),
        };
        if !self.args.pane {
            let bar = container(
                row![text("▶  00:12 / 00:20").size(16), iced::widget::space::horizontal(), text(format!("{:?}", self.args.route)).size(16)]
                    .padding(12),
            )
            .style(panel)
            .width(Length::Fill);
            return stack![video, column![iced::widget::space::vertical(), bar]].into();
        }
        // The file manager's preview pane: a sidebar, a scrolling column with the video inside,
        // and an info column. Only the video area is left without a background.
        let block = |label: String, h: f32| -> Element<'_, Message> {
            container(text(label).size(14)).padding(10).width(Length::Fill).height(h).style(panel).into()
        };
        let mut items = column![block("header".into(), 160.0)];
        items = items.push(container(video).width(Length::Fill).height(self.pane_h));
        for i in 0..8 {
            items = items.push(block(format!("row {i}"), 140.0));
        }
        let pane = scrollable(items)
            .id(SCROLL_ID)
            .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(0).scroller_width(0)))
            .width(self.pane_w)
            .height(Length::Fill);
        let side = container(column((0..30).map(|i| text(format!("file-{i:02}.mkv")).size(14).into())).spacing(6).padding(10))
            .width(240)
            .height(Length::Fill)
            .style(panel);
        let info = container(text("info").size(14)).padding(10).width(Length::Fill).height(Length::Fill).style(panel);
        row![side, pane, info].into()
    }

    fn subscription(&self) -> Subscription<Message> {
        let animating = self.anim_t0.is_some_and(|a| a.elapsed().as_secs_f64() < ANIM)
            && self.args.scenario != Scenario::Play;
        let mut subs = vec![iced::time::every(Duration::from_millis(100)).map(Message::Tick)];
        if animating {
            subs.push(window::frames().map(Message::Frame));
        }
        if matches!(self.backend, Some(Backend::Tex(_) | Backend::Dmabuf(_))) {
            subs.push(Subscription::run(wake_stream));
        }
        Subscription::batch(subs)
    }
}

/// Resizes the (focused) spike window from the compositor's side, as an interactive resize
/// does: `hecate msg action resize_to` as fast as it goes, for the animation's length.
fn spawn_compositor_resizes(base: Size) {
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut n = 0;
        while t0.elapsed().as_secs_f64() < ANIM {
            let at = t0.elapsed().as_secs_f64();
            let phase = (at * std::f64::consts::TAU * 0.7).sin() as f32;
            let (w, h) = ((base.width + 300.0 * phase) as i32, (base.height + 180.0 * phase) as i32);
            let json = format!("{{\"resize_to\":{{\"width\":{w},\"height\":{h}}}}}");
            let ok = std::process::Command::new("hecate")
                .args(["msg", "action", &json])
                .stdout(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                eprintln!("hecate msg action resize_to failed");
                break;
            }
            n += 1;
            std::thread::sleep(Duration::from_millis(8));
        }
        eprintln!("compositor resizes sent: {n}");
    });
}

fn wake_stream() -> impl iced::futures::Stream<Item = Message> {
    use iced::futures::StreamExt;
    let rx = WAKE_RX.lock().unwrap().take().expect("wake receiver");
    rx.map(|_| Message::Wake)
}

fn panel(_: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(Color::from_rgb8(0x1c, 0x1b, 0x22).into()),
        text_color: Some(Color::from_rgb8(0xe0, 0xde, 0xf4)),
        border: iced::Border { color: Color::from_rgb8(0x3a, 0x38, 0x46), width: 1.0, radius: 0.0.into() },
        ..Default::default()
    }
}

/// The subsurface route's widget: takes space, draws nothing (a transparent hole), and tells the
/// subsurface where it is and what of it is visible each time iced draws.
///
/// `draw` only knows bounds in its parent's coordinates (a scrollable translates its content),
/// so it computes the visible part relative to the view (`viewport` is in the same space) and
/// hands it to a primitive: iced transforms a primitive's bounds into window coordinates before
/// `prepare`, which runs on the window thread right before the frame is rendered and committed.
/// A widget scrolled fully out of view isn't drawn at all, so a [`HoleFrame`] primitive at the
/// root starts each frame and parks the subsurface when the previous frame didn't place it.
struct Hole {
    sub: Arc<sub::Sub>,
}

type R = iced::Renderer;

impl<Message, Theme> Widget<Message, Theme, R> for Hole {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &R, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(&self, _: &Tree, renderer: &mut R, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        use iced_wgpu::primitive::Renderer as _;
        let view = layout.bounds();
        let crop = view
            .intersection(viewport)
            .map(|v| Rectangle::new(iced::Point::new(v.x - view.x, v.y - view.y), v.size()))
            .unwrap_or(Rectangle::new(iced::Point::ORIGIN, Size::ZERO));
        renderer.draw_primitive(view, HolePrimitive { sub: self.sub.clone(), crop });
    }

    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::stateless()
    }
}

impl<'a, Message: 'a, Theme: 'a> From<Hole> for Element<'a, Message, Theme, R> {
    fn from(h: Hole) -> Self {
        Element::new(h)
    }
}

struct HolePrimitive {
    sub: Arc<sub::Sub>,
    /// The visible part, relative to the view's origin (logical pixels).
    crop: Rectangle,
}

impl std::fmt::Debug for HolePrimitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HolePrimitive")
    }
}

struct NoPipeline;
impl iced::widget::shader::Pipeline for NoPipeline {
    fn new(_: &wgpu::Device, _: &wgpu::Queue, _: wgpu::TextureFormat) -> Self {
        NoPipeline
    }
}

impl iced::widget::shader::Primitive for HolePrimitive {
    type Pipeline = NoPipeline;

    fn prepare(&self, _: &mut NoPipeline, _: &wgpu::Device, _: &wgpu::Queue, bounds: &Rectangle, viewport: &iced::widget::shader::Viewport) {
        let c = self.crop;
        let visible = Rectangle { x: bounds.x + c.x, y: bounds.y + c.y, width: c.width, height: c.height };
        self.sub.place(*bounds, visible, viewport.scale_factor() as f32);
    }

    fn draw(&self, _: &NoPipeline, _: &mut wgpu::RenderPass<'_>) -> bool {
        true
    }
}

/// Root-level marker: its primitive is prepared before the scrollable's layer each frame.
struct HoleFrame {
    sub: Arc<sub::Sub>,
}

impl<Message, Theme> Widget<Message, Theme, R> for HoleFrame {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &R, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(&self, _: &Tree, renderer: &mut R, _: &Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, _: &Rectangle) {
        use iced_wgpu::primitive::Renderer as _;
        renderer.draw_primitive(layout.bounds(), FramePrimitive { sub: self.sub.clone() });
    }
}

impl<'a, Message: 'a, Theme: 'a> From<HoleFrame> for Element<'a, Message, Theme, R> {
    fn from(h: HoleFrame) -> Self {
        Element::new(h)
    }
}

struct FramePrimitive {
    sub: Arc<sub::Sub>,
}

impl std::fmt::Debug for FramePrimitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FramePrimitive")
    }
}

impl iced::widget::shader::Primitive for FramePrimitive {
    type Pipeline = NoPipeline;

    fn prepare(&self, _: &mut NoPipeline, _: &wgpu::Device, _: &wgpu::Queue, _: &Rectangle, _: &iced::widget::shader::Viewport) {
        self.sub.begin_frame();
    }

    fn draw(&self, _: &NoPipeline, _: &mut wgpu::RenderPass<'_>) -> bool {
        true
    }
}

static SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000); // 1.0

/// The window's scale factor, as iced reported it when the window opened.
fn scale_factor() -> f32 {
    f32::from_bits(SCALE.load(Relaxed))
}

/// A tiny JSON writer (the spike has no serde).
mod serde_like {
    #[derive(Default, Clone, Debug)]
    pub struct Obj(Vec<(String, String)>);
    impl Obj {
        pub fn s(&mut self, k: &str, v: String) {
            self.0.push((k.into(), format!("{:?}", v)));
        }
        pub fn n(&mut self, k: &str, v: f64) {
            let v = if v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v:.2}") };
            self.0.push((k.into(), v));
        }
    }
    impl std::fmt::Display for Obj {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let body: Vec<String> = self.0.iter().map(|(k, v)| format!("{k:?}: {v}")).collect();
            write!(f, "{{{}}}", body.join(", "))
        }
    }
}

fn main() -> iced::Result {
    stats::START.set(Instant::now()).unwrap();
    let args = parse_args();
    let size = args.size;
    ARGS.set(args).unwrap();
    iced::application(App::new, App::update, App::view)
        .subscription(App::subscription)
        .style(|_, _| iced::theme::Style { background_color: Color::TRANSPARENT, text_color: Color::WHITE })
        .window(window::Settings {
            size,
            transparent: true,
            decorations: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "mpv-spike".into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .title("mpv spike")
        .run()
}
