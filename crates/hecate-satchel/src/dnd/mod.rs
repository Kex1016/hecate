//! Drag and drop and the file clipboard, by route (b) (decided 2026-12-12): a second Wayland
//! client on winit's own connection, with `hecate_mpv::wl::ForeignWindow` (the glue shared
//! with the video subsurface, X0 finding 4), an event queue on its own thread, our own
//! `wl_seat` pointer and keyboard for the serials, and the data device.
//!
//! The rules X0 found, kept here:
//!
//! 1. Satchel never deletes anything because of a drag it started: a target that takes a
//!    move moves the files itself, and a GTK3 "ask" drop reports `cancelled` even when the
//!    copy happened. The source only refreshes its folder.
//! 2. A drop's offer is finished only with copy or move: an "ask" drop keeps its offer until
//!    the drop menu is answered, then `set_actions(chosen, chosen)` + `finish`; a cancelled
//!    menu destroys it unfinished. Every offer is destroyed once it is done with.
//! 3. `set_selection` quotes the newest input serial: the copy goes through a `wl_display.sync`
//!    on our queue, so the key event that asked for it has been seen when it is sent.
//!
//! 4. The connection is the window's: libwayland frees it when the window closes, and whatever
//!    still uses it then crashes. So only [`Wl`] and its thread keep it, dropping `Wl` stops
//!    the thread and waits for it, and everything that may outlive `Wl` (a paste still waiting
//!    for its source, a dropped offer) goes through a [`Line`], which is cut first.
//!
//! Outgoing drags offer copy and ask, and move only while Shift is held (Firefox takes a
//! drag with "move" when it may, and would ask the source to delete).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use hecate_mpv::wl::{ForeignWindow, RawHandles};
use hecate_satchel::core::clipboard::{self, ClipFiles, ClipOp};
use wayland_client::backend::WaylandError;
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
    wl_data_source, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, event_created_child};

use wl_data_device_manager::DndAction;

use crate::ui::Event;
use crate::ui::bus::{self, Take};
use crate::ui::icons::{self, Icon};
use haiiro_iced::iced::Color;
use haiiro_iced::tokens::Ink;

const URI_LIST: &str = "text/uri-list";

/// What the drop's source and the compositor settled on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Move,
    Ask,
    None,
}

impl Action {
    fn of(a: DndAction) -> Action {
        if a.contains(DndAction::Move) {
            Action::Move
        } else if a.contains(DndAction::Copy) {
            Action::Copy
        } else if a.contains(DndAction::Ask) {
            Action::Ask
        } else {
            Action::None
        }
    }

    fn dnd(self) -> DndAction {
        match self {
            Action::Copy => DndAction::Copy,
            Action::Move => DndAction::Move,
            Action::Ask => DndAction::Ask,
            Action::None => DndAction::empty(),
        }
    }
}

/// The connection, for those who may still be around when the window closes. [`Wl`] cuts it
/// when it stops; after that nothing reaches Wayland through it.
#[derive(Clone)]
struct Line(Arc<Mutex<Option<Connection>>>);

impl Line {
    fn new(conn: Connection) -> Self {
        Line(Arc::new(Mutex::new(Some(conn))))
    }

    /// Sends the requests `f` makes. `None`, without calling `f`, once the line is cut. Keep
    /// `f` short: `cut` waits for it.
    fn send<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        let conn = self.0.lock().unwrap();
        let conn = conn.as_ref()?;
        let r = f();
        let _ = conn.flush();
        Some(r)
    }

    fn cut(&self) {
        self.0.lock().unwrap().take();
    }
}

/// A dropped offer, kept until the app knows what to do with it.
pub struct Dropped {
    offer: wl_data_offer::WlDataOffer,
    line: Line,
}

impl Dropped {
    /// Says what was done and lets the offer go. `None`: the drop was cancelled.
    pub fn finish(self, done: Option<Action>) {
        self.line.send(|| {
            if let Some(a @ (Action::Copy | Action::Move)) = done
                && self.offer.version() >= 3
            {
                self.offer.set_actions(a.dnd(), a.dnd());
                self.offer.finish();
            }
            self.offer.destroy();
        });
    }
}

impl Drop for Dropped {
    fn drop(&mut self) {
        // A Dropped that was never finished still lets go.
        if self.offer.is_alive() {
            self.line.send(|| self.offer.destroy());
        }
    }
}

/// What the Wayland thread tells the app.
#[derive(Clone, Debug)]
pub enum WlEvent {
    Ready,
    Failed(String),
    /// A drag from anyone (us included) entered the window, with what it offers.
    Enter {
        x: f64,
        y: f64,
        files: bool,
    },
    Motion {
        x: f64,
        y: f64,
    },
    Leave,
    /// Files dropped on us, with the action the compositor settled on.
    Drop {
        paths: Vec<PathBuf>,
        action: Action,
        x: f64,
        y: f64,
        offer: Take<Dropped>,
    },
    /// Our drag ended: taken with this action, or cancelled.
    DragDone {
        action: Option<Action>,
    },
    /// Another app took the clipboard from our copy or cut.
    ClipboardLost,
    /// What the clipboard offers now.
    Selection {
        mimes: Vec<String>,
    },
    /// The clipboard's files, read for a paste.
    Pasted(Option<ClipFiles>),
    /// One type of the clipboard, read for "paste as file".
    Data {
        mime: String,
        bytes: Vec<u8>,
    },
}

#[derive(Default)]
struct Offer {
    mimes: Vec<String>,
    action: Option<DndAction>,
}

#[derive(Clone)]
enum Payload {
    Drag(Vec<PathBuf>),
    Clip(ClipFiles),
}

impl Payload {
    fn bytes(&self, mime: &str) -> Option<Vec<u8>> {
        match self {
            Payload::Clip(c) => c.encode(mime),
            Payload::Drag(paths) => ClipFiles::new(ClipOp::Copy, paths.clone()).encode(mime),
        }
    }
}

#[derive(Default)]
struct Shared {
    press_serial: u32,
    input_serial: u32,
    device: Option<wl_data_device::WlDataDevice>,
    ddm: Option<wl_data_device_manager::WlDataDeviceManager>,
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    sources: Vec<(wl_data_source::WlDataSource, Payload)>,
    /// Clipboard sources waiting for their sync (finding 3), by request.
    pending_selection: HashMap<u64, wl_data_source::WlDataSource>,
    next_request: u64,
    icon: Option<(wl_surface::WlSurface, wl_buffer::WlBuffer)>,
    selection: Option<wl_data_offer::WlDataOffer>,
    selection_mimes: Vec<String>,
    drag_action: Option<DndAction>,
}

struct State {
    seat: Option<wl_seat::WlSeat>,
    ddm: Option<wl_data_device_manager::WlDataDeviceManager>,
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    press_serial: u32,
    input_serial: u32,
    offers: Vec<(wl_data_offer::WlDataOffer, Offer)>,
    dnd_offer: Option<wl_data_offer::WlDataOffer>,
    dnd_pos: (f64, f64),
    selection: Option<wl_data_offer::WlDataOffer>,
    shared: Arc<Mutex<Shared>>,
    line: Line,
}

/// The handle the app keeps. Requests go out from the UI thread (proxies are thread-safe);
/// events come back on the bus as [`Event::Wl`]. Dropping it stops the thread and lets go of
/// the window's connection, so it has to go before the window does. Only when the compositor
/// has gone away may it come after.
pub struct Wl {
    conn: Connection,
    qh: QueueHandle<State>,
    origin: wl_surface::WlSurface,
    shared: Arc<Mutex<Shared>>,
    line: Line,
    /// A byte in here wakes the thread and ends it.
    stop: OwnedFd,
    /// Closes when the thread has let go of the connection.
    ended: mpsc::Receiver<()>,
}

/// How long closing the window waits for the thread. It answers at once unless something else
/// holds up reading the connection.
const STOP_WAIT: Duration = Duration::from_secs(2);

impl Drop for Wl {
    fn drop(&mut self) {
        self.line.cut();
        if let Err(e) = rustix::io::write(&self.stop, &[1]) {
            tracing::debug!("the drag and drop thread has ended already: {e}");
        }
        if let Err(mpsc::RecvTimeoutError::Timeout) = self.ended.recv_timeout(STOP_WAIT) {
            tracing::warn!("the drag and drop thread is still busy; closing without it");
        }
    }
}

/// Reads and dispatches the queue until `stop` has something to read. Not
/// `blocking_dispatch`: nothing but the compositor can wake that.
fn listen(
    queue: &mut EventQueue<State>,
    state: &mut State,
    stop: &OwnedFd,
) -> Result<(), wayland_client::DispatchError> {
    loop {
        queue.dispatch_pending(state)?;
        state.share();
        queue.flush()?;
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let watch = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut fds = [watch(guard.connection_fd().as_raw_fd()), watch(stop.as_raw_fd())];
        // SAFETY: two valid pollfds for the call's duration.
        while unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(WaylandError::Io(e).into());
            }
        }
        if fds[1].revents != 0 {
            return Ok(());
        }
        match guard.read() {
            Ok(_) => {}
            // Another reader of the connection was faster.
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
    }
}

fn send(e: WlEvent) {
    bus::send(Event::Wl(e));
}

impl Wl {
    /// # Safety
    /// `h` must be the live window's handles, and the result dropped before it closes.
    pub unsafe fn start(h: RawHandles) -> Result<Wl, String> {
        let fw = unsafe { ForeignWindow::new(h) }.map_err(|e| e.to_string())?;
        let conn = fw.conn;
        let origin = fw.surface;
        let mut queue: EventQueue<State> = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let shared = Arc::new(Mutex::new(Shared::default()));
        let line = Line::new(conn.clone());
        let mut state = State {
            seat: None,
            ddm: None,
            compositor: None,
            shm: None,
            pointer: None,
            keyboard: None,
            press_serial: 0,
            input_serial: 0,
            offers: Vec::new(),
            dnd_offer: None,
            dnd_pos: (0., 0.),
            selection: None,
            shared: shared.clone(),
            line: line.clone(),
        };
        queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
        queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
        let (Some(ddm), Some(seat)) = (state.ddm.clone(), state.seat.clone()) else {
            return Err("the compositor has no data device manager or seat".into());
        };
        let device = ddm.get_data_device(&seat, &qh, ());
        {
            let mut s = shared.lock().unwrap();
            s.device = Some(device);
            s.ddm = Some(ddm);
            s.compositor = state.compositor.clone();
            s.shm = state.shm.clone();
        }
        let (stopped, stop) =
            rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).map_err(|e| e.to_string())?;
        let (end, ended) = mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("satchel-wl".into())
            .spawn(move || {
                send(WlEvent::Ready);
                let done = listen(&mut queue, &mut state, &stopped);
                match &done {
                    // The queue holds the connection: gone before `end` says so.
                    Ok(()) => drop(queue),
                    // The compositor is gone, and winit gives up as well: it frees the
                    // connection first and the app, with `Wl` in it, after that. So this
                    // hold stays for good, and dropping `Wl` leaves the connection alone.
                    Err(_) => {
                        state.line.cut();
                        std::mem::forget(queue);
                    }
                }
                drop(state);
                drop(end);
                if let Err(e) = done {
                    send(WlEvent::Failed(format!("wayland: {e}")));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Wl {
            conn,
            qh,
            origin,
            shared,
            line,
            stop,
            ended,
        })
    }

    fn source(&self, payload: Payload) -> Option<wl_data_source::WlDataSource> {
        let mut s = self.shared.lock().unwrap();
        let src = s.ddm.as_ref()?.create_data_source(&self.qh, ());
        let offers: &[&str] = match payload {
            Payload::Clip(_) => clipboard::OFFER,
            Payload::Drag(_) => &[URI_LIST, "text/plain;charset=utf-8", "text/plain"],
        };
        for m in offers {
            src.offer((*m).into());
        }
        s.sources.push((src.clone(), payload));
        Some(src)
    }

    /// Starts a drag of `paths` from the window, while the button that started it is held.
    /// `icons` are the dragged files' icons, front first (up to three are drawn).
    pub fn start_drag(&self, paths: Vec<PathBuf>, icons: &[Icon], allow_move: bool) {
        let n = paths.len();
        let Some(src) = self.source(Payload::Drag(paths)) else {
            return;
        };
        let mut actions = DndAction::Copy | DndAction::Ask;
        if allow_move {
            actions |= DndAction::Move;
        }
        src.set_actions(actions);
        let icon = self.icon(n, icons);
        let mut s = self.shared.lock().unwrap();
        s.drag_action = None;
        let serial = s.press_serial;
        tracing::debug!(
            "drag of {n} file(s) from press serial {serial} (move allowed: {allow_move}, data device: {})",
            s.device.is_some()
        );
        if let Some(dev) = &s.device {
            dev.start_drag(Some(&src), &self.origin, icon.as_ref(), serial);
        }
        drop(s);
        let _ = self.conn.flush();
    }

    /// The drag icon ([`drag_picture`]) as a surface.
    fn icon(&self, n: usize, icons: &[Icon]) -> Option<wl_surface::WlSurface> {
        let s = self.shared.lock().unwrap();
        let (compositor, shm) = (s.compositor.clone()?, s.shm.clone()?);
        drop(s);
        let (w, h) = (DRAG_W as i32, DRAG_H as i32);
        let stride = w * 4;
        let size = (stride * h) as usize;
        let fd = rustix::fs::memfd_create("satchel-icon", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        let px = drag_picture(n, icons);
        let mut f = std::fs::File::from(fd);
        f.write_all(&px).ok()?;
        let pool = shm.create_pool(f.as_fd(), size as i32, &self.qh, ());
        let buf = pool.create_buffer(0, w, h, stride, wl_shm::Format::Argb8888, &self.qh, ());
        pool.destroy();
        let surf = compositor.create_surface(&self.qh, ());
        surf.attach(Some(&buf), 0, 0);
        surf.damage_buffer(0, 0, w, h);
        surf.commit();
        if let Some((old, oldbuf)) = self.shared.lock().unwrap().icon.replace((surf.clone(), buf)) {
            old.destroy();
            oldbuf.destroy();
        }
        Some(surf)
    }

    /// Puts files on the clipboard (copy or cut) in every format file managers read. The
    /// selection is set from the Wayland thread after a sync (finding 3).
    pub fn copy(&self, files: ClipFiles) {
        let Some(src) = self.source(Payload::Clip(files)) else {
            return;
        };
        let id = {
            let mut s = self.shared.lock().unwrap();
            s.next_request += 1;
            let id = s.next_request;
            s.pending_selection.insert(id, src);
            id
        };
        self.conn.display().sync(&self.qh, id);
        let _ = self.conn.flush();
    }

    /// What the clipboard offers now.
    pub fn offered(&self) -> Vec<String> {
        self.shared.lock().unwrap().selection_mimes.clone()
    }

    /// Reads the clipboard's files on a worker; answers with [`WlEvent::Pasted`].
    pub fn paste(&self) {
        let (offered, offer, line) = (self.offered(), self.selection(), self.line.clone());
        std::thread::spawn(move || {
            let read = |mime: &str| read_offer(&line, offer.as_ref()?, mime);
            send(WlEvent::Pasted(ClipFiles::decode(&offered, read)));
        });
    }

    /// Reads one type of the clipboard on a worker; answers with [`WlEvent::Data`].
    pub fn read(&self, mime: String) {
        let Some(offer) = self.selection() else {
            return;
        };
        let line = self.line.clone();
        std::thread::spawn(move || {
            if let Some(bytes) = read_offer(&line, &offer, &mime) {
                send(WlEvent::Data { mime, bytes });
            }
        });
    }

    fn selection(&self) -> Option<wl_data_offer::WlDataOffer> {
        self.shared.lock().unwrap().selection.clone()
    }
}

const DRAG_W: usize = 64;
const DRAG_H: usize = 64;

/// 3x5 digits for the count badge.
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// Premultiplied ARGB8888 bytes (B G R A, little endian) of an opaque colour.
fn bgra(c: Color) -> [u8; 4] {
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    [b(c.b), b(c.g), b(c.r), 0xff]
}

/// The drag icon, 64x64: a card per file (up to three, stacked), the front file's own icon on
/// it at twice its size, and the number of files in a badge when there is more than one.
pub fn drag_picture(n: usize, icons: &[Icon]) -> Vec<u8> {
    let mut px = vec![0u8; DRAG_W * DRAG_H * 4];
    let mut put = |x: usize, y: usize, c: [u8; 4]| {
        if x < DRAG_W && y < DRAG_H {
            let i = (y * DRAG_W + x) * 4;
            px[i..i + 4].copy_from_slice(&c);
        }
    };
    let edge = bgra(Ink::Gold.color());
    let fill = bgra(Ink::Surface.color());
    let cards = n.clamp(1, 3);
    let (cw, ch, step) = (44usize, 50usize, 6usize);
    // back to front: the front card is the first file
    for k in (0..cards).rev() {
        let o = (cards - 1 - k) * step;
        let (x0, y0) = (o, o / 2);
        for y in y0..y0 + ch {
            for x in x0..x0 + cw {
                let on_edge = x == x0 || x == x0 + cw - 1 || y == y0 || y == y0 + ch - 1;
                put(x, y, if on_edge { edge } else { fill });
            }
        }
        let icon = icons.get(k).copied().unwrap_or(Icon::Unknown);
        let art = icons::pixels(icon);
        let scale = 2;
        let (ix, iy) = (x0 + (cw - 16 * scale) / 2, y0 + (ch - 16 * scale) / 2);
        for (ay, row) in art.iter().enumerate() {
            for (ax, c) in row.iter().enumerate() {
                if let Some(c) = c {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            put(ix + ax * scale + dx, iy + ay * scale + dy, bgra(*c));
                        }
                    }
                }
            }
        }
    }
    if n > 1 {
        let digits: Vec<usize> = if n > 99 {
            vec![9, 9]
        } else {
            n.to_string().bytes().map(|b| (b - b'0') as usize).collect()
        };
        let plus = n > 99;
        // each digit 3x5 at 2x with a 2px gap, 3px padding
        let tw = digits.len() * 6 + (digits.len() - 1) * 2 + if plus { 8 } else { 0 };
        let (bw, bh) = (tw + 6, 16usize);
        let (bx, by) = (DRAG_W - bw, DRAG_H - bh);
        let badge = bgra(Ink::Love.color());
        let ink = bgra(Ink::Base.color());
        for y in by..by + bh {
            for x in bx..bx + bw {
                put(x, y, badge);
            }
        }
        let mut x = bx + 3;
        for d in digits {
            for (r, bits) in DIGITS[d].iter().enumerate() {
                for c in 0..3 {
                    if bits & (0b100 >> c) != 0 {
                        for dy in 0..2 {
                            for dx in 0..2 {
                                put(x + c * 2 + dx, by + 3 + r * 2 + dy, ink);
                            }
                        }
                    }
                }
            }
            x += 8;
        }
        if plus {
            for i in 0..6 {
                put(x + i, by + 7, ink);
                put(x + i, by + 8, ink);
                put(x + 2, by + 5 + i, ink);
                put(x + 3, by + 5 + i, ink);
            }
        }
    }
    px
}

fn read_offer(line: &Line, offer: &wl_data_offer::WlDataOffer, mime: &str) -> Option<Vec<u8>> {
    let (r, w) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).ok()?;
    line.send(|| offer.receive(mime.into(), w.as_fd()))?;
    drop(w);
    let got = read_pipe(std::fs::File::from(r), READ_IDLE, 64 << 20);
    if got.is_none() {
        bus::send(Event::Notice(
            "the app holding the clipboard or the drag didn't answer".into(),
            true,
        ));
    }
    got
}

/// How long a source may stay silent before a paste or drop gives up on it.
const READ_IDLE: Duration = Duration::from_secs(5);

/// Reads until the writer closes its end, at most `cap` bytes. `None` when it stays silent for
/// `idle` (a hung app keeps the pipe open without writing).
fn read_pipe(mut f: std::fs::File, idle: Duration, cap: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let mut p = libc::pollfd {
            fd: f.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd for the call's duration.
        let n = unsafe { libc::poll(&mut p, 1, idle.as_millis() as libc::c_int) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return None;
        }
        if n == 0 {
            return None;
        }
        match f.read(&mut buf) {
            Ok(0) => return Some(out),
            Ok(k) => {
                out.extend_from_slice(&buf[..k.min(cap - out.len())]);
                if out.len() >= cap {
                    return Some(out);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        st: &mut Self,
        reg: &wl_registry::WlRegistry,
        ev: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = ev
        {
            match interface.as_str() {
                "wl_seat" if st.seat.is_none() => st.seat = Some(reg.bind(name, version.min(7), qh, ())),
                "wl_data_device_manager" => st.ddm = Some(reg.bind(name, version.min(3), qh, ())),
                "wl_compositor" => st.compositor = Some(reg.bind(name, version.min(4), qh, ())),
                "wl_shm" => st.shm = Some(reg.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        st: &mut Self,
        seat: &wl_seat::WlSeat,
        ev: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = ev
        {
            // A capability that goes away (the only mouse unplugged) leaves the old object
            // inert: release it, so a new one is made when it comes back.
            if c.contains(wl_seat::Capability::Pointer) {
                if st.pointer.is_none() {
                    st.pointer = Some(seat.get_pointer(qh, ()));
                }
            } else if let Some(p) = st.pointer.take()
                && p.version() >= 3
            {
                p.release();
            }
            if c.contains(wl_seat::Capability::Keyboard) {
                if st.keyboard.is_none() {
                    st.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            } else if let Some(k) = st.keyboard.take()
                && k.version() >= 3
            {
                k.release();
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        st: &mut Self,
        _: &wl_pointer::WlPointer,
        ev: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            wl_pointer::Event::Button {
                serial,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => {
                st.press_serial = serial;
                st.input_serial = serial;
                st.shared.lock().unwrap().press_serial = serial;
            }
            wl_pointer::Event::Button { serial, .. } | wl_pointer::Event::Enter { serial, .. } => {
                st.input_serial = serial
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        st: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        ev: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            wl_keyboard::Event::Key { serial, .. } | wl_keyboard::Event::Enter { serial, .. } => {
                st.input_serial = serial
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, u64> for State {
    fn event(
        st: &mut Self,
        _: &wl_callback::WlCallback,
        ev: wl_callback::Event,
        id: &u64,
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = ev {
            let mut s = st.shared.lock().unwrap();
            if let (Some(src), Some(dev)) = (s.pending_selection.remove(id), s.device.clone()) {
                dev.set_selection(Some(&src), st.input_serial);
            }
            drop(s);
            let _ = conn.flush();
        }
    }
}

impl State {
    fn forget_offer(&mut self, offer: &wl_data_offer::WlDataOffer) {
        self.offers.retain(|(p, _)| p != offer);
    }

    /// Puts what the app reads where it reads it.
    fn share(&self) {
        let mut s = self.shared.lock().unwrap();
        s.press_serial = self.press_serial;
        s.input_serial = self.input_serial;
        s.selection = self.selection.clone();
        s.selection_mimes = self
            .selection
            .as_ref()
            .and_then(|o| self.offers.iter().find(|(p, _)| p == o))
            .map(|(_, o)| o.mimes.clone())
            .unwrap_or_default();
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(
        st: &mut Self,
        _: &wl_data_device::WlDataDevice,
        ev: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_device::Event as E;
        match ev {
            E::DataOffer { id } => st.offers.push((id, Offer::default())),
            E::Enter { serial, x, y, id, .. } => {
                st.dnd_offer = id.clone();
                st.dnd_pos = (x, y);
                let files = id
                    .as_ref()
                    .and_then(|o| st.offers.iter().find(|(p, _)| p == o))
                    .is_some_and(|(_, o)| o.mimes.iter().any(|m| m == URI_LIST));
                if let Some(o) = &id {
                    if files {
                        o.accept(serial, Some(URI_LIST.into()));
                        if o.version() >= 3 {
                            // A plain drop asks (the drop menu); Ctrl copies, Shift moves.
                            o.set_actions(DndAction::Copy | DndAction::Move | DndAction::Ask, DndAction::Ask);
                        }
                    } else {
                        o.accept(serial, None);
                    }
                }
                send(WlEvent::Enter { x, y, files });
            }
            E::Motion { x, y, .. } => {
                st.dnd_pos = (x, y);
                send(WlEvent::Motion { x, y });
            }
            E::Leave => {
                if let Some(o) = st.dnd_offer.take() {
                    st.forget_offer(&o);
                    o.destroy();
                }
                send(WlEvent::Leave);
            }
            E::Drop => {
                let Some(offer) = st.dnd_offer.take() else {
                    return;
                };
                let action = st
                    .offers
                    .iter()
                    .find(|(p, _)| *p == offer)
                    .and_then(|(_, o)| o.action)
                    .map(Action::of)
                    .unwrap_or(Action::Copy);
                st.forget_offer(&offer);
                let (x, y) = st.dnd_pos;
                let line = st.line.clone();
                // Read off this thread: the source may be us, answering on this queue.
                std::thread::spawn(move || {
                    let bytes = read_offer(&line, &offer, URI_LIST).unwrap_or_default();
                    let paths = clipboard::parse_uri_list(&bytes);
                    send(WlEvent::Drop {
                        paths,
                        action,
                        x,
                        y,
                        offer: Take::new(Dropped { offer, line }),
                    });
                });
            }
            E::Selection { id } => {
                if let Some(old) = st.selection.take()
                    && Some(&old) != id.as_ref()
                {
                    st.forget_offer(&old);
                    old.destroy();
                }
                let mimes = id
                    .as_ref()
                    .and_then(|o| st.offers.iter().find(|(p, _)| p == o))
                    .map(|(_, o)| o.mimes.clone())
                    .unwrap_or_default();
                st.selection = id;
                send(WlEvent::Selection { mimes });
            }
            _ => {}
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for State {
    fn event(
        st: &mut Self,
        offer: &wl_data_offer::WlDataOffer,
        ev: wl_data_offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some((_, o)) = st.offers.iter_mut().find(|(p, _)| p == offer) else {
            return;
        };
        match ev {
            wl_data_offer::Event::Offer { mime_type } => o.mimes.push(mime_type),
            wl_data_offer::Event::Action {
                dnd_action: WEnum::Value(a),
            } => o.action = Some(a),
            _ => {}
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for State {
    fn event(
        st: &mut Self,
        src: &wl_data_source::WlDataSource,
        ev: wl_data_source::Event,
        _: &(),
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_data_source::Event as E;
        let payload = st
            .shared
            .lock()
            .unwrap()
            .sources
            .iter()
            .find(|(s, _)| s == src)
            .map(|(_, p)| p.clone());
        let forget = || {
            src.destroy();
            st.shared.lock().unwrap().sources.retain(|(s, _)| s != src);
            let _ = conn.flush();
        };
        if matches!(payload, Some(Payload::Drag(_))) {
            // what the target and the compositor said, for "the drop did nothing" reports
            tracing::debug!("drag source: {ev:?}");
        }
        match ev {
            E::Send { mime_type, fd } => {
                if let Some(bytes) = payload.and_then(|p| p.bytes(&mime_type)) {
                    std::thread::spawn(move || {
                        let _ = std::fs::File::from(fd).write_all(&bytes);
                    });
                }
            }
            E::Action {
                dnd_action: WEnum::Value(a),
            } => st.shared.lock().unwrap().drag_action = Some(a),
            E::DndFinished => {
                let a = st.shared.lock().unwrap().drag_action.take();
                send(WlEvent::DragDone {
                    action: a.map(Action::of),
                });
                forget();
            }
            E::Cancelled => {
                // Our own newer copy replaces an older one: that isn't losing the clipboard.
                let newer_ours = {
                    let s = st.shared.lock().unwrap();
                    s.sources
                        .iter()
                        .any(|(o, p)| o != src && matches!(p, Payload::Clip(_)))
                        || !s.pending_selection.is_empty()
                };
                match payload {
                    Some(Payload::Clip(_)) if newer_ours => {}
                    Some(Payload::Clip(_)) => send(WlEvent::ClipboardLost),
                    _ => send(WlEvent::DragDone { action: None }),
                }
                forget();
            }
            _ => {}
        }
    }
}

macro_rules! ignore {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
ignore!(
    wl_data_device_manager::WlDataDeviceManager,
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    wl_surface::WlSurface
);

#[cfg(test)]
mod closing;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_source_times_out_and_a_closed_one_is_read() {
        let (r, w) = rustix::pipe::pipe().unwrap();
        let t = std::time::Instant::now();
        assert!(read_pipe(std::fs::File::from(r), Duration::from_millis(200), 1 << 20).is_none());
        assert!(t.elapsed() >= Duration::from_millis(200));
        drop(w);
        let (r, w) = rustix::pipe::pipe().unwrap();
        let mut w = std::fs::File::from(w);
        w.write_all(b"file:///tmp/a\r\n").unwrap();
        drop(w);
        let got = read_pipe(std::fs::File::from(r), Duration::from_secs(5), 1 << 20).unwrap();
        assert_eq!(got, b"file:///tmp/a\r\n");
        let (r, w) = rustix::pipe::pipe().unwrap();
        let mut w = std::fs::File::from(w);
        w.write_all(&[7u8; 100]).unwrap();
        let got = read_pipe(std::fs::File::from(r), Duration::from_secs(5), 10).unwrap();
        assert_eq!(got.len(), 10);
    }

    #[test]
    fn actions_prefer_move_then_copy_then_ask() {
        assert_eq!(Action::of(DndAction::Move | DndAction::Copy), Action::Move);
        assert_eq!(Action::of(DndAction::Copy | DndAction::Ask), Action::Copy);
        assert_eq!(Action::of(DndAction::Ask), Action::Ask);
        assert_eq!(Action::of(DndAction::empty()), Action::None);
    }

    #[test]
    fn a_drag_offers_the_uri_list_with_paths_encoded() {
        let p = Payload::Drag(vec![PathBuf::from("/tmp/a b.txt")]);
        let b = p.bytes(URI_LIST).unwrap();
        assert_eq!(String::from_utf8(b).unwrap().trim_end(), "file:///tmp/a%20b.txt");
    }

    #[test]
    fn the_drag_picture_shows_the_files_and_how_many() {
        let at = |px: &[u8], x: usize, y: usize| {
            let i = (y * DRAG_W + x) * 4;
            [px[i], px[i + 1], px[i + 2], px[i + 3]]
        };
        let one = drag_picture(1, &[Icon::Image]);
        assert_eq!(one.len(), DRAG_W * DRAG_H * 4);
        // the card's edge, and the image icon's rose accent somewhere on it
        assert_eq!(at(&one, 0, 0), bgra(Ink::Gold.color()));
        let rose = bgra(Ink::Rose.color());
        assert!(one.chunks(4).any(|p| p == rose), "the file's own icon is drawn");
        // no count for one file
        let love = bgra(Ink::Love.color());
        assert!(!one.chunks(4).any(|p| p == love));
        let many = drag_picture(12, &[Icon::Text, Icon::Folder, Icon::Code]);
        assert_eq!(at(&many, DRAG_W - 1, DRAG_H - 1), love, "the count badge");
        if let Some(out) = std::env::var_os("SATCHEL_DRAG_DUMP") {
            std::fs::write(out, &many).unwrap();
        }
    }
}
