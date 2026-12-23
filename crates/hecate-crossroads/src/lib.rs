//! Crossroads, hecate's xdg-desktop-portal backend (`hecate-crossroads`).
//!
//! One D-Bus service, `org.freedesktop.impl.portal.desktop.hecate`, that the portal frontend
//! (`xdg-desktop-portal`) calls for the interfaces `hecate.portal` lists. It draws nothing:
//! a question for the person goes to the shell over its socket ([`shell`]), and when no
//! shell answers the request is refused (response 2), never guessed at (plan part 1).
//!
//! | Interface | Module | Needs the shell |
//! | --- | --- | --- |
//! | `org.freedesktop.impl.portal.Settings` | [`settings`] | no (reads its config and state) |
//! | `org.freedesktop.impl.portal.Inhibit` | [`inhibit`] | no |
//! | `org.freedesktop.impl.portal.Notification` | [`notification`] | its notification server |
//! | `org.freedesktop.impl.portal.AppChooser` | [`app_chooser`] | yes (`portal.ask`) |
//! | `org.freedesktop.impl.portal.Access` | [`access`] | yes (`portal.ask`) |
//! | `org.freedesktop.impl.portal.ScreenCast` | [`screencast`] | yes, unless a restore token says what to share |
//! | `org.freedesktop.impl.portal.Screenshot` | [`screenshot`] | interactive only; `PickColor` is hecate's |
//! | `org.freedesktop.impl.portal.GlobalShortcuts` | [`global_shortcuts`] | yes (`portal.ask`), and hecate |
//! | `org.freedesktop.impl.portal.Background` | [`background`] | `NotifyBackground` (`portal.ask`); app states from hecate |
//! | `org.freedesktop.impl.portal.Wallpaper` | [`wallpaper`] | yes (`portal.ask`) |
//! | `org.freedesktop.impl.portal.RemoteDesktop` | [`remote_desktop`] | yes, unless a restore token says what; and hecate |
//! | `org.freedesktop.impl.portal.InputCapture` | [`input_capture`] | once per app (`portal.ask`); and hecate |
//! | `org.freedesktop.impl.portal.Clipboard` | [`clipboard`] | no (the remote dialog enables it) |
//! | `org.freedesktop.impl.portal.FileChooser` | [`file_chooser`] | no: `hecate-satchel --portal` asks (GTK's chooser when it can't) |
//!
//! Besides the portal interfaces it serves `moe.haiiro.hecate.Crossroads1` ([`control`]):
//! the inhibitor list and the session-end steps the shell's session menu drives;
//! `moe.haiiro.hecate.ScreenCasts1` ([`screencast::Control`]) on the same object: the running
//! casts and the remembered choices (RemoteDesktop and InputCapture sessions among them, with
//! `control` set), for the bar and Lens; and
//! `moe.haiiro.hecate.Shortcuts1` ([`global_shortcuts::Control`]) for Settings › shortcuts.
//!
//! Later tasks hang their interfaces on the same pieces: [`request`] (the per-call `Request`
//! objects), [`session`] (per-session `Session` objects), [`shell`] (asking the shell) and
//! [`compositor`] (hecate's socket).

pub mod access;
pub mod app_chooser;
pub mod background;
pub mod clipboard;
pub mod compositor;
pub mod control;
pub mod desktop;
pub mod file_chooser;
pub mod global_shortcuts;
pub mod idle;
pub mod inhibit;
pub mod input_capture;
pub mod keys;
pub mod mimeapps;
pub mod notification;
pub mod refuse;
pub mod remote;
pub mod remote_desktop;
pub mod request;
pub mod restore;
pub mod screencast;
pub mod screenshot;
pub mod session;
pub mod settings;
pub mod shell;
pub mod wallpaper;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;

/// The portal's errors, as the frontend names them.
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.portal.Error")]
pub enum PortalError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotFound(String),
    Failed(String),
}

/// `$XDG_RUNTIME_DIR`, else `/run/user/<uid>`.
pub fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        // SAFETY: getuid has no failure mode.
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })))
}

/// Build a connection whose tasks (method calls, signal streams) run on tokio, so the
/// interfaces can use tokio's sockets and timers. Call from inside the runtime.
pub async fn connect(builder: zbus::connection::Builder<'_>) -> zbus::Result<zbus::Connection> {
    let conn = builder.internal_executor(false).build().await?;
    let ticker = conn.clone();
    tokio::spawn(async move {
        loop {
            ticker.executor().tick().await;
        }
    });
    Ok(conn)
}

pub async fn connect_session() -> zbus::Result<zbus::Connection> {
    connect(zbus::connection::Builder::session()?).await
}

pub async fn connect_system() -> zbus::Result<zbus::Connection> {
    connect(zbus::connection::Builder::system()?).await
}

/// The bus name the frontend looks for (`DBusName` in `hecate.portal`).
pub const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.hecate";
/// Where every portal backend interface lives.
pub const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";

/// Serve every interface on `conn`'s session bus and hold the bus name. Returns once the
/// name is owned; the work goes on in tasks.
pub async fn serve(conn: &zbus::Connection) -> anyhow::Result<Services> {
    let requests = request::Registry::new(conn.clone());
    requests.watch_peers().await;
    let sessions = session::Registry::new(conn.clone());
    sessions.watch_peers().await;

    let settings = settings::Settings::new();
    let idle = idle::IdleHold::start();
    let inhibits = inhibit::Inhibits::new(conn.clone(), idle);
    let notifications = notification::Notifications::new(conn.clone());
    let shortcuts = global_shortcuts::Shortcuts::new(conn.clone());

    let server = conn.object_server();
    server
        .at(PORTAL_PATH, settings::Interface(settings.clone()))
        .await
        .context("Settings")?;
    server
        .at(
            PORTAL_PATH,
            inhibit::Interface {
                inhibits: inhibits.clone(),
                requests: requests.clone(),
                sessions: sessions.clone(),
            },
        )
        .await
        .context("Inhibit")?;
    server
        .at(PORTAL_PATH, notification::Interface(notifications.clone()))
        .await
        .context("Notification")?;
    server
        .at(PORTAL_PATH, app_chooser::Interface::new(requests.clone()))
        .await
        .context("AppChooser")?;
    server
        .at(
            PORTAL_PATH,
            access::Interface {
                requests: requests.clone(),
            },
        )
        .await
        .context("Access")?;
    server
        .at(
            PORTAL_PATH,
            global_shortcuts::Interface {
                shortcuts: shortcuts.clone(),
                requests: requests.clone(),
                sessions: sessions.clone(),
            },
        )
        .await
        .context("GlobalShortcuts")?;
    server
        .at(
            PORTAL_PATH,
            background::Interface {
                requests: requests.clone(),
            },
        )
        .await
        .context("Background")?;
    server
        .at(
            PORTAL_PATH,
            wallpaper::Interface {
                requests: requests.clone(),
            },
        )
        .await
        .context("Wallpaper")?;
    server
        .at(
            PORTAL_PATH,
            file_chooser::Interface {
                requests: requests.clone(),
            },
        )
        .await
        .context("FileChooser")?;
    server
        .at(control::PATH, control::Interface(inhibits.clone()))
        .await
        .context("Crossroads1")?;
    let casts = screencast::ScreenCasts::new(
        conn.clone(),
        sessions.clone(),
        inhibits.clone(),
        restore::Store::load(restore::default_path()),
    );
    server
        .at(
            PORTAL_PATH,
            screencast::Interface {
                casts: casts.clone(),
                requests: requests.clone(),
            },
        )
        .await
        .context("ScreenCast")?;
    server
        .at(control::PATH, screencast::Control(casts.clone()))
        .await
        .context("ScreenCasts1")?;
    let clipboard = clipboard::Clipboard::new(conn.clone(), sessions.clone(), inhibits.clone());
    server
        .at(PORTAL_PATH, clipboard::Interface(clipboard.clone()))
        .await
        .context("Clipboard")?;
    let desktops = remote_desktop::RemoteDesktops::new(conn.clone(), casts.clone(), clipboard.clone());
    server
        .at(
            PORTAL_PATH,
            remote_desktop::Interface {
                desktops: desktops.clone(),
                requests: requests.clone(),
            },
        )
        .await
        .context("RemoteDesktop")?;
    let captures = input_capture::Captures::new(conn.clone(), casts.clone());
    server
        .at(
            PORTAL_PATH,
            input_capture::Interface {
                captures: captures.clone(),
                requests: requests.clone(),
            },
        )
        .await
        .context("InputCapture")?;
    server
        .at(
            PORTAL_PATH,
            screenshot::Interface {
                requests: requests.clone(),
            },
        )
        .await
        .context("Screenshot")?;
    server
        .at(control::PATH, global_shortcuts::Control(shortcuts.clone()))
        .await
        .context("Shortcuts1")?;

    settings.clone().watch(conn.clone());
    inhibits.clone().watch_lock();
    notifications.clone().listen().await;
    background::watch(conn.clone());

    conn.request_name(BUS_NAME)
        .await
        .with_context(|| format!("owning {BUS_NAME}"))?;
    Ok(Services {
        settings,
        casts,
        desktops,
        captures,
        clipboard,
        inhibits,
        notifications,
        shortcuts,
        requests,
        sessions,
    })
}

/// The running services, for tests and the binary to hold on to.
#[derive(Clone)]
pub struct Services {
    pub settings: Arc<settings::Settings>,
    pub casts: Arc<screencast::ScreenCasts>,
    pub desktops: Arc<remote_desktop::RemoteDesktops>,
    pub captures: Arc<input_capture::Captures>,
    pub clipboard: Arc<clipboard::Clipboard>,
    pub inhibits: Arc<inhibit::Inhibits>,
    pub notifications: Arc<notification::Notifications>,
    pub shortcuts: Arc<global_shortcuts::Shortcuts>,
    pub requests: request::Registry,
    pub sessions: session::Registry,
}

#[cfg(test)]
mod tests;
