//! The D-Bus service: `org.hecate.SatchelHelper1` on the system bus.
//!
//! Every method asks polkit about its own action first (the caller is the bus name that sent the
//! message, which polkit resolves to a user and a process itself), and only then checks the path
//! and touches the disk. The password prompt belongs to the polkit agent of the caller's
//! session: the shell's. Polkit keeps no answer. A batch of files asks once by saying up front
//! what it will do (`Begin`, see `task`), and only that goes through without another prompt.
//!
//! Paths are byte strings (`ay`): a folder (absolute, plain) and one name in it. Copy takes the
//! source as a file descriptor the caller opened, so the helper reads only what the caller
//! could read itself.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zbus::export::ordered_stream::OrderedStreamExt;
use zbus::message::Header;
use zbus::zvariant::OwnedFd;
use zbus::{Connection, interface};

use crate::message;
use crate::names::*;
use crate::polkit::{self, Denied};
use crate::safe::{self, Real, Refused};
use crate::task::{self, Allowed, Wire};

/// "Keep the owner (or group) as it is" for `Chown`.
pub const KEEP: u32 = u32::MAX;

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.hecate.SatchelHelper.Error")]
pub enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    /// Polkit said no, or the user closed the password prompt.
    NotAuthorized(String),
    /// Refused before anything was touched: not a plain path, Nix's, a link.
    Refused(String),
    /// The name is taken (and the call said not to replace it).
    Exists(String),
    /// A rename across two file systems: copy instead.
    CrossDevice(String),
    /// The system call failed.
    Failed(String),
}

impl From<Denied> for Error {
    fn from(d: Denied) -> Self {
        match d {
            Denied::No(_) => Self::NotAuthorized(d.to_string()),
            Denied::Unavailable(_) => Self::Failed(d.to_string()),
        }
    }
}

impl From<Refused> for Error {
    fn from(r: Refused) -> Self {
        Self::Refused(r.to_string())
    }
}

impl From<safe::Error> for Error {
    fn from(e: safe::Error) -> Self {
        let text = e.to_string();
        match (&e, e.os_error()) {
            (safe::Error::Refused(_), _) => Self::Refused(text),
            (_, Some(libc::EEXIST)) | (_, Some(libc::ENOTEMPTY)) => Self::Exists(text),
            (_, Some(libc::EXDEV)) => Self::CrossDevice(text),
            _ => Self::Failed(text),
        }
    }
}

/// When the helper last had work, so the process can leave after a while: it is started by the
/// bus whenever someone calls.
#[derive(Default)]
pub struct Idle {
    started: Option<Instant>,
    last_ms: AtomicU64,
    busy: AtomicUsize,
}

impl Idle {
    pub fn new() -> Self {
        Self {
            started: Some(Instant::now()),
            ..Default::default()
        }
    }

    fn now_ms(&self) -> u64 {
        self.started.map(|s| s.elapsed().as_millis() as u64).unwrap_or(0)
    }

    fn enter(self: &Arc<Self>) -> Busy {
        self.busy.fetch_add(1, Ordering::SeqCst);
        self.last_ms.store(self.now_ms(), Ordering::SeqCst);
        Busy(self.clone())
    }

    /// Nothing is running and nothing has been for `after`.
    pub fn expired(&self, after: Duration) -> bool {
        self.busy.load(Ordering::SeqCst) == 0
            && self.now_ms().saturating_sub(self.last_ms.load(Ordering::SeqCst)) >= after.as_millis() as u64
    }
}

struct Busy(Arc<Idle>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.last_ms.store(self.0.now_ms(), Ordering::SeqCst);
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The running tasks, by the bus name that began each. A task keeps the helper from leaving: it
/// may wait for an answer from the user between two calls.
type Tasks = Arc<Mutex<HashMap<String, (Allowed, Busy)>>>;

pub struct Helper {
    idle: Arc<Idle>,
    tasks: Tasks,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn sender<'a>(hdr: &'a Header<'_>) -> Result<&'a str, Error> {
    hdr.sender()
        .map(|s| s.as_str())
        .ok_or_else(|| Error::NotAuthorized("a call without a sender".into()))
}

impl Helper {
    /// Lets a call through that the sender's task `covers`, and asks polkit about any other.
    async fn authorize(
        &self,
        conn: &Connection,
        hdr: &Header<'_>,
        action: &str,
        message: &str,
        covers: impl FnOnce(&Allowed) -> bool,
    ) -> Result<(), Error> {
        let sender = sender(hdr)?;
        let covered = lock(&self.tasks).get(sender).is_some_and(|(t, _)| covers(t));
        if !covered {
            polkit::check(conn, sender, action, message).await?;
        }
        Ok(())
    }
}

#[interface(name = "org.hecate.SatchelHelper1")]
impl Helper {
    /// Asks once for all of a task's changes. They then go through without a prompt until the
    /// caller leaves the bus or begins another task.
    async fn begin(
        &self,
        changes: Vec<Wire>,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), Error> {
        let busy = self.idle.enter();
        let sender = sender(&hdr)?;
        lock(&self.tasks).remove(sender);
        let changes = task::read(&changes)?;
        polkit::check(conn, sender, changes[0].action(), &message::task(&changes)).await?;
        tracing::info!("a task of {} changes for {sender}", changes.len());
        lock(&self.tasks).insert(sender.to_owned(), (Allowed::new(&changes), busy));
        // it may have left while the prompt was open, before there was a task to end
        let here = async {
            let name = zbus::names::BusName::try_from(sender)?;
            let bus = zbus::fdo::DBusProxy::new(conn).await?;
            zbus::Result::Ok(bus.name_has_owner(name).await?)
        };
        if !here.await.unwrap_or(false) {
            lock(&self.tasks).remove(sender);
        }
        Ok(())
    }

    /// Copies the regular file behind `source` to `dir/name`; returns the bytes written.
    async fn copy(
        &self,
        dir: Vec<u8>,
        name: Vec<u8>,
        source: OwnedFd,
        replace: bool,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<u64, Error> {
        let _busy = self.idle.enter();
        let (dir, name) = (safe::folder(&dir)?, safe::name(&name)?);
        let message = message::copy(&dir.join(&name), replace);
        self.authorize(conn, &hdr, ACTION_COPY, &message, |t| {
            t.write(&dir.join(&name), replace)
        })
        .await?;
        tracing::info!("copy into {}", dir.join(&name).display());
        Ok(safe::copy(&dir, &name, source.into(), replace, &Real)?)
    }

    /// Makes the folder `dir/name` with `mode`.
    async fn make_dir(
        &self,
        dir: Vec<u8>,
        name: Vec<u8>,
        mode: u32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), Error> {
        let _busy = self.idle.enter();
        let (dir, name) = (safe::folder(&dir)?, safe::name(&name)?);
        let message = message::make_dir(&dir.join(&name));
        self.authorize(conn, &hdr, ACTION_MKDIR, &message, |t| {
            t.write(&dir.join(&name), false)
        })
        .await?;
        tracing::info!("make {}", dir.join(&name).display());
        Ok(safe::mkdir(&dir, &name, mode, &Real)?)
    }

    /// Renames `from_dir/from` to `to_dir/to` on one file system.
    #[allow(clippy::too_many_arguments)]
    async fn rename(
        &self,
        from_dir: Vec<u8>,
        from: Vec<u8>,
        to_dir: Vec<u8>,
        to: Vec<u8>,
        replace: bool,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), Error> {
        let _busy = self.idle.enter();
        let (from_dir, from) = (safe::folder(&from_dir)?, safe::name(&from)?);
        let (to_dir, to) = (safe::folder(&to_dir)?, safe::name(&to)?);
        let message = message::rename(&from_dir.join(&from), &to_dir.join(&to), replace);
        self.authorize(conn, &hdr, ACTION_RENAME, &message, |t| {
            t.rename(&from_dir.join(&from), &to_dir.join(&to), replace)
        })
        .await?;
        tracing::info!(
            "rename {} to {}",
            from_dir.join(&from).display(),
            to_dir.join(&to).display()
        );
        Ok(safe::rename(&from_dir, &from, &to_dir, &to, replace, &Real)?)
    }

    /// Removes `dir/name` and everything in it, for good; returns how many entries went.
    async fn remove(
        &self,
        dir: Vec<u8>,
        name: Vec<u8>,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<u64, Error> {
        let _busy = self.idle.enter();
        let (dir, name) = (safe::folder(&dir)?, safe::name(&name)?);
        let message = message::remove(&dir.join(&name));
        self.authorize(conn, &hdr, ACTION_DELETE, &message, |t| {
            t.remove(&dir.join(&name))
        })
        .await?;
        tracing::info!("remove {}", dir.join(&name).display());
        Ok(safe::remove(&dir, &name, &Real)?)
    }

    /// Sets `dir/name`'s permission bits.
    async fn chmod(
        &self,
        dir: Vec<u8>,
        name: Vec<u8>,
        mode: u32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), Error> {
        let _busy = self.idle.enter();
        let (dir, name) = (safe::folder(&dir)?, safe::name(&name)?);
        let message = message::chmod(&dir.join(&name), mode);
        self.authorize(conn, &hdr, ACTION_CHMOD, &message, |t| {
            t.chmod(&dir.join(&name), mode)
        })
        .await?;
        tracing::info!("chmod {:o} {}", mode, dir.join(&name).display());
        Ok(safe::chmod(&dir, &name, mode, &Real)?)
    }

    /// Sets `dir/name`'s owner and group; `KEEP` (u32::MAX) keeps one.
    async fn chown(
        &self,
        dir: Vec<u8>,
        name: Vec<u8>,
        uid: u32,
        gid: u32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), Error> {
        let _busy = self.idle.enter();
        let (dir, name) = (safe::folder(&dir)?, safe::name(&name)?);
        let message = message::chown(&dir.join(&name), uid, gid);
        self.authorize(conn, &hdr, ACTION_CHOWN, &message, |t| {
            t.chown(&dir.join(&name), uid, gid)
        })
        .await?;
        let keep = |v: u32| (v != KEEP).then_some(v);
        tracing::info!("chown {uid}:{gid} {}", dir.join(&name).display());
        Ok(safe::chown(&dir, &name, keep(uid), keep(gid), &Real)?)
    }
}

pub async fn serve(builder: zbus::connection::Builder<'_>, idle: Arc<Idle>) -> zbus::Result<Connection> {
    let tasks = Tasks::default();
    let helper = Helper {
        idle,
        tasks: tasks.clone(),
    };
    // the name comes last: nobody begins a task before its end is watched for
    let conn = builder.serve_at(OBJECT_PATH, helper)?.build().await?;
    let mut owners = zbus::fdo::DBusProxy::new(&conn)
        .await?
        .receive_name_owner_changed()
        .await?;
    let watch = async move {
        while let Some(change) = owners.next().await {
            if let Ok(c) = change.args()
                && c.new_owner.is_none()
            {
                lock(&tasks).remove(c.name.as_str());
            }
        }
    };
    conn.executor()
        .spawn(watch, "ends the tasks of callers that left")
        .detach();
    conn.request_name(BUS_NAME).await?;
    Ok(conn)
}
