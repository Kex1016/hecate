//! What Lectern does with a file besides reading it: a copy with the notes in it, printing, another
//! app, the file manager. All of it may wait for a disk or the session bus, so it runs beside the
//! window ([`Task::perform`](haiiro_iced::iced::Task::perform)).

use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use hecate_lectern::engine::{Document, Highlight};
use zbus::zvariant::{Fd, Value};

/// Runs something that waits on a thread of its own.
pub async fn beside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
}

fn open(path: &Path) -> Result<File, String> {
    File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .map_err(|e| e.to_string())
}

/// A path as the prompt line shows it.
pub fn home_relative(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() && home != Path::new("/") => {
            format!("~/{}", rest.to_string_lossy())
        }
        _ => path.to_string_lossy().into_owned(),
    }
}

/// What a person types for a file: from the folder the document is in, or from home.
pub fn typed_path(typed: &str, folder: &Path, home: &Path) -> Option<PathBuf> {
    let typed = typed.trim();
    let mut path = match typed.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => folder.join(typed),
    };
    if typed.is_empty() || typed.ends_with('/') || typed.contains('\0') || path.file_name().is_none() {
        return None;
    }
    if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
        let mut name = path.file_name()?.to_owned();
        name.push(".pdf");
        path.set_file_name(name);
    }
    Some(path)
}

/// A name for a copy that isn't taken: `walks-notes.pdf`, `walks-notes-2.pdf`.
pub fn free_name(path: &Path, what: &str) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default();
    let folder = path.parent().unwrap_or(Path::new("/"));
    let mut n = 1;
    loop {
        let name = match n {
            1 => format!("{stem}-{what}.pdf"),
            n => format!("{stem}-{n}-{what}.pdf"),
        };
        if n > 999 || folder.join(&name).symlink_metadata().is_err() {
            return name;
        }
        n += 1;
    }
}

/// Writes a copy with what was filled in and the highlights. Never over another file, and nothing
/// is left behind when it doesn't work out.
pub fn save_copy(
    document: &Document,
    marks: Vec<Highlight>,
    original: &Path,
    to: &Path,
) -> Result<(), String> {
    let name = to.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    let taken = || format!("{name} is already there");
    if to.symlink_metadata().is_ok() {
        return Err(taken());
    }
    let folder = to.parent().ok_or("no folder")?;
    let file = tempfile::NamedTempFile::new_in(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let into = file.as_file().try_clone().map_err(|e| e.to_string())?;
    document.save(marks, into).wait().map_err(|e| e.to_string())?;
    // as readable as the file it is a copy of
    if let Ok(meta) = original.metadata() {
        let mode = meta.permissions().mode() & 0o666 | 0o600;
        let _ = file
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode));
    }
    match file.persist_noclobber(to) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => Err(taken()),
        Err(e) => Err(e.error.to_string()),
    }
}

fn portal<B>(interface: &str, method: &str, body: &B) -> Result<(), String>
where
    B: serde::ser::Serialize + zbus::zvariant::DynamicType,
{
    let bus = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    bus.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some(format!("org.freedesktop.portal.{interface}").as_str()),
        method,
        body,
    )
    .map(|_| ())
    .map_err(|e| format!("the portal: {e}"))
}

/// Hands the document to the system's print dialog, as it is, or with what was filled in.
pub fn print(path: &Path, title: &str, filled: Option<&Document>) -> Result<(), String> {
    let file = match filled {
        None => open(path)?,
        Some(document) => {
            // without a name, and gone with the last one who has it open
            let file = tempfile::tempfile().map_err(|e| e.to_string())?;
            let into = file.try_clone().map_err(|e| e.to_string())?;
            document.save(vec![], into).wait().map_err(|e| e.to_string())?;
            file
        }
    };
    portal(
        "Print",
        "Print",
        &("", title, Fd::from(&file), HashMap::<&str, Value<'_>>::new()),
    )
}

/// Asks which app opens the file.
pub fn open_with(path: &Path) -> Result<(), String> {
    let file = open(path)?;
    let ask = HashMap::from([("ask", Value::from(true))]);
    portal("OpenURI", "OpenFile", &("", Fd::from(&file), ask))
}

/// Opens an address from a link in the app for it. The engine lets only `http`, `https` and
/// `mailto` through as something to open.
pub fn open_address(address: &str) -> Result<(), String> {
    portal(
        "OpenURI",
        "OpenURI",
        &("", address, HashMap::<&str, Value<'_>>::new()),
    )
}

/// Shows the file in the file manager.
pub fn reveal(path: &Path) -> Result<(), String> {
    let uri = format!("file://{}", hecate_trash::encode(path));
    let bus = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    bus.call_method(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        Some("org.freedesktop.FileManager1"),
        "ShowItems",
        &(vec![uri], ""),
    )
    .map(|_| ())
    .map_err(|e| format!("no file manager answered: {e}"))
}

/// Opens or closes the shell's on-screen keyboard, for a prompt that a pad opened.
pub fn on_screen_keyboard(open: bool) {
    let run = std::process::Command::new("hecate-shell")
        .args(["msg", "osk", if open { "open" } else { "close" }])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if let Err(e) = run {
        tracing::info!("no on-screen keyboard: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_becomes_a_file_beside_the_document() {
        let of = |typed| typed_path(typed, Path::new("/books"), Path::new("/home/x"));
        assert_eq!(of("walks"), Some("/books/walks.pdf".into()));
        assert_eq!(of(" v1.2 "), Some("/books/v1.2.pdf".into()));
        assert_eq!(of("~/a/b.PDF"), Some("/home/x/a/b.PDF".into()));
        assert_eq!(of("/tmp/c.pdf"), Some("/tmp/c.pdf".into()));
        for nothing in ["", "  ", "/", "a/", "..", "a\0b"] {
            assert_eq!(of(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_copys_name_is_a_free_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("night-walks.pdf");
        assert_eq!(free_name(&file, "notes"), "night-walks-notes.pdf");
        std::fs::write(dir.path().join("night-walks-notes.pdf"), "").unwrap();
        assert_eq!(free_name(&file, "notes"), "night-walks-2-notes.pdf");
    }

    #[test]
    fn paths_are_shown_from_home() {
        let shown = |p: &str| home_relative(Path::new(p), Path::new("/home/x"));
        assert_eq!(shown("/home/x/books/a.pdf"), "~/books/a.pdf");
        assert_eq!(shown("/home/xy/a.pdf"), "/home/xy/a.pdf");
    }
}
