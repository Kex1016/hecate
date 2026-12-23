//! Reliquary's service (plan part 4): the clipboard history, kept as files, and the way an
//! entry goes back on the clipboard. No UI: the panel (S2) reads [`State`] and sends
//! [`Command`]s; the launcher's clipboard mode reads the same service instead of cliphist.
//!
//! - **Watching**: an `ext-data-control-v1` client on the seat. Each new selection is looked
//!   at by the types it offers ([`select`]): files, text or an image up to 10 MB, one entry
//!   each. Primary selection is not looked at.
//! - **Secrets are not stored**: an offer with `x-kde-passwordManagerHint` = `secret` is
//!   skipped (a hint that can't be read, or is empty, counts as secret) unless
//!   `clipboard.skipSecrets` is off, and so is a copy made while the focused app is in
//!   `clipboard.ignore`. What the shell itself copies as a secret is never stored. History pauses
//!   while locked: the lock panel calls [`set_locked`]. Nothing from before the pause is kept in
//!   memory, and with `clipboard.forgetOnLock` only the pinned entries stay on disk.
//!   `clipboard.keep` off keeps nothing new.
//! - **Store**: [`store`], `$XDG_STATE_HOME/hecate/clipboard/`, user-only. Limits are
//!   `clipboard.max` (200) and `clipboard.days` (7); pinned entries never expire. The history
//!   starts empty (no cliphist import).
//! - **Putting back**: [`Command::Select`] makes the service the selection's source, offering
//!   the entry's own types (text also as `UTF8_STRING` and the other aliases). Sending Ctrl+V
//!   afterwards (`clipboard.paste`) is the panel's job.
//!
//! The settings are the shell config's `clipboard` object (`max`, `days`, `ignore`, `paste`,
//! `keep`, `skipSecrets`, `forgetOnLock`).
//!
//! The shell must keep the service running for the history to grow: the first
//! [`Handle`](super::hub::Handle) starts it, and the shell holds one for the session.

use std::os::fd::{AsFd, AsRawFd};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::unix::AsyncFd;
use wayland_client::backend::WaylandError;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_seat;
use wayland_client::{Connection, QueueHandle};

use super::hub::{Backoff, Handle, Io, Service, Status};
use crate::config::Config;

pub mod select;
pub mod store;
mod wl;

use store::{Copy, Kind, Limits, Store};
use wl::{Device, Manager, OWN_MARKER, Offer, Source, Wl};

/// The most time a source gets to hand over one type.
const READ_TIMEOUT: Duration = Duration::from_secs(5);
/// The secret hint is a few bytes; a source that is slow with it is treated as secret.
const HINT_TIMEOUT: Duration = Duration::from_secs(1);

/// What the config says (`clipboard.*`).
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub limits: Limits,
    /// App ids (parts of them) whose copies are never kept.
    pub ignore: Vec<String>,
    /// Whether anything new is kept.
    pub keep: bool,
    /// Leave out what an app marks as secret.
    pub skip_secrets: bool,
    /// Forget what isn't pinned when the screen locks.
    pub forget_on_lock: bool,
}

/// Password managers, until the user lists their own (a user's `clipboard.ignore` replaces
/// this list).
pub fn default_ignore() -> Vec<String> {
    [
        "keepassxc",
        "keepass",
        "bitwarden",
        "1password",
        "enpass",
        "proton-pass",
        "seahorse",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

impl Settings {
    pub fn from_config(config: &Config) -> Settings {
        let c = &config.clipboard;
        Settings {
            limits: Limits {
                max: c.max.clamp(1, 10_000) as usize,
                days: u64::from(c.days).clamp(1, 3650),
            },
            ignore: c.ignore.clone(),
            keep: c.keep,
            skip_secrets: c.skip_secrets,
            forget_on_lock: c.forget_on_lock,
        }
    }
}

/// One entry as the panels see it.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryInfo {
    pub id: u64,
    pub kind: Kind,
    pub preview: String,
    /// Milliseconds since the epoch.
    pub time: u64,
    pub pinned: bool,
    /// Bytes of the primary type.
    pub size: u64,
    pub mime: String,
    /// The primary blob: an image entry's PNG, for a thumbnail.
    pub path: PathBuf,
    pub dimensions: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    /// Newest first, pinned entries in their place by time.
    pub entries: Vec<EntryInfo>,
    /// History is paused (the session is locked).
    pub paused: bool,
}

#[derive(Debug)]
pub enum Command {
    /// Put the entry on the clipboard (and move it to the top).
    Select(u64),
    Pin(u64, bool),
    Delete(u64),
    /// Remove every unpinned entry, or all of them.
    Clear {
        include_pinned: bool,
    },
    /// The session locked or unlocked. See [`set_locked`].
    Locked(bool),
    /// Put a secret on the clipboard as text (Ley's "copy the password"), offered with
    /// `x-kde-passwordManagerHint: secret` so no clipboard history keeps it, this one included.
    CopySecret(String),
}

/// Whether the session is locked, for the service to read when it starts.
static LOCKED: AtomicBool = AtomicBool::new(false);

/// Tell the service the session locked (history pauses) or unlocked. Call it from where the
/// lock is requested and released; a no-op for the service when it isn't running.
pub fn set_locked(on: bool) {
    let before = LOCKED.swap(on, Ordering::SeqCst);
    if before != on && Handle::<Clipboard>::is_running() {
        Handle::<Clipboard>::get().send(Command::Locked(on));
    }
}

/// Whether the session is locked as far as the service knows.
pub fn is_locked() -> bool {
    LOCKED.load(Ordering::SeqCst)
}

pub struct Clipboard;

impl Service for Clipboard {
    const NAME: &'static str = "clipboard";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            let reason = match Store::open(&store::default_dir()) {
                Ok(mut store) => {
                    let result = serve(&mut io, &mut store).await;
                    match result {
                        Ok(()) => return,
                        Err(e) => e,
                    }
                }
                Err(e) => format!("the history directory: {e}"),
            };
            tracing::warn!("clipboard: {reason}");
            io.state.modify(|s| s.status = Status::Unavailable(reason));
            backoff.wait().await;
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn publish(io: &Io<Clipboard>, store: &Store, paused: bool) {
    let entries: Vec<EntryInfo> = store
        .entries()
        .iter()
        .map(|e| EntryInfo {
            id: e.id,
            kind: e.kind,
            preview: e.preview.clone(),
            time: e.time,
            pinned: e.pinned,
            size: e.primary().size,
            mime: e.primary().mime.clone(),
            path: store.dir().join(&e.primary().file),
            dimensions: e.dimensions,
        })
        .collect();
    io.state.modify(|s| {
        s.entries = entries;
        s.paused = paused;
    });
}

/// A selection read: the copy to keep, or nothing, and how often the history had been forgotten
/// when the read began.
struct Captured(Option<Copy>, u64);

/// What the screen's lock leaves of the history when it is told to forget: the pinned entries.
fn forget_for_lock(store: &mut Store) {
    if let Err(e) = store.clear(false) {
        tracing::warn!("clipboard: forgetting for the lock: {e}");
    }
}

async fn serve(io: &mut Io<Clipboard>, store: &mut Store) -> Result<(), String> {
    let mut paused = LOCKED.load(Ordering::SeqCst);
    let mut settings = Settings::from_config(&io.config.borrow());
    store
        .prune_and_save(now(), settings.limits)
        .map_err(|e| e.to_string())?;
    // it started under a lock that should have found the history empty
    if paused && settings.forget_on_lock {
        forget_for_lock(store);
    }
    // a read that began before the history was forgotten must not bring its copy back
    let mut forgotten = 0u64;
    publish(io, store, paused);

    let conn = Connection::connect_to_env().map_err(|e| format!("no Wayland: {e}"))?;
    let (globals, mut queue) = registry_queue_init::<Wl>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let manager: Manager = globals
        .bind(&qh, 1..=1, ())
        .map_err(|_| "the compositor has no ext-data-control".to_string())?;
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|e| e.to_string())?;
    let device: Device = manager.get_data_device(&seat, &qh, ());

    let fd = AsyncFd::new(conn.as_fd().as_raw_fd()).map_err(|e| e.to_string())?;
    let mut wl = Wl::default();
    let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel::<Captured>();
    let mut own: Option<Source> = None;
    let mut prune = tokio::time::interval(Duration::from_secs(3600));
    prune.tick().await;
    let mut config = io.config.clone();

    io.state.modify(|s| s.status = Status::Ready);
    let result = loop {
        if let Err(e) = queue.dispatch_pending(&mut wl) {
            break Err(e.to_string());
        }
        if wl.finished {
            break Err("the compositor ended the data device".into());
        }
        if wl.source_cancelled {
            wl.source_cancelled = false;
            own = None;
            wl.payload.clear();
        }
        match wl.selection.take() {
            // The selection was cleared: nothing to keep.
            Some(None) | None => {}
            Some(Some(selected)) => {
                if paused || !settings.keep {
                    selected.offer.destroy();
                } else {
                    let time = now();
                    let (conn, tx, ignore) = (conn.clone(), done_tx.clone(), settings.ignore.clone());
                    let (secrets, since) = (settings.skip_secrets, forgotten);
                    tokio::spawn(async move {
                        let (offer, mimes) = (&selected.offer, &selected.mimes);
                        let copy = capture(&conn, offer, mimes, &ignore, secrets, time).await;
                        selected.offer.destroy();
                        let _ = conn.flush();
                        let _ = tx.send(Captured(copy, since));
                    });
                }
            }
        }
        if let Err(e) = conn.flush() {
            break Err(e.to_string());
        }

        tokio::select! {
            ready = fd.readable() => {
                let mut ready = match ready {
                    Ok(r) => r,
                    Err(e) => break Err(e.to_string()),
                };
                if let Some(read) = queue.prepare_read() {
                    // The same draining rule as the idle service: an empty read is `Ok(0)`
                    // with the system backend, and readiness must be cleared either way.
                    match read.read() {
                        Ok(_) => ready.clear_ready(),
                        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            ready.clear_ready();
                        }
                        Err(e) => break Err(format!("Wayland: {e}")),
                    }
                }
            }
            Some(Captured(copy, since)) = done_rx.recv() => {
                if let Some(copy) = copy {
                    if paused || !settings.keep || since != forgotten {
                        // Locked, forgotten or switched off while the read was running: drop it.
                    } else if let Err(e) = store.add(copy, settings.limits) {
                        tracing::warn!("clipboard: keeping a copy: {e}");
                    }
                    publish(io, store, paused);
                }
            }
            _ = prune.tick() => {
                if store.prune_and_save(now(), settings.limits).unwrap_or(false) {
                    publish(io, store, paused);
                }
            }
            changed = config.changed() => {
                if changed.is_err() {
                    break Ok(());
                }
                let next = Settings::from_config(&config.borrow_and_update());
                if next != settings {
                    settings = next;
                    if paused && settings.forget_on_lock {
                        forget_for_lock(store);
                        forgotten += 1;
                        publish(io, store, paused);
                    }
                    if store.prune_and_save(now(), settings.limits).unwrap_or(false) {
                        publish(io, store, paused);
                    }
                }
            }
            command = io.commands.recv() => {
                let Some(command) = command else { break Ok(()) };
                match command {
                    Command::Locked(on) => {
                        paused = on;
                        if on && settings.forget_on_lock {
                            forget_for_lock(store);
                            forgotten += 1;
                        }
                        publish(io, store, paused);
                    }
                    Command::CopySecret(text) => {
                        let source = offer_secret(&mut wl, &manager, &device, &qh, text);
                        if let Some(old) = own.replace(source) {
                            old.destroy();
                        }
                    }
                    Command::Select(id) => {
                        match put_back(store, &mut wl, &manager, &device, &qh, id) {
                            Ok(source) => {
                                if let Some(old) = own.replace(source) {
                                    old.destroy();
                                }
                            }
                            Err(e) => tracing::warn!("clipboard: putting entry {id} back: {e}"),
                        }
                        publish(io, store, paused);
                    }
                    other => {
                        let r = match other {
                            Command::Pin(id, on) => store.set_pinned(id, on).map(|_| ()),
                            Command::Delete(id) => store.delete(id).map(|_| ()),
                            Command::Clear { include_pinned } => {
                                forgotten += 1;
                                store.clear(include_pinned)
                            }
                            Command::Select(_) | Command::Locked(_) | Command::CopySecret(_) => Ok(()),
                        };
                        if let Err(e) = r {
                            tracing::warn!("clipboard: {e}");
                        }
                        publish(io, store, paused);
                    }
                }
            }
        }
    };
    if let Some(s) = own {
        s.destroy();
    }
    device.destroy();
    let _ = conn.flush();
    result
}

/// Become the selection's source with a secret: text under the usual text types, and the
/// password manager hint that tells every history (ours too) to skip it.
fn offer_secret(
    wl: &mut Wl,
    manager: &Manager,
    device: &Device,
    qh: &QueueHandle<Wl>,
    text: String,
) -> Source {
    let bytes = Arc::new(text.into_bytes());
    let mut payload: Vec<(String, Arc<Vec<u8>>)> = [
        "text/plain;charset=utf-8",
        "text/plain",
        "UTF8_STRING",
        "STRING",
        "TEXT",
    ]
    .into_iter()
    .map(|m| (m.to_owned(), bytes.clone()))
    .collect();
    payload.push((select::SECRET_HINT.to_owned(), Arc::new(b"secret".to_vec())));
    payload.push((OWN_MARKER.to_owned(), Arc::new(Vec::new())));
    let source = manager.create_data_source(qh, ());
    for (mime, _) in &payload {
        source.offer(mime.clone());
    }
    device.set_selection(Some(&source));
    wl.payload = payload;
    wl.source_cancelled = false;
    source
}

/// Become the selection's source with an entry's types.
fn put_back(
    store: &mut Store,
    wl: &mut Wl,
    manager: &Manager,
    device: &Device,
    qh: &QueueHandle<Wl>,
    id: u64,
) -> Result<Source, String> {
    let kind = store.get(id).ok_or("no such entry")?.kind;
    let parts = store.read(id).map_err(|e| e.to_string())?;
    let stored: Vec<String> = parts.iter().map(|(m, _)| m.clone()).collect();
    let types = select::offer_types(kind, &stored);
    let primary = Arc::new(parts[0].1.clone());
    let mut payload: Vec<(String, Arc<Vec<u8>>)> = Vec::new();
    for t in &types {
        let bytes = parts
            .iter()
            .find(|(m, _)| m.eq_ignore_ascii_case(t))
            .map_or_else(|| primary.clone(), |(_, b)| Arc::new(b.clone()));
        payload.push((t.clone(), bytes));
    }
    payload.push((OWN_MARKER.to_owned(), Arc::new(Vec::new())));

    let source = manager.create_data_source(qh, ());
    for (mime, _) in &payload {
        source.offer(mime.clone());
    }
    device.set_selection(Some(&source));
    wl.payload = payload;
    wl.source_cancelled = false;
    // It is on top now.
    if let Err(e) = store.touch(id, now()) {
        tracing::warn!("clipboard: {e}");
    }
    Ok(source)
}

/// Read what to keep of one selection. Nothing when it is a secret, comes from an ignored
/// app, is our own, or has no type we keep.
async fn capture(
    conn: &Connection,
    offer: &Offer,
    mimes: &[String],
    ignore: &[String],
    skip_secrets: bool,
    time: u64,
) -> Option<Copy> {
    if mimes.iter().any(|m| m == OWN_MARKER) {
        return None;
    }
    let plan = select::plan(mimes)?;
    if skip_secrets && select::has_secret_hint(mimes) {
        let hint = mimes
            .iter()
            .find(|m| m.eq_ignore_ascii_case(select::SECRET_HINT))?;
        match read_type(conn, offer, hint, 256, HINT_TIMEOUT).await {
            Ok(bytes) if select::hint_allows(&bytes) => {}
            // A secret, or a hint that can't be read or is empty: fail closed.
            _ => return None,
        }
    }
    if !ignore.is_empty() && select::ignored(focused_app().await.as_deref(), ignore) {
        return None;
    }
    let mut read = Vec::new();
    for (i, mime) in plan.mimes.iter().enumerate() {
        match read_type(conn, offer, mime, select::MAX_BYTES, READ_TIMEOUT).await {
            Ok(bytes) => read.push((mime.clone(), bytes)),
            Err(e) => {
                tracing::debug!("clipboard: {mime}: {e:?}");
                // The primary type decides; an extra the source won't give is just left out.
                if i == 0 {
                    return None;
                }
            }
        }
    }
    select::build(&plan, read, time)
}

async fn read_type(
    conn: &Connection,
    offer: &Offer,
    mime: &str,
    cap: usize,
    timeout: Duration,
) -> Result<Vec<u8>, wl::ReadError> {
    let (rx, tx) = wl::pipe().map_err(|e| wl::ReadError::Io(e.to_string()))?;
    offer.receive(mime.to_owned(), tx.as_fd());
    // The source gets its end through the compositor; ours must be closed or the read never
    // sees the end of the data.
    drop(tx);
    conn.flush().map_err(|e| wl::ReadError::Io(e.to_string()))?;
    wl::read_all(rx, cap, timeout).await
}

/// The focused window's app id, when the compositor says.
async fn focused_app() -> Option<String> {
    use hecate_ipc::{Payload, Request};
    match crate::ipc::compositor::request(Request::FocusedWindow).await {
        Ok(Payload::Window(Some(w))) => w.app_id,
        _ => None,
    }
}

#[cfg(test)]
mod tests;
