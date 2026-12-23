//! The D-Bus service: `org.hecate.WispHelper1` on the system bus.
//!
//! Every method asks polkit about its own action first (the caller is the bus name that sent the
//! message, which polkit resolves to a user and a process itself), saying which processes or
//! which unit it is for ([`crate::message`]), and only then touches one. The password prompt belongs to the polkit agent of the caller's session:
//! the shell's.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use zbus::message::Header;
use zbus::{Connection, interface};

use crate::message;
use crate::names::*;
use crate::polkit::{self, Denied};
use crate::target::{SIGNALS, Target, TargetError, Verified};
use crate::unit::{self, ManagerProxy};

/// Most targets in one call.
pub const MAX_TARGETS: usize = 512;

/// polkit keeps the authorization for a priority or weight change (`auth_admin_keep`) for the
/// program that asked, so the prompt says the password covers more than the named target.
pub const KEPT: &str =
    ". For a few minutes, the program that asked can then also change others without asking again";

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.hecate.WispHelper.Error")]
pub enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    /// Polkit said no, or the user closed the password prompt.
    NotAuthorized(String),
    /// The call was malformed: a signal that isn't offered, a name that isn't a unit.
    Invalid(String),
    /// systemd refused or the system call failed.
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

/// What a target of a call came to: `(pid, code, message)`. The code is `ok`, `gone`, `stale`,
/// `refused` or `failed`.
pub type Outcome = (u32, String, String);

fn outcome(pid: u32, r: Result<(), TargetError>) -> Outcome {
    match r {
        Ok(()) => (pid, "ok".into(), String::new()),
        Err(e) => (pid, e.code().into(), e.to_string()),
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

fn check_count(n: usize) -> Result<(), Error> {
    if n == 0 || n > MAX_TARGETS {
        Err(Error::Invalid(format!("1 to {MAX_TARGETS} targets, not {n}")))
    } else {
        Ok(())
    }
}

#[interface(name = "org.hecate.WispHelper1")]
impl Helper {
    /// Sends `signal` (TERM, KILL, STOP, CONT, HUP, INT, USR1 or USR2) to each process, one
    /// password for all of them.
    async fn signal(
        &self,
        targets: Vec<(u32, u64)>,
        signal: i32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<Vec<Outcome>, Error> {
        let _busy = self.idle.enter();
        check_count(targets.len())?;
        if !SIGNALS.contains(&signal) {
            return Err(Error::Invalid(format!("signal {signal} is not offered")));
        }
        // Nothing left to act on: no password for that.
        let who = match message::processes(&targets) {
            Ok(who) => who,
            Err(gone) => return Ok(gone.into_iter().map(|(pid, e)| outcome(pid, Err(e))).collect()),
        };
        let msg = format!(
            "Authentication is required to send {} to {who}",
            message::signal(signal)
        );
        authorize(conn, &hdr, ACTION_SIGNAL, &msg).await?;
        Ok(targets
            .into_iter()
            .map(|(pid, start_time)| {
                outcome(
                    pid,
                    Verified::open(Target { pid, start_time }).and_then(|v| v.signal(signal)),
                )
            })
            .collect())
    }

    /// Sets the nice value (-20 to 19) of each process.
    async fn renice(
        &self,
        targets: Vec<(u32, u64)>,
        nice: i32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<Vec<Outcome>, Error> {
        let _busy = self.idle.enter();
        check_count(targets.len())?;
        if !(-20..=19).contains(&nice) {
            return Err(Error::Invalid(format!("nice {nice} is outside -20 to 19")));
        }
        // Nothing left to act on: no password for that.
        let who = match message::processes(&targets) {
            Ok(who) => who,
            Err(gone) => return Ok(gone.into_iter().map(|(pid, e)| outcome(pid, Err(e))).collect()),
        };
        let msg = format!("Authentication is required to set the priority of {who} to {nice}{KEPT}");
        authorize(conn, &hdr, ACTION_RENICE, &msg).await?;
        Ok(targets
            .into_iter()
            .map(|(pid, start_time)| {
                outcome(
                    pid,
                    Verified::open(Target { pid, start_time }).and_then(|v| v.renice(nice)),
                )
            })
            .collect())
    }

    /// Sets the I/O class (1 realtime, 2 best effort, 3 idle) and level (0 to 7) of each process.
    async fn set_io_priority(
        &self,
        targets: Vec<(u32, u64)>,
        class: u32,
        level: u32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<Vec<Outcome>, Error> {
        let _busy = self.idle.enter();
        check_count(targets.len())?;
        if !(1..=3).contains(&class) || level > 7 {
            return Err(Error::Invalid(format!("class {class} level {level}")));
        }
        // Nothing left to act on: no password for that.
        let who = match message::processes(&targets) {
            Ok(who) => who,
            Err(gone) => return Ok(gone.into_iter().map(|(pid, e)| outcome(pid, Err(e))).collect()),
        };
        let msg = format!("Authentication is required to change the disk priority of {who}{KEPT}");
        authorize(conn, &hdr, ACTION_IOPRIO, &msg).await?;
        Ok(targets
            .into_iter()
            .map(|(pid, start_time)| {
                outcome(
                    pid,
                    Verified::open(Target { pid, start_time }).and_then(|v| v.set_ioprio(class, level)),
                )
            })
            .collect())
    }

    /// Stops a system service or scope.
    async fn stop_unit(
        &self,
        name: String,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), Error> {
        let _busy = self.idle.enter();
        unit::check_name(&name).map_err(Error::Invalid)?;
        let msg = format!("Authentication is required to stop the system service {name}");
        authorize(conn, &hdr, ACTION_UNIT_STOP, &msg).await?;
        let m = ManagerProxy::new(conn).await?;
        m.stop_unit(&name, "replace")
            .await
            .map_err(|e| Error::Failed(e.to_string()))?;
        Ok(())
    }

    /// Sends a signal to every process of a system service or scope.
    async fn kill_unit(
        &self,
        name: String,
        signal: i32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), Error> {
        let _busy = self.idle.enter();
        unit::check_name(&name).map_err(Error::Invalid)?;
        if !SIGNALS.contains(&signal) {
            return Err(Error::Invalid(format!("signal {signal} is not offered")));
        }
        let msg = format!(
            "Authentication is required to send {} to every process of the system service {name}",
            message::signal(signal)
        );
        authorize(conn, &hdr, ACTION_UNIT_KILL, &msg).await?;
        let m = ManagerProxy::new(conn).await?;
        m.kill_unit(&name, "all", signal)
            .await
            .map_err(|e| Error::Failed(e.to_string()))?;
        Ok(())
    }

    /// Sets `CPUWeight` and `IOWeight` of a system service or scope (until it stops); 0 leaves
    /// one as it is.
    async fn set_unit_weights(
        &self,
        name: String,
        cpu_weight: u64,
        io_weight: u64,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), Error> {
        use zbus::zvariant::Value;
        let _busy = self.idle.enter();
        unit::check_name(&name).map_err(Error::Invalid)?;
        let mut props: Vec<(&str, Value<'_>)> = Vec::new();
        for (key, w) in [("CPUWeight", cpu_weight), ("IOWeight", io_weight)] {
            if w != 0 {
                unit::check_weight(w).map_err(Error::Invalid)?;
                props.push((key, Value::from(w)));
            }
        }
        if props.is_empty() {
            return Err(Error::Invalid("no weight to set".into()));
        }
        let msg = format!(
            "Authentication is required to change the CPU or disk weight of the system service {name}{KEPT}"
        );
        authorize(conn, &hdr, ACTION_UNIT_WEIGHT, &msg).await?;
        let m = ManagerProxy::new(conn).await?;
        m.set_unit_properties(&name, true, &props)
            .await
            .map_err(|e| Error::Failed(e.to_string()))?;
        Ok(())
    }
}

/// Claims the bus name and serves the interface on the connection the builder makes.
pub async fn serve(builder: zbus::connection::Builder<'_>, idle: Arc<Idle>) -> zbus::Result<Connection> {
    builder
        .name(BUS_NAME)?
        .serve_at(OBJECT_PATH, Helper { idle })?
        .build()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_waits_for_work_and_then_for_the_time() {
        let idle = Idle::new();
        assert!(idle.expired(Duration::ZERO));
        assert!(!idle.expired(Duration::from_secs(60)));
        let busy = idle.enter();
        assert!(!idle.expired(Duration::ZERO), "a call in flight keeps it");
        drop(busy);
        std::thread::sleep(Duration::from_millis(30));
        assert!(idle.expired(Duration::from_millis(10)));
        assert!(!idle.expired(Duration::from_secs(60)));
    }
}
