//! The Wayland idle inhibitor behind Inhibit's idle flag.
//!
//! One `zwp_idle_inhibitor_v1` on a bare `wl_surface` of Crossroads' own connection, held
//! while any portal inhibition asks for idle. hecate honours an inhibitor on any surface (the
//! shell's keep-awake works the same way), and ext-idle-notify respects it, so the shell's
//! idle service holds lock, screen-off and suspend off with no change on its side.
//!
//! One inhibitor rather than one per request: hecate keys inhibitors by surface, and a count
//! here is simpler than a surface per request. The thread that holds it connects when idle is
//! first held and disconnects when it is let go, so nothing here runs or wakes while nobody
//! holds idle. After a compositor restart the inhibitor comes back.

use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_compositor, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols::wp::idle_inhibit::zv1::client::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1};

/// Holds the inhibitor on or off. The thread ends with the last clone.
#[derive(Clone)]
pub struct IdleHold {
    /// One byte per change: 1 on, 0 off. A socket, so the thread can wait for it and for the
    /// compositor at once.
    tx: Option<Arc<UnixStream>>,
}

impl IdleHold {
    /// Start the thread. Without `WAYLAND_DISPLAY` (tests, another compositor) it is a
    /// no-op that says so once.
    pub fn start() -> IdleHold {
        if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|d| d.is_empty()) {
            tracing::info!("idle: no WAYLAND_DISPLAY, Inhibit's idle flag does nothing");
            return IdleHold { tx: None };
        }
        IdleHold::spawn(Wayland::connect).unwrap_or_else(|e| {
            tracing::warn!("idle: {e}");
            IdleHold { tx: None }
        })
    }

    fn spawn<H: Hold>(connect: impl Fn() -> Result<H, String> + Send + 'static) -> std::io::Result<IdleHold> {
        let (tx, rx) = UnixStream::pair()?;
        std::thread::Builder::new()
            .name("crossroads-idle".into())
            .spawn(move || run(rx, connect))?;
        Ok(IdleHold {
            tx: Some(Arc::new(tx)),
        })
    }

    /// A hold that does nothing (tests).
    pub fn none() -> IdleHold {
        IdleHold { tx: None }
    }

    pub fn set(&self, on: bool) {
        if let Some(tx) = &self.tx {
            let _ = (&**tx).write_all(&[u8::from(on)]);
        }
    }
}

/// An inhibitor that is on for as long as this lives.
trait Hold {
    /// Readable when the compositor said something, or went.
    fn fd(&self) -> std::os::fd::BorrowedFd<'_>;
    /// Take what the compositor said. An error: the inhibitor is gone.
    fn read(&mut self) -> Result<(), String>;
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

/// The connection with its inhibitor. Dropping it closes the connection, which ends the
/// inhibitor.
struct Wayland {
    conn: Connection,
    queue: EventQueue<App>,
    _surface: wl_surface::WlSurface,
    _inhibitor: zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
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
        let inhibitor = manager.create_inhibitor(&surface, &qh, ());
        conn.flush().map_err(|e| e.to_string())?;
        Ok(Wayland {
            conn,
            queue,
            _surface: surface,
            _inhibitor: inhibitor,
        })
    }
}

impl Hold for Wayland {
    fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.conn.as_fd()
    }

    /// Never blocks: called when the socket is readable, and the read itself doesn't wait.
    fn read(&mut self) -> Result<(), String> {
        if let Some(guard) = self.queue.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        self.queue.dispatch_pending(&mut App).map_err(|e| e.to_string())?;
        self.conn.flush().map_err(|e| e.to_string())
    }
}

/// How long until the compositor is tried again while idle is held and there is none.
const RETRY: Duration = Duration::from_secs(1);
const RETRY_MOST: Duration = Duration::from_secs(30);

fn run<H: Hold>(mut rx: UnixStream, connect: impl Fn() -> Result<H, String>) {
    let mut wanted = false;
    let mut hold: Option<H> = None;
    let mut retry = RETRY;
    loop {
        if !wanted {
            hold = None;
            retry = RETRY;
        } else if hold.is_none() {
            match connect() {
                Ok(h) => {
                    hold = Some(h);
                    retry = RETRY;
                }
                Err(e) => tracing::warn!("idle: {e}; again in {} s", retry.as_secs()),
            }
        }
        // Only an inhibitor that is wanted and can't be had is worth a timer.
        let timeout = (wanted && hold.is_none()).then_some(retry);
        let (changed, said) = wait(&rx, hold.as_ref().map(Hold::fd), timeout);
        if !changed && !said {
            retry = (retry * 2).min(RETRY_MOST);
        }
        if changed {
            let mut bytes = [0u8; 64];
            match rx.read(&mut bytes) {
                Ok(0) => return,
                Ok(n) => {
                    wanted = bytes[n - 1] != 0;
                    tracing::debug!("idle: inhibitor {}", if wanted { "on" } else { "off" });
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    tracing::warn!("idle: {e}");
                    return;
                }
            }
        }
        if said && let Some(Err(e)) = hold.as_mut().map(Hold::read) {
            tracing::warn!("idle: lost the compositor ({e})");
            hold = None;
            // A compositor on its way out may still take connections: not at once again.
            wait(&rx, None, Some(RETRY));
        }
    }
}

/// Block until `rx` or the compositor's socket has something to read (which of the two), or
/// `timeout` is over.
fn wait(
    rx: &UnixStream,
    compositor: Option<std::os::fd::BorrowedFd<'_>>,
    timeout: Option<Duration>,
) -> (bool, bool) {
    let pollfd = |fd: i32| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // poll skips a negative descriptor
    let mut fds = [
        pollfd(rx.as_raw_fd()),
        pollfd(compositor.map_or(-1, |fd| fd.as_raw_fd())),
    ];
    let ms = timeout.map_or(-1, |t| t.as_millis() as i32);
    loop {
        // SAFETY: two valid pollfds, and both descriptors outlive the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if n >= 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            break;
        }
    }
    (fds[0].revents != 0, fds[1].revents != 0)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::*;

    /// A compositor for the thread: every connection is reported, and ends when its other half
    /// is dropped.
    struct Fake {
        sock: UnixStream,
        gone: Sender<&'static str>,
    }

    impl Hold for Fake {
        fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
            self.sock.as_fd()
        }

        fn read(&mut self) -> Result<(), String> {
            match self.sock.read(&mut [0u8; 8]) {
                Ok(0) => Err("closed".into()),
                Ok(_) => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = self.gone.send("off");
        }
    }

    type Server = Arc<Mutex<Option<UnixStream>>>;

    fn fake() -> (IdleHold, Receiver<&'static str>, Server) {
        let (tx, news) = channel();
        let server = Server::default();
        let theirs = server.clone();
        let tx = Mutex::new(tx);
        let hold = IdleHold::spawn(move || {
            let (a, b) = UnixStream::pair().map_err(|e| e.to_string())?;
            *theirs.lock().unwrap() = Some(b);
            let gone = tx.lock().unwrap().clone();
            let _ = gone.send("on");
            Ok(Fake { sock: a, gone })
        })
        .unwrap();
        (hold, news, server)
    }

    fn next(news: &Receiver<&'static str>) -> Option<&'static str> {
        news.recv_timeout(Duration::from_secs(5)).ok()
    }

    #[test]
    fn it_connects_only_while_idle_is_held() {
        let (hold, news, _server) = fake();
        assert!(
            news.recv_timeout(Duration::from_millis(200)).is_err(),
            "no connection while nobody holds idle"
        );
        hold.set(true);
        assert_eq!(next(&news), Some("on"));
        hold.set(true);
        hold.set(false);
        assert_eq!(
            next(&news),
            Some("off"),
            "held once, however often it is asked for"
        );
        drop(hold);
        assert_eq!(
            news.recv_timeout(Duration::from_secs(5)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
            "the thread ends with the last handle"
        );
    }

    #[test]
    fn it_comes_back_after_the_compositor_restarts() {
        let (hold, news, server) = fake();
        hold.set(true);
        assert_eq!(next(&news), Some("on"));
        server.lock().unwrap().take();
        assert_eq!(next(&news), Some("off"));
        assert_eq!(next(&news), Some("on"), "held again");
    }
}
