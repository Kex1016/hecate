//! Route A: libmpv's OpenGL render API drawing into a Wayland subsurface placed below the iced
//! window's surface. iced leaves a transparent hole where the video goes and draws its chrome
//! on top.
//!
//! The subsurface lives on iced's own `wl_display` (wrapped as a foreign display) with its own
//! event queue. A render thread owns the EGL context and mpv's render context and only renders
//! and swaps. Geometry (place, crop, size) is applied by the window thread itself from the
//! widget's `draw`, i.e. right before iced commits the parent surface:
//!
//! - the subsurface is switched to synchronized mode, so child commits wait for the parent's;
//! - position, crop (`wp_viewport` source) and destination size are set and the child committed
//!   at once with the buffer it already has (scaled if its size differs), so the next window
//!   frame shows the video at the right place and size, at worst stretched;
//! - when the size changed, the window thread asks the render thread for a frame at the new size
//!   and waits for it (bounded); if it arrives in time it supersedes the stretched commit;
//! - after a quiet period the subsurface goes back to desynchronized mode so video frames don't
//!   wait for iced.
//!
//! A mutex around the child surface's state keeps the two threads' commits from interleaving.

use crate::gl::{self, Context};
use crate::mpv::{self, Mpv, OpenglFbo, OpenglInitParams, RenderContext};
use crate::stats::Stats;
use iced::Rectangle;
use khronos_egl as egl;
use std::ffi::c_void;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_compositor::WlCompositor, wl_region::WlRegion, wl_registry::WlRegistry,
    wl_subcompositor::WlSubcompositor, wl_subsurface::WlSubsurface, wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};

#[allow(non_camel_case_types)]
type wl_egl_window = c_void;

#[link(name = "wayland-egl")]
unsafe extern "C" {
    fn wl_egl_window_create(surface: *mut c_void, w: i32, h: i32) -> *mut wl_egl_window;
    fn wl_egl_window_resize(w: *mut wl_egl_window, width: i32, height: i32, dx: i32, dy: i32);
    fn wl_egl_window_destroy(w: *mut wl_egl_window);
}

/// How long the window thread waits for a frame at a new size.
const SYNC_TIMEOUT: Duration = Duration::from_millis(50);
/// After this long without a geometry change the subsurface goes back to desync.
const QUIET: Duration = Duration::from_millis(300);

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
        (v.x - s.x).abs() > 0.5 || (v.y - s.y).abs() > 0.5 || (v.width - s.width).abs() > 0.5 || (v.height - s.height).abs() > 0.5
    }

    fn hidden(&self) -> bool {
        self.visible.width < 1.0 || self.visible.height < 1.0
    }
}

enum Cmd {
    Resize((i32, i32), SyncSender<()>),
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
    last_change: Instant,
}

impl Surf {
    /// Crop (only when clipped) and destination for a buffer of `buf` pixels.
    fn set_viewport(&self, g: Geom, buf: (i32, i32)) {
        if g.hidden() {
            // Parked outside the window; any valid state will do.
            self.viewport.set_source(-1.0, -1.0, -1.0, -1.0);
            self.viewport.set_destination(1, 1);
            return;
        }
        let vis = g.visible;
        if g.clipped() {
            // Whole buffer pixels, clamped, so wl_fixed rounding can't push it past the buffer.
            let sx = buf.0 as f64 / g.view.width as f64;
            let sy = buf.1 as f64 / g.view.height as f64;
            let x = (((vis.x - g.view.x) as f64 * sx).floor() as i32).clamp(0, buf.0 - 1);
            let y = (((vis.y - g.view.y) as f64 * sy).floor() as i32).clamp(0, buf.1 - 1);
            let w = ((vis.width as f64 * sx).round() as i32).clamp(1, buf.0 - x);
            let h = ((vis.height as f64 * sy).round() as i32).clamp(1, buf.1 - y);
            self.viewport.set_source(x as f64, y as f64, w as f64, h as f64);
        } else {
            self.viewport.set_source(-1.0, -1.0, -1.0, -1.0);
        }
        self.viewport.set_destination(vis.width.round().max(1.0) as i32, vis.height.round().max(1.0) as i32);
    }

    fn set_position(&self, g: Geom) {
        if g.hidden() {
            self.subsurface.set_position(-(g.view.width as i32) - 100, -(g.view.height as i32) - 100);
        } else {
            self.subsurface.set_position(g.visible.x.round() as i32, g.visible.y.round() as i32);
        }
    }
}

pub struct Sub {
    /// Whether `place` ran since the last `begin_frame`.
    seen: std::sync::atomic::AtomicBool,
    tx: Sender<Cmd>,
    surf: Arc<Mutex<Surf>>,
    stats: Arc<Stats>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Size of the last buffer swapped, signalled on every swap.
    shown: Arc<(Mutex<(i32, i32)>, Condvar)>,
    /// Window frames begun; the render thread swaps at most once per window frame in sync mode
    /// when MPV_SPIKE_SUB=one-per-frame.
    window_frames: Arc<AtomicU64>,
}

struct State;
impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
delegate_noop!(State: ignore WlCompositor);
delegate_noop!(State: ignore WlSubcompositor);
delegate_noop!(State: ignore WlSurface);
delegate_noop!(State: ignore WlSubsurface);
delegate_noop!(State: ignore WlRegion);
delegate_noop!(State: ignore WpViewporter);
delegate_noop!(State: ignore WpViewport);

struct SendPtr(*mut c_void);
unsafe impl Send for SendPtr {}

impl Sub {
    /// `display` and `surface` are the iced window's `wl_display*` and `wl_surface*`.
    pub fn new(display: *mut c_void, parent: *mut c_void, mpv: Arc<Mpv>, stats: Arc<Stats>) -> anyhow::Result<Arc<Self>> {
        let backend = unsafe { wayland_backend::sys::client::Backend::from_foreign_display(display as *mut _) };
        let conn = Connection::from_backend(backend);
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let compositor: WlCompositor = globals.bind(&qh, 4..=6, ())?;
        let subcompositor: WlSubcompositor = globals.bind(&qh, 1..=1, ())?;
        let viewporter: WpViewporter = globals.bind(&qh, 1..=1, ())?;
        let parent_id = unsafe {
            wayland_backend::sys::client::ObjectId::from_ptr(WlSurface::interface(), parent as *mut _)
        }?;
        let parent = WlSurface::from_id(&conn, parent_id)?;
        let child = compositor.create_surface(&qh, ());
        let subsurface = subcompositor.get_subsurface(&child, &parent, &qh, ());
        subsurface.place_below(&parent);
        subsurface.set_sync();
        // The video takes no input: pointer and keys go to the iced surface above it.
        let region = compositor.create_region(&qh, ());
        child.set_input_region(Some(&region));
        region.destroy();
        let viewport = viewporter.get_viewport(&child, &qh, ());
        queue.roundtrip(&mut State)?;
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
            last_change: Instant::now(),
        }));
        let (tx, rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let display = SendPtr(display);
        let shown = Arc::new((Mutex::new((1, 1)), Condvar::new()));
        let window_frames = Arc::new(AtomicU64::new(0));
        let (tx2, st, surf2, shown2, wf2) = (tx.clone(), stats.clone(), surf.clone(), shown.clone(), window_frames.clone());
        let thread = std::thread::Builder::new()
            .name("mpv-sub".into())
            .spawn(move || {
                let (display, child_ptr) = (display, child_ptr);
                match Renderer::new(display.0, child_ptr.0, mpv, st, surf2, tx2, shown2, wf2) {
                    Ok(mut r) => {
                        let _ = init_tx.send(Ok(()));
                        r.run(rx, queue);
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                    }
                }
            })?;
        init_rx.recv()??;
        Ok(Arc::new(Sub { seen: std::sync::atomic::AtomicBool::new(false), tx, surf, stats, thread: Mutex::new(Some(thread)), shown, window_frames }))
    }

    /// A new window frame begins. If the previous frame didn't draw the video (scrolled fully
    /// out of view, so iced skipped the widget), park the subsurface.
    pub fn begin_frame(&self) {
        self.window_frames.fetch_add(1, Relaxed);
        if self.seen.swap(false, Relaxed) {
            return;
        }
        let last = self.surf.lock().unwrap().geom;
        if let Some(g) = last
            && !g.hidden()
        {
            let hidden = Rectangle::new(g.view.position(), iced::Size::ZERO);
            self.place(g.view, hidden, g.scale);
            self.seen.store(false, Relaxed);
        }
    }

    /// Called right before iced renders and commits the parent surface.
    pub fn place(&self, view: Rectangle, visible: Rectangle, scale: f32) {
        self.seen.store(true, Relaxed);
        let g = Geom { view, visible, scale };
        let t = Instant::now();
        let resize = {
            let mut s = self.surf.lock().unwrap();
            if s.geom == Some(g) {
                return;
            }
            s.geom = Some(g);
            s.last_change = Instant::now();
            if !s.sync {
                s.subsurface.set_sync();
                s.sync = true;
            }
            s.set_position(g);
            s.set_viewport(g, s.buf);
            s.child.commit();
            let _ = s.conn.flush();
            let size = g.buffer_size();
            let changed = size != s.target && !g.hidden();
            if changed {
                s.target = size;
            }
            changed.then_some(size)
        };
        self.stats.geometry_changes.fetch_add(1, Relaxed);
        if let Some(size) = resize {
            let (ack_tx, _ack_rx) = mpsc::sync_channel(1);
            let _ = self.tx.send(Cmd::Resize(size, ack_tx));
            // Any swap at the new size counts, whichever command drew it.
            let (lock, cv) = &*self.shown;
            let shown = lock.lock().unwrap();
            let (_shown, timeout) = cv.wait_timeout_while(shown, SYNC_TIMEOUT, |s| *s != size).unwrap();
            if timeout.timed_out() {
                // The window frame shows the old frame stretched to the new size.
                self.stats.late.fetch_add(1, Relaxed);
                self.stats.stretched.fetch_add(1, Relaxed);
            }
        }
        self.stats.sync_wait_us.lock().unwrap().push(t.elapsed().as_micros() as u64);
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
    egl_window: *mut wl_egl_window,
    ctx: Context,
    surface: egl::Surface,
    rc: Option<RenderContext>,
    _mpv: Arc<Mpv>,
    stats: Arc<Stats>,
    size: (i32, i32),
    shown: Arc<(Mutex<(i32, i32)>, Condvar)>,
    window_frames: Arc<AtomicU64>,
    /// Window frame of the last swap.
    swapped_in: u64,
    one_per_frame: bool,
}

impl Renderer {
    #[allow(clippy::too_many_arguments)]
    fn new(display: *mut c_void, child: *mut c_void, mpv: Arc<Mpv>, stats: Arc<Stats>, surf: Arc<Mutex<Surf>>, tx: Sender<Cmd>, shown: Arc<(Mutex<(i32, i32)>, Condvar)>, window_frames: Arc<AtomicU64>) -> anyhow::Result<Self> {
        let ctx = Context::new(gl::PLATFORM_WAYLAND_KHR, display, true)?;
        let egl_window = unsafe { wl_egl_window_create(child, 1, 1) };
        anyhow::ensure!(!egl_window.is_null(), "wl_egl_window_create failed");
        let surface = unsafe {
            ctx.egl.create_platform_window_surface(ctx.display, ctx.config, egl_window, &[egl::ATTRIB_NONE])
        }?;
        ctx.make_current(Some(surface))?;
        ctx.egl.swap_interval(ctx.display, 0)?;
        let glow = ctx.glow();
        *stats.renderer.lock().unwrap() = ctx.renderer_string(&glow);
        // Mesa allocated a 1x1 back buffer at make_current; swap it out now so the first frame
        // after the first resize is drawn at the new size.
        {
            use glow::HasContext;
            let _s = surf.lock().unwrap();
            unsafe {
                glow.clear_color(0.0, 0.0, 0.0, 1.0);
                glow.clear(glow::COLOR_BUFFER_BIT);
            }
            ctx.egl.swap_buffers(ctx.display, surface)?;
        }

        let mut init = OpenglInitParams { get_proc_address: Some(gl::get_proc_address), get_proc_address_ctx: std::ptr::null_mut() };
        let mut params = [
            mpv::param(mpv::PARAM_API_TYPE, mpv::API_OPENGL.as_ptr() as *mut c_void),
            mpv::param(mpv::PARAM_OPENGL_INIT_PARAMS, &mut init as *mut _ as *mut c_void),
            mpv::param(mpv::PARAM_WL_DISPLAY, display),
            mpv::end(),
        ];
        let mut rc = unsafe { RenderContext::new(&mpv, &mut params) }?;
        rc.set_update_callback(move || {
            let _ = tx.send(Cmd::Update);
        });
        let one_per_frame = std::env::var("MPV_SPIKE_SUB").as_deref() == Ok("one-per-frame");
        Ok(Renderer { surf, egl_window, ctx, surface, rc: Some(rc), _mpv: mpv, stats, size: (1, 1), shown, window_frames, swapped_in: u64::MAX, one_per_frame })
    }

    fn run(&mut self, rx: Receiver<Cmd>, mut queue: wayland_client::EventQueue<State>) {
        loop {
            let cmd = match rx.recv_timeout(QUIET) {
                Ok(c) => c,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.maybe_desync();
                    continue;
                }
                Err(_) => break,
            };
            match cmd {
                Cmd::Quit => break,
                Cmd::Update => {
                    let flags = self.rc.as_ref().unwrap().update();
                    let (target, sync) = {
                        let s = self.surf.lock().unwrap();
                        (s.target, s.sync)
                    };
                    if flags & mpv::UPDATE_FRAME != 0 && target != (1, 1) {
                        // In sync mode every swap waits in the compositor's cache for iced's
                        // next commit; with one-per-frame a second swap in the same window frame
                        // is skipped (mpv drops or repeats that video frame instead).
                        if self.one_per_frame && sync && self.swapped_in == self.window_frames.load(Relaxed) {
                            self.stats.held.fetch_add(1, Relaxed);
                        } else {
                            self.draw(target, true);
                        }
                    }
                    self.maybe_desync();
                }
                Cmd::Resize(size, ack) => {
                    // Skip stale requests: only the latest size matters.
                    if self.surf.lock().unwrap().target == size && self.size != size {
                        self.draw(size, false);
                    }
                    let _ = ack.send(());
                }
            }
            let _ = queue.dispatch_pending(&mut State);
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

    fn draw(&mut self, size: (i32, i32), block: bool) {
        let t = Instant::now();
        if size != self.size {
            unsafe { wl_egl_window_resize(self.egl_window, size.0, size.1, 0, 0) };
            self.size = size;
        }
        let (w, h) = size;
        let mut fbo = OpenglFbo { fbo: 0, w, h, internal_format: 0 };
        let mut flip: i32 = 1;
        // A resize frame renders now instead of waiting for the video frame's display time.
        let mut block_for_target: i32 = block as i32;
        let mut params = [
            mpv::param(mpv::PARAM_OPENGL_FBO, &mut fbo as *mut _ as *mut c_void),
            mpv::param(mpv::PARAM_FLIP_Y, &mut flip as *mut _ as *mut c_void),
            mpv::param(mpv::PARAM_BLOCK_FOR_TARGET_TIME, &mut block_for_target as *mut _ as *mut c_void),
            mpv::end(),
        ];
        let rc = self.rc.as_ref().unwrap();
        if let Err(e) = unsafe { rc.render(&mut params) } {
            eprintln!("mpv render: {e}");
            return;
        }
        let t_render = t.elapsed();
        {
            // The viewport for this buffer and the swap (attach + commit) go out together.
            let mut s = self.surf.lock().unwrap();
            if let Some(g) = s.geom {
                s.set_viewport(g, size);
            }
            let ts = Instant::now();
            if let Err(e) = self.ctx.egl.swap_buffers(self.ctx.display, self.surface) {
                eprintln!("swap: {e}");
                return;
            }
            self.stats.swap_us.lock().unwrap().push(ts.elapsed().as_micros() as u64);
            s.buf = size;
        }
        self.swapped_in = self.window_frames.load(Relaxed);
        {
            let (lock, cv) = &*self.shown;
            *lock.lock().unwrap() = size;
            cv.notify_all();
        }
        if std::env::var_os("MPV_SPIKE_DEBUG").is_some() && t.elapsed().as_millis() > 25 {
            eprintln!("draw {size:?}: render {:?} swap {:?}", t_render, t.elapsed() - t_render);
        }
        rc.report_swap();
        self.stats.frame_presented();
        self.stats.render_us.lock().unwrap().push(t.elapsed().as_micros() as u64);
    }
}
