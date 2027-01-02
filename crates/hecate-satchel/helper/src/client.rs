//! The caller's side: a blocking proxy for Satchel to call the helper with.

use zbus::proxy;
use zbus::zvariant::Fd;

/// `org.hecate.SatchelHelper1`: folders are absolute plain paths, names one component, both as
/// bytes.
#[proxy(
    interface = "org.hecate.SatchelHelper1",
    default_service = "org.hecate.SatchelHelper",
    default_path = "/org/hecate/SatchelHelper"
)]
pub trait Helper {
    /// What the calls of this connection will do, asked for in one prompt
    /// ([`crate::task::Change::wire`]).
    fn begin(&self, changes: &[crate::task::Wire]) -> zbus::Result<()>;
    fn copy(&self, dir: &[u8], name: &[u8], source: Fd<'_>, replace: bool) -> zbus::Result<u64>;
    fn make_dir(&self, dir: &[u8], name: &[u8], mode: u32) -> zbus::Result<()>;
    fn rename(
        &self,
        from_dir: &[u8],
        from: &[u8],
        to_dir: &[u8],
        to: &[u8],
        replace: bool,
    ) -> zbus::Result<()>;
    fn remove(&self, dir: &[u8], name: &[u8]) -> zbus::Result<u64>;
    fn chmod(&self, dir: &[u8], name: &[u8], mode: u32) -> zbus::Result<()>;
    fn chown(&self, dir: &[u8], name: &[u8], uid: u32, gid: u32) -> zbus::Result<()>;
}

/// What a failed call came to, by its D-Bus error name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Polkit said no, or the password prompt was closed.
    NotAuthorized,
    /// Refused before anything was touched (Nix's, a link, not a plain path).
    Refused,
    Exists,
    CrossDevice,
    /// The helper isn't installed (no such name on the system bus).
    Missing,
    Failed,
}

pub fn kind(e: &zbus::Error) -> Kind {
    match e {
        zbus::Error::MethodError(name, _, _) => match name.as_str().rsplit('.').next() {
            Some("NotAuthorized") => Kind::NotAuthorized,
            Some("Refused") => Kind::Refused,
            Some("Exists") => Kind::Exists,
            Some("CrossDevice") => Kind::CrossDevice,
            Some("ServiceUnknown") | Some("NameHasNoOwner") => Kind::Missing,
            _ => Kind::Failed,
        },
        _ => Kind::Failed,
    }
}

/// The message of a failed call, without the D-Bus error name.
pub fn message(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(_, Some(m), _) => m.clone(),
        e => e.to_string(),
    }
}
