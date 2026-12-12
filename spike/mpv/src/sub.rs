//! Route A: libmpv's OpenGL render API drawing into a Wayland subsurface placed below the iced
//! window's surface. iced leaves a transparent hole where the video goes and draws its chrome
//! on top.
//!
//! The subsurface lives on iced's own `wl_display` (wrapped as a foreign display) with its own
//! event queue, and is driven by a render thread that owns the EGL context and mpv's render
//! context. The iced thread calls [`Sub::place`] from the widget's `draw`, i.e. right before
//! iced presents (commits) the parent surface. A geometry change switches the subsurface to
//! synchronized mode and waits (bounded) for the render thread to commit the child at the new
//! size, so the parent commit that follows applies both at once. After a quiet period the
//! subsurface goes back to desynchronized mode so video frames don't wait for iced.

use crate::gl::{self, Context};
use crate::mpv::{self, Mpv, OpenglFbo, OpenglInitParams, RenderContext};
use crate::stats::Stats;
use iced::Rectangle;
use khronos_egl as egl;
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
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

/// How long the window thread waits for the video at a geometry change.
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
}

enum Cmd {
    Geom(Geom, SyncSender<()>),
    Update,
    Quit,
}

pub struct Sub {
    tx: Sender<Cmd>,
    last: Mutex<Option<Geom>>,
    stats: Arc<Stats>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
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
    pub fn new(display: *mut c_void, surface: *mut c_void, mpv: Arc<Mpv>, stats: Arc<Stats>) -> anyhow::Result<Arc<Self>> {
        let (tx, rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::sync_channel(1);
        let display = SendPtr(display);
        let surface = SendPtr(surface);
        let tx2 = tx.clone();
        let st = stats.clone();
        let thread = std::thread::Builder::new()
            .name("mpv-sub".into())
            .spawn(move || {
                let (display, surface) = (display, surface);
                match Renderer::new(display.0, surface.0, mpv, st, tx2) {
                    Ok(mut r) => {
                        let _ = init_tx.send(Ok(()));
                        r.run(rx);
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                    }
                }
            })?;
        init_rx.recv()??;
        Ok(Arc::new(Sub { tx, last: Mutex::new(None), stats, thread: Mutex::new(Some(thread)) }))
    }

    /// Called from the widget's `draw`, before iced commits the parent surface.
    pub fn place(&self, view: Rectangle, visible: Rectangle, scale: f32) {
        let g = Geom { view, visible, scale };
        {
            let mut last = self.last.lock().unwrap();
            if *last == Some(g) {
                return;
            }
            *last = Some(g);
        }
        self.stats.geometry_changes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        let t = Instant::now();
        if self.tx.send(Cmd::Geom(g, ack_tx)).is_err() {
            return;
        }
        if ack_rx.recv_timeout(SYNC_TIMEOUT).is_err() {
            self.stats.late.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
    conn: Connection,
    queue: wayland_client::EventQueue<State>,
    child: WlSurface,
    subsurface: WlSubsurface,
    viewport: WpViewport,
    egl_window: *mut wl_egl_window,
    ctx: Context,
    surface: egl::Surface,
    rc: Option<RenderContext>,
    _mpv: Arc<Mpv>,
    stats: Arc<Stats>,
    size: (i32, i32),
    geom: Option<Geom>,
    sync: bool,
    last_change: Instant,
}

impl Renderer {
    fn new(display: *mut c_void, parent: *mut c_void, mpv: Arc<Mpv>, stats: Arc<Stats>, tx: Sender<Cmd>) -> anyhow::Result<Self> {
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

        let ctx = Context::new(gl::PLATFORM_WAYLAND_KHR, display, true)?;
        let egl_window = unsafe { wl_egl_window_create(child.id().as_ptr() as *mut c_void, 1, 1) };
        anyhow::ensure!(!egl_window.is_null(), "wl_egl_window_create failed");
        let surface = unsafe {
            ctx.egl.create_platform_window_surface(ctx.display, ctx.config, egl_window, &[egl::ATTRIB_NONE])
        }?;
        ctx.make_current(Some(surface))?;
        ctx.egl.swap_interval(ctx.display, 0)?;
        let glow = ctx.glow();
        // Mesa allocated a 1x1 back buffer at make_current; swap it out now so the first real
        // frame after the first resize is drawn at the new size.
        unsafe {
            use glow::HasContext;
            glow.clear_color(0.0, 0.0, 0.0, 1.0);
            glow.clear(glow::COLOR_BUFFER_BIT);
        }
        ctx.egl.swap_buffers(ctx.display, surface)?;
        *stats.renderer.lock().unwrap() = ctx.renderer_string(&glow);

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
        Ok(Renderer {
            conn,
            queue,
            child,
            subsurface,
            viewport,
            egl_window,
            ctx,
            surface,
            rc: Some(rc),
            _mpv: mpv,
            stats,
            size: (1, 1),
            geom: None,
            sync: true,
            last_change: Instant::now(),
        })
    }

    fn run(&mut self, rx: Receiver<Cmd>) {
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
                    if flags & mpv::UPDATE_FRAME != 0 && self.geom.is_some() {
                        self.draw();
                    }
                    self.maybe_desync();
                }
                Cmd::Geom(g, ack) => {
                    self.apply(g);
                    let _ = ack.send(());
                }
            }
            let _ = self.queue.dispatch_pending(&mut State);
        }
        self.rc = None;
        let _ = self.ctx.egl.make_current(self.ctx.display, None, None, None);
        let _ = self.ctx.egl.destroy_surface(self.ctx.display, self.surface);
        unsafe { wl_egl_window_destroy(self.egl_window) };
        self.viewport.destroy();
        self.subsurface.destroy();
        self.child.destroy();
        let _ = self.conn.flush();
    }

    fn maybe_desync(&mut self) {
        if self.sync && self.geom.is_some() && self.last_change.elapsed() >= QUIET {
            self.subsurface.set_desync();
            self.sync = false;
            let _ = self.conn.flush();
        }
    }

    /// A geometry change. First the subsurface takes the new place and size at once with the
    /// buffer it already has (scaled if its size differs, like the texture routes stretch their
    /// last frame); then, when the size changed, mpv renders at the new size and that commit
    /// supersedes the first. Both are cached (sync mode) until iced commits the window, so the
    /// window never shows the video at the wrong place or size, at worst stretched for a frame.
    fn apply(&mut self, g: Geom) {
        self.last_change = Instant::now();
        if !self.sync {
            self.subsurface.set_sync();
            self.sync = true;
        }
        let vis = g.visible;
        self.geom = Some(g);
        if vis.width < 1.0 || vis.height < 1.0 {
            // Fully clipped: park it outside the window.
            self.subsurface.set_position(-(g.view.width as i32) - 100, -(g.view.height as i32) - 100);
            self.child.commit();
            let _ = self.conn.flush();
            return;
        }
        self.subsurface.set_position(vis.x.round() as i32, vis.y.round() as i32);
        self.set_viewport(g, self.size);
        self.child.commit();
        let _ = self.conn.flush();
        let size = g.buffer_size();
        if size != self.size {
            self.size = size;
            unsafe { wl_egl_window_resize(self.egl_window, size.0, size.1, 0, 0) };
            self.set_viewport(g, size);
            self.draw();
        }
    }

    /// Crop (only when clipped) and destination, for a buffer of `buf` pixels.
    fn set_viewport(&self, g: Geom, buf: (i32, i32)) {
        let vis = g.visible;
        if vis == g.view {
            self.viewport.set_source(-1.0, -1.0, -1.0, -1.0);
        } else {
            let sx = buf.0 as f64 / g.view.width as f64;
            let sy = buf.1 as f64 / g.view.height as f64;
            self.viewport.set_source(
                (vis.x - g.view.x) as f64 * sx,
                (vis.y - g.view.y) as f64 * sy,
                vis.width as f64 * sx,
                vis.height as f64 * sy,
            );
        }
        self.viewport.set_destination(vis.width.round().max(1.0) as i32, vis.height.round().max(1.0) as i32);
    }

    fn draw(&mut self) {
        let t = Instant::now();
        let (w, h) = self.size;
        let mut fbo = OpenglFbo { fbo: 0, w, h, internal_format: 0 };
        let mut flip: i32 = 1;
        let mut params = [
            mpv::param(mpv::PARAM_OPENGL_FBO, &mut fbo as *mut _ as *mut c_void),
            mpv::param(mpv::PARAM_FLIP_Y, &mut flip as *mut _ as *mut c_void),
            mpv::end(),
        ];
        let rc = self.rc.as_ref().unwrap();
        if let Err(e) = unsafe { rc.render(&mut params) } {
            eprintln!("mpv render: {e}");
            return;
        }
        if let Err(e) = self.ctx.egl.swap_buffers(self.ctx.display, self.surface) {
            eprintln!("swap: {e}");
            return;
        }
        rc.report_swap();
        self.stats.frame_presented();
        self.stats.render_us.lock().unwrap().push(t.elapsed().as_micros() as u64);
    }
}
