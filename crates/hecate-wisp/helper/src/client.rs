//! The caller's side: a typed proxy for Wisp (and anything else) to call the helper with.

use zbus::proxy;

use crate::names::{BUS_NAME, OBJECT_PATH};
use crate::service::Outcome;

/// `org.hecate.WispHelper1`. Targets are `(pid, start_time)` as `hecate-sysinfo` lists them.
#[proxy(
    interface = "org.hecate.WispHelper1",
    default_service = "org.hecate.WispHelper",
    default_path = "/org/hecate/WispHelper"
)]
pub trait Helper {
    fn signal(&self, targets: &[(u32, u64)], signal: i32) -> zbus::Result<Vec<Outcome>>;
    fn renice(&self, targets: &[(u32, u64)], nice: i32) -> zbus::Result<Vec<Outcome>>;
    fn set_io_priority(&self, targets: &[(u32, u64)], class: u32, level: u32) -> zbus::Result<Vec<Outcome>>;
    fn stop_unit(&self, name: &str) -> zbus::Result<()>;
    fn kill_unit(&self, name: &str, signal: i32) -> zbus::Result<()>;
    fn set_unit_weights(&self, name: &str, cpu_weight: u64, io_weight: u64) -> zbus::Result<()>;
}

/// What happened to one target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    /// The process ended before the helper got to it.
    Gone,
    /// The pid belongs to another process now: the list the caller worked from is out of date.
    Stale,
    /// Not something the helper acts on (pid 1, a kernel thread, itself).
    Refused,
    Failed,
}

pub fn status(code: &str) -> Status {
    match code {
        "ok" => Status::Ok,
        "gone" => Status::Gone,
        "stale" => Status::Stale,
        "refused" => Status::Refused,
        _ => Status::Failed,
    }
}

/// The error name of a refused password prompt or a denied polkit check.
pub const NOT_AUTHORIZED: &str = "org.hecate.WispHelper.Error.NotAuthorized";

/// Whether an error from a call is polkit saying no (so the app says "not allowed" rather than
/// "failed").
pub fn is_not_authorized(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::MethodError(name, _, _) if name.as_str() == NOT_AUTHORIZED)
}

/// Where the helper lives, for a caller that builds its own proxy.
pub fn destination() -> (&'static str, &'static str) {
    (BUS_NAME, OBJECT_PATH)
}
