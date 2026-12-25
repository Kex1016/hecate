//! Notices for a nearly full disk, a failing drive, a crashed program, a Wi-Fi sign-in page and a
//! hecate config that is not all in use.
//!
//! The last is said once, as the shell starts, and has no switch. Each other one has a watcher of its own behind its own `health` switch. The core dump folder, udisks2
//! and NetworkManager say when something happens, so those three sleep until then; nothing says
//! that a disk fills up, so that one looks every ten minutes. The notices go through the
//! notification service, so per-app rules, do not disturb and quiet hours apply to them, under
//! the names `storage`, `crashes`, `network` and `hecate`.
//!
//! A user may show notification text on the lock screen, so a notice holds a program's name, a
//! drive's model or a mount point: never a command line, a file's name or the network's name.

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::StreamExt;
use iced::{Element, Task};
use tokio::sync::watch;
use zbus::Connection;
use zbus::zvariant::Value;

use crate::config::Config as Shell;
use crate::config::schema::section;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::services::dbus;
use crate::services::hub::{Handle, Io, Service, bus};

pub mod config;
pub mod crashes;
pub mod disks;
pub mod drives;
pub mod portal;
#[cfg(test)]
mod tests;

section! {
    /// Notices (`health`).
    pub struct Config {
        /// A disk is nearly full.
        disk: bool = true,
        /// A drive says it is failing.
        drives: bool = true,
        /// A program of yours crashed.
        crashes: bool = true,
        /// The network wants a sign-in before it lets you out.
        portal: bool = true,
    }
}

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

/// One notice to send.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// The name per-app notification rules go by.
    pub app: &'static str,
    pub icon: &'static str,
    pub summary: String,
    pub body: String,
    pub critical: bool,
    /// Ids and labels in turn.
    pub actions: &'static [&'static str],
}

/// A name from outside (a mount point, a drive's model, a program) made safe for a notice.
pub fn tidy(words: &str) -> String {
    let words: String = words.chars().filter(|c| !matches!(c, '<' | '>')).collect();
    crate::panels::portal::question::plain(&words)
}

/// The notification server, as its client.
#[derive(Clone)]
pub struct Notifier {
    pub conn: Connection,
    pub dest: &'static str,
}

impl Notifier {
    pub fn new(conn: Connection, dest: &'static str) -> Notifier {
        Notifier { conn, dest }
    }

    /// Send it once a server is there (the shell's own may still be starting); its id.
    pub async fn send(&self, notice: &Notice) -> Option<u32> {
        match self.try_send(notice).await {
            Ok(id) => Some(id),
            Err(e) => {
                tracing::warn!("health: notice \"{}\": {e}", notice.summary);
                None
            }
        }
    }

    async fn try_send(&self, notice: &Notice) -> zbus::Result<u32> {
        let mut owners = dbus::owner_changes(&self.conn, self.dest).await?;
        if !dbus::has_owner(&self.conn, self.dest).await {
            while let Some(up) = owners.next().await {
                if up {
                    break;
                }
            }
        }
        drop(owners);
        let urgency = Value::U8(if notice.critical { 2 } else { 1 });
        let hints = HashMap::from([("urgency", urgency)]);
        self.conn
            .call_method(
                Some(self.dest),
                "/org/freedesktop/Notifications",
                Some(NOTIFICATIONS),
                "Notify",
                &(
                    notice.app,
                    0u32,
                    notice.icon,
                    &notice.summary,
                    &notice.body,
                    notice.actions,
                    hints,
                    -1i32,
                ),
            )
            .await?
            .body()
            .deserialize()
    }

    /// Take a notice back.
    pub async fn close(&self, id: u32) {
        let done = self
            .conn
            .call_method(
                Some(self.dest),
                "/org/freedesktop/Notifications",
                Some(NOTIFICATIONS),
                "CloseNotification",
                &(id,),
            )
            .await;
        if let Err(e) = done {
            tracing::debug!("health: closing notice {id}: {e}");
        }
    }
}

/// The room on the filesystem at a path.
pub type Room = Arc<dyn Fn(&Path) -> Option<disks::Space> + Send + Sync>;

/// Asks hecate what is wrong with its config.
pub type ConfigError = Arc<dyn Fn() -> futures::future::BoxFuture<'static, Option<String>> + Send + Sync>;

/// Where the watchers look; tests point them at stand-ins.
#[derive(Clone)]
pub struct Sources {
    pub notifier: Notifier,
    /// The bus udisks2 and NetworkManager are on.
    pub system: Option<Connection>,
    pub udisks: &'static str,
    pub network: &'static str,
    /// The mount table.
    pub mountinfo: PathBuf,
    pub space: Room,
    /// Where systemd-coredump puts its files.
    pub coredumps: PathBuf,
    pub uid: u32,
    pub config_error: ConfigError,
    /// Start a program.
    pub open: Arc<dyn Fn(Vec<String>) + Send + Sync>,
}

impl Sources {
    fn real(session: Connection, system: Option<Connection>) -> Sources {
        Sources {
            notifier: Notifier::new(session, NOTIFICATIONS),
            system,
            udisks: "org.freedesktop.UDisks2",
            network: "org.freedesktop.NetworkManager",
            mountinfo: "/proc/self/mountinfo".into(),
            space: Arc::new(disks::space),
            coredumps: "/var/lib/systemd/coredump".into(),
            // SAFETY: only reads the process's own credentials.
            uid: unsafe { libc::geteuid() },
            config_error: Arc::new(|| Box::pin(config::error())),
            open: Arc::new(|argv| crate::panels::launcher::apps::spawn_named(&argv, "xdg-open")),
        }
    }
}

/// `watcher` for as long as its switch is on: dropped when it goes off, started anew when it
/// comes back. One that gives up is not tried again until then.
async fn while_on<F: Future<Output = anyhow::Result<()>>>(
    mut config: watch::Receiver<Arc<Shell>>,
    on: fn(&Shell) -> bool,
    name: &str,
    watcher: impl Fn() -> F,
) {
    let mut other = config.clone();
    loop {
        if config.wait_for(|c| on(c)).await.is_err() {
            return;
        }
        let off = async {
            let _ = other.wait_for(|c| !on(c)).await;
        };
        tokio::select! {
            _ = off => {}
            done = watcher() => {
                if let Err(e) = done {
                    tracing::warn!("health: {name}: {e}");
                }
                if config.wait_for(|c| !on(c)).await.is_err() {
                    return;
                }
            }
        }
    }
}

async fn watch(config: watch::Receiver<Arc<Shell>>, sources: Sources) {
    let s = &sources;
    tokio::join!(
        config::run(s),
        while_on(
            config.clone(),
            |c| c.health.disk,
            "disks",
            || disks::run(config.clone(), s)
        ),
        while_on(config.clone(), |c| c.health.drives, "drives", || drives::run(s)),
        while_on(
            config.clone(),
            |c| c.health.crashes,
            "crashes",
            || crashes::run(s)
        ),
        while_on(config.clone(), |c| c.health.portal, "sign-in", || portal::run(s)),
    );
}

pub struct Health;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {}

#[derive(Debug)]
pub enum Command {}

impl Service for Health {
    const NAME: &'static str = "health";
    type State = State;
    type Command = Command;

    async fn run(io: Io<Self>) {
        // a connection of its own: only its match rules bring it notification signals
        let session = match Connection::session().await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("health: no session bus: {e}");
                return;
            }
        };
        let system = bus::system().await.ok();
        watch(io.config, Sources::real(session, system)).await;
    }
}

/// Holds the service while switched on, so it runs whether or not anything shows it.
#[derive(Default)]
pub struct Target(Option<Handle<Health>>);

#[derive(Debug, Clone)]
pub enum Message {}

impl Panel for Target {
    type Message = Message;

    fn name(&self) -> &'static str {
        "health"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::Space::new().into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {}
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(on) = event {
            self.0 = on.then(Handle::get);
        }
        Task::none()
    }
}
