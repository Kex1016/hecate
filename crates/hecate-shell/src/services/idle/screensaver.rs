//! `org.freedesktop.ScreenSaver` and `org.gnome.Mutter.IdleMonitor` on the session bus (found
//! by H0: Steam, SDL games and Zen call them, and nothing owned them, so their idle inhibit did
//! nothing).
//!
//! | Name, path | Member | What |
//! | --- | --- | --- |
//! | ScreenSaver, `/org/freedesktop/ScreenSaver` and `/ScreenSaver` | `Inhibit(s app, s reason) -> u cookie` | hold lock, screen-off and suspend until `UnInhibit` or until the caller leaves the bus |
//! | | `UnInhibit(u cookie)` | only the connection that took the cookie can give it back |
//! | | `SimulateUserActivity()` | counts as input (rate-limited to once a second); ignored while locked, so a game behind the lock can't keep the locked screen on |
//! | | `GetActive() -> b`, `GetActiveTime() -> u` | locked, and for how many seconds |
//! | | `GetSessionIdleTime() -> u` | seconds without input |
//! | | `Lock()`, `SetActive(true)` | lock the screen (as `loginctl lock-session` can); `SetActive(false)` can't unlock and says false |
//! | | `ActiveChanged(b)` | the lock came on or went |
//! | IdleMonitor, `/org/gnome/Mutter/IdleMonitor/Core` | `GetIdletime() -> t` | milliseconds without input |
//!
//! The service serves them on a connection of its own, so stopping it gives the names back. If
//! another program owns a name already (a GNOME or Plasma session), the service waits in the
//! queue.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::{fdo, interface};

use super::holds::Hold;

pub const SCREENSAVER: &str = "org.freedesktop.ScreenSaver";
pub const IDLE_MONITOR: &str = "org.gnome.Mutter.IdleMonitor";
/// Where apps look: SDL and Chromium use the first, Firefox and KDE apps the second.
pub const PATHS: [&str; 2] = ["/org/freedesktop/ScreenSaver", "/ScreenSaver"];
pub const IDLE_MONITOR_PATH: &str = "/org/gnome/Mutter/IdleMonitor/Core";

/// One `Inhibit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cookie {
    /// The caller's unique bus name.
    pub owner: String,
    pub app: String,
    pub reason: String,
}

/// What the D-Bus side and the service share.
#[derive(Default)]
pub struct Shared {
    cookies: Mutex<BTreeMap<u32, Cookie>>,
    next: AtomicU32,
    /// When the seat went idle (the probe notification), or `None` while in use.
    idle_since: Mutex<Option<Instant>>,
    /// When the session locked, or `None` while unlocked.
    locked_since: Mutex<Option<Instant>>,
    /// The cookies changed: the service recomputes its holds.
    pub changed: tokio::sync::Notify,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    /// Take a cookie for `owner`. Never 0 (some apps treat 0 as "failed").
    pub fn inhibit(&self, owner: &str, app: &str, reason: &str) -> u32 {
        let cookie = self.next.fetch_add(1, Ordering::Relaxed).wrapping_add(1).max(1);
        lock(&self.cookies).insert(
            cookie,
            Cookie {
                owner: owner.to_owned(),
                app: app.to_owned(),
                reason: reason.to_owned(),
            },
        );
        tracing::info!("idle: {app} holds idle off ({reason}), cookie {cookie}");
        self.changed.notify_one();
        cookie
    }

    /// Give a cookie back; only its owner can. Returns whether it was given back.
    pub fn uninhibit(&self, owner: &str, cookie: u32) -> bool {
        let mut cookies = lock(&self.cookies);
        match cookies.get(&cookie) {
            Some(c) if c.owner == owner => {
                tracing::info!("idle: {} lets idle go (cookie {cookie})", c.app);
                cookies.remove(&cookie);
                drop(cookies);
                self.changed.notify_one();
                true
            }
            Some(_) => {
                tracing::warn!("idle: {owner} tried to give back cookie {cookie}, which isn't its own");
                false
            }
            None => false,
        }
    }

    /// Drop every cookie of a connection that left the bus.
    pub fn vanished(&self, owner: &str) {
        let mut cookies = lock(&self.cookies);
        let before = cookies.len();
        cookies.retain(|_, c| c.owner != owner);
        if cookies.len() != before {
            tracing::info!("idle: {owner} left the bus; its idle holds go with it");
            drop(cookies);
            self.changed.notify_one();
        }
    }

    pub fn holds(&self) -> Vec<Hold> {
        lock(&self.cookies)
            .values()
            .map(|c| Hold::ScreenSaver {
                app: c.app.clone(),
                reason: c.reason.clone(),
            })
            .collect()
    }

    pub fn set_idle_since(&self, since: Option<Instant>) {
        *lock(&self.idle_since) = since;
    }

    /// Milliseconds without input.
    pub fn idle_ms(&self) -> u64 {
        lock(&self.idle_since).map_or(0, |t| t.elapsed().as_millis() as u64)
    }

    /// Returns whether it changed.
    pub fn set_locked(&self, locked: bool) -> bool {
        let mut since = lock(&self.locked_since);
        if since.is_some() == locked {
            return false;
        }
        *since = locked.then(Instant::now);
        true
    }

    pub fn locked(&self) -> bool {
        lock(&self.locked_since).is_some()
    }

    fn locked_secs(&self) -> u32 {
        lock(&self.locked_since).map_or(0, |t| t.elapsed().as_secs() as u32)
    }
}

fn sender(header: &Header<'_>) -> String {
    header.sender().map(|s| s.to_string()).unwrap_or_default()
}

fn request_lock() {
    crate::services::hub::runtime().spawn_blocking(|| {
        crate::ipc::client::msg(crate::ipc::Call::new("lock", "activate", &[]));
    });
}

pub struct ScreenSaver(pub Arc<Shared>);

#[interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaver {
    fn inhibit(
        &self,
        #[zbus(header)] header: Header<'_>,
        application_name: String,
        reason_for_inhibit: String,
    ) -> u32 {
        self.0
            .inhibit(&sender(&header), &application_name, &reason_for_inhibit)
    }

    #[zbus(name = "UnInhibit")]
    fn un_inhibit(&self, #[zbus(header)] header: Header<'_>, cookie: u32) {
        self.0.uninhibit(&sender(&header), cookie);
    }

    fn simulate_user_activity(&self) {
        if !self.0.locked() {
            super::activity();
        }
    }

    fn get_active(&self) -> bool {
        self.0.locked()
    }

    fn get_active_time(&self) -> u32 {
        self.0.locked_secs()
    }

    fn get_session_idle_time(&self) -> u32 {
        (self.0.idle_ms() / 1000) as u32
    }

    fn set_active(&self, e: bool) -> bool {
        if e {
            request_lock();
            true
        } else {
            false
        }
    }

    fn lock(&self) {
        request_lock();
    }

    #[zbus(signal)]
    pub async fn active_changed(emitter: &SignalEmitter<'_>, new_value: bool) -> zbus::Result<()>;
}

pub struct IdleMonitor(pub Arc<Shared>);

#[interface(name = "org.gnome.Mutter.IdleMonitor")]
impl IdleMonitor {
    fn get_idletime(&self) -> fdo::Result<u64> {
        Ok(self.0.idle_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_belong_to_their_caller() {
        let s = Shared::default();
        let a = s.inhibit(":1.5", "Steam", "game");
        let b = s.inhibit(":1.6", "zen", "video");
        assert_ne!(a, 0);
        assert_ne!(a, b);
        assert_eq!(s.holds().len(), 2);
        assert!(!s.uninhibit(":1.6", a), "another caller can't give it back");
        assert_eq!(s.holds().len(), 2);
        assert!(s.uninhibit(":1.5", a));
        assert!(!s.uninhibit(":1.5", a), "only once");
        assert_eq!(
            s.holds(),
            vec![Hold::ScreenSaver {
                app: "zen".into(),
                reason: "video".into()
            }]
        );
        s.vanished(":1.6");
        assert!(
            s.holds().is_empty(),
            "a caller that leaves the bus takes its holds along"
        );
    }

    #[test]
    fn idle_and_lock_times() {
        let s = Shared::default();
        assert_eq!(s.idle_ms(), 0);
        s.set_idle_since(Some(Instant::now() - std::time::Duration::from_secs(3)));
        assert!((3000..4000).contains(&s.idle_ms()));
        s.set_idle_since(None);
        assert_eq!(s.idle_ms(), 0);
        assert!(s.set_locked(true));
        assert!(!s.set_locked(true), "no change, no signal");
        assert!(s.locked());
        assert!(s.set_locked(false));
        assert_eq!(s.locked_secs(), 0);
    }
}
