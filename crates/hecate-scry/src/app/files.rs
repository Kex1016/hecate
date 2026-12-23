//! What the viewer does to files: trash, rename, copy it or its path, open with another app, show
//! in the file manager. Small on purpose: the file manager is Satchel; Scry only needs the
//! gallery's keys (plan part 10d).
//!
//! - **Trash** is Satchel's (`hecate-trash`): a file on the home filesystem goes to
//!   `$XDG_DATA_HOME/Trash`, one on another drive to that drive's `.Trash/<uid>` (when the
//!   admin made a sticky one) or `.Trash-<uid>`, and a trash folder that is a link or someone
//!   else's is refused. Trashing is always a rename; when it can't be (no trash on that drive),
//!   it fails and says to use Satchel.
//! - **Rename** never replaces (`renameat2(RENAME_NOREPLACE)`).
//! - **Open with** asks the OpenURI portal with `ask` set, which shows Crossroads' app chooser.
//! - **Show in files** is `org.freedesktop.FileManager1.ShowItems` (Satchel, or Dolphin).

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Move `path` to the trash. Returns where it went.
pub fn trash(path: &Path) -> Result<PathBuf, String> {
    said(hecate_trash::trash(path))
}

fn said(r: hecate_trash::Result<hecate_trash::Trashed>) -> Result<PathBuf, String> {
    use hecate_trash::Error;
    match r {
        Ok(t) => Ok(t.file()),
        Err(Error::NoTrash(_)) => Err("this drive has no trash; Satchel can delete it for good".into()),
        Err(Error::OtherFilesystem(_)) => {
            Err("it's on another drive than its trash; Satchel can delete it".into())
        }
        Err(Error::NotOurs(p)) => Err(format!(
            "{} isn't a trash folder of yours, so nothing was moved",
            p.display()
        )),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether `name` is a plain file name (no `/`, not `.` or `..`, not empty).
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

/// Rename `path` to `name` in the same folder, never over another file.
pub fn rename(path: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err(format!("{name:?} isn't a file name"));
    }
    let dir = path.parent().ok_or("no folder")?;
    let to = dir.join(name);
    if to == path {
        return Ok(to);
    }
    match hecate_trash::rename_noreplace(path, &to) {
        Ok(()) => Ok(to),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(format!("{name} is already there")),
        Err(e) => Err(e.to_string()),
    }
}

/// The paths as text for the clipboard, one per line.
pub fn paths_text(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Put the files on the clipboard as `text/uri-list`, which file managers paste as a copy.
/// iced's clipboard only takes text, which Satchel would paste as a new text file. Blocks until
/// `wl-copy` has them (it stays behind to serve them).
pub fn yank(paths: &[PathBuf]) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("wl-copy")
        .args(["--type", "text/uri-list"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("wl-copy: {e}"))?;
    let written = child
        .stdin
        .take()
        .map_or(Ok(()), |mut i| i.write_all(uri_list(paths).as_bytes()));
    let status = child.wait().map_err(|e| format!("wl-copy: {e}"))?;
    match written {
        Ok(()) if status.success() => Ok(()),
        Ok(()) => Err("the clipboard didn't take it".into()),
        Err(e) => Err(format!("wl-copy: {e}")),
    }
}

/// The paths as a `text/uri-list`: one URI per line, CRLF.
fn uri_list(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| file_uri(p) + "\r\n").collect()
}

fn file_uri(p: &Path) -> String {
    format!("file://{}", hecate_trash::encode(p))
}

/// Ask the OpenURI portal which app opens `path` (its chooser shows). Blocks.
pub fn open_with(path: &Path) -> Result<(), String> {
    use std::collections::HashMap;
    use zbus::zvariant::{Fd, Value};
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let conn = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
    opts.insert("ask", Value::from(true));
    let fd = Fd::from(&file);
    conn.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.OpenURI"),
        "OpenFile",
        &("", fd, opts),
    )
    .map(|_| ())
    .map_err(|e| format!("the portal: {e}"))
}

/// Show `path` in the file manager (FileManager1.ShowItems). Blocks.
pub fn reveal(path: &Path) -> Result<(), String> {
    let conn = zbus::blocking::Connection::session().map_err(|e| e.to_string())?;
    conn.call_method(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        Some("org.freedesktop.FileManager1"),
        "ShowItems",
        &(vec![file_uri(path)], ""),
    )
    .map(|_| ())
    .map_err(|e| format!("no file manager answered: {e}"))
}

/// A name for a new file in `dir` that isn't taken: `stem.ext`, `stem-2.ext`, ...
pub fn free_name(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut n = 1;
    loop {
        let name = if n == 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{n}.{ext}")
        };
        let p = dir.join(name);
        if p.symlink_metadata().is_err() {
            return p;
        }
        n += 1;
    }
}

/// The program `name` on `PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(OsStr::new(name)))
        .find(|p| p.is_file())
}

/// One extended attribute as text (`None` when it isn't set or can't be read).
fn xattr(path: &Path, name: &str) -> Option<String> {
    let p = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let n = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0u8; 4096];
    // SAFETY: both strings are NUL-terminated and the buffer is as long as said.
    let len = unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    if len <= 0 {
        return None;
    }
    buf.truncate(len as usize);
    let s = String::from_utf8_lossy(&buf)
        .trim_end_matches('\0')
        .trim()
        .to_string();
    (!s.is_empty()).then_some(s)
}

/// The person's own marks on a file, for the info pane's "yours": the tags and rating KDE
/// (Baloo) and GNOME write as extended attributes.
pub fn yours(path: &Path) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if path.as_os_str().is_empty() {
        return out;
    }
    if let Some(t) = xattr(path, "user.xdg.tags") {
        out.push((
            "tags",
            t.split(',').map(str::trim).collect::<Vec<_>>().join(" · "),
        ));
    }
    if let Some(r) = xattr(path, "user.baloo.rating").and_then(|r| r.parse::<u32>().ok()) {
        // Baloo rates 0-10, in half stars.
        let r = r.min(10);
        out.push((
            "rating",
            format!(
                "{}{}",
                "★".repeat((r / 2) as usize),
                if r % 2 == 1 { "½" } else { "" }
            ),
        ));
    }
    if let Some(c) = xattr(path, "user.xdg.comment") {
        out.push(("comment", c));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trash_with(path: &Path, home: &Path) -> Result<PathBuf, String> {
        said(hecate_trash::trash_in(path, home, hecate_trash::device_top))
    }

    #[test]
    fn trash_writes_the_info_file_first_and_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("data/Trash");
        let pic = d.path().join("a b%.png");
        fs::write(&pic, b"one").unwrap();
        let went = trash_with(&pic, &home).unwrap();
        assert_eq!(went, home.join("files/a b%.png"));
        assert!(!pic.exists());
        let info = fs::read_to_string(home.join("info/a b%.png.trashinfo")).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath=/"), "{info}");
        assert!(info.contains("a%20b%25.png\nDeletionDate="), "{info}");
        // The same name again gets its own slot.
        fs::write(&pic, b"two").unwrap();
        let went = trash_with(&pic, &home).unwrap();
        assert_eq!(went, home.join("files/a b%.png.2"));
        assert_eq!(fs::read(home.join("files/a b%.png")).unwrap(), b"one");
        assert!(home.join("info/a b%.png.2.trashinfo").exists());
    }

    // X4 #2: a trash folder planted as a link is refused, and the file stays where it was
    #[test]
    fn a_planted_trash_link_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let elsewhere = d.path().join("someone-else");
        fs::create_dir_all(elsewhere.join("files")).unwrap();
        fs::create_dir_all(elsewhere.join("info")).unwrap();
        fs::create_dir_all(d.path().join("data")).unwrap();
        let home = d.path().join("data/Trash");
        std::os::unix::fs::symlink(&elsewhere, &home).unwrap();
        let pic = d.path().join("secret.jpg");
        fs::write(&pic, b"x").unwrap();
        let said = trash_with(&pic, &home).unwrap_err();
        assert!(said.contains("isn't a trash folder of yours"), "{said}");
        assert!(pic.exists());
        assert_eq!(fs::read_dir(elsewhere.join("files")).unwrap().count(), 0);
    }

    #[test]
    fn yanked_files_are_a_uri_list_satchel_reads() {
        let files = [PathBuf::from("/a b/ü.png"), PathBuf::from("/c#d%.jpg")];
        assert_eq!(
            uri_list(&files),
            "file:///a%20b/%C3%BC.png\r\nfile:///c%23d%25.jpg\r\n"
        );
    }

    #[test]
    fn rename_refuses_to_replace() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.png");
        let b = d.path().join("b.png");
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        assert!(rename(&a, "b.png").unwrap_err().contains("already there"));
        assert!(rename(&a, "../x.png").is_err());
        assert!(rename(&a, "").is_err());
        let c = rename(&a, "c.png").unwrap();
        assert_eq!(fs::read(c).unwrap(), b"a");
        assert_eq!(fs::read(&b).unwrap(), b"b");
    }

    #[test]
    fn free_names_count_up() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(free_name(d.path(), "shot", "png"), d.path().join("shot.png"));
        fs::write(d.path().join("shot.png"), b"").unwrap();
        assert_eq!(free_name(d.path(), "shot", "png"), d.path().join("shot-2.png"));
    }

    #[test]
    fn yours_reads_tags_and_rating_where_the_filesystem_keeps_them() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("tarn.png");
        std::fs::write(&f, b"x").unwrap();
        assert!(yours(&f).is_empty());
        let set = |name: &str, value: &str| {
            let p = std::ffi::CString::new(f.as_os_str().as_bytes()).unwrap();
            let n = std::ffi::CString::new(name).unwrap();
            // SAFETY: NUL-terminated strings, value pointer and length agree.
            unsafe { libc::setxattr(p.as_ptr(), n.as_ptr(), value.as_ptr().cast(), value.len(), 0) == 0 }
        };
        // Some filesystems (the Nix sandbox's) keep no user attributes: nothing to read then.
        if !set("user.xdg.tags", "lake,night") {
            return;
        }
        set("user.baloo.rating", "7");
        assert_eq!(
            yours(&f),
            vec![
                ("tags", "lake · night".to_string()),
                ("rating", "★★★½".to_string())
            ]
        );
    }
}
