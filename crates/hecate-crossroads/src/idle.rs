//! The Wayland idle inhibitor behind Inhibit's idle flag.
//!
//! One `zwp_idle_inhibitor_v1` on a bare `wl_surface` of Crossroads' own connection, held
//! while any portal inhibition asks for idle. hecate honours an inhibitor on any surface (the
//! shell's keep-awake works the same way), and ext-idle-notify respects it, so the shell's
//! idle service holds lock, screen-off and suspend off with no change on its side.
//!
//! One inhibitor rather than one per request: hecate keys inhibitors by surface, and a count
//! here is simpler than a surface per request. The connection lives on its own thread and
//! comes back after a compositor restart with the inhibitor it had.

use std::os::fd::AsRawFd;
use std::sync::mpsc;
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_compositor, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols::wp::idle_inhibit::zv1::client::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1};

/// Holds the inhibitor on or off.
#[derive(Clone)]
pub struct IdleHold {
    tx: Option<mpsc::Sender<bool>>,
}

impl IdleHold {
    /// Start the thread. Without `WAYLAND_DISPLAY` (tests, another compositor) it is a
    /// no-op that says so once.
    pub fn start() -> IdleHold {
        if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|d| d.is_empty()) {
            tracing::info!("idle: no WAYLAND_DISPLAY, Inhibit's idle flag does nothing");
            return IdleHold { tx: None };
        }
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("crossroads-idle".into())
            .spawn(move || run(rx));
        match spawned {
            Ok(_) => IdleHold { tx: Some(tx) },
            Err(e) => {
                tracing::warn!("idle: {e}");
                IdleHold { tx: None }
            }
        }
    }

    /// A hold that does nothing (tests).
    pub fn none() -> IdleHold {
        IdleHold { tx: None }
    }

    pub fn set(&self, on: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(on);
        }
    }
}

struct App;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut App,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

delegate_noop!(App: ignore wl_compositor::WlCompositor);
delegate_noop!(App: ignore wl_surface::WlSurface);
delegate_noop!(App: ignore zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1);
delegate_noop!(App: ignore zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1);

struct Wayland {
    conn: Connection,
    queue: EventQueue<App>,
    surface: wl_surface::WlSurface,
    manager: zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1,
    inhibitor: Option<zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1>,
}

impl Wayland {
    fn connect() -> Result<Wayland, String> {
        let conn = Connection::connect_to_env().map_err(|e| e.to_string())?;
        let (globals, queue) = registry_queue_init::<App>(&conn).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals
            .bind(&qh, 1..=4, ())
            .map_err(|e| format!("wl_compositor: {e}"))?;
        let manager: zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|e| format!("zwp_idle_inhibit_manager_v1: {e}"))?;
        let surface = compositor.create_surface(&qh, ());
        Ok(Wayland {
            conn,
            queue,
            surface,
            manager,
            inhibitor: None,
        })
    }

    fn set(&mut self, on: bool) -> Result<(), String> {
        match (on, self.inhibitor.take()) {
            (true, None) => {
                let qh = self.queue.handle();
                self.inhibitor = Some(self.manager.create_inhibitor(&self.surface, &qh, ()));
            }
            (false, Some(i)) => i.destroy(),
            (_, kept) => self.inhibitor = kept,
        }
        self.conn.flush().map_err(|e| e.to_string())
    }

    /// Read what the compositor sent (delete_id and errors) without blocking.
    fn pump(&mut self) -> Result<(), String> {
        if let Some(guard) = self.queue.prepare_read() {
            let fd = guard.connection_fd().as_raw_fd();
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd, no timeout.
            let ready = unsafe { libc::poll(&mut pfd, 1, 0) };
            if ready > 0 {
                guard.read().map_err(|e| e.to_string())?;
            }
        }
        self.queue.dispatch_pending(&mut App).map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn run(rx: mpsc::Receiver<bool>) {
    let mut wanted = false;
    loop {
        let mut wl = match Wayland::connect() {
            Ok(wl) => wl,
            Err(e) => {
                tracing::warn!("idle: {e}; retrying");
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(on) => wanted = on,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                continue;
            }
        };
        let mut result = wl.set(wanted);
        while result.is_ok() {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(on) => {
                    wanted = on;
                    while let Ok(on) = rx.try_recv() {
                        wanted = on;
                    }
                    tracing::debug!("idle: inhibitor {}", if wanted { "on" } else { "off" });
                    result = wl.set(wanted);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if result.is_ok() {
                result = wl.pump();
            }
        }
        if let Err(e) = result {
            tracing::warn!("idle: lost the compositor ({e}); reconnecting");
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
