//! Removable drives (plan part 5), over udisks2 on the system bus. No UI: the toast, the
//! devices list and the LUKS dialog (S2) read [`State`] and send [`Command`]s.
//!
//! - **Mounting**: a removable filesystem (USB stick, card, external disk, a disc with data)
//!   is mounted with `Filesystem.Mount` as soon as the service sees it, unless its UUID is in
//!   `mounts.never` or the session is locked (then on unlock; see [`set_locked`]). The call
//!   asks udisks never to prompt (`auth.no_user_interaction`): the stock polkit rules let the
//!   active session mount removable media (H0 measured it on David's PC), and where they
//!   don't, a failed mount is a [`NoticeKind::MountFailed`], not a password dialog out of
//!   nowhere. A volume is tried once per plug: one the user unmounted is not mounted again
//!   until it is unplugged. Volumes already there when the service starts are mounted too.
//! - **LUKS**: a locked container shows as a device with `locked`. [`Command::Unlock`] takes
//!   the passphrase from the shell's dialog (zeroed after use, never logged); `remember` hands
//!   it to the keyring ([`keyring`]), and a remembered passphrase unlocks the container by
//!   itself when it is plugged in. The filesystem inside appears as its own device and is
//!   mounted like any other.
//! - **Eject**: unmount every volume of the drive, lock its containers, then `PowerOff` where
//!   the drive allows it (`Eject` for discs). When an unmount fails because the volume is
//!   busy, [`NoticeKind::EjectFailed`] names the processes holding it ([`holders`]).
//! - **Notices**: what the toast says is in [`State::notices`], oldest first with growing ids;
//!   a panel shows the ones past the id it last showed.
//!
//! Phones (MTP) and network shares stay with gvfs. `mounts.never` is the shell config's list of
//! volume UUIDs.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use futures::StreamExt;
use tokio::sync::mpsc;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, Value};
use zeroize::Zeroizing;

use super::dbus;
use super::hub::{Backoff, Handle, Io, Service, Status, bus};
use super::value::Props;
use crate::config::Config;

pub mod holders;
pub mod keyring;
pub mod model;

pub use holders::Holder;
use model::{BLOCK, DRIVE, ENCRYPTED, FILESYSTEM, Objects, Release};
pub use model::{Device, Medium};

const DEST: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";
/// Notices kept in the state.
const KEEP_NOTICES: usize = 8;

/// A passphrase in flight to `Encrypted.Unlock`: zeroed when dropped, and never printed.
pub struct Passphrase(Zeroizing<String>);

impl Passphrase {
    pub fn new(text: String) -> Passphrase {
        Passphrase(Zeroizing::new(text))
    }
}

impl std::fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Passphrase(..)")
    }
}

/// Something that happened that the user should hear of.
#[derive(Debug, Clone, PartialEq)]
pub enum NoticeKind {
    /// Mounted by this service: "<label> mounted · Open · Eject".
    Mounted {
        device: String,
        label: String,
        mount_point: String,
    },
    Unmounted {
        device: String,
        label: String,
    },
    /// Safe to remove.
    Ejected {
        label: String,
    },
    /// A locked container with no remembered passphrase: the shell asks for one.
    NeedsUnlock {
        device: String,
        label: String,
    },
    MountFailed {
        device: String,
        label: String,
        reason: String,
    },
    UnlockFailed {
        device: String,
        label: String,
        reason: String,
    },
    /// An unmount or eject failed; `holders` is who keeps the volume busy (may be empty).
    EjectFailed {
        device: String,
        label: String,
        reason: String,
        holders: Vec<Holder>,
    },
    /// The volume unlocked but the keyring would not keep the passphrase.
    RememberFailed {
        label: String,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub id: u64,
    pub kind: NoticeKind,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    /// Removable volumes, sorted by device node.
    pub devices: Vec<Device>,
    /// The latest notices, oldest first.
    pub notices: Vec<Notice>,
    /// Auto-mounting waits (the session is locked).
    pub paused: bool,
}

impl State {
    pub fn device(&self, path: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.path == path)
    }

    /// Volumes that are mounted now.
    pub fn mounted(&self) -> impl Iterator<Item = &Device> {
        self.devices.iter().filter(|d| d.is_mounted())
    }
}

/// Device paths are udisks object paths, as in [`Device::path`].
#[derive(Debug)]
pub enum Command {
    Mount(String),
    Unmount(String),
    /// Unmount everything on the device's drive, lock its containers, power off or eject.
    Eject(String),
    Unlock {
        device: String,
        passphrase: Passphrase,
        remember: bool,
    },
    /// The session locked or unlocked. See [`set_locked`].
    Locked(bool),
}

static LOCKED: AtomicBool = AtomicBool::new(false);

/// Tell the service the session locked (nothing mounts) or unlocked (what waited mounts).
/// A no-op for the service when it isn't running; it reads the flag when it starts.
pub fn set_locked(on: bool) {
    let before = LOCKED.swap(on, Ordering::SeqCst);
    if before != on && Handle::<Udisks>::is_running() {
        Handle::<Udisks>::get().send(Command::Locked(on));
    }
}

/// `mounts.never`: volume UUIDs that are never mounted by themselves.
pub fn never_from_config(config: &Config) -> Vec<String> {
    config
        .mounts
        .never
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Whether the session is locked as far as the service knows.
pub fn is_locked() -> bool {
    LOCKED.load(Ordering::SeqCst)
}

pub struct Udisks;

impl Service for Udisks {
    const NAME: &'static str = "udisks";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = watch(&mut io).await {
                tracing::warn!("udisks: {e}");
                io.state.modify(|s| {
                    s.status = Status::Unavailable(e.to_string());
                    s.devices.clear();
                });
            }
            backoff.wait().await;
        }
    }
}

/// The end of a task that ran off the loop.
struct Done {
    /// Devices to stop marking busy.
    devices: Vec<String>,
    notice: Option<NoticeKind>,
}

/// Everything the loop keeps between events.
struct Ctx {
    objects: Objects,
    /// Volumes already tried this plug (mounted or failed): not tried again.
    attempted: HashSet<String>,
    /// Containers already offered an unlock this plug.
    unlock_tried: HashSet<String>,
    busy: HashSet<String>,
    never: Vec<String>,
    paused: bool,
    next_notice: u64,
}

type Managed = HashMap<OwnedObjectPath, BTreeMap<String, Props>>;

async fn load(conn: &Connection) -> zbus::Result<Objects> {
    let managed: Managed = conn
        .call_method(
            Some(DEST),
            ROOT,
            Some("org.freedesktop.DBus.ObjectManager"),
            "GetManagedObjects",
            &(),
        )
        .await?
        .body()
        .deserialize()?;
    Ok(managed
        .into_iter()
        .map(|(p, ifaces)| (p.to_string(), ifaces))
        .collect())
}

fn publish(io: &Io<Udisks>, ctx: &Ctx) {
    let mut devices = model::volumes(&ctx.objects);
    for d in &mut devices {
        d.busy = ctx.busy.contains(&d.path);
    }
    io.state.modify(|s| {
        s.status = Status::Ready;
        s.devices = devices;
        s.paused = ctx.paused;
    });
}

fn notify(io: &Io<Udisks>, ctx: &mut Ctx, kind: NoticeKind) {
    ctx.next_notice += 1;
    let id = ctx.next_notice;
    io.state.modify(|s| {
        s.notices.push(Notice { id, kind });
        let extra = s.notices.len().saturating_sub(KEEP_NOTICES);
        s.notices.drain(..extra);
    });
}

async fn watch(io: &mut Io<Udisks>) -> zbus::Result<()> {
    let conn = bus::system().await?;
    let mut owner = dbus::owner_changes(&conn, DEST).await?;
    // One stream, so udisks' signals are handled in the order it sent them (a mount's
    // MountPoints change after the Filesystem interface's InterfacesAdded, never before).
    let mut signals = dbus::all_signals(&conn, DEST, ROOT).await?;
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<Done>();
    let mut config = io.config.clone();

    // Asking activates udisksd when it isn't running.
    let objects = load(&conn).await?;
    let mut ctx = Ctx {
        objects,
        attempted: HashSet::new(),
        unlock_tried: HashSet::new(),
        busy: HashSet::new(),
        never: never_from_config(&config.borrow()),
        paused: LOCKED.load(Ordering::SeqCst),
        // the panel has seen the notices up to here, whichever daemon they were about
        next_notice: io.state.get().notices.last().map_or(0, |n| n.id),
    };
    publish(io, &ctx);
    automount(&mut ctx, &conn, &done_tx);

    loop {
        tokio::select! {
            Some(up) = owner.next() => {
                if !up {
                    return Err(zbus::Error::Failure("udisks2 went away".into()));
                }
                ctx.objects = load(&conn).await?;
                publish(io, &ctx);
                automount(&mut ctx, &conn, &done_tx);
            }
            Some(m) = signals.next() => {
                let iface = m.header().interface().map(|i| i.to_string()).unwrap_or_default();
                let member = m.header().member().map(|i| i.to_string()).unwrap_or_default();
                match (iface.as_str(), member.as_str()) {
                    ("org.freedesktop.DBus.Properties", "PropertiesChanged") => {
                        let Some(c) = dbus::prop_change(&m) else { continue };
                        let known = ctx.objects.get_mut(c.path.as_str()).and_then(|i| i.get_mut(c.iface.as_str()));
                        if let Some(props) = known {
                            props.extend(c.changed);
                            for gone in &c.invalidated {
                                props.remove(gone);
                            }
                            publish(io, &ctx);
                        }
                    }
                    ("org.freedesktop.DBus.ObjectManager", "InterfacesAdded") => {
                        if let Ok((path, ifaces)) = m.body().deserialize::<(OwnedObjectPath, BTreeMap<String, Props>)>() {
                            let entry = ctx.objects.entry(path.to_string()).or_default();
                            for (iface, props) in ifaces {
                                entry.entry(iface).or_default().extend(props);
                            }
                            publish(io, &ctx);
                            automount(&mut ctx, &conn, &done_tx);
                        }
                    }
                    ("org.freedesktop.DBus.ObjectManager", "InterfacesRemoved") => {
                        if let Ok((path, ifaces)) = m.body().deserialize::<(OwnedObjectPath, Vec<String>)>() {
                            let key = path.to_string();
                            if let Some(entry) = ctx.objects.get_mut(&key) {
                                for i in &ifaces {
                                    entry.remove(i);
                                }
                                if entry.is_empty() {
                                    ctx.objects.remove(&key);
                                }
                            }
                            // Unplugged (or gone): it is a new plug when it comes back.
                            if !ctx.objects.contains_key(&key) || !ctx.objects[&key].contains_key(BLOCK) {
                                ctx.attempted.remove(&key);
                                ctx.unlock_tried.remove(&key);
                                ctx.busy.remove(&key);
                            } else if ifaces.iter().any(|i| i == FILESYSTEM) {
                                // Another disc in the same drive is a new plug as well.
                                ctx.attempted.remove(&key);
                            }
                            publish(io, &ctx);
                        }
                    }
                    _ => {}
                }
            }
            Some(done) = done_rx.recv() => {
                for d in &done.devices {
                    ctx.busy.remove(d);
                }
                if let Some(kind) = done.notice {
                    notify(io, &mut ctx, kind);
                }
                publish(io, &ctx);
            }
            changed = config.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                ctx.never = never_from_config(&config.borrow_and_update());
            }
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                run_command(&mut ctx, &conn, &done_tx, command);
                publish(io, &ctx);
            }
        }
    }
}

/// Start what the volumes in view call for: mount the new ones, unlock the remembered ones,
/// ask for the passphrases that aren't.
fn automount(ctx: &mut Ctx, conn: &Connection, done: &mpsc::UnboundedSender<Done>) {
    if ctx.paused {
        return;
    }
    for d in model::volumes(&ctx.objects) {
        if ctx.busy.contains(&d.path) {
            continue;
        }
        let uuid = d.uuid.to_lowercase();
        let container_uuid = d
            .container
            .as_deref()
            .and_then(|c| ctx.objects.get(c)?.get(BLOCK)?.get("IdUUID"))
            .and_then(|v| super::value::str(v))
            .unwrap_or_default()
            .to_lowercase();
        let never = ctx.never.iter().any(|n| {
            (!uuid.is_empty() && *n == uuid) || (!container_uuid.is_empty() && *n == container_uuid)
        });
        if never {
            continue;
        }
        if d.locked && ctx.unlock_tried.insert(d.path.clone()) {
            ctx.busy.insert(d.path.clone());
            spawn_remembered_unlock(conn, done, d);
        } else if d.can_mount() && ctx.attempted.insert(d.path.clone()) {
            ctx.busy.insert(d.path.clone());
            let (conn, done) = (conn.clone(), done.clone());
            tokio::spawn(async move {
                let _ = done.send(mount_op(&conn, &d, true).await);
            });
        }
    }
}

fn spawn_remembered_unlock(conn: &Connection, done: &mpsc::UnboundedSender<Done>, d: Device) {
    let (conn, done) = (conn.clone(), done.clone());
    tokio::spawn(async move {
        let remembered = match bus::session().await {
            Ok(session) => keyring::lookup(&session, &d.uuid).await,
            Err(_) => None,
        };
        let outcome = match remembered {
            Some(pass) => unlock_op(&conn, &d, &pass, false).await,
            None => Done {
                devices: vec![d.path.clone()],
                notice: Some(NoticeKind::NeedsUnlock {
                    device: d.path.clone(),
                    label: d.label.clone(),
                }),
            },
        };
        let _ = done.send(outcome);
    });
}

fn run_command(ctx: &mut Ctx, conn: &Connection, done: &mpsc::UnboundedSender<Done>, command: Command) {
    let devices = model::volumes(&ctx.objects);
    let find = |path: &str| devices.iter().find(|d| d.path == path).cloned();
    match command {
        Command::Locked(on) => {
            ctx.paused = on;
            if !on {
                automount(ctx, conn, done);
            }
        }
        Command::Mount(path) => {
            let Some(d) = find(&path).filter(|d| d.can_mount() && !ctx.busy.contains(&path)) else {
                return;
            };
            ctx.busy.insert(path.clone());
            ctx.attempted.insert(path);
            let (conn, done) = (conn.clone(), done.clone());
            tokio::spawn(async move {
                let _ = done.send(mount_op(&conn, &d, false).await);
            });
        }
        Command::Unmount(path) => {
            let Some(d) = find(&path).filter(|d| d.is_mounted() && !ctx.busy.contains(&path)) else {
                return;
            };
            ctx.busy.insert(path);
            let (conn, done) = (conn.clone(), done.clone());
            tokio::spawn(async move {
                let _ = done.send(unmount_op(&conn, &d).await);
            });
        }
        Command::Eject(path) => {
            let Some(first) = find(&path) else { return };
            let group: Vec<Device> = devices
                .iter()
                .filter(|d| d.drive == first.drive)
                .cloned()
                .collect();
            if group.iter().any(|d| ctx.busy.contains(&d.path)) {
                return;
            }
            let release = model::release(&ctx.objects, &first.drive);
            for d in &group {
                ctx.busy.insert(d.path.clone());
            }
            let (conn, done) = (conn.clone(), done.clone());
            tokio::spawn(async move {
                let _ = done.send(eject_op(&conn, group, release).await);
            });
        }
        Command::Unlock {
            device,
            passphrase,
            remember,
        } => {
            let Some(d) = find(&device).filter(|d| d.locked && !ctx.busy.contains(&device)) else {
                return;
            };
            ctx.busy.insert(device);
            let (conn, done) = (conn.clone(), done.clone());
            tokio::spawn(async move {
                let _ = done.send(unlock_op(&conn, &d, &passphrase.0, remember).await);
            });
        }
    }
}

/// A method error's name and message, as text for a toast.
fn reason(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(_, Some(msg), _) => msg.clone(),
        zbus::Error::MethodError(name, None, _) => name.to_string(),
        other => other.to_string(),
    }
}

fn is_error(e: &zbus::Error, suffix: &str) -> bool {
    matches!(e, zbus::Error::MethodError(name, _, _) if name.as_str().ends_with(suffix))
}

fn options(no_interaction: bool) -> HashMap<&'static str, Value<'static>> {
    let mut o = HashMap::new();
    if no_interaction {
        o.insert("auth.no_user_interaction", Value::Bool(true));
    }
    o
}

async fn mount_op(conn: &Connection, d: &Device, auto: bool) -> Done {
    let r = conn
        .call_method(
            Some(DEST),
            d.path.as_str(),
            Some(FILESYSTEM),
            "Mount",
            &(options(auto),),
        )
        .await;
    let notice = match r {
        Ok(reply) => match reply.body().deserialize::<String>() {
            Ok(mount_point) => Some(NoticeKind::Mounted {
                device: d.path.clone(),
                label: d.label.clone(),
                mount_point,
            }),
            Err(e) => Some(NoticeKind::MountFailed {
                device: d.path.clone(),
                label: d.label.clone(),
                reason: e.to_string(),
            }),
        },
        // Someone else got there first: nothing to say.
        Err(e) if is_error(&e, "AlreadyMounted") => None,
        Err(e) => {
            tracing::info!("udisks: mounting {}: {}", d.node, reason(&e));
            Some(NoticeKind::MountFailed {
                device: d.path.clone(),
                label: d.label.clone(),
                reason: reason(&e),
            })
        }
    };
    Done {
        devices: vec![d.path.clone()],
        notice,
    }
}

/// Unmount one volume. `Err` carries what to tell, with the holders when it was busy.
async fn unmount(conn: &Connection, d: &Device) -> Result<(), NoticeKind> {
    match conn
        .call_method(
            Some(DEST),
            d.path.as_str(),
            Some(FILESYSTEM),
            "Unmount",
            &(options(false),),
        )
        .await
    {
        Ok(_) => Ok(()),
        // Not mounted any more: that is what was asked.
        Err(e) if is_error(&e, "NotMounted") => Ok(()),
        Err(e) => {
            let holders = if is_error(&e, "DeviceBusy") {
                let mounts = d.mount_points.clone();
                tokio::task::spawn_blocking(move || holders::holders(&mounts))
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Err(NoticeKind::EjectFailed {
                device: d.path.clone(),
                label: d.label.clone(),
                reason: reason(&e),
                holders,
            })
        }
    }
}

async fn unmount_op(conn: &Connection, d: &Device) -> Done {
    let notice = match unmount(conn, d).await {
        Ok(()) => NoticeKind::Unmounted {
            device: d.path.clone(),
            label: d.label.clone(),
        },
        Err(n) => n,
    };
    Done {
        devices: vec![d.path.clone()],
        notice: Some(notice),
    }
}

async fn eject_op(conn: &Connection, group: Vec<Device>, release: Release) -> Done {
    let paths: Vec<String> = group.iter().map(|d| d.path.clone()).collect();
    let label = group.first().map(|d| d.label.clone()).unwrap_or_default();
    let device = group.first().map(|d| d.path.clone()).unwrap_or_default();
    let fail = |notice: NoticeKind| Done {
        devices: paths.clone(),
        notice: Some(notice),
    };
    for d in group.iter().filter(|d| d.is_mounted()) {
        if let Err(n) = unmount(conn, d).await {
            return fail(n);
        }
    }
    for container in group.iter().filter_map(|d| d.container.clone()) {
        if let Err(e) = conn
            .call_method(
                Some(DEST),
                container.as_str(),
                Some(ENCRYPTED),
                "Lock",
                &(options(false),),
            )
            .await
            && !is_error(&e, "NotUnlocked")
        {
            return fail(NoticeKind::EjectFailed {
                device,
                label,
                reason: reason(&e),
                holders: Vec::new(),
            });
        }
    }
    let drive = group.first().map(|d| d.drive.clone()).unwrap_or_default();
    let method = match release {
        Release::Eject => Some("Eject"),
        Release::PowerOff => Some("PowerOff"),
        Release::None => None,
    };
    if let Some(method) = method
        && let Err(e) = conn
            .call_method(
                Some(DEST),
                drive.as_str(),
                Some(DRIVE),
                method,
                &(options(false),),
            )
            .await
    {
        return fail(NoticeKind::EjectFailed {
            device,
            label,
            reason: reason(&e),
            holders: Vec::new(),
        });
    }
    Done {
        devices: paths,
        notice: Some(if method.is_some() {
            NoticeKind::Ejected { label }
        } else {
            NoticeKind::Unmounted { device, label }
        }),
    }
}

async fn unlock_op(conn: &Connection, d: &Device, passphrase: &Zeroizing<String>, remember: bool) -> Done {
    let r = conn
        .call_method(
            Some(DEST),
            d.path.as_str(),
            Some(ENCRYPTED),
            "Unlock",
            &(passphrase.as_str(), options(false)),
        )
        .await;
    let notice = match r {
        Ok(_) => {
            if remember {
                match bus::session().await {
                    Ok(session) => keyring::store(&session, &d.uuid, &d.label, passphrase)
                        .await
                        .err(),
                    Err(e) => Some(e.to_string()),
                }
                .map(|reason| NoticeKind::RememberFailed {
                    label: d.label.clone(),
                    reason,
                })
            } else {
                None
            }
        }
        Err(e) => Some(NoticeKind::UnlockFailed {
            device: d.path.clone(),
            label: d.label.clone(),
            reason: reason(&e),
        }),
    };
    Done {
        devices: vec![d.path.clone()],
        notice,
    }
}

#[cfg(test)]
mod tests;
