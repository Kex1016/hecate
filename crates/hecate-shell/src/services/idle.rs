//! Idle, replacing `services/Idle.qml` and the monitors of `HecateIdle.qml`: one
//! ext-idle-notify notification per idle time in `hyprland.idle` (lock, screens off, suspend;
//! seconds, 0 = never) and the keep-awake inhibitor.
//!
//! The service only says which times have passed; what happens then (locking, turning the
//! screens off, suspending) is the idle panel's job (N13), as it is `HecateIdle.qml`'s today.
//! The notifications respect inhibitors, so keep-awake, video players and fullscreen games
//! hold all three off, as in QML.
//!
//! Keep-awake is a zwp-idle-inhibit inhibitor on a bare `wl_surface` of the service's own
//! Wayland connection (hecate takes an inhibitor on any surface), and it is remembered in
//! `$XDG_STATE_HOME/quickshell/states.json` under `idle.inhibit`, the key `Persistent.qml`
//! uses, so either shell starts with the other's choice.

use std::os::fd::{AsFd, AsRawFd};
use std::path::PathBuf;

use tokio::io::unix::AsyncFd;
use wayland_client::backend::WaylandError;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_compositor, wl_registry, wl_seat, wl_surface};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::{ext_idle_notification_v1, ext_idle_notifier_v1};
use wayland_protocols::wp::idle_inhibit::zv1::client::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1};

use super::hub::{Backoff, Io, Service, Status};
use crate::config::Config;

/// The three idle times, in the order of [`Times::seconds`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Times {
    pub lock: u32,
    pub screen_off: u32,
    pub suspend: u32,
}

impl Times {
    pub fn from_config(config: &Config) -> Times {
        let idle = &config.hyprland.idle;
        let s = |v: i64| v.clamp(0, i64::from(u32::MAX / 1000)) as u32;
        Times {
            lock: s(idle.lock),
            screen_off: s(idle.screen_off),
            suspend: s(idle.suspend),
        }
    }

    fn seconds(&self) -> [u32; 3] {
        [self.lock, self.screen_off, self.suspend]
    }
}

/// Which idle times have passed. Each drops back to false on the next input.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Idled {
    pub lock: bool,
    pub screen_off: bool,
    pub suspend: bool,
}

impl Idled {
    fn from_flags(f: [bool; 3]) -> Idled {
        Idled {
            lock: f[0],
            screen_off: f[1],
            suspend: f[2],
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub times: Times,
    pub idled: Idled,
    /// Keep-awake.
    pub inhibit: bool,
    /// False when the compositor has no zwp-idle-inhibit (keep-awake does nothing).
    pub can_inhibit: bool,
}

#[derive(Debug)]
pub enum Command {
    /// Keep-awake on, off, or toggled (`None`). Remembered across restarts.
    Inhibit(Option<bool>),
}

pub struct Idle;

impl Service for Idle {
    const NAME: &'static str = "idle";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let inhibit = load_inhibit();
        io.state.modify(|s| s.inhibit = inhibit);
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            match serve(&mut io).await {
                Ok(()) => return,
                Err(e) => {
                    tracing::warn!("idle: {e}");
                    io.state.modify(|s| {
                        s.status = Status::Unavailable(e);
                        s.idled = Idled::default();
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

fn apply(io: &Io<Idle>, command: Command) {
    let Command::Inhibit(on) = command;
    let on = on.unwrap_or(!io.state.get().inhibit);
    // Saved first, so whoever sees the state can read the file.
    if let Err(e) = save_inhibit(on) {
        tracing::warn!("idle: saving keep-awake: {e}");
    }
    io.state.modify(|s| s.inhibit = on);
}

/// What the Wayland events change.
#[derive(Default)]
struct Wl {
    /// Per time, indexed like [`Times::seconds`].
    idled: [bool; 3],
}

/// Which of the three times a notification is for.
struct Slot(usize);

async fn serve(io: &mut Io<Idle>) -> Result<(), String> {
    let conn = Connection::connect_to_env().map_err(|e| format!("no Wayland: {e}"))?;
    let (globals, mut queue) = registry_queue_init::<Wl>(&conn).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let notifier: ext_idle_notifier_v1::ExtIdleNotifierV1 = globals
        .bind(&qh, 1..=1, ())
        .map_err(|_| "the compositor has no ext-idle-notify".to_string())?;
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
    let mut wl = Wl::default();
    let mut config = io.config.clone();
    let mut times = None;
    let mut notifications: Vec<ext_idle_notification_v1::ExtIdleNotificationV1> = vec![];
    let mut inhibitor: Option<zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1> = None;
    let can_inhibit = inhibit_manager.is_some();

    let result = loop {
        // Bring the objects in line with the config and keep-awake.
        let now = Times::from_config(&config.borrow_and_update());
        if times != Some(now) {
            for n in notifications.drain(..) {
                n.destroy();
            }
            wl.idled = [false; 3];
            for (i, secs) in now.seconds().into_iter().enumerate() {
                if secs > 0 {
                    notifications.push(notifier.get_idle_notification(secs * 1000, &seat, &qh, Slot(i)));
                }
            }
            times = Some(now);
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
        io.state.modify(|s| {
            s.status = Status::Ready;
            s.can_inhibit = can_inhibit;
            s.times = now;
            s.idled = Idled::from_flags(wl.idled);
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
            command = io.commands.recv() => match command {
                Some(c) => apply(io, c),
                None => break Ok(()),
            },
        }
    };
    if let Some(i) = inhibitor {
        i.destroy();
    }
    for n in notifications {
        n.destroy();
    }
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
        match event {
            ext_idle_notification_v1::Event::Idled => wl.idled[slot.0] = true,
            ext_idle_notification_v1::Event::Resumed => wl.idled[slot.0] = false,
            _ => {}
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
