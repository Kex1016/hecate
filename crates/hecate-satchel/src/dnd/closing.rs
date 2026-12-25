//! The window closing under drag and drop: a small compositor in this process, a connection
//! that stands for winit's, and [`Wl`] on it. Once `Wl` is gone nothing may hold the
//! connection, because the next thing that happens is that it is freed.

use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use wayland_client::Proxy as _;
use wayland_server::protocol::{
    wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_region, wl_seat,
    wl_surface,
};
use wayland_server::{Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource};

use super::{Dropped, Line, URI_LIST, Wl};

/// The compositor: one seat, and files from another app on the clipboard.
struct Server {
    /// The pipes the client asked the clipboard's owner to write to.
    asked: Sender<OwnedFd>,
}

macro_rules! global {
    ($($t:ty),*) => {$(
        impl GlobalDispatch<$t, ()> for Server {
            fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, new: New<$t>, _: &(), init: &mut DataInit<'_, Self>) {
                init.init(new, ());
            }
        }
    )*};
}
global!(
    wl_compositor::WlCompositor,
    wl_seat::WlSeat,
    wl_data_device_manager::WlDataDeviceManager
);

macro_rules! silent {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for Server {
            fn request(_: &mut Self, _: &Client, _: &$t, _: <$t as Resource>::Request, _: &(), _: &DisplayHandle, _: &mut DataInit<'_, Self>) {}
        }
    )*};
}
silent!(
    wl_seat::WlSeat,
    wl_data_device::WlDataDevice,
    wl_data_source::WlDataSource,
    wl_region::WlRegion,
    wl_surface::WlSurface
);

impl Dispatch<wl_compositor::WlCompositor, ()> for Server {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &wl_compositor::WlCompositor,
        r: wl_compositor::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match r {
            wl_compositor::Request::CreateSurface { id } => drop(init.init(id, ())),
            wl_compositor::Request::CreateRegion { id } => drop(init.init(id, ())),
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for Server {
    fn request(
        _: &mut Self,
        client: &Client,
        _: &wl_data_device_manager::WlDataDeviceManager,
        r: wl_data_device_manager::Request,
        _: &(),
        dh: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match r {
            wl_data_device_manager::Request::CreateDataSource { id } => drop(init.init(id, ())),
            wl_data_device_manager::Request::GetDataDevice { id, .. } => {
                let device = init.init(id, ());
                let offer = client
                    .create_resource::<wl_data_offer::WlDataOffer, (), Server>(dh, device.version(), ())
                    .unwrap();
                device.data_offer(&offer);
                offer.offer(URI_LIST.into());
                device.selection(Some(&offer));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for Server {
    fn request(
        st: &mut Self,
        _: &Client,
        _: &wl_data_offer::WlDataOffer,
        r: wl_data_offer::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let wl_data_offer::Request::Receive { fd, .. } = r {
            let _ = st.asked.send(fd);
        }
    }
}

/// The window's own side of the connection, as winit has it.
struct Window {
    conn: wayland_client::Connection,
    surface: wayland_client::protocol::wl_surface::WlSurface,
    asked: Receiver<OwnedFd>,
    /// Dropped to end the compositor.
    server: Sender<()>,
}

struct App;
wayland_client::delegate_noop!(App: ignore wayland_client::protocol::wl_registry::WlRegistry);
wayland_client::delegate_noop!(App: wayland_client::protocol::wl_compositor::WlCompositor);
wayland_client::delegate_noop!(App: ignore wayland_client::protocol::wl_surface::WlSurface);

impl Window {
    fn open() -> Window {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (tx, asked) = channel();
        let (server, running) = channel::<()>();
        std::thread::spawn(move || {
            let mut display = Display::<Server>::new().unwrap();
            let mut dh = display.handle();
            // the compositor is the first global, so its name is 1
            dh.create_global::<Server, wl_compositor::WlCompositor, ()>(4, ());
            dh.create_global::<Server, wl_seat::WlSeat, ()>(7, ());
            dh.create_global::<Server, wl_data_device_manager::WlDataDeviceManager, ()>(3, ());
            dh.insert_client(theirs, Arc::new(())).unwrap();
            let mut server = Server { asked: tx };
            while let Err(TryRecvError::Empty) = running.try_recv() {
                let _ = display.dispatch_clients(&mut server);
                let _ = display.flush_clients();
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let conn = wayland_client::Connection::from_socket(ours).unwrap();
        let mut queue = conn.new_event_queue::<App>();
        let qh = queue.handle();
        let registry = conn.display().get_registry(&qh, ());
        queue.roundtrip(&mut App).unwrap();
        let compositor: wayland_client::protocol::wl_compositor::WlCompositor = registry.bind(1, 4, &qh, ());
        let surface = compositor.create_surface(&qh, ());
        queue.roundtrip(&mut App).unwrap();
        Window {
            conn,
            surface,
            asked,
            server,
        }
    }

    /// Satchel's drag and drop on this window, once it has seen the clipboard.
    fn wl(&self) -> Wl {
        let h = hecate_mpv::RawHandles {
            display: self.conn.backend().display_ptr() as usize,
            surface: self.surface.id().as_ptr() as usize,
        };
        // SAFETY: every test drops it before the window.
        let wl = unsafe { Wl::start(h) }.unwrap();
        let t = Instant::now();
        while wl.offered().is_empty() {
            assert!(t.elapsed() < Duration::from_secs(10), "no clipboard");
            std::thread::sleep(Duration::from_millis(1));
        }
        wl
    }
}

/// Drops `wl` and says whether anything still holds the connection it was using.
fn held_after_drop(wl: Wl) -> bool {
    let weak = wl.conn.backend().downgrade();
    drop(wl);
    weak.upgrade().is_some()
}

#[test]
fn nothing_holds_the_connection_once_drag_and_drop_is_dropped() {
    let window = Window::open();
    let wl = window.wl();
    let t = Instant::now();
    assert!(!held_after_drop(wl), "the thread still reads the connection");
    assert!(
        t.elapsed() < super::STOP_WAIT,
        "it stops when asked, not by the time limit"
    );
    drop(window);
}

#[test]
fn a_paste_still_waiting_lets_the_window_close() {
    let window = Window::open();
    let wl = window.wl();
    wl.paste();
    // the clipboard's owner has been asked and doesn't answer
    let fd = window.asked.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!held_after_drop(wl), "the paste still holds the connection");
    drop(window);
    // the answer comes after the window is gone, and its reader is still there to take it
    std::fs::File::from(fd).write_all(b"file:///tmp/a\r\n").unwrap();
}

#[test]
fn a_drop_nobody_answered_lets_the_window_close() {
    let window = Window::open();
    let wl = window.wl();
    let dropped = |line: &Line| Dropped {
        offer: wl.selection().unwrap(),
        line: line.clone(),
    };
    let (kept, answered) = (dropped(&wl.line), dropped(&wl.line));
    assert!(
        !held_after_drop(wl),
        "the dropped files still hold the connection"
    );
    drop(window);
    answered.finish(Some(super::Action::Copy));
    drop(kept);
}

/// When the compositor goes away (a logout), winit closes the connection before the app and
/// its [`Wl`] are dropped.
#[test]
fn a_lost_compositor_lets_drag_and_drop_come_after_the_window() {
    let window = Window::open();
    let wl = window.wl();
    let Window {
        conn,
        surface,
        server,
        ..
    } = window;
    drop(server);
    assert_eq!(
        wl.ended.recv_timeout(Duration::from_secs(10)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
        "the thread ends by itself"
    );
    // files dropped on the window, still waiting for an answer
    let dropped = || Dropped {
        offer: wl.selection().unwrap(),
        line: wl.line.clone(),
    };
    let (kept, answered) = (dropped(), dropped());
    drop((surface, conn));
    answered.finish(Some(super::Action::Copy));
    drop(kept);
    assert!(
        held_after_drop(wl),
        "a connection that is freed already isn't let go of again"
    );
}
