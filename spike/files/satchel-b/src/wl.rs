//! Route (b): drag and drop and the file clipboard on winit's own Wayland connection.
//!
//! winit 0.30 (iced 0.14) binds no `wl_data_device_manager`, so nothing in iced can start a
//! drag or see one. This module wraps winit's `wl_display` (from the window's raw display
//! handle) in a second `wayland_client::Connection`, with its own event queue on its own
//! thread, and binds what drag and drop needs: a `wl_seat` with our own `wl_pointer` and
//! `wl_keyboard` (the same seat's events reach every pointer object of the client, so the
//! button serial that `start_drag` must quote arrives here too), the data device, and
//! `wl_compositor` + `wl_shm` for the drag icon. winit's `wl_surface` is wrapped by pointer
//! so it can be the drag's origin.
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::UnboundedSender;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source,
    wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, event_created_child};

use wl_data_device_manager::DndAction;

const URI_LIST: &str = "text/uri-list";
const GNOME: &str = "x-special/gnome-copied-files";
const KDE_CUT: &str = "application/x-kde-cutselection";
const TEXT: &str = "text/plain;charset=utf-8";

/// What the Wayland thread tells the app.
#[derive(Debug, Clone)]
pub enum WlEvent {
    Ready,
    /// a drag from any client entered our window, with what it offers
    DragEnter { x: f64, y: f64, mimes: Vec<String> },
    DragMotion { x: f64, y: f64 },
    DragLeave,
    /// files dropped on us, with the action the compositor settled on
    Dropped { uris: Vec<String>, action: String, x: f64, y: f64 },
    /// our drag ended: the target took it (and with which action) or it was cancelled
    DragDone { action: Option<String> },
    /// a target asked our drag source for data (proof the data crossed)
    SourceSend { mime: String },
    /// the clipboard changed, with the formats on offer
    Selection { mimes: Vec<String> },
    /// a paste read back
    Pasted { cut: bool, uris: Vec<String>, from: String },
    Log(String),
}

#[derive(Default)]
struct Offer {
    mimes: Vec<String>,
    source_actions: Option<DndAction>,
    action: Option<DndAction>,
}

struct State {
    tx: UnboundedSender<WlEvent>,
    seat: Option<wl_seat::WlSeat>,
    ddm: Option<wl_data_device_manager::WlDataDeviceManager>,
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    device: Option<wl_data_device::WlDataDevice>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    /// the serial of the last button press on our window: `start_drag` must quote it
    press_serial: u32,
    /// the latest input serial of any kind (what `set_selection` quotes)
    input_serial: u32,
    /// data offers by object, with their mime types and actions
    offers: Vec<(wl_data_offer::WlDataOffer, Offer)>,
    dnd_offer: Option<wl_data_offer::WlDataOffer>,
    dnd_pos: (f64, f64),
    selection: Option<wl_data_offer::WlDataOffer>,
    shared: Arc<Mutex<Shared>>,
}

#[derive(Clone)]
struct Payload {
    uris: Vec<String>,
    cut: bool,
}

impl Payload {
    fn bytes(&self, mime: &str) -> Vec<u8> {
        match mime {
            URI_LIST => self.uris.iter().map(|u| format!("{u}\r\n")).collect::<String>().into_bytes(),
            GNOME => {
                let mut s = String::from(if self.cut { "cut" } else { "copy" });
                for u in &self.uris {
                    s.push('\n');
                    s.push_str(u);
                }
                s.into_bytes()
            }
            KDE_CUT => if self.cut { b"1".to_vec() } else { b"0".to_vec() },
            _ => self
                .uris
                .iter()
                .map(|u| uri_to_path(u))
                .collect::<Vec<_>>()
                .join("\n")
                .into_bytes(),
        }
    }
}

/// A handle the app keeps: requests are sent from the UI thread (wayland-client proxies are
/// thread-safe), events come back on the channel.
#[derive(Clone)]
pub struct Wl {
    conn: Connection,
    qh: QueueHandle<State>,
    origin: wl_surface::WlSurface,
    shared: Arc<Mutex<Shared>>,
}

/// What the UI thread reads from the Wayland thread's state without a round trip.
#[derive(Default)]
struct Shared {
    press_serial: u32,
    input_serial: u32,
    device: Option<wl_data_device::WlDataDevice>,
    ddm: Option<wl_data_device_manager::WlDataDeviceManager>,
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    /// the payloads our sources give out, by source
    sources: Vec<(wl_data_source::WlDataSource, Payload)>,
    /// the drag icon, kept alive until the next drag
    icon: Option<(wl_surface::WlSurface, wl_buffer::WlBuffer)>,
    selection: Option<wl_data_offer::WlDataOffer>,
    selection_mimes: Vec<String>,
}

impl Wl {
    /// # Safety
    /// `display` and `surface` must be winit's live `wl_display` and `wl_surface` pointers, and
    /// outlive the returned handle.
    pub unsafe fn start(display: *mut std::ffi::c_void, surface: *mut std::ffi::c_void, tx: UnboundedSender<WlEvent>) -> anyhow::Result<Wl> {
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let conn = Connection::from_backend(backend);
        let id = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), surface.cast()) }?;
        let origin = wl_surface::WlSurface::from_id(&conn, id)?;
        let mut queue: EventQueue<State> = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut state = State {
            tx: tx.clone(),
            seat: None,
            ddm: None,
            compositor: None,
            shm: None,
            device: None,
            pointer: None,
            keyboard: None,
            press_serial: 0,
            input_serial: 0,
            offers: Vec::new(),
            dnd_offer: None,
            dnd_pos: (0.0, 0.0),
            selection: None,
            shared: shared.clone(),
        };
        queue.roundtrip(&mut state)?;
        queue.roundtrip(&mut state)?;
        let (Some(ddm), Some(seat)) = (state.ddm.clone(), state.seat.clone()) else {
            anyhow::bail!("no wl_data_device_manager or wl_seat");
        };
        let device = ddm.get_data_device(&seat, &qh, ());
        state.device = Some(device.clone());
        {
            let mut s = shared.lock().unwrap();
            s.device = Some(device);
            s.ddm = Some(ddm);
            s.compositor = state.compositor.clone();
            s.shm = state.shm.clone();
        }
        let sh = shared.clone();
        std::thread::Builder::new().name("satchel-wl".into()).spawn(move || {
            let _ = state.tx.unbounded_send(WlEvent::Ready);
            loop {
                if let Err(e) = queue.blocking_dispatch(&mut state) {
                    let _ = state.tx.unbounded_send(WlEvent::Log(format!("wayland thread: {e}")));
                    break;
                }
                let mut s = sh.lock().unwrap();
                s.press_serial = state.press_serial;
                s.input_serial = state.input_serial;
                s.selection = state.selection.clone();
                s.selection_mimes = state
                    .selection
                    .as_ref()
                    .and_then(|o| state.offers.iter().find(|(p, _)| p == o))
                    .map(|(_, o)| o.mimes.clone())
                    .unwrap_or_default();
            }
        })?;
        Ok(Wl { conn, qh, origin, shared })
    }

    fn source(&self, payload: Payload, with_clipboard_formats: bool) -> Option<wl_data_source::WlDataSource> {
        let s = self.shared.lock().unwrap();
        let src = s.ddm.as_ref()?.create_data_source(&self.qh, ());
        src.offer(URI_LIST.into());
        if with_clipboard_formats {
            src.offer(GNOME.into());
            src.offer(KDE_CUT.into());
        }
        src.offer(TEXT.into());
        src.offer("text/plain".into());
        drop(s);
        self.shared.lock().unwrap().sources.push((src.clone(), payload));
        Some(src)
    }

    /// Starts a drag of `uris` from our window. Must run while the button that started it is
    /// still held: the compositor checks the serial against the pointer's implicit grab.
    pub fn start_drag(&self, uris: Vec<String>) {
        let Some(src) = self.source(Payload { uris: uris.clone(), cut: false }, false) else { return };
        src.set_actions(DndAction::Copy | DndAction::Move | DndAction::Ask);
        let icon = self.icon(uris.len());
        let s = self.shared.lock().unwrap();
        let serial = s.press_serial;
        if let Some(dev) = &s.device {
            dev.start_drag(Some(&src), &self.origin, icon.as_ref(), serial);
        }
        drop(s);
        let _ = self.conn.flush();
    }

    /// A small drag icon drawn into shm: one block per file, up to three (no thumbnails here).
    fn icon(&self, n: usize) -> Option<wl_surface::WlSurface> {
        let s = self.shared.lock().unwrap();
        let (compositor, shm) = (s.compositor.clone()?, s.shm.clone()?);
        drop(s);
        let (w, h) = (48i32, 48i32);
        let stride = w * 4;
        let size = (stride * h) as usize;
        let fd = rustix::fs::memfd_create("satchel-icon", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        let mut px = vec![0u8; size];
        let blocks = n.clamp(1, 3) as i32;
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let inside = (0..blocks).any(|b| {
                    let o = b * 6;
                    x >= o && x < o + 34 && y >= o && y < o + 40
                });
                let edge = (0..blocks).any(|b| {
                    let o = b * 6;
                    (x == o || x == o + 33 || y == o || y == o + 39) && x >= o && x < o + 34 && y >= o && y < o + 40
                });
                // premultiplied ARGB8888, little endian: B G R A (haiiro gold on base)
                let (b, g, r, a) = if edge { (0xc6, 0xd3, 0xe0, 0xff) } else if inside { (0x2c, 0x1d, 0x1f, 0xff) } else { (0, 0, 0, 0) };
                px[i..i + 4].copy_from_slice(&[b, g, r, a]);
            }
        }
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

    /// Puts files on the Wayland clipboard in the three formats file managers read.
    pub fn copy(&self, uris: Vec<String>, cut: bool) {
        let Some(src) = self.source(Payload { uris, cut }, true) else { return };
        let s = self.shared.lock().unwrap();
        let serial = s.input_serial;
        if let Some(dev) = &s.device {
            dev.set_selection(Some(&src), serial);
        }
        drop(s);
        let _ = self.conn.flush();
    }

    /// Reads the clipboard's files: gnome's format first (it says copy or cut), then KDE's
    /// cut flag with the uri list.
    pub fn paste(&self, tx: UnboundedSender<WlEvent>) {
        let s = self.shared.lock().unwrap();
        let (Some(offer), mimes) = (s.selection.clone(), s.selection_mimes.clone()) else {
            let _ = tx.unbounded_send(WlEvent::Log("paste: clipboard empty".into()));
            return;
        };
        drop(s);
        let conn = self.conn.clone();
        std::thread::spawn(move || {
            let read = |mime: &str| -> Option<String> {
                let (r, w) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).ok()?;
                offer.receive(mime.into(), w.as_fd());
                drop(w);
                let _ = conn.flush();
                let mut out = String::new();
                std::fs::File::from(r).read_to_string(&mut out).ok()?;
                Some(out)
            };
            if mimes.iter().any(|m| m == GNOME) {
                if let Some(s) = read(GNOME) {
                    let mut lines = s.lines();
                    let cut = lines.next() == Some("cut");
                    let uris = lines.map(str::to_owned).filter(|l| !l.is_empty()).collect();
                    let _ = tx.unbounded_send(WlEvent::Pasted { cut, uris, from: GNOME.into() });
                    return;
                }
            }
            if mimes.iter().any(|m| m == URI_LIST) {
                let cut = mimes.iter().any(|m| m == KDE_CUT) && read(KDE_CUT).as_deref() == Some("1");
                if let Some(s) = read(URI_LIST) {
                    let uris = parse_uri_list(&s);
                    let _ = tx.unbounded_send(WlEvent::Pasted { cut, uris, from: URI_LIST.into() });
                    return;
                }
            }
            let _ = tx.unbounded_send(WlEvent::Log(format!("paste: no files on the clipboard ({mimes:?})")));
        });
    }
}

pub fn parse_uri_list(s: &str) -> Vec<String> {
    s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect()
}

pub fn path_to_uri(p: &std::path::Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    const SET: &percent_encoding::AsciiSet =
        &percent_encoding::NON_ALPHANUMERIC.remove(b'/').remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    format!("file://{}", percent_encoding::percent_encode(p.as_os_str().as_bytes(), SET))
}

pub fn uri_to_path(u: &str) -> String {
    let rest = u.strip_prefix("file://").unwrap_or(u);
    percent_encoding::percent_decode_str(rest).decode_utf8_lossy().into_owned()
}

fn action_name(a: DndAction) -> String {
    if a.contains(DndAction::Move) {
        "move".into()
    } else if a.contains(DndAction::Copy) {
        "copy".into()
    } else if a.contains(DndAction::Ask) {
        "ask".into()
    } else {
        "none".into()
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(st: &mut Self, reg: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = ev {
            match interface.as_str() {
                "wl_seat" if st.seat.is_none() => {
                    let seat = reg.bind::<wl_seat::WlSeat, _, _>(name, version.min(7), qh, ());
                    st.seat = Some(seat);
                }
                "wl_data_device_manager" => st.ddm = Some(reg.bind(name, version.min(3), qh, ())),
                "wl_compositor" => st.compositor = Some(reg.bind(name, version.min(4), qh, ())),
                "wl_shm" => st.shm = Some(reg.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(st: &mut Self, seat: &wl_seat::WlSeat, ev: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = ev {
            if c.contains(wl_seat::Capability::Pointer) && st.pointer.is_none() {
                st.pointer = Some(seat.get_pointer(qh, ()));
            }
            if c.contains(wl_seat::Capability::Keyboard) && st.keyboard.is_none() {
                st.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(st: &mut Self, _: &wl_pointer::WlPointer, ev: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_pointer::Event::Button { serial, state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. } => {
                st.press_serial = serial;
                st.input_serial = serial;
            }
            wl_pointer::Event::Button { serial, .. } | wl_pointer::Event::Enter { serial, .. } => st.input_serial = serial,
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(st: &mut Self, _: &wl_keyboard::WlKeyboard, ev: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_keyboard::Event::Key { serial, .. } | wl_keyboard::Event::Enter { serial, .. } => st.input_serial = serial,
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(st: &mut Self, _: &wl_data_device::WlDataDevice, ev: wl_data_device::Event, _: &(), conn: &Connection, _: &QueueHandle<Self>) {
        use wl_data_device::Event as E;
        match ev {
            E::DataOffer { id } => st.offers.push((id, Offer::default())),
            E::Enter { serial, x, y, id, .. } => {
                st.dnd_offer = id.clone();
                st.dnd_pos = (x, y);
                let mimes = id.as_ref().and_then(|o| st.offers.iter().find(|(p, _)| p == o)).map(|(_, o)| o.mimes.clone()).unwrap_or_default();
                if let Some(o) = &id {
                    if mimes.iter().any(|m| m == URI_LIST) {
                        o.accept(serial, Some(URI_LIST.into()));
                        // Dolphin's rule: same filesystem moves, Shift/Ctrl pick; the compositor
                        // turns the modifiers into the action, we prefer copy and allow move/ask
                        o.set_actions(DndAction::Copy | DndAction::Move | DndAction::Ask, DndAction::Copy);
                    } else {
                        o.accept(serial, None);
                    }
                }
                let _ = st.tx.unbounded_send(WlEvent::DragEnter { x, y, mimes });
            }
            E::Motion { x, y, .. } => {
                st.dnd_pos = (x, y);
                let _ = st.tx.unbounded_send(WlEvent::DragMotion { x, y });
            }
            E::Leave => {
                st.dnd_offer = None;
                let _ = st.tx.unbounded_send(WlEvent::DragLeave);
            }
            E::Drop => {
                let Some(offer) = st.dnd_offer.take() else { return };
                let action = st.offers.iter().find(|(p, _)| *p == offer).and_then(|(_, o)| o.action).map(action_name).unwrap_or_else(|| "copy".into());
                let Ok((r, w)) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC) else { return };
                offer.receive(URI_LIST.into(), w.as_fd());
                drop(w);
                let _ = conn.flush();
                let tx = st.tx.clone();
                let (x, y) = st.dnd_pos;
                let conn = conn.clone();
                // read off this thread: the source answers through the same connection
                std::thread::spawn(move || {
                    let mut s = String::new();
                    let _ = std::fs::File::from(OwnedFd::from(r)).read_to_string(&mut s);
                    offer.finish();
                    offer.destroy();
                    let _ = conn.flush();
                    let _ = tx.unbounded_send(WlEvent::Dropped { uris: parse_uri_list(&s), action, x, y });
                });
            }
            E::Selection { id } => {
                if let Some(old) = st.selection.take() {
                    if Some(&old) != id.as_ref() {
                        old.destroy();
                        st.offers.retain(|(p, _)| *p != old);
                    }
                }
                let mimes = id.as_ref().and_then(|o| st.offers.iter().find(|(p, _)| p == o)).map(|(_, o)| o.mimes.clone()).unwrap_or_default();
                st.selection = id;
                let _ = st.tx.unbounded_send(WlEvent::Selection { mimes });
            }
            _ => {}
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for State {
    fn event(st: &mut Self, offer: &wl_data_offer::WlDataOffer, ev: wl_data_offer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some((_, o)) = st.offers.iter_mut().find(|(p, _)| p == offer) else { return };
        match ev {
            wl_data_offer::Event::Offer { mime_type } => o.mimes.push(mime_type),
            wl_data_offer::Event::SourceActions { source_actions: WEnum::Value(a) } => o.source_actions = Some(a),
            wl_data_offer::Event::Action { dnd_action: WEnum::Value(a) } => o.action = Some(a),
            _ => {}
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for State {
    fn event(st: &mut Self, src: &wl_data_source::WlDataSource, ev: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use wl_data_source::Event as E;
        let payload = st.shared.lock().unwrap().sources.iter().find(|(s, _)| s == src).map(|(_, p)| p.clone());
        match ev {
            E::Send { mime_type, fd } => {
                if let Some(p) = payload {
                    let bytes = p.bytes(&mime_type);
                    let _ = st.tx.unbounded_send(WlEvent::SourceSend { mime: mime_type });
                    std::thread::spawn(move || {
                        let _ = std::fs::File::from(fd).write_all(&bytes);
                    });
                }
            }
            E::Action { dnd_action: WEnum::Value(a) } => {
                let _ = st.tx.unbounded_send(WlEvent::Log(format!("drag action now {}", action_name(a))));
                LAST_ACTION.with(|l| l.set(Some(a)));
            }
            E::DndFinished => {
                let a = LAST_ACTION.with(|l| l.take());
                let _ = st.tx.unbounded_send(WlEvent::DragDone { action: a.map(action_name) });
                src.destroy();
                st.shared.lock().unwrap().sources.retain(|(s, _)| s != src);
            }
            E::Cancelled => {
                // a cancelled drag, or a clipboard source replaced by someone else's copy
                let _ = st.tx.unbounded_send(WlEvent::DragDone { action: None });
                src.destroy();
                st.shared.lock().unwrap().sources.retain(|(s, _)| s != src);
            }
            _ => {}
        }
    }
}

thread_local! {
    static LAST_ACTION: std::cell::Cell<Option<DndAction>> = const { std::cell::Cell::new(None) };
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
