//! A second Wayland client on an iced window's own connection (X0 finding 4): winit's
//! `wl_display` wrapped as a foreign display and its `wl_surface` as a foreign object, with an
//! event queue of our own. No winit or iced fork. Satchel's drag and drop module (F2a) and
//! the video subsurface both stand on this, so the rules live in one place:
//!
//! - get the raw pointers on iced's thread with [`raw_handles`] inside `iced::window::run`;
//! - one libwayland-client serves both (wayland-backend's `client_system`, linking the
//!   system's libwayland-client, which winit uses too);
//! - drop every object made here before the window closes: the surface pointer dies with it;
//! - when the compositor goes away, winit frees the connection by itself, before the app is
//!   dropped. What may still be around then asks a [`Pulse`] first, and if the connection is
//!   lost it leaves its objects alone for good.

use std::ffi::c_void;
use std::os::fd::{AsRawFd, OwnedFd};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_backend::sys::client::{Backend, ObjectId};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Proxy};

/// The raw `wl_display*` and `wl_surface*` of a window, as integers so they can cross
/// threads and go in messages. `None` off Wayland.
pub fn raw_handles<W: HasWindowHandle + HasDisplayHandle + ?Sized>(window: &W) -> Option<RawHandles> {
    let d = window.display_handle().ok()?.as_raw();
    let w = window.window_handle().ok()?.as_raw();
    match (d, w) {
        (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(w)) => Some(RawHandles {
            display: d.display.as_ptr() as usize,
            surface: w.surface.as_ptr() as usize,
        }),
        _ => None,
    }
}

/// A window's Wayland pointers (see [`raw_handles`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RawHandles {
    pub display: usize,
    pub surface: usize,
}

impl RawHandles {
    pub fn display_ptr(&self) -> *mut c_void {
        self.display as *mut c_void
    }
}

/// Tells whether the compositor is still at the other end. It has its own descriptor of the
/// connection's socket, so asking is safe after the connection has been freed.
///
/// It knows nothing of a window that closes in the ordinary way: the socket stays open for as
/// long as this does.
pub struct Pulse(OwnedFd);

impl Pulse {
    pub fn new(conn: &Connection) -> std::io::Result<Self> {
        Ok(Pulse(conn.backend().poll_fd().try_clone_to_owned()?))
    }

    pub fn lost(&self) -> bool {
        let mut p = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: 0,
            revents: 0,
        };
        // SAFETY: one valid pollfd, and the call doesn't wait.
        unsafe { libc::poll(&mut p, 1, 0) > 0 }
    }
}

/// The window's connection and surface as wayland-client objects.
pub struct ForeignWindow {
    pub conn: Connection,
    pub surface: WlSurface,
}

impl ForeignWindow {
    /// # Safety
    /// `h` must come from [`raw_handles`] of a window that is still open, and everything made
    /// from the result must be dropped before that window closes.
    pub unsafe fn new(h: RawHandles) -> Result<Self, crate::Error> {
        let backend = unsafe { Backend::from_foreign_display(h.display as *mut _) };
        let conn = Connection::from_backend(backend);
        let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), h.surface as *mut _) }
            .map_err(|e| crate::Error::Wayland(format!("window surface: {e}")))?;
        let surface = WlSurface::from_id(&conn, id)
            .map_err(|e| crate::Error::Wayland(format!("window surface: {e}")))?;
        Ok(ForeignWindow { conn, surface })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pulse_outlives_the_connection_and_knows_when_the_compositor_goes() {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let conn = Connection::from_socket(ours).unwrap();
        let pulse = Pulse::new(&conn).unwrap();
        assert!(!pulse.lost());
        // something to read is no loss
        std::io::Write::write_all(&mut &theirs, b"x").unwrap();
        assert!(!pulse.lost());
        drop(conn);
        assert!(!pulse.lost());
        drop(theirs);
        assert!(pulse.lost());
    }
}
