//! The subsurface route (decided 2026-12-12 after V0): libmpv's OpenGL render API drawing into
//! a `wl_subsurface` placed below the iced window's surface. iced leaves a hole where the video
//! goes and draws its chrome on top; video frames never make iced redraw.
//!
//! A render thread owns the EGL context and mpv's render context and only renders and swaps.
//! Geometry (place, crop, size) is applied by iced's thread from the widget's render
//! primitive, right before iced commits the parent surface:
//!
//! - the subsurface goes to synchronized mode, so child commits wait for the parent's;
//! - position, crop (`wp_viewport` source) and destination are set and the child committed
//!   with the buffer it has (scaled if its size differs): the next window frame shows the video
//!   in the right place at the right size, at worst stretched;
//! - when the size changed, iced's thread waits for a frame at the new size for **at most one
//!   output frame** (from the output's refresh rate; X0 finding 7), and not at all when GL is a
//!   software rasterizer: a slow frame costs a stretched frame, never a late UI;
//! - after 300 ms without changes it goes back to desynchronized mode, so video frames don't
//!   wait for iced.
//!
//! A view that isn't drawn (hidden, scrolled out) is **unmapped** (a null buffer), not moved
//! aside (X0 finding 8); on its return it is mapped again by the next frame, and until that
//! frame is up the widget paints its hole black instead of showing what is behind the window.
//!
//! A mutex around the child surface keeps the two threads' commits from interleaving.
//!
//! All of this stands on the window's connection. When the compositor goes away, winit frees
//! that before the app and its [`Sub`] are dropped. The render thread notices ([`Pulse`]) and
//! leaves everything it has as it is, for destroying it would use the freed connection.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use haiiro_iced::iced::Rectangle;
use khronos_egl as egl;
use wayland_client::backend::ObjectId;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_compositor::WlCompositor, wl_output, wl_output::WlOutput, wl_region::WlRegion,
    wl_registry::WlRegistry, wl_subcompositor::WlSubcompositor, wl_subsurface::WlSubsurface, wl_surface,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};

use crate::egl::Context;
use crate::ffi::{self, OpenglFbo, OpenglInitParams};
use crate::player::{Event, Mpv};
use crate::render::RenderContext;
use crate::stats::Stats;
use crate::wl::{ForeignWindow, Pulse, RawHandles};

#[allow(non_camel_case_types)]
type wl_egl_window = c_void;

#[link(name = "wayland-egl")]
unsafe extern "C" {
    fn wl_egl_window_create(surface: *mut c_void, w: i32, h: i32) -> *mut wl_egl_window;
    fn wl_egl_window_resize(w: *mut wl_egl_window, width: i32, height: i32, dx: i32, dy: i32);
    fn wl_egl_window_destroy(w: *mut wl_egl_window);
}

/// After this long without a geometry change the subsurface goes back to desync.
const QUIET: Duration = Duration::from_millis(300);
/// When no output has told us its refresh rate.
const DEFAULT_REFRESH_MHZ: u32 = 60_000;

/// Where the view is, in window coordinates (logical pixels), and what part of it shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Geom {
    pub view: Rectangle,
    pub visible: Rectangle,
    pub scale: f32,
}

impl Geom {
    fn buffer_size(&self) -> (i32, i32) {
        (
            (self.view.width * self.scale).round().max(1.0) as i32,
            (self.view.height * self.scale).round().max(1.0) as i32,
        )
    }

    fn clipped(&self) -> bool {
        let (v, s) = (self.view, self.visible);
        (v.x - s.x).abs() > 0.5
            || (v.y - s.y).abs() > 0.5
            || (v.width - s.width).abs() > 0.5
            || (v.height - s.height).abs() > 0.5
    }

    pub fn hidden(&self) -> bool {
        self.visible.width < 1.0 || self.visible.height < 1.0
    }
}

/// The wp_viewport source for a buffer of `buf` pixels: whole pixels, clamped so wl_fixed
/// rounding can't push it past the buffer (protocol error 2 kills the client). `None` when
/// the view isn't clipped (no source: the whole buffer).
pub fn viewport_source(g: &Geom, buf: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    if !g.clipped() {
        return None;
    }
    let vis = g.visible;
    let sx = buf.0 as f64 / g.view.width.max(1.0) as f64;
    let sy = buf.1 as f64 / g.view.height.max(1.0) as f64;
    let x = (((vis.x - g.view.x) as f64 * sx).floor() as i32).clamp(0, buf.0 - 1);
    let y = (((vis.y - g.view.y) as f64 * sy).floor() as i32).clamp(0, buf.1 - 1);
    let w = ((vis.width as f64 * sx).round() as i32).clamp(1, buf.0 - x);
    let h = ((vis.height as f64 * sy).round() as i32).clamp(1, buf.1 - y);
    Some((x, y, w, h))
}

/// How long iced's thread may wait for a frame at a new size: one frame of the fastest output
/// the video is on, none for a software rasterizer.
pub fn wait_budget(refresh_mhz: u32, software: bool) -> Duration {
    if software || refresh_mhz == 0 {
        return Duration::ZERO;
    }
    Duration::from_micros(1_000_000_000 / refresh_mhz as u64)
}

enum Cmd {
    Resize((i32, i32)),
    Update,
    Quit,
}

/// The child surface's protocol state, shared by both threads.
struct Surf {
    conn: Connection,
    child: WlSurface,
    subsurface: WlSubsurface,
    viewport: WpViewport,
    geom: Option<Geom>,
    /// Size of the buffer of the last child commit.
    buf: (i32, i32),
    /// Size the render thread should render at.
    target: (i32, i32),
    sync: bool,
    /// Unmapped (null buffer) because the view isn't drawn.
    parked: bool,
    last_change: Instant,
}

impl Surf {
    fn set_viewport(&self, g: Geom, buf: (i32, i32)) {
        match viewport_source(&g, buf) {
            Some((x, y, w, h)) => self.viewport.set_source(x as f64, y as f64, w as f64, h as f64),
            None => self.viewport.set_source(-1.0, -1.0, -1.0, -1.0),
        }
        self.viewport.set_destination(
            g.visible.width.round().max(1.0) as i32,
            g.visible.height.round().max(1.0) as i32,
        );
    }

    fn park(&mut self) {
        if !self.parked {
            self.child.attach(None, 0, 0);
            self.child.commit();
            let _ = self.conn.flush();
            self.parked = true;
        }
    }
}

/// Shared with the render thread: the size of the last buffer swapped.
type Shown = Arc<(Mutex<ShownState>, Condvar)>;

struct ShownState {
    /// Size of the last buffer swapped.
    size: (i32, i32),
    /// The size iced last asked for, when, and one output frame then: the swap at that size
    /// gives the resize latency.
    asked: Option<((i32, i32), Instant, Duration)>,
}

pub struct Sub {
    /// Whether `place` ran since the last `begin_frame`.
    seen: AtomicBool,
    tx: Sender<Cmd>,
    surf: Arc<Mutex<Surf>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    shown: Shown,
    /// A frame is on the child since it was last mapped.
    showing: Arc<AtomicBool>,
    software: bool,
    refresh_mhz: Arc<AtomicU32>,
    renderer: String,
    pub(crate) stats: Arc<Stats>,
}

struct State {
    /// Current refresh (mHz) per output.
    outputs: HashMap<ObjectId, u32>,
    /// Outputs the video surface is on.
    entered: Vec<ObjectId>,
    refresh: Arc<AtomicU32>,
}

impl State {
    fn update_refresh(&self) {
        let r = self
            .entered
            .iter()
            .filter_map(|o| self.outputs.get(o).copied())
            .max()
            .or_else(|| self.outputs.values().copied().max())
            .unwrap_or(DEFAULT_REFRESH_MHZ);
        self.refresh.store(r, Relaxed);
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Mode {
            flags: WEnum::Value(flags),
            refresh,
            ..
        } = event
            && flags.contains(wl_output::Mode::Current)
            && refresh > 0
        {
            state.outputs.insert(output.id(), refresh as u32);
            state.update_refresh();
        }
    }
}

impl Dispatch<WlSurface, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_surface::Event::Enter { output } => state.entered.push(output.id()),
            wl_surface::Event::Leave { output } => state.entered.retain(|o| *o != output.id()),
            _ => {}
        }
        state.update_refresh();
    }
}

delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ignore WlSubcompositor);
delegate_noop!(State: ignore WlSubsurface);
delegate_noop!(State: ignore WlRegion);
delegate_noop!(State: ignore WpViewporter);
delegate_noop!(State: ignore WpViewport);

struct SendPtr(*mut c_void);
unsafe impl Send for SendPtr {}

impl Sub {
    /// # Safety
    /// `h` must be the handles of an open iced window; the [`Sub`] must be quit before it
    /// closes.
    pub unsafe fn new(
        h: RawHandles,
        mpv: Arc<Mpv>,
        sink: Arc<dyn Fn(Event) + Send + Sync>,
    ) -> Result<Arc<Self>, crate::Error> {
        let werr = |e: &dyn std::fmt::Display| crate::Error::Wayland(e.to_string());
        let win = unsafe { ForeignWindow::new(h) }?;
        let conn = win.conn.clone();
        let pulse = Pulse::new(&conn).map_err(|e| werr(&e))?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| werr(&e))?;
        let qh = queue.handle();
        let compositor: WlCompositor = globals.bind(&qh, 4..=6, ()).map_err(|e| werr(&e))?;
        let subcompositor: WlSubcompositor = globals.bind(&qh, 1..=1, ()).map_err(|e| werr(&e))?;
        let viewporter: WpViewporter = globals.bind(&qh, 1..=1, ()).map_err(|e| werr(&e))?;
        // Every output, for its refresh rate.
        let outputs: Vec<WlOutput> = globals
            .contents()
            .clone_list()
            .into_iter()
            .filter(|g| g.interface == WlOutput::interface().name)
            .map(|g| {
                globals
                    .registry()
                    .bind::<WlOutput, _, _>(g.name, g.version.min(4), &qh, ())
            })
            .collect();
        let child = compositor.create_surface(&qh, ());
        let subsurface = subcompositor.get_subsurface(&child, &win.surface, &qh, ());
        subsurface.place_below(&win.surface);
        subsurface.set_sync();
        // The video takes no input: pointer and keys go to the iced surface above it.
        let region = compositor.create_region(&qh, ());
        child.set_input_region(Some(&region));
        region.destroy();
        let viewport = viewporter.get_viewport(&child, &qh, ());
        let refresh = Arc::new(AtomicU32::new(DEFAULT_REFRESH_MHZ));
        let mut state = State {
            outputs: HashMap::new(),
            entered: Vec::new(),
            refresh: refresh.clone(),
        };
        queue.roundtrip(&mut state).map_err(|e| werr(&e))?;
        let child_ptr = SendPtr(child.id().as_ptr() as *mut c_void);

        let surf = Arc::new(Mutex::new(Surf {
            conn,
            child,
            subsurface,
            viewport,
            geom: None,
            buf: (1, 1),
            target: (1, 1),
            sync: true,
            parked: true,
            last_change: Instant::now(),
        }));
        let (tx, rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let display = SendPtr(h.display_ptr());
        let shown: Shown = Arc::new((
            Mutex::new(ShownState {
                size: (1, 1),
                asked: None,
            }),
            Condvar::new(),
        ));
        let showing = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Stats::default());
        let ctx = (
            tx.clone(),
            surf.clone(),
            shown.clone(),
            showing.clone(),
            stats.clone(),
        );
        let thread = std::thread::Builder::new()
            .name("mpv-sub".into())
            .spawn(move || {
                let (display, child_ptr) = (display, child_ptr);
                let (tx, surf, shown, showing, stats) = ctx;
                let _outputs = outputs;
                match Renderer::new(
                    display.0,
                    child_ptr.0,
                    mpv,
                    surf,
                    pulse,
                    tx,
                    shown,
                    showing,
                    sink,
                    stats,
                ) {
                    Ok(r) => {
                        let _ = init_tx.send(Ok(r.renderer.clone()));
                        r.run(rx, queue, state);
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| werr(&e))?;
        let renderer = init_rx.recv().map_err(|e| werr(&e))??;
        let software = crate::egl::is_software(&renderer);
        Ok(Arc::new(Sub {
            seen: AtomicBool::new(false),
            tx,
            surf,
            thread: Mutex::new(Some(thread)),
            shown,
            showing,
            software,
            refresh_mhz: refresh,
            renderer,
            stats,
        }))
    }

    /// The GL renderer mpv draws with.
    pub fn renderer(&self) -> &str {
        &self.renderer
    }

    pub fn software(&self) -> bool {
        self.software
    }

    /// A frame is on screen at the current place.
    pub fn showing(&self) -> bool {
        self.showing.load(Acquire)
    }

    /// A new window frame begins. If the previous frame didn't draw the view (scrolled out,
    /// hidden), unmap the subsurface.
    pub fn begin_frame(&self) {
        if self.seen.swap(false, Relaxed) {
            return;
        }
        let mut s = self.surf.lock().unwrap();
        if s.geom.is_some() && !s.parked {
            tracing::debug!("mpv: view not drawn this frame, unmapping");
            s.park();
            self.showing.store(false, Release);
            if let Some(g) = s.geom.as_mut() {
                g.visible = Rectangle::new(g.view.position(), haiiro_iced::iced::Size::ZERO);
            }
        }
    }

    /// Called right before iced renders and commits the parent surface.
    pub fn place(&self, view: Rectangle, visible: Rectangle, scale: f32) {
        self.seen.store(true, Relaxed);
        let g = Geom { view, visible, scale };
        let t = Instant::now();
        let resize = {
            let mut s = self.surf.lock().unwrap();
            if s.geom == Some(g) && !s.parked {
                return;
            }
            s.geom = Some(g);
            s.last_change = Instant::now();
            if g.hidden() {
                tracing::debug!(?g, "mpv: view hidden, unmapping");
                s.park();
                self.showing.store(false, Release);
                return;
            }
            if !s.sync {
                s.subsurface.set_sync();
                s.sync = true;
            }
            s.subsurface
                .set_position(g.visible.x.round() as i32, g.visible.y.round() as i32);
            let size = g.buffer_size();
            let unpark = s.parked;
            if !unpark {
                let buf = s.buf;
                s.set_viewport(g, buf);
                s.child.commit();
            }
            let _ = s.conn.flush();
            let changed = size != s.target;
            s.target = size;
            // Unparking needs a new buffer even at the same size.
            (changed || unpark).then_some(size)
        };
        self.stats.geometry_changes.fetch_add(1, Relaxed);
        let Some(size) = resize else { return };
        let refresh = self.refresh_mhz.load(Relaxed);
        let frame = wait_budget(refresh.max(1), false).min(Duration::from_millis(50));
        {
            // Unparking or a new size: any swap at that size counts, whichever command drew it.
            let mut st = self.shown.0.lock().unwrap();
            st.size = (0, 0);
            st.asked = Some((
                size,
                Instant::now(),
                if refresh == 0 {
                    Duration::from_micros(16_667)
                } else {
                    frame
                },
            ));
        }
        let _ = self.tx.send(Cmd::Resize(size));
        // Software GL takes longer than a frame to draw: iced doesn't wait for it (X0 #7).
        let budget = match std::env::var("HECATE_MPV_WAIT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
        {
            Some(ms) => Duration::from_millis(ms),
            None => wait_budget(refresh, self.software),
        };
        if budget.is_zero() {
            return;
        }
        let (lock, cv) = &*self.shown;
        let shown = lock.lock().unwrap();
        let _ = cv.wait_timeout_while(shown, budget, |s| s.size != size).unwrap();
        self.stats.wait(t.elapsed());
    }

    pub fn refresh_mhz(&self) -> u32 {
        self.refresh_mhz.load(Relaxed)
    }

    pub fn quit(&self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

struct Renderer {
    surf: Arc<Mutex<Surf>>,
    pulse: Pulse,
    egl_window: *mut wl_egl_window,
    ctx: Context,
    surface: egl::Surface,
    rc: Option<RenderContext>,
    _mpv: Arc<Mpv>,
    size: (i32, i32),
    shown: Shown,
    showing: Arc<AtomicBool>,
    sink: Arc<dyn Fn(Event) + Send + Sync>,
    stats: Arc<Stats>,
    renderer: String,
    frames: AtomicU64,
}

impl Renderer {
    #[allow(clippy::too_many_arguments)]
    fn new(
        display: *mut c_void,
        child: *mut c_void,
        mpv: Arc<Mpv>,
        surf: Arc<Mutex<Surf>>,
        pulse: Pulse,
        tx: Sender<Cmd>,
        shown: Shown,
        showing: Arc<AtomicBool>,
        sink: Arc<dyn Fn(Event) + Send + Sync>,
        stats: Arc<Stats>,
    ) -> Result<Self, crate::Error> {
        let ctx = unsafe { Context::new(display) }?;
        let egl_window = unsafe { wl_egl_window_create(child, 1, 1) };
        if egl_window.is_null() {
            return Err(crate::Error::Egl("wl_egl_window_create failed".into()));
        }
        let surface = unsafe {
            ctx.egl
                .create_platform_window_surface(ctx.display, ctx.config, egl_window, &[egl::ATTRIB_NONE])
        }
        .map_err(|e| crate::Error::Egl(e.to_string()))?;
        ctx.make_current(Some(surface))?;
        let _ = ctx.egl.swap_interval(ctx.display, 0);
        let renderer = ctx.renderer();
        {
            // Mesa allocated a 1x1 back buffer at make_current: swap it out now so the first
            // frame after the first resize is drawn at the new size, then unmap the child
            // again (both land with iced's next commit, in sync mode).
            let s = surf.lock().unwrap();
            ctx.clear_black();
            ctx.egl
                .swap_buffers(ctx.display, surface)
                .map_err(|e| crate::Error::Egl(e.to_string()))?;
            s.child.attach(None, 0, 0);
            s.child.commit();
            let _ = s.conn.flush();
        }

        let mut init = OpenglInitParams {
            get_proc_address: Some(crate::egl::get_proc_address),
            get_proc_address_ctx: std::ptr::null_mut(),
        };
        let mut params = [
            ffi::param(ffi::PARAM_API_TYPE, ffi::API_OPENGL.as_ptr() as *mut c_void),
            ffi::param(ffi::PARAM_OPENGL_INIT_PARAMS, &mut init as *mut _ as *mut c_void),
            // For VA-API interop: mpv makes its VADisplay from the window's wl_display.
            ffi::param(ffi::PARAM_WL_DISPLAY, display),
            ffi::end(),
        ];
        let mut rc = unsafe { RenderContext::new(&mpv, &mut params) }?;
        rc.set_update_callback(move || {
            let _ = tx.send(Cmd::Update);
        });
        Ok(Renderer {
            surf,
            pulse,
            egl_window,
            ctx,
            surface,
            rc: Some(rc),
            _mpv: mpv,
            size: (1, 1),
            shown,
            showing,
            sink,
            stats,
            renderer,
            frames: AtomicU64::new(0),
        })
    }

    fn run(mut self, rx: Receiver<Cmd>, mut queue: wayland_client::EventQueue<State>, mut state: State) {
        loop {
            let cmd = rx.recv_timeout(QUIET);
            if self.pulse.lost() {
                return self.abandon(queue);
            }
            let cmd = match cmd {
                Ok(c) => c,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.maybe_desync();
                    let _ = queue.dispatch_pending(&mut state);
                    continue;
                }
                Err(_) => break,
            };
            match cmd {
                Cmd::Quit => break,
                Cmd::Update => {
                    let flags = self.rc.as_ref().unwrap().update();
                    // Nothing to show while the view isn't drawn.
                    let (target, hidden) = {
                        let s = self.surf.lock().unwrap();
                        (s.target, s.geom.is_none_or(|g| g.hidden()))
                    };
                    if flags & ffi::UPDATE_FRAME != 0 && target != (1, 1) && !hidden {
                        self.draw(target, true);
                    }
                    self.maybe_desync();
                }
                Cmd::Resize(size) => {
                    // Only the latest size matters.
                    let (target, hidden) = {
                        let s = self.surf.lock().unwrap();
                        (s.target, s.geom.is_none_or(|g| g.hidden()))
                    };
                    if target == size && !hidden {
                        self.draw(size, false);
                    }
                }
            }
            if self.pulse.lost() {
                return self.abandon(queue);
            }
            let _ = queue.dispatch_pending(&mut state);
        }
        self.rc = None;
        let _ = self.ctx.egl.make_current(self.ctx.display, None, None, None);
        let _ = self.ctx.egl.destroy_surface(self.ctx.display, self.surface);
        unsafe { wl_egl_window_destroy(self.egl_window) };
        let s = self.surf.lock().unwrap();
        s.viewport.destroy();
        s.subsurface.destroy();
        s.child.destroy();
        let _ = s.conn.flush();
    }

    /// The compositor is gone. Everything stays as it is until the process ends, mpv's core
    /// too, which may not go before its render context.
    fn abandon(self, queue: wayland_client::EventQueue<State>) {
        tracing::debug!("mpv: the compositor is gone, leaving the video's surface");
        std::mem::forget((self, queue));
    }

    fn maybe_desync(&mut self) {
        let mut s = self.surf.lock().unwrap();
        if s.sync && s.geom.is_some() && s.last_change.elapsed() >= QUIET {
            s.subsurface.set_desync();
            s.sync = false;
            // Applies whatever is still cached from sync mode.
            s.child.commit();
            let _ = s.conn.flush();
        }
    }

    /// Render a frame at `size` and swap it. `block` waits for the video frame's display time
    /// (ordinary playback); a resize frame renders at once.
    fn draw(&mut self, size: (i32, i32), block: bool) {
        let t = Instant::now();
        if size != self.size {
            unsafe { wl_egl_window_resize(self.egl_window, size.0, size.1, 0, 0) };
            self.size = size;
        }
        let mut fbo = OpenglFbo {
            fbo: 0,
            w: size.0,
            h: size.1,
            internal_format: 0,
        };
        let mut flip: i32 = 1;
        let mut block_for_target: i32 = block as i32;
        let mut params = [
            ffi::param(ffi::PARAM_OPENGL_FBO, &mut fbo as *mut _ as *mut c_void),
            ffi::param(ffi::PARAM_FLIP_Y, &mut flip as *mut _ as *mut c_void),
            ffi::param(
                ffi::PARAM_BLOCK_FOR_TARGET_TIME,
                &mut block_for_target as *mut _ as *mut c_void,
            ),
            ffi::end(),
        ];
        let rc = self.rc.as_ref().unwrap();
        if let Err(e) = unsafe { rc.render(&mut params) } {
            tracing::warn!("mpv render: {e}");
            return;
        }
        if tracing::enabled!(tracing::Level::TRACE) {
            let px = self.ctx.read_pixel(size.0 / 2, size.1 / 2);
            tracing::trace!(?size, block, ?px, "mpv: rendered");
        }
        let newly_showing;
        {
            // The viewport for this buffer and the swap (attach + commit) go out together.
            let mut s = self.surf.lock().unwrap();
            let Some(g) = s.geom.filter(|g| !g.hidden()) else {
                return;
            };
            // Drawing may have waited for the frame's time.
            if self.pulse.lost() {
                return;
            }
            s.set_viewport(g, size);
            if let Err(e) = self.ctx.egl.swap_buffers(self.ctx.display, self.surface) {
                tracing::warn!("mpv swap: {e}");
                return;
            }
            s.buf = size;
            s.parked = false;
            newly_showing = !self.showing.swap(true, Release);
        }
        {
            let (lock, cv) = &*self.shown;
            let mut st = lock.lock().unwrap();
            st.size = size;
            if let Some((asked, at, frame)) = st.asked
                && asked == size
            {
                st.asked = None;
                self.stats.resized(at.elapsed(), frame);
            }
            cv.notify_all();
        }
        rc.report_swap();
        self.frames.fetch_add(1, Relaxed);
        self.stats.frame(t.elapsed());
        if newly_showing {
            (self.sink)(Event::Frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haiiro_iced::iced::{Point, Size};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), Size::new(w, h))
    }

    #[test]
    fn budget_is_one_output_frame_or_none() {
        assert_eq!(wait_budget(200_000, false), Duration::from_micros(5_000));
        assert_eq!(wait_budget(60_000, false), Duration::from_micros(16_666));
        assert_eq!(wait_budget(144_000, true), Duration::ZERO);
    }

    #[test]
    fn viewport_source_stays_inside_the_buffer() {
        let view = rect(0.0, -100.0, 640.0, 360.0);
        // Unclipped: no source.
        let g = Geom {
            view,
            visible: view,
            scale: 1.0,
        };
        assert_eq!(viewport_source(&g, (640, 360)), None);
        // The top 100 px scrolled away, at scale 1.5 with an odd buffer.
        let g = Geom {
            view,
            visible: rect(0.0, 0.0, 640.0, 260.0),
            scale: 1.5,
        };
        let (x, y, w, h) = viewport_source(&g, (961, 541)).unwrap();
        assert!(
            x >= 0 && y >= 0 && x + w <= 961 && y + h <= 541,
            "{x} {y} {w} {h}"
        );
        assert_eq!(y, 150);
        // An older, smaller buffer than the view (a stretched frame) still fits.
        let (x, y, w, h) = viewport_source(&g, (320, 180)).unwrap();
        assert!(x + w <= 320 && y + h <= 180);
        // A sliver.
        let g = Geom {
            view,
            visible: rect(639.6, 259.6, 0.4, 0.4),
            scale: 1.0,
        };
        let (x, y, w, h) = viewport_source(&g, (640, 360)).unwrap();
        assert!(w >= 1 && h >= 1 && x + w <= 640 && y + h <= 360);
    }

    #[test]
    fn hidden_when_nothing_shows() {
        let view = rect(0.0, 0.0, 100.0, 100.0);
        assert!(
            Geom {
                view,
                visible: rect(0.0, 0.0, 0.0, 100.0),
                scale: 1.0
            }
            .hidden()
        );
        assert!(
            !Geom {
                view,
                visible: view,
                scale: 1.0
            }
            .hidden()
        );
    }
}
