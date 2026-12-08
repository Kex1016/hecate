//! logind for the lock: lock before the machine sleeps, and on the session's `Lock` signal
//! (`loginctl lock-session`).
//!
//! Before sleep: the lock holds a *delay* inhibitor on `sleep`. When logind announces
//! `PrepareForSleep(true)` the lock locks, and lets the inhibitor go once the compositor has
//! confirmed the lock (or after [`RELEASE_AFTER`], so a broken lock can't keep the machine
//! awake; logind's own `InhibitDelayMaxSec` caps it too). After waking it takes a new one.
//!
//! The session's `Unlock` signal is ignored on purpose: unlocking takes a password.

use std::os::fd::OwnedFd;
use std::sync::Mutex;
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

/// The delay inhibitor, while held.
static INHIBITOR: Mutex<Option<OwnedFd>> = Mutex::new(None);

/// Let the machine sleep (the lock is up).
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
