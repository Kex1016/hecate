//! `org.freedesktop.impl.portal.Clipboard`: the clipboard of a RemoteDesktop session, through
//! the same `ext-data-control-v1` the compositor serves Reliquary (so what a remote program
//! copies is in Reliquary's history like any copy).
//!
//! The app asks with `RequestClipboard` before `Start`; the person ticks it in the remote
//! dialog (off unless ticked), and only then is the session's clipboard enabled. An enabled
//! session hears `SelectionOwnerChanged` whenever the selection changes; `SetSelection` makes
//! it the owner (Crossroads offers its types), `SelectionTransfer` asks it for the data when
//! somebody pastes, and `SelectionRead` reads the selection. Nothing is read or set while the
//! session is locked.
//!
//! InputCapture sessions don't get the clipboard (the plan's capture dialog has no such tick).

use std::collections::{HashMap, HashSet};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::unix::AsyncFd;
use tokio::sync::mpsc;
use wayland_client::backend::WaylandError;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{
    Connection as Wayland, Dispatch, Proxy, QueueHandle, delegate_noop, event_created_child,
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as device, ext_data_control_manager_v1 as manager,
    ext_data_control_offer_v1 as offer, ext_data_control_source_v1 as source,
};
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use crate::PortalError;

/// Offered with every selection Crossroads sets for a session, so its own selection is known
/// when it comes back; never shown to the sessions.
pub const OWN_MARKER: &str = "application/x-hecate-crossroads";

enum Command {
    Set(Vec<String>),
    Clear,
    Receive(String, OwnedFd),
}

/// What the Wayland side says.
enum News {
    /// The selection changed: its types (none: cleared), and whether it is ours.
    Selection(Vec<String>, bool),
    /// Somebody pastes from our selection: write `mime` to `fd`.
    Send(String, OwnedFd),
    /// The compositor has no data-control, or the connection ended.
    Gone(String),
}

#[derive(Default)]
struct State {
    requested: HashSet<OwnedObjectPath>,
    enabled: HashSet<OwnedObjectPath>,
    /// The session whose data the selection is.
    owner: Option<OwnedObjectPath>,
    /// The current selection's types (without our marker).
    mimes: Vec<String>,
    /// Pastes waiting for the owner's `SelectionWrite`: serial -> (owner, the paster's pipe).
    pending: HashMap<u32, (OwnedObjectPath, OwnedFd)>,
    commands: Option<mpsc::UnboundedSender<Command>>,
}

pub struct Clipboard {
    conn: Connection,
    sessions: crate::session::Registry,
    inhibits: Arc<crate::inhibit::Inhibits>,
    state: Mutex<State>,
    serial: AtomicU32,
}

impl Clipboard {
    pub fn new(
        conn: Connection,
        sessions: crate::session::Registry,
        inhibits: Arc<crate::inhibit::Inhibits>,
    ) -> Arc<Clipboard> {
        Arc::new(Clipboard {
            conn,
            sessions,
            inhibits,
            state: Mutex::default(),
            serial: AtomicU32::new(1),
        })
    }

    /// The app asked for the clipboard before starting.
    pub fn requested(&self, path: &OwnedObjectPath) -> bool {
        self.state.lock().unwrap().requested.contains(path)
    }

    /// The person allowed it: the session hears the selection from now on.
    pub async fn enable(self: &Arc<Self>, path: &OwnedObjectPath) {
        let mimes = {
            let mut state = self.state.lock().unwrap();
            state.enabled.insert(path.clone());
            if state.commands.is_none() {
                let (tx, rx) = mpsc::unbounded_channel();
                state.commands = Some(tx);
                let me = Arc::downgrade(self);
                let (news_tx, mut news) = mpsc::unbounded_channel();
                tokio::spawn(async move {
                    let why = match wayland(rx, news_tx.clone()).await {
                        Ok(()) => "ended".to_owned(),
                        Err(e) => e,
                    };
                    let _ = news_tx.send(News::Gone(why));
                });
                tokio::spawn(async move {
                    while let Some(n) = news.recv().await {
                        let Some(me) = me.upgrade() else { return };
                        me.news(n).await;
                    }
                });
            }
            state.mimes.clone()
        };
        // What is there now.
        self.tell_owner(path, &mimes, false).await;
    }

    /// The session ended.
    pub async fn end(&self, path: &OwnedObjectPath) {
        let mut state = self.state.lock().unwrap();
        state.requested.remove(path);
        state.enabled.remove(path);
        state.pending.retain(|_, (owner, _)| owner != path);
        if state.owner.as_ref() == Some(path) {
            // Nobody can serve it any more.
            state.owner = None;
            if let Some(c) = &state.commands {
                let _ = c.send(Command::Clear);
            }
        }
    }

    fn enabled(&self, path: &OwnedObjectPath) -> Result<(), PortalError> {
        if !self.state.lock().unwrap().enabled.contains(path) {
            return Err(PortalError::Failed(
                "the clipboard isn't enabled for this session".into(),
            ));
        }
        if self.inhibits.locked() {
            return Err(PortalError::Failed("the session is locked".into()));
        }
        Ok(())
    }

    async fn tell_owner(&self, path: &OwnedObjectPath, mimes: &[String], is_owner: bool) {
        let Ok(emitter) = SignalEmitter::new(&self.conn, crate::PORTAL_PATH) else {
            return;
        };
        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        options.insert("mime_types", Value::from(mimes.to_vec()));
        options.insert("session_is_owner", Value::from(is_owner));
        let _ = Interface::selection_owner_changed(&emitter, path.as_ref(), options).await;
    }

    async fn news(&self, news: News) {
        match news {
            News::Selection(mimes, ours) => {
                let (sessions, owner) = {
                    let mut state = self.state.lock().unwrap();
                    if !ours {
                        state.owner = None;
                    }
                    state.mimes = mimes.clone();
                    (
                        state.enabled.iter().cloned().collect::<Vec<_>>(),
                        state.owner.clone(),
                    )
                };
                for s in sessions {
                    let is_owner = owner.as_ref() == Some(&s);
                    self.tell_owner(&s, &mimes, is_owner).await;
                }
            }
            News::Send(mime, fd) => {
                let serial = self.serial.fetch_add(1, Ordering::Relaxed);
                let owner = {
                    let mut state = self.state.lock().unwrap();
                    let Some(owner) = state.owner.clone() else { return };
                    if !state.enabled.contains(&owner) {
                        return;
                    }
                    state.pending.insert(serial, (owner.clone(), fd));
                    owner
                };
                if self.inhibits.locked() {
                    self.state.lock().unwrap().pending.remove(&serial);
                    return;
                }
                if let Ok(emitter) = SignalEmitter::new(&self.conn, crate::PORTAL_PATH) {
                    let _ = Interface::selection_transfer(&emitter, owner.as_ref(), &mime, serial).await;
                }
            }
            News::Gone(why) => {
                tracing::warn!("clipboard: {why}");
                let mut state = self.state.lock().unwrap();
                state.commands = None;
                state.owner = None;
                state.mimes.clear();
                state.pending.clear();
            }
        }
    }
}

/// A pipe: (read end, write end), both close-on-exec.
fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0i32; 2];
    // SAFETY: `fds` has room for the two descriptors pipe2 writes.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: pipe2 just returned these, and nothing else owns them.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

pub struct Interface(pub Arc<Clipboard>);

#[interface(name = "org.freedesktop.impl.portal.Clipboard")]
impl Interface {
    async fn request_clipboard(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
    ) {
        let path = self.0.sessions.of_caller(session_handle, &header);
        tracing::debug!("clipboard {path}: requested");
        self.0.state.lock().unwrap().requested.insert(path);
    }

    async fn set_selection(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<String, OwnedValue>,
    ) -> Result<(), PortalError> {
        let path = self.0.sessions.of_caller(session_handle, &header);
        self.0.enabled(&path)?;
        let mimes: Vec<String> = options
            .get("mime_types")
            .and_then(|v| Vec::<String>::try_from(v.clone()).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m != OWN_MARKER)
            .collect();
        let mut state = self.0.state.lock().unwrap();
        let Some(commands) = state.commands.clone() else {
            return Err(PortalError::Failed("no clipboard".into()));
        };
        state.owner = (!mimes.is_empty()).then(|| path.clone());
        let _ = commands.send(if mimes.is_empty() {
            Command::Clear
        } else {
            Command::Set(mimes)
        });
        Ok(())
    }

    async fn selection_write(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        serial: u32,
    ) -> Result<zbus::zvariant::OwnedFd, PortalError> {
        let path = self.0.sessions.of_caller(session_handle, &header);
        self.0.enabled(&path)?;
        let mut state = self.0.state.lock().unwrap();
        match state.pending.remove(&serial) {
            Some((owner, fd)) if owner == path => Ok(fd.into()),
            Some(other) => {
                state.pending.insert(serial, other);
                Err(PortalError::NotFound("not this session's transfer".into()))
            }
            None => Err(PortalError::NotFound("no such transfer".into())),
        }
    }

    async fn selection_write_done(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        serial: u32,
        success: bool,
    ) {
        let path = self.0.sessions.of_caller(session_handle, &header);
        tracing::debug!("clipboard {path}: transfer {serial} done ({success})");
        let mut state = self.0.state.lock().unwrap();
        if state.pending.get(&serial).is_some_and(|(o, _)| *o == path) {
            state.pending.remove(&serial);
        }
    }

    async fn selection_read(
        &self,
        #[zbus(header)] header: Header<'_>,
        session_handle: ObjectPath<'_>,
        mime_type: &str,
    ) -> Result<zbus::zvariant::OwnedFd, PortalError> {
        let path = self.0.sessions.of_caller(session_handle, &header);
        self.0.enabled(&path)?;
        let state = self.0.state.lock().unwrap();
        if !state.mimes.iter().any(|m| m == mime_type) {
            return Err(PortalError::NotFound(format!("the selection has no {mime_type}")));
        }
        let commands = state
            .commands
            .clone()
            .ok_or_else(|| PortalError::Failed("no clipboard".into()))?;
        let (read, write) = pipe().map_err(|e| PortalError::Failed(e.to_string()))?;
        let _ = commands.send(Command::Receive(mime_type.to_owned(), write));
        Ok(read.into())
    }

    #[zbus(signal)]
    async fn selection_owner_changed(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn selection_transfer(
        emitter: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        mime_type: &str,
        serial: u32,
    ) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

// ---- the Wayland side ----

#[derive(Default)]
struct Wl {
    offers: HashMap<wayland_client::backend::ObjectId, Vec<String>>,
    /// The offer that is the selection now.
    current: Option<offer::ExtDataControlOfferV1>,
    out: Vec<News>,
    finished: bool,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wl {
    fn event(
        _: &mut Wl,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Wayland,
        _: &QueueHandle<Wl>,
    ) {
    }
}

delegate_noop!(Wl: ignore wl_seat::WlSeat);
delegate_noop!(Wl: manager::ExtDataControlManagerV1);

impl Dispatch<device::ExtDataControlDeviceV1, ()> for Wl {
    fn event(
        wl: &mut Wl,
        _: &device::ExtDataControlDeviceV1,
        event: device::Event,
        _: &(),
        _: &Wayland,
        _: &QueueHandle<Wl>,
    ) {
        match event {
            device::Event::DataOffer { id } => {
                wl.offers.insert(id.id(), Vec::new());
            }
            device::Event::Selection { id } => {
                if let Some(old) = wl.current.take() {
                    old.destroy();
                }
                let mimes = id
                    .as_ref()
                    .and_then(|o| wl.offers.remove(&o.id()))
                    .unwrap_or_default();
                let ours = mimes.iter().any(|m| m == OWN_MARKER);
                let shown = mimes.into_iter().filter(|m| m != OWN_MARKER).collect();
                wl.current = id;
                wl.out.push(News::Selection(shown, ours));
            }
            device::Event::PrimarySelection { id: Some(offer) } => {
                wl.offers.remove(&offer.id());
                offer.destroy();
            }
            device::Event::Finished => wl.finished = true,
            _ => {}
        }
    }

    event_created_child!(Wl, device::ExtDataControlDeviceV1, [
        device::EVT_DATA_OFFER_OPCODE => (offer::ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<offer::ExtDataControlOfferV1, ()> for Wl {
    fn event(
        wl: &mut Wl,
        offer: &offer::ExtDataControlOfferV1,
        event: offer::Event,
        _: &(),
        _: &Wayland,
        _: &QueueHandle<Wl>,
    ) {
        if let offer::Event::Offer { mime_type } = event {
            wl.offers.entry(offer.id()).or_default().push(mime_type);
        }
    }
}

impl Dispatch<source::ExtDataControlSourceV1, ()> for Wl {
    fn event(
        wl: &mut Wl,
        source: &source::ExtDataControlSourceV1,
        event: source::Event,
        _: &(),
        _: &Wayland,
        _: &QueueHandle<Wl>,
    ) {
        match event {
            source::Event::Send { mime_type, fd } => wl.out.push(News::Send(mime_type, fd)),
            source::Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}

async fn wayland(
    mut commands: mpsc::UnboundedReceiver<Command>,
    news: mpsc::UnboundedSender<News>,
) -> Result<(), String> {
    let conn = Wayland::connect_to_env().map_err(|e| format!("no Wayland: {e}"))?;
    let (globals, mut queue) = registry_queue_init::<Wl>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let manager: manager::ExtDataControlManagerV1 = globals
        .bind(&qh, 1..=1, ())
        .map_err(|_| "the compositor has no ext-data-control".to_string())?;
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|e| e.to_string())?;
    let device = manager.get_data_device(&seat, &qh, ());
    let fd = AsyncFd::new(conn.as_fd().as_raw_fd()).map_err(|e| e.to_string())?;
    let mut wl = Wl::default();
    let mut own: Option<source::ExtDataControlSourceV1> = None;
    loop {
        queue.dispatch_pending(&mut wl).map_err(|e| e.to_string())?;
        for n in wl.out.drain(..) {
            if news.send(n).is_err() {
                return Ok(());
            }
        }
        if wl.finished {
            return Err("the compositor ended the data device".into());
        }
        conn.flush().map_err(|e| e.to_string())?;
        tokio::select! {
            ready = fd.readable() => {
                let mut ready = ready.map_err(|e| e.to_string())?;
                if let Some(read) = queue.prepare_read() {
                    match read.read() {
                        Ok(_) => ready.clear_ready(),
                        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => ready.clear_ready(),
                        Err(e) => return Err(format!("Wayland: {e}")),
                    }
                }
            }
            c = commands.recv() => {
                let Some(c) = c else { return Ok(()) };
                match c {
                    Command::Set(mimes) => {
                        if let Some(old) = own.take() {
                            old.destroy();
                        }
                        let s = manager.create_data_source(&qh, ());
                        for m in &mimes {
                            s.offer(m.clone());
                        }
                        s.offer(OWN_MARKER.to_owned());
                        device.set_selection(Some(&s));
                        own = Some(s);
                    }
                    Command::Clear => {
                        if let Some(old) = own.take() {
                            old.destroy();
                            device.set_selection(None);
                        }
                    }
                    Command::Receive(mime, write) => match &wl.current {
                        Some(offer) => {
                            offer.receive(mime, write.as_fd());
                            conn.flush().map_err(|e| e.to_string())?;
                            // our end closes: the source's EOF is the reader's
                            drop(write);
                        }
                        None => drop(write),
                    },
                }
            }
        }
    }
}
