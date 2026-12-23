//! Satchel on the session bus: one process, many tabs, and `org.freedesktop.FileManager1`.
//!
//! - `moe.haiiro.Satchel` (`/moe/haiiro/Satchel`, interface `moe.haiiro.Satchel1`): a second
//!   `hecate-satchel PATH` finds the running one here and asks it to `Open` the path in a new
//!   tab ([`hand_over`]), which is what makes opening a folder instant.
//! - `org.freedesktop.FileManager1` (`/org/freedesktop/FileManager1`): `ShowFolders`,
//!   `ShowItems`, `ShowItemProperties`, so Zen's "show in folder", Steam's "browse local files"
//!   and the rest land here with the file under the cursor. The name is only taken when free:
//!   while Dolphin holds it (it stays installed until David's trial passes), Dolphin answers.
//!
//! Requests reach the window as [`crate::ui::Event::Show`]. The connection lives on its own
//! thread; dropping [`Service`] closes it.

pub mod admin;
pub mod keyring;
pub mod udisks;

use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use hecate_satchel::core::open::uri::uri_to_path;
use zbus::blocking::Connection;
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::interface;

use crate::ui::{Event, Show, Start, bus};

pub const NAME: &str = "moe.haiiro.Satchel";
pub const PATH: &str = "/moe/haiiro/Satchel";
pub const FILE_MANAGER: &str = "org.freedesktop.FileManager1";
pub const FILE_MANAGER_PATH: &str = "/org/freedesktop/FileManager1";

/// What the window is asked to show.
fn send(how: Show, paths: Vec<PathBuf>, token: String) {
    if paths.is_empty() {
        return;
    }
    bus::send(Event::Show {
        how,
        paths,
        token: (!token.is_empty()).then_some(token),
    });
}

/// URIs (`file:///a%20b`) or plain absolute paths, as callers send them.
pub fn paths_of(uris: &[String]) -> Vec<PathBuf> {
    uris.iter()
        .filter_map(|u| {
            uri_to_path(u).or_else(|| {
                let p = PathBuf::from(u);
                p.is_absolute().then_some(p)
            })
        })
        .collect()
}

struct Satchel;

#[interface(name = "moe.haiiro.Satchel1")]
impl Satchel {
    /// Opens each path (bytes: names need not be UTF-8) in a new tab; a file opens its folder
    /// with the cursor on it.
    fn open(&self, paths: Vec<Vec<u8>>, activation_token: String) {
        let paths = paths
            .into_iter()
            .map(|b| PathBuf::from(std::ffi::OsString::from_vec(b)))
            .filter(|p| p.is_absolute())
            .collect();
        send(Show::Open, paths, activation_token);
    }
}

struct FileManager;

#[interface(name = "org.freedesktop.FileManager1")]
impl FileManager {
    fn show_folders(&self, uris: Vec<String>, startup_id: String) {
        send(Show::Folders, paths_of(&uris), startup_id);
    }

    fn show_items(&self, uris: Vec<String>, startup_id: String) {
        send(Show::Items, paths_of(&uris), startup_id);
    }

    fn show_item_properties(&self, uris: Vec<String>, startup_id: String) {
        send(Show::Properties, paths_of(&uris), startup_id);
    }
}

/// The bus connection while Satchel owns its names.
pub struct Service {
    _conn: Connection,
    /// Whether `org.freedesktop.FileManager1` is ours (else another file manager has it).
    pub file_manager: bool,
}

/// Takes `moe.haiiro.Satchel` (and FileManager1 when it's free). `Ok(None)`: another Satchel
/// holds the name (it started at the same moment); this one runs on its own.
pub fn serve() -> zbus::Result<Option<Service>> {
    let conn = Connection::session()?;
    conn.object_server().at(PATH, Satchel)?;
    conn.object_server().at(FILE_MANAGER_PATH, FileManager)?;
    let flags = RequestNameFlags::DoNotQueue.into();
    match conn.request_name_with_flags(NAME, flags)? {
        RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => {}
        _ => return Ok(None),
    }
    let file_manager = matches!(
        conn.request_name_with_flags(FILE_MANAGER, flags),
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner)
    );
    Ok(Some(Service {
        _conn: conn,
        file_manager,
    }))
}

#[zbus::proxy(
    interface = "moe.haiiro.Satchel1",
    default_service = "moe.haiiro.Satchel",
    default_path = "/moe/haiiro/Satchel"
)]
trait Running {
    fn open(&self, paths: Vec<Vec<u8>>, activation_token: &str) -> zbus::Result<()>;
}

/// Whether another Satchel owns the name (and so the session and FileManager1).
pub fn running() -> bool {
    (|| -> zbus::Result<bool> {
        let conn = Connection::session()?;
        let dbus = zbus::blocking::fdo::DBusProxy::new(&conn)?;
        Ok(dbus.name_has_owner(NAME.try_into()?)?)
    })()
    .unwrap_or(false)
}

/// The paths of [`hand_over`]'s `Open`, as bytes: every place `start` names, files by their own
/// path so the cursor lands on them.
fn asked(start: &Start) -> Vec<Vec<u8>> {
    start
        .places
        .iter()
        .map(|p| p.path().into_os_string().into_vec())
        .collect()
}

/// Hands `start` to a running Satchel: `Ok(true)` when one took it (this process can exit).
/// Never starts one through D-Bus activation: only a name that has an owner counts.
pub fn hand_over(start: &Start) -> zbus::Result<bool> {
    let conn = Connection::session()?;
    let dbus = zbus::blocking::fdo::DBusProxy::new(&conn)?;
    if !dbus.name_has_owner(NAME.try_into()?)? {
        return Ok(false);
    }
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    RunningProxyBlocking::new(&conn)?.open(asked(start), &token)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_and_paths_are_both_taken() {
        let p = paths_of(&[
            "file:///home/a/b%20c.txt".into(),
            "/abs/path".into(),
            "relative".into(),
            "sftp://host/x".into(),
        ]);
        assert_eq!(p, [PathBuf::from("/home/a/b c.txt"), PathBuf::from("/abs/path")]);
    }

    #[test]
    fn a_running_satchel_is_handed_every_place() {
        use crate::ui::Place;
        let bad = std::ffi::OsString::from_vec(b"caf\xe9".to_vec());
        let start = Start {
            places: vec![
                Place::folder("/home/a/my dir".into()),
                Place {
                    dir: "/tmp".into(),
                    select: Some(bad),
                },
            ],
            ..Start::default()
        };
        assert_eq!(
            asked(&start),
            [b"/home/a/my dir".to_vec(), b"/tmp/caf\xe9".to_vec()]
        );
    }
}
