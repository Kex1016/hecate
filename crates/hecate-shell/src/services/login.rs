//! systemd-logind calls the services share: suspend, this session, backlight brightness.

use zbus::zvariant::{OwnedFd, OwnedObjectPath};

use super::hub::bus;

pub mod buttons;

const DEST: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";

pub async fn suspend() -> zbus::Result<()> {
    let conn = bus::system().await?;
    conn.call_method(Some(DEST), PATH, Some(MANAGER), "Suspend", &(false,))
        .await
        .map(|_| ())
}

/// This process's session object (`GetSessionByPID`, else logind's `auto`).
pub async fn session_path() -> zbus::Result<OwnedObjectPath> {
    let conn = bus::system().await?;
    let by_pid = conn
        .call_method(
            Some(DEST),
            PATH,
            Some(MANAGER),
            "GetSessionByPID",
            &(std::process::id(),),
        )
        .await
        .and_then(|r| r.body().deserialize::<OwnedObjectPath>());
    match by_pid {
        Ok(p) => Ok(p),
        Err(_) => Ok(OwnedObjectPath::try_from("/org/freedesktop/login1/session/auto")?),
    }
}

/// This session's id (polkit's `unix-session` subject).
pub async fn session_id() -> zbus::Result<String> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID")
        && !id.is_empty()
    {
        return Ok(id);
    }
    let conn = bus::system().await?;
    let path = session_path().await?;
    let v = super::dbus::get(&conn, DEST, path.as_str(), SESSION, "Id").await?;
    super::value::str(&v).ok_or_else(|| zbus::Error::Failure("session has no Id".into()))
}

/// Set a backlight's raw brightness, as the session's user (no root, no udev rule).
pub async fn set_brightness(subsystem: &str, name: &str, value: u32) -> zbus::Result<()> {
    let conn = bus::system().await?;
    let path = session_path().await?;
    conn.call_method(
        Some(DEST),
        path.as_str(),
        Some(SESSION),
        "SetBrightness",
        &(subsystem, name, value),
    )
    .await
    .map(|_| ())
}

/// Take a *block* inhibitor on `what` (`handle-power-key`, `handle-lid-switch`): logind leaves
/// it alone until the descriptor closes, so a crash gives it back.
async fn block(conn: &zbus::Connection, dest: &str, what: &str, why: &str) -> zbus::Result<OwnedFd> {
    conn.call_method(
        Some(dest),
        PATH,
        Some(MANAGER),
        "Inhibit",
        &(what, "hecate-shell", why, "block"),
    )
    .await?
    .body()
    .deserialize()
}

/// What logind itself does on a key or the lid (`HandlePowerKey`, `HandleLidSwitch`): one of
/// logind.conf's words, like `poweroff` or `suspend`.
pub async fn handles(property: &str) -> Option<String> {
    let conn = bus::system().await.ok()?;
    let v = super::dbus::get(&conn, DEST, PATH, MANAGER, property)
        .await
        .ok()?;
    super::value::str(&v)
}
