//! Test source for the capture spike: a surface that commits a fresh full frame at a fixed rate
//! (default 60 Hz, from a timer, not frame callbacks), with the commit time drawn as a 64-cell
//! code in its top-left corner so a consumer can measure end-to-end latency.
//!
//! `p0-ticker [--layer] [--hz 60] [--app-id p0-ticker] [--size 1920x1080]`
//! `--layer`: a full-output layer surface (origin = output origin); else an xdg toplevel.

use std::os::fd::AsFd;
use std::time::Duration;

use p0_capture::{encode_ts, memfd, now_ns};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_registry, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

struct Buf {
    buffer: wl_buffer::WlBuffer,
    ptr: *mut u32,
    busy: bool,
}

struct App {
    configured: bool,
    width: i32,
    height: i32,
    bufs: Vec<Buf>,
    closed: bool,
    cb_ready: bool,
}

impl Dispatch<wl_callback::WlCallback, ()> for App {
    fn event(
        app: &mut Self,
        _: &wl_callback::WlCallback,
        ev: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = ev {
            app.cb_ready = true;
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(App: ignore wl_compositor::WlCompositor);
delegate_noop!(App: ignore wl_surface::WlSurface);
delegate_noop!(App: ignore wl_shm::WlShm);
delegate_noop!(App: ignore wl_shm_pool::WlShmPool);
delegate_noop!(App: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);

impl Dispatch<wl_buffer::WlBuffer, usize> for App {
    fn event(
        app: &mut Self,
        _: &wl_buffer::WlBuffer,
        ev: wl_buffer::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = ev
            && let Some(b) = app.bufs.get_mut(*idx)
        {
            b.busy = false;
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for App {
    fn event(
        _: &mut Self,
        wm: &xdg_wm_base::XdgWmBase,
        ev: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = ev {
            wm.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for App {
    fn event(
        app: &mut Self,
        s: &xdg_surface::XdgSurface,
        ev: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = ev {
            s.ack_configure(serial);
            app.configured = true;
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for App {
    fn event(
        app: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        ev: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            xdg_toplevel::Event::Configure { width, height, .. } if width > 0 && height > 0 => {
                app.width = width;
                app.height = height;
            }
            xdg_toplevel::Event::Close => app.closed = true,
            _ => (),
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for App {
    fn event(
        app: &mut Self,
        s: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        ev: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                s.ack_configure(serial);
                if width > 0 && height > 0 {
                    app.width = width as i32;
                    app.height = height as i32;
                }
                app.configured = true;
            }
            zwlr_layer_surface_v1::Event::Closed => app.closed = true,
            _ => (),
        }
    }
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let layer = args.iter().any(|a| a == "--layer");
    // Draw only after a frame callback, like real clients do (and at most at --hz).
    let callbacks = args.iter().any(|a| a == "--callbacks");
    let hz: f64 = arg(&args, "--hz").and_then(|v| v.parse().ok()).unwrap_or(60.0);
    let app_id = arg(&args, "--app-id").unwrap_or_else(|| "p0-ticker".into());
    let (w0, h0) = arg(&args, "--size")
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1920, 1080));

    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 4..=6, ())?;
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
    let surface = compositor.create_surface(&qh, ());
    let mut app = App {
        configured: false,
        width: w0,
        height: h0,
        bufs: Vec::new(),
        closed: false,
        cb_ready: true,
    };

    let _roles: Box<dyn std::any::Any> = if layer {
        let ls: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ())?;
        let s = ls.get_layer_surface(
            &surface,
            None,
            zwlr_layer_shell_v1::Layer::Bottom,
            "p0-ticker".into(),
            &qh,
            (),
        );
        use zwlr_layer_surface_v1::Anchor;
        s.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right | Anchor::Bottom);
        s.set_exclusive_zone(-1);
        s.set_size(0, 0);
        surface.commit();
        Box::new((ls, s))
    } else {
        let wm: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=6, ())?;
        let xs = wm.get_xdg_surface(&surface, &qh, ());
        let tl = xs.get_toplevel(&qh, ());
        tl.set_app_id(app_id.clone());
        tl.set_title(format!("{app_id} {hz} Hz"));
        surface.commit();
        Box::new((wm, xs, tl))
    };
    while !app.configured {
        queue.blocking_dispatch(&mut app)?;
    }

    let (w, h) = (app.width, app.height);
    let stride = w * 4;
    let size = (stride * h) as usize;
    let nbuf = 4;
    let fd = memfd("p0-ticker", size * nbuf)?;
    let pool = shm.create_pool(fd.as_fd(), (size * nbuf) as i32, &qh, ());
    // SAFETY: mapping the memfd we just sized, shared with the compositor.
    let base = unsafe {
        rustix::mm::mmap(
            std::ptr::null_mut(),
            size * nbuf,
            rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
            rustix::mm::MapFlags::SHARED,
            &fd,
            0,
        )?
    } as *mut u8;
    for i in 0..nbuf {
        let buffer = pool.create_buffer((size * i) as i32, w, h, stride, wl_shm::Format::Xrgb8888, &qh, i);
        // SAFETY: inside the mapping.
        let ptr = unsafe { base.add(size * i) } as *mut u32;
        app.bufs.push(Buf {
            buffer,
            ptr,
            busy: false,
        });
    }
    eprintln!(
        "p0-ticker: {w}x{h} at {hz} Hz ({})",
        if layer { "layer" } else { "toplevel" }
    );

    let tfd = rustix::time::timerfd_create(
        TimerfdClockId::Monotonic,
        TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK,
    )?;
    let period = Duration::from_secs_f64(1.0 / hz);
    let ts = |d: Duration| Timespec {
        tv_sec: d.as_secs() as _,
        tv_nsec: d.subsec_nanos() as _,
    };
    rustix::time::timerfd_settime(
        &tfd,
        TimerfdTimerFlags::empty(),
        &Itimerspec {
            it_interval: ts(period),
            it_value: ts(period),
        },
    )?;

    let (mut frame, mut skipped, mut throttled) = (0u64, 0u64, 0u64);
    let started = now_ns();
    let (mut last_log, mut last_frames) = (started, 0u64);
    while !app.closed {
        queue.flush()?;
        queue.dispatch_pending(&mut app)?;
        let guard = conn.prepare_read();
        let mut fds = [
            PollFd::new(&tfd, PollFlags::IN),
            PollFd::from_borrowed_fd(conn.as_fd(), PollFlags::IN),
        ];
        poll(&mut fds, None)?;
        let (timer, wl) = (
            fds[0].revents().contains(PollFlags::IN),
            fds[1].revents().contains(PollFlags::IN),
        );
        if wl {
            if let Some(g) = guard {
                let _ = g.read();
            }
        } else {
            drop(guard);
        }
        queue.dispatch_pending(&mut app)?;
        if !timer {
            continue;
        }
        let mut exp = [0u8; 8];
        let _ = rustix::io::read(&tfd, &mut exp);
        if callbacks && !app.cb_ready {
            throttled += 1;
            continue;
        }
        let Some(b) = app.bufs.iter_mut().find(|b| !b.busy) else {
            skipped += 1;
            continue;
        };
        // SAFETY: the buffer is released by the compositor, so we own its pixels.
        let px = unsafe { std::slice::from_raw_parts_mut(b.ptr, (w * h) as usize) };
        // Every pixel changes each frame: a colour wash plus a moving bar (worst case for damage).
        let shade = (frame % 200) as u32;
        let bar = ((frame * 16) % w as u64) as usize;
        for y in 0..h as usize {
            let row = &mut px[y * w as usize..(y + 1) * w as usize];
            let c =
                0xff00_0000 | ((shade + (y as u32 >> 3)) & 0xff) << 16 | (0x40 << 8) | (0x80 - (shade >> 1));
            row.fill(c);
            let end = (bar + 32).min(w as usize);
            row[bar..end].fill(0xffe0_c060);
        }
        encode_ts(px, w as usize, now_ns());
        surface.attach(Some(&b.buffer), 0, 0);
        surface.damage_buffer(0, 0, w, h);
        b.busy = true;
        if callbacks {
            surface.frame(&qh, ());
            app.cb_ready = false;
        }
        surface.commit();
        frame += 1;
        if now_ns() - last_log >= 5_000_000_000 {
            let secs = (now_ns() - started) as f64 / 1e9;
            eprintln!(
                "p0-ticker: {frame} frames in {secs:.1} s, {:.1} fps last 5 s, {skipped} skipped (no free buffer), {throttled} ticks waiting for a frame callback",
                (frame - last_frames) as f64 / ((now_ns() - last_log) as f64 / 1e9)
            );
            last_log = now_ns();
            last_frames = frame;
        }
    }
    Ok(())
}
