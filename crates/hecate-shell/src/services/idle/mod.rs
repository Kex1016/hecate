//! Idle, replacing `services/Idle.qml` and the monitors of `HecateIdle.qml`: one
//! ext-idle-notify notification per idle time in `hyprland.idle` (lock, screens off, suspend;
//! seconds, 0 = never) and the keep-awake inhibitor.
//!
//! The service only says which times have passed; what happens then (locking, turning the
//! screens off, suspending) is the idle panel's job, as it was `HecateIdle.qml`'s.
//! The notifications respect Wayland inhibitors, so keep-awake, video players, fullscreen games
//! and Crossroads' `Inhibit` hold all three off.
//!
//! S3 (plan part 3) adds the rules the compositor can't see, gathered in [`holds`]:
//! - `org.freedesktop.ScreenSaver` and Mutter's `IdleMonitor` ([`screensaver`]): `Inhibit`
//!   holds all three, `SimulateUserActivity` counts as input;
//! - a logind inhibitor on `idle` (logind's `BlockInhibited`, read every
//!   [`LOGIND_EVERY`]: logind sends no change signal for it);
//! - the shell's own ([`hold`]): a game holding a pad, Game Mode, a running capture;
//! - while the session is locked ([`set_locked`]), the screens turn off after
//!   `hyprland.idle.lockedScreenOff` seconds without input;
//! - input the compositor doesn't see (the pads) through [`activity`];
//! - `power.dim` seconds before the lock or the screens turning off, the screens dim ([`dim`]).
//!
//! It also runs [`login::buttons`](super::login::buttons) (the power button and the lid), since
//! it is the power side of the session that is always there.
//!
//! Keep-awake is a zwp-idle-inhibit inhibitor on a bare `wl_surface` of the service's own
//! Wayland connection (hecate takes an inhibitor on any surface), and it is remembered in
//! `$XDG_STATE_HOME/quickshell/states.json` under `idle.inhibit`, the key `Persistent.qml`
//! uses, so either shell starts with the other's choice.

pub mod dim;
pub mod holds;
pub mod screensaver;

use std::os::fd::{AsFd, AsRawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures::StreamExt;
use tokio::io::unix::AsyncFd;
use tokio::sync::watch;
use wayland_client::backend::WaylandError;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_compositor, wl_registry, wl_seat, wl_surface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::{ext_idle_notification_v1, ext_idle_notifier_v1};
use wayland_protocols::wp::idle_inhibit::zv1::client::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1};
use zbus::object_server::SignalEmitter;

use super::hub::{Backoff, Io, Publisher, Service, Status};
use crate::config::Config;
use holds::{DIM, LOCK, LOCKED_SCREEN_OFF, PROBE, PROBE_MS, SCREEN_OFF, SLOTS, SUSPEND, Want};
pub use holds::{Hold, Source};
use screensaver::Shared;

/// How often logind's `BlockInhibited` is read.
pub const LOGIND_EVERY: Duration = Duration::from_secs(5);

/// The idle times, in seconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Times {
    pub lock: u32,
    pub screen_off: u32,
    pub suspend: u32,
    /// While locked.
    pub locked_screen_off: u32,
    /// How long before the lock or the screens turning off they dim.
    pub dim: u32,
}

impl Times {
    pub fn from_config(config: &Config) -> Times {
        let idle = &config.hyprland.idle;
        let s = |v: i64| v.clamp(0, i64::from(u32::MAX / 1000)) as u32;
        Times {
            lock: s(idle.lock),
            screen_off: s(idle.screen_off),
            suspend: s(idle.suspend),
            locked_screen_off: s(idle.locked_screen_off),
            dim: s(config.power.dim),
        }
    }

    fn seconds(&self) -> holds::Seconds {
        holds::Seconds {
            lock: self.lock,
            screen_off: self.screen_off,
            suspend: self.suspend,
            locked_screen_off: self.locked_screen_off,
            dim: self.dim,
        }
    }
}

/// Which idle times have passed. Each drops back to false on the next input, and when a hold
/// starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Idled {
    pub lock: bool,
    pub screen_off: bool,
    pub suspend: bool,
    /// `lockedScreenOff` passed while locked.
    pub locked_screen_off: bool,
}

impl Idled {
    fn from_flags(f: [bool; SLOTS]) -> Idled {
        Idled {
            lock: f[LOCK],
            screen_off: f[SCREEN_OFF],
            suspend: f[SUSPEND],
            locked_screen_off: f[LOCKED_SCREEN_OFF],
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub times: Times,
    pub idled: Idled,
    /// The screens are dimmed.
    pub dimmed: bool,
    /// Keep-awake.
    pub inhibit: bool,
    /// False when the compositor has no zwp-idle-inhibit (keep-awake does nothing).
    pub can_inhibit: bool,
    /// What holds idle off now, besides Wayland inhibitors.
    pub holds: Vec<Hold>,
    /// The session is locked (as the compositor says).
    pub locked: bool,
    /// The service owns `org.freedesktop.ScreenSaver`.
    pub screensaver: bool,
}

#[derive(Debug)]
pub enum Command {
    /// Keep-awake on, off, or toggled (`None`). Remembered across restarts.
    Inhibit(Option<bool>),
}

/// What the shell's panels tell the service, kept while it isn't running.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ShellSide {
    /// [`Source::bit`]s.
    holds: u8,
    locked: bool,
}

fn shell() -> &'static watch::Sender<ShellSide> {
    static TX: OnceLock<watch::Sender<ShellSide>> = OnceLock::new();
    TX.get_or_init(|| watch::channel(ShellSide::default()).0)
}

/// A shell-side hold came on or went (the idle panel and the quick panel call it). Kept until
/// changed, so it counts from the moment the service starts.
pub fn hold(source: Source, on: bool) {
    shell().send_if_modified(|s| {
        let before = s.holds;
        if on {
            s.holds |= source.bit();
        } else {
            s.holds &= !source.bit();
        }
        s.holds != before
    });
}

/// Whether [`hold`] has `source` on.
#[cfg(test)]
pub fn holding(source: Source) -> bool {
    shell().borrow().holds & source.bit() != 0
}

/// The session lock came on or went, as the compositor reports it (`LockChanged`: on means
/// every output shows the lock).
pub fn set_locked(on: bool) {
    shell().send_if_modified(|s| std::mem::replace(&mut s.locked, on) != on);
}

/// Whether the compositor has confirmed the session lock.
pub fn locked() -> bool {
    shell().borrow().locked
}

/// Wait up to `timeout` for the session lock.
pub async fn wait_locked(timeout: Duration) -> bool {
    let mut rx = shell().subscribe();
    tokio::time::timeout(timeout, rx.wait_for(|s| s.locked))
        .await
        .is_ok_and(|r| r.is_ok())
}

/// Input hecate doesn't see (a pad, `SimulateUserActivity`): hecate's `notify_activity`, which
/// resets the idle times and wakes screens turned off for idle. At most once a second.
pub fn activity() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(Instant::now());
    }
    super::hub::runtime().spawn(async {
        if let Err(e) = crate::ipc::compositor::action(serde_json::json!("notify_activity")).await {
            tracing::debug!("idle: notify_activity: {e}");
        }
    });
}

/// Whether a logind inhibitor holds `idle` now.
static LOGIND_IDLE: AtomicBool = AtomicBool::new(false);

pub struct Idle;

impl Service for Idle {
    const NAME: &'static str = "idle";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let inhibit = load_inhibit();
        io.state.modify(|s| s.inhibit = inhibit);
        let shared = Arc::new(Shared::default());
        // The D-Bus side lives across compositor restarts.
        let _dbus = Abort(vec![
            super::hub::runtime()
                .spawn(serve_dbus(shared.clone(), io.state.clone()))
                .abort_handle(),
            super::hub::runtime()
                .spawn(watch_logind(shared.clone()))
                .abort_handle(),
            super::hub::runtime()
                .spawn(super::login::buttons::run(io.config.clone()))
                .abort_handle(),
        ]);
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            match serve(&mut io, &shared).await {
                Ok(()) => return,
                Err(e) => {
                    tracing::warn!("idle: {e}");
                    io.state.modify(|s| {
                        s.status = Status::Unavailable(e);
                        s.idled = Idled::default();
                        s.dimmed = false;
                    });
                }
            }
            // Commands while the compositor is away still count.
            while let Ok(c) = io.commands.try_recv() {
                apply(&io, c);
            }
            backoff.wait().await;
        }
    }
}

/// Aborts the side tasks when the service ends.
struct Abort(Vec<tokio::task::AbortHandle>);

impl Drop for Abort {
    fn drop(&mut self) {
        for t in &self.0 {
            t.abort();
        }
    }
}

fn apply(io: &Io<Idle>, command: Command) {
    let Command::Inhibit(on) = command;
    let on = on.unwrap_or(!io.state.get().inhibit);
    // Saved first, so whoever sees the state can read the file.
    if let Err(e) = save_inhibit(on) {
        tracing::warn!("idle: saving keep-awake: {e}");
    }
    io.state.modify(|s| s.inhibit = on);
}

/// Everything that holds idle off now.
fn gather(shared: &Shared, side: ShellSide) -> Vec<Hold> {
    let mut out = shared.holds();
    if LOGIND_IDLE.load(Ordering::Relaxed) {
        out.push(Hold::Logind);
    }
    for s in Source::ALL {
        if side.holds & s.bit() != 0 {
            out.push(s.hold());
        }
    }
    out
}

/// Serve `org.freedesktop.ScreenSaver` and Mutter's `IdleMonitor`, and say `ActiveChanged`
/// when the lock comes or goes. Retries while there is no session bus.
async fn serve_dbus(shared: Arc<Shared>, state: Publisher<State>) {
    let mut backoff = Backoff::default();
    loop {
        backoff.started();
        if let Err(e) = serve_dbus_once(&shared, &state).await {
            tracing::info!("idle: {}: {e}", screensaver::SCREENSAVER);
        }
        state.modify(|s| s.screensaver = false);
        backoff.wait().await;
    }
}

async fn serve_dbus_once(shared: &Arc<Shared>, state: &Publisher<State>) -> zbus::Result<()> {
    use screensaver::{IDLE_MONITOR, IDLE_MONITOR_PATH, IdleMonitor, PATHS, SCREENSAVER, ScreenSaver};
    use zbus::fdo::{DBusProxy, RequestNameFlags, RequestNameReply};

    let conn = zbus::connection::Builder::session()?
        .serve_at(PATHS[0], ScreenSaver(shared.clone()))?
        .serve_at(PATHS[1], ScreenSaver(shared.clone()))?
        .serve_at(IDLE_MONITOR_PATH, IdleMonitor(shared.clone()))?
        .build()
        .await?;
    let dbus = DBusProxy::new(&conn).await?;
    let mut owners = dbus.receive_name_owner_changed().await?;
    let mut acquired = dbus.receive_name_acquired().await?;
    let mut lost = dbus.receive_name_lost().await?;
    let flags = RequestNameFlags::AllowReplacement.into();
    let owned = matches!(
        conn.request_name_with_flags(SCREENSAVER, flags).await?,
        RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner
    );
    if !owned {
        tracing::info!("idle: {SCREENSAVER} is taken; waiting in the queue");
    }
    if let Err(e) = conn.request_name_with_flags(IDLE_MONITOR, flags).await {
        tracing::info!("idle: {IDLE_MONITOR}: {e}");
    }
    state.modify(|s| s.screensaver = owned);

    let emitters = PATHS
        .iter()
        .map(|p| SignalEmitter::new(&conn, *p).map(|e| e.into_owned()))
        .collect::<zbus::Result<Vec<_>>>()?;
    let mut side = shell().subscribe();
    loop {
        let locked = side.borrow_and_update().locked;
        if shared.set_locked(locked) {
            for e in &emitters {
                let _ = ScreenSaver::active_changed(e, locked).await;
            }
        }
        tokio::select! {
            changed = side.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
            }
            Some(signal) = owners.next() => {
                if let Ok(a) = signal.args()
                    && a.new_owner().is_none()
                    && a.name().starts_with(':')
                {
                    shared.vanished(a.name());
                }
            }
            Some(signal) = acquired.next() => {
                if signal.args().is_ok_and(|a| a.name() == SCREENSAVER) {
                    tracing::info!("idle: now serving {SCREENSAVER}");
                    state.modify(|s| s.screensaver = true);
                }
            }
            Some(signal) = lost.next() => {
                if signal.args().is_ok_and(|a| a.name() == SCREENSAVER) {
                    state.modify(|s| s.screensaver = false);
                }
            }
        }
    }
}

/// Read logind's `BlockInhibited` every [`LOGIND_EVERY`] (no change signal exists for it).
async fn watch_logind(shared: Arc<Shared>) {
    loop {
        let on = match block_inhibited().await {
            Ok(v) => holds::logind_holds_idle(&v),
            Err(e) => {
                tracing::debug!("idle: logind: {e}");
                false
            }
        };
        if LOGIND_IDLE.swap(on, Ordering::Relaxed) != on {
            tracing::info!(
                "idle: a logind inhibitor {} idle",
                if on { "holds" } else { "no longer holds" }
            );
            shared.changed.notify_one();
        }
        tokio::time::sleep(LOGIND_EVERY).await;
    }
}

async fn block_inhibited() -> zbus::Result<String> {
    let conn = super::hub::bus::system().await?;
    let reply = conn
        .call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.freedesktop.login1.Manager", "BlockInhibited"),
        )
        .await?;
    let v: zbus::zvariant::OwnedValue = reply.body().deserialize()?;
    String::try_from(v).map_err(Into::into)
}

/// What the Wayland events change.
struct Wl {
    /// Per slot, indexed like [`holds::plan`].
    idled: [bool; SLOTS],
    shared: Arc<Shared>,
}

/// Which slot a notification is for.
struct Slot(usize);

async fn serve(io: &mut Io<Idle>, shared: &Arc<Shared>) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("no Wayland: {e}"))?;
    let (globals, mut queue) = registry_queue_init::<Wl>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let notifier: ext_idle_notifier_v1::ExtIdleNotifierV1 = globals
        .bind(&qh, 1..=2, ())
        .map_err(|_| "the compositor has no ext-idle-notify".to_string())?;
    // v2's input-idle notifications ignore inhibitors (the locked screen-off, the idle time).
    let input_idle = notifier.version() >= 2;
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|e| e.to_string())?;
    let inhibit_manager: Option<zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1> =
        globals.bind(&qh, 1..=1, ()).ok();
    let surface: Option<wl_surface::WlSurface> = match &inhibit_manager {
        Some(_) => {
            let compositor: wl_compositor::WlCompositor =
                globals.bind(&qh, 1..=4, ()).map_err(|e| e.to_string())?;
            Some(compositor.create_surface(&qh, ()))
        }
        None => None,
    };

    let fd = AsyncFd::new(conn.as_fd().as_raw_fd()).map_err(|e| e.to_string())?;
    let mut wl = Wl {
        idled: [false; SLOTS],
        shared: shared.clone(),
    };
    let mut config = io.config.clone();
    let mut side = shell().subscribe();
    let mut slots: [Option<(Want, ext_idle_notification_v1::ExtIdleNotificationV1)>; SLOTS] =
        Default::default();
    let mut inhibitor: Option<zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1> = None;
    let can_inhibit = inhibit_manager.is_some();
    let mut dimmer = dim::Dimmer::default();

    let result = loop {
        // Bring the objects in line with the config, the holds and keep-awake.
        let times = Times::from_config(&config.borrow_and_update());
        let now_side = *side.borrow_and_update();
        let holds = gather(shared, now_side);
        let plan = holds::plan(times.seconds(), now_side.locked, holds::held(&holds), input_idle);
        for (i, want) in plan.into_iter().enumerate() {
            if slots[i].as_ref().map(|(w, _)| *w) == want {
                continue;
            }
            if let Some((_, n)) = slots[i].take() {
                n.destroy();
            }
            wl.idled[i] = false;
            if i == PROBE {
                shared.set_idle_since(None);
            }
            if let Some(w) = want {
                let n = if w.input {
                    notifier.get_input_idle_notification(w.ms, &seat, &qh, Slot(i))
                } else {
                    notifier.get_idle_notification(w.ms, &seat, &qh, Slot(i))
                };
                slots[i] = Some((w, n));
            }
        }
        let want = io.state.get().inhibit;
        match (&inhibit_manager, &surface, &inhibitor, want) {
            (Some(m), Some(s), None, true) => {
                inhibitor = Some(m.create_inhibitor(s, &qh, ()));
            }
            (_, _, Some(i), false) => {
                i.destroy();
                inhibitor = None;
            }
            _ => {}
        }

        if let Err(e) = queue.dispatch_pending(&mut wl) {
            break Err(e.to_string());
        }
        dimmer.set(wl.idled[DIM]);
        io.state.modify(|s| {
            s.status = Status::Ready;
            s.can_inhibit = can_inhibit;
            s.times = times;
            s.idled = Idled::from_flags(wl.idled);
            s.dimmed = wl.idled[DIM];
            s.holds = holds;
            s.locked = now_side.locked;
        });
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
                    // libwayland reads everything the socket holds, and with wayland-client's
                    // system backend an empty read is `Ok(0)`, not `WouldBlock`. Either way
                    // the socket is drained now: clear readiness, or `readable()` answers at
                    // once forever and the loop spins a core.
                    match read.read() {
                        Ok(_) => ready.clear_ready(),
                        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            ready.clear_ready();
                        }
                        Err(e) => break Err(format!("Wayland: {e}")),
                    }
                }
            }
            changed = config.changed() => {
                if changed.is_err() {
                    break Ok(());
                }
            }
            changed = side.changed() => {
                if changed.is_err() {
                    break Ok(());
                }
            }
            () = shared.changed.notified() => {}
            command = io.commands.recv() => match command {
                Some(c) => apply(io, c),
                None => break Ok(()),
            },
        }
    };
    if let Some(i) = inhibitor {
        i.destroy();
    }
    for (_, n) in slots.into_iter().flatten() {
        n.destroy();
    }
    shared.set_idle_since(None);
    let _ = conn.flush();
    result
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, Slot> for Wl {
    fn event(
        wl: &mut Wl,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        slot: &Slot,
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
        let idled = match event {
            ext_idle_notification_v1::Event::Idled => true,
            ext_idle_notification_v1::Event::Resumed => false,
            _ => return,
        };
        wl.idled[slot.0] = idled;
        if slot.0 == PROBE {
            // The probe fires PROBE_MS after the last input.
            let since = idled.then(|| Instant::now() - Duration::from_millis(u64::from(PROBE_MS)));
            wl.shared.set_idle_since(since);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wl {
    fn event(
        _: &mut Wl,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
    }
}

delegate_noop!(Wl: ext_idle_notifier_v1::ExtIdleNotifierV1);
delegate_noop!(Wl: ignore wl_seat::WlSeat);
delegate_noop!(Wl: wl_compositor::WlCompositor);
delegate_noop!(Wl: ignore wl_surface::WlSurface);
delegate_noop!(Wl: zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1);
delegate_noop!(Wl: zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1);

/// `Persistent.qml`'s file.
fn states_file() -> PathBuf {
    let dir = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"));
    dir.join("quickshell/states.json")
}

fn load_inhibit() -> bool {
    std::fs::read(states_file())
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("idle")?.get("inhibit")?.as_bool())
        .unwrap_or(false)
}

/// Sets `idle.inhibit`, keeping every other key of the file.
fn save_inhibit(on: bool) -> std::io::Result<()> {
    let path = states_file();
    let mut root = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    let obj = root.as_object_mut().expect("checked above");
    let idle = obj.entry("idle").or_insert_with(|| serde_json::json!({}));
    if !idle.is_object() {
        *idle = serde_json::json!({});
    }
    idle["inhibit"] = serde_json::Value::Bool(on);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&root)?)?;
    std::fs::rename(&tmp, &path)
}

#[cfg(test)]
mod tests;
