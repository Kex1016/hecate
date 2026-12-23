//! Scribe's side of the helper: the text into a sealed memfd, one `Save` call on the system
//! bus. Blocking (the password prompt can take minutes): call it off the UI thread.

use std::ffi::CString;
use std::io::Write;
use std::os::fd::{FromRawFd, OwnedFd};
use std::time::Duration;

use zbus::blocking::{Connection, connection};

use super::write::{Expect, FileId, Seen};
use super::{BUS_NAME, INTERFACE, OBJECT_PATH, WireSeen};

/// How long a save may wait, password prompt included.
const TIMEOUT: Duration = Duration::from_secs(600);

/// Why a save as root didn't happen. `code` is the helper's error name without its prefix
/// (`NotAuthorized`, `Refused`, `Stale`, ...) or `Unavailable` when the helper can't be reached.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SaveError {
    pub code: String,
    pub message: String,
}

impl SaveError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        SaveError {
            code: code.into(),
            message: message.into(),
        }
    }

    /// The user closed the password prompt or isn't an admin.
    pub fn not_authorized(&self) -> bool {
        self.code == "NotAuthorized"
    }
}

fn memfd(bytes: &[u8]) -> std::io::Result<OwnedFd> {
    let name = CString::new("scribe-save").expect("no NUL");
    // SAFETY: a valid C string; the flags are plain bits.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: memfd_create returned a new descriptor we own.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut f = std::fs::File::from(owned);
    f.write_all(bytes)?;
    let seals = libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL;
    use std::os::fd::AsRawFd;
    // SAFETY: an fd we own.
    if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_ADD_SEALS, seals) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OwnedFd::from(f))
}

/// Saves `bytes` to `path` (absolute, through real folders) as root. Returns the new file.
pub fn save_as_root(path: &str, bytes: &[u8], expect: Expect) -> Result<Seen, SaveError> {
    let fd =
        memfd(bytes).map_err(|e| SaveError::new("Failed", format!("could not hand over the text: {e}")))?;
    let conn = connection::Builder::system()
        .and_then(|b| b.method_timeout(TIMEOUT).build())
        .map_err(|e| SaveError::new("Unavailable", format!("no system bus: {e}")))?;
    call(&conn, path, fd, expect)
}

fn call(conn: &Connection, path: &str, fd: OwnedFd, expect: Expect) -> Result<Seen, SaveError> {
    let (exists, seen) = match expect {
        Expect::New => (false, WireSeen::default()),
        Expect::Existing(s) => (true, (s.id.dev, s.id.ino, s.size, s.mtime.0, s.mtime.1)),
    };
    let reply = conn.call_method(
        Some(BUS_NAME),
        OBJECT_PATH,
        Some(INTERFACE),
        "Save",
        &(path, zbus::zvariant::Fd::from(&fd), exists, seen),
    );
    match reply {
        Ok(m) => {
            let (dev, ino, size, sec, nsec): WireSeen = m
                .body()
                .deserialize()
                .map_err(|e| SaveError::new("Failed", format!("a strange reply: {e}")))?;
            Ok(Seen {
                id: FileId { dev, ino },
                size,
                mtime: (sec, nsec),
            })
        }
        Err(zbus::Error::MethodError(name, msg, _)) => {
            let n = name.as_str();
            let code = n
                .strip_prefix("org.hecate.ScribeHelper.Error.")
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if n == "org.freedesktop.DBus.Error.ServiceUnknown" {
                        "Unavailable".into()
                    } else {
                        n.rsplit('.').next().unwrap_or(n).to_owned()
                    }
                });
            let message = match (code.as_str(), msg) {
                ("Unavailable", _) => "the save-as-root helper isn't installed".to_string(),
                (_, Some(m)) => m,
                (_, None) => n.to_string(),
            };
            Err(SaveError { code, message })
        }
        Err(e) => Err(SaveError::new("Unavailable", e.to_string())),
    }
}
