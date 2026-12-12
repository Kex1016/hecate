//! logind for the lock: lock before the machine sleeps, and on the session's `Lock` signal
//! (`loginctl lock-session`).
//!
//! Before sleep: the lock holds a *delay* inhibitor on `sleep`. When logind announces
//! `PrepareForSleep(true)` the lock locks, and lets the inhibitor go once the compositor has
//! confirmed the lock (or after [`RELEASE_AFTER`], so a broken lock can't keep the machine
//! awake; logind's own `InhibitDelayMaxSec` caps it too). After waking it takes a new one.
//!
//! The inhibitor is let go only while a sleep waits on it ([`locked`]): one let go on an
//! ordinary lock would be gone after the unlock, and the next lid close would sleep before the
//! lock is up.
//!
//! The shell's own ways to sleep (the idle timer, the session menu, the pad's shell menu) go
//! through [`suspend`], which locks first and waits for hecate to confirm the lock, and
//! doesn't sleep at all if the lock never comes: the delay inhibitor alone lets the machine go
//! after [`RELEASE_AFTER`] whether or not the lock is up.
//!
//! The machine never sleeps unlocked unless `hyprland.idle.lock` is 0 *and* `lock.beforeSleep`
//! is false ([`lock_before_sleep`]).
//!
//! The session's `Unlock` signal is ignored on purpose: unlocking takes a password.

use std::os::fd::OwnedFd;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::StreamExt;
use haiiro_iced::iced;
use iced::Subscription;
use iced::futures::SinkExt;
use iced::stream;

use crate::services::hub::bus;

/// What logind says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sleep {
    /// The machine is about to sleep: lock now.
    Preparing,
    /// It woke up.
    Woke,
    /// `loginctl lock-session` (or the session's idle hint policy): lock now.
    LockRequested,
}

/// The longest the inhibitor is held after `PrepareForSleep(true)`.
pub const RELEASE_AFTER: Duration = Duration::from_secs(3);

/// How long [`suspend`] waits for the lock before it gives up on sleeping.
pub const LOCK_WAIT: Duration = Duration::from_secs(5);

/// The delay inhibitor, while held.
static INHIBITOR: Mutex<Option<OwnedFd>> = Mutex::new(None);

/// logind said `PrepareForSleep(true)` and the machine hasn't woken yet.
static PREPARING: AtomicBool = AtomicBool::new(false);

/// Whether the screen must lock before the machine sleeps: always, unless locking on idle is
/// off (`hyprland.idle.lock` = 0) *and* `lock.beforeSleep` is false.
pub fn lock_before_sleep(config: &crate::config::Config) -> bool {
    config.hyprland.idle.lock > 0 || config.lock.before_sleep
}

/// The lock is up: if a sleep waits on it, let it go. An ordinary lock keeps the inhibitor.
pub fn locked() {
    if PREPARING.load(Ordering::SeqCst) {
        release();
    }
}

/// Whether the delay inhibitor is held (for tests and the hand-back's checks).
pub fn holding() -> bool {
    INHIBITOR.lock().map(|fd| fd.is_some()).unwrap_or(false)
}

/// The ways to sleep [`suspend`] knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Suspend,
    Hibernate,
}

impl Verb {
    pub fn command(self) -> &'static str {
        match self {
            Verb::Suspend => "systemctl suspend || loginctl suspend",
            Verb::Hibernate => "systemctl hibernate || loginctl hibernate",
        }
    }
}

/// Sleep, for the shell's own ways to sleep. With `lock_first` ([`lock_before_sleep`]) it
/// locks, waits up to [`LOCK_WAIT`] for hecate to confirm it, and stays awake (saying so in a
/// notification) if the lock doesn't come.
pub fn suspend(verb: Verb, lock_first: bool) {
    crate::services::hub::runtime().spawn(async move {
        if lock_first && !crate::services::idle::locked() {
            let _ = tokio::task::spawn_blocking(|| {
                crate::ipc::client::msg(crate::ipc::Call::new("lock", "activate", &[]));
            })
            .await;
            if !crate::services::idle::wait_locked(LOCK_WAIT).await {
                tracing::warn!("lock: the screen didn't lock; not going to sleep");
                let _ = crate::services::notify::send(
                    "hecate",
                    "Staying awake",
                    "The screen didn't lock, so the machine didn't go to sleep.",
                    false,
                    true,
                )
                .await;
                return;
            }
        }
        crate::panels::launcher::apps::sh(verb.command());
    });
}

/// Let the machine sleep.
pub fn release() {
    if let Ok(mut fd) = INHIBITOR.lock()
        && fd.take().is_some()
    {
        tracing::debug!("lock: sleep inhibitor released");
    }
}

/// logind's signals, as a subscription. The D-Bus side runs on the services' runtime and
/// retries every 30 s while logind is missing.
pub fn watch() -> Subscription<Sleep> {
    Subscription::run(|| {
        stream::channel(8, async move |mut out| {
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<Sleep>();
            crate::services::hub::runtime().spawn(async move {
                while !tx.is_closed() {
                    if let Err(e) = serve(&tx).await {
                        tracing::debug!("lock: logind: {e}");
                    }
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                release();
            });
            while let Some(s) = rx.next().await {
                if out.send(s).await.is_err() {
                    break;
                }
            }
        })
    })
}

async fn serve(out: &futures::channel::mpsc::UnboundedSender<Sleep>) -> zbus::Result<()> {
    let conn = bus::system().await?;
    let session = crate::services::login::session_path().await.ok();
    let manager = zbus::Proxy::new(
        &conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let mut sleeping = manager.receive_signal("PrepareForSleep").await?;
    let mut locks = match &session {
        Some(path) => Some(
            zbus::Proxy::new(
                &conn,
                "org.freedesktop.login1",
                path.as_str(),
                "org.freedesktop.login1.Session",
            )
            .await?
            .receive_signal("Lock")
            .await?,
        ),
        None => None,
    };
    inhibit(&manager).await;
    loop {
        let lock_signal = async {
            match locks.as_mut() {
                Some(s) => s.next().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            msg = sleeping.next() => {
                let Some(msg) = msg else { return Ok(()) };
                let start: bool = msg.body().deserialize().unwrap_or(false);
                PREPARING.store(start, Ordering::SeqCst);
                if start {
                    if out.unbounded_send(Sleep::Preparing).is_err() {
                        return Ok(());
                    }
                    // Released by the lock once it is up; this is the backstop.
                    tokio::time::sleep(RELEASE_AFTER).await;
                    release();
                } else {
                    let _ = out.unbounded_send(Sleep::Woke);
                    inhibit(&manager).await;
                }
            }
            msg = lock_signal => {
                if msg.is_none() {
                    return Ok(());
                }
                let _ = out.unbounded_send(Sleep::LockRequested);
            }
        }
    }
}

/// Take a delay inhibitor on sleep, unless one is held.
async fn inhibit(manager: &zbus::Proxy<'_>) {
    if INHIBITOR.lock().map(|fd| fd.is_some()).unwrap_or(true) {
        return;
    }
    let reply: zbus::Result<zbus::zvariant::OwnedFd> = manager
        .call(
            "Inhibit",
            &(
                "sleep",
                "hecate-shell",
                "Lock the screen before sleeping",
                "delay",
            ),
        )
        .await;
    match reply {
        Ok(fd) => {
            if let Ok(mut held) = INHIBITOR.lock() {
                *held = Some(fd.into());
            }
            tracing::debug!("lock: sleep inhibitor taken");
        }
        Err(e) => tracing::debug!("lock: no sleep inhibitor: {e}"),
    }
}
