//! The D-Bus service: `org.hecate.SatchelHelper1` on the system bus.
//!
//! Every method asks polkit about its own action first (the caller is the bus name that sent the
//! message, which polkit resolves to a user and a process itself), and only then checks the path
//! and touches the disk. The password prompt belongs to the polkit agent of the caller's
//! session: the shell's. The actions are `auth_admin_keep` for an active session, so a batch of
//! files asks once.
//!
//! Paths are byte strings (`ay`): a folder (absolute, plain) and one name in it. Copy takes the
//! source as a file descriptor the caller opened, so the helper reads only what the caller
//! could read itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use zbus::message::Header;
use zbus::zvariant::OwnedFd;
use zbus::{Connection, interface};

use crate::message;
use crate::names::*;
use crate::polkit::{self, Denied};
use crate::safe::{self, Real, Refused};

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

    fn enter(&self) -> Busy<'_> {
        self.busy.fetch_add(1, Ordering::SeqCst);
        self.last_ms.store(self.now_ms(), Ordering::SeqCst);
        Busy(self)
    }

    /// Nothing is running and nothing has been for `after`.
    pub fn expired(&self, after: Duration) -> bool {
        self.busy.load(Ordering::SeqCst) == 0
            && self.now_ms().saturating_sub(self.last_ms.load(Ordering::SeqCst)) >= after.as_millis() as u64
    }
}

struct Busy<'a>(&'a Idle);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.last_ms.store(self.0.now_ms(), Ordering::SeqCst);
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct Helper {
    pub idle: Arc<Idle>,
}

async fn authorize(conn: &Connection, hdr: &Header<'_>, action: &str, message: &str) -> Result<(), Error> {
    let Some(sender) = hdr.sender() else {
        return Err(Error::NotAuthorized("a call without a sender".into()));
    };
    polkit::check(conn, sender.as_str(), action, message).await?;
    Ok(())
}

#[interface(name = "org.hecate.SatchelHelper1")]
impl Helper {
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
        authorize(conn, &hdr, ACTION_COPY, &message).await?;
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
        authorize(conn, &hdr, ACTION_MKDIR, &message).await?;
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
        authorize(conn, &hdr, ACTION_RENAME, &message).await?;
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
        authorize(conn, &hdr, ACTION_DELETE, &message).await?;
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
        authorize(conn, &hdr, ACTION_CHMOD, &message).await?;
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
        authorize(conn, &hdr, ACTION_CHOWN, &message).await?;
        let keep = |v: u32| (v != KEEP).then_some(v);
        tracing::info!("chown {uid}:{gid} {}", dir.join(&name).display());
        Ok(safe::chown(&dir, &name, keep(uid), keep(gid), &Real)?)
    }
}

pub async fn serve(builder: zbus::connection::Builder<'_>, idle: Arc<Idle>) -> zbus::Result<Connection> {
    builder
        .name(BUS_NAME)?
        .serve_at(OBJECT_PATH, Helper { idle })?
        .build()
        .await
}
