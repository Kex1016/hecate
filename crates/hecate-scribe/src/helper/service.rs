//! The D-Bus service: `org.hecate.ScribeHelper1` on the system bus.
//!
//! `Save` checks the path's shape and walks to it first (so a save that would be refused never
//! asks for a password), then asks polkit about [`super::ACTION`] for the bus name that sent the
//! message, then walks again and writes ([`super::write`]).

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use zbus::message::Header;
use zbus::zvariant::OwnedFd;
use zbus::{Connection, interface};

use super::polkit::{self, Denied};
use super::write::{Expect, FileId, Fs, Seen, WriteError, read_text};
use super::{MAX_BYTES, OBJECT_PATH, WireSeen};

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.hecate.ScribeHelper.Error")]
pub enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    /// Polkit said no, or the password prompt was closed.
    NotAuthorized(String),
    /// A malformed call.
    Invalid(String),
    /// A path the helper never writes.
    Refused(String),
    /// The file changed since it was opened.
    Stale(String),
    /// A system call failed.
    Failed(String),
}

impl From<WriteError> for Error {
    fn from(e: WriteError) -> Self {
        match e {
            WriteError::Invalid(m) => Error::Invalid(m),
            WriteError::Refused(m) => Error::Refused(m),
            WriteError::Stale(m) => Error::Stale(m),
            WriteError::Failed(m) => Error::Failed(m),
        }
    }
}

impl From<Denied> for Error {
    fn from(d: Denied) -> Self {
        match d {
            Denied::No(_) => Error::NotAuthorized(d.to_string()),
            Denied::Unavailable(_) => Error::Failed(d.to_string()),
        }
    }
}

/// When the helper last had work, so it can leave after a while.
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
    /// One save at a time.
    pub lock: Mutex<()>,
}

fn expect(exists: bool, (dev, ino, size, sec, nsec): WireSeen) -> Expect {
    if exists {
        Expect::Existing(Seen {
            id: FileId { dev, ino },
            size,
            mtime: (sec, nsec),
        })
    } else {
        Expect::New
    }
}

#[interface(name = "org.hecate.ScribeHelper1")]
impl Helper {
    /// Saves `text` (a memfd or regular file, read from offset 0) to `path`, which must be the
    /// file the editor opened, as it was then (`exists`, `seen`: device, inode, size, and
    /// modification time in seconds and nanoseconds), or still not exist (`exists` false).
    /// Returns the same five for the new file.
    async fn save(
        &self,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        path: String,
        text: OwnedFd,
        exists: bool,
        seen: WireSeen,
    ) -> Result<WireSeen, Error> {
        let _busy = self.idle.enter();
        let want = expect(exists, seen);
        let fs = Fs::system()?;
        // Refuse before asking for a password.
        fs.walk(&path, want)?;
        let Some(sender) = hdr.sender() else {
            return Err(Error::NotAuthorized("a call without a sender".into()));
        };
        polkit::check(conn, sender.as_str(), &path).await?;
        // only now: up to the cap, it is root's memory the caller fills
        let data = read_text(text.as_fd(), MAX_BYTES)?;
        let _one = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let new = fs.save(&path, &data, want)?;
        tracing::info!("saved {path} for {sender} ({} bytes)", data.len());
        Ok((new.id.dev, new.id.ino, new.size, new.mtime.0, new.mtime.1))
    }

    /// The interface version, for a client that wants to check what it talks to.
    #[zbus(property)]
    fn version(&self) -> u32 {
        2
    }
}

use std::os::fd::AsFd;

/// Serves the helper on a connection built by `builder` (the system bus in the binary).
pub async fn serve(builder: zbus::connection::Builder<'_>, idle: Arc<Idle>) -> zbus::Result<Connection> {
    builder
        .name(super::BUS_NAME)?
        .serve_at(
            OBJECT_PATH,
            Helper {
                idle,
                lock: Mutex::new(()),
            },
        )?
        .build()
        .await
}
