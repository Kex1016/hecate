//! What the viewer does to files: trash, rename, copy the path, open with another app, show in
//! the file manager. Small on purpose: the file manager is Satchel; Scry only needs the
//! gallery's keys (plan part 10d).
//!
//! - **Trash** follows the freedesktop trash spec like Satchel's: a file on the home
//!   filesystem goes to `$XDG_DATA_HOME/Trash`, one on another mount to that mount's
//!   `.Trash/<uid>` (when the admin made a sticky one) or `.Trash-<uid>`. Trashing is always a
//!   rename; when it can't be (no trash on that drive), it fails and says to use Satchel.
//! - **Rename** never replaces (`renameat2(RENAME_NOREPLACE)`).
//! - **Open with** asks the OpenURI portal with `ask` set, which shows Crossroads' app chooser.
//! - **Show in files** is `org.freedesktop.FileManager1.ShowItems` (Satchel, or Dolphin).

use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

/// `$XDG_DATA_HOME/Trash`.
pub fn home_trash() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    data.join("Trash")
}

/// The top folder of the filesystem `path` is on.
fn mount_top(path: &Path) -> Option<PathBuf> {
    let dev = fs::symlink_metadata(path).ok()?.dev();
    let mut top = path.to_path_buf();
    while let Some(parent) = top.parent() {
        match fs::metadata(parent) {
            Ok(m) if m.dev() == dev => top = parent.to_path_buf(),
            _ => break,
        }
    }
    Some(top)
}

fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// The trash a file goes to, and the top it is relative to (a per-mount trash).
fn trash_for(path: &Path, home: &Path) -> Result<(PathBuf, Option<PathBuf>), String> {
    let file_dev = fs::symlink_metadata(path).map_err(|e| e.to_string())?.dev();
    // The home trash's filesystem: the trash itself, else the nearest folder that exists.
    let mut probe = home.to_path_buf();
    let home_dev = loop {
        if let Ok(m) = fs::metadata(&probe) {
            break Some(m.dev());
        }
        if !probe.pop() {
            break None;
        }
    };
    if home_dev == Some(file_dev) {
        return Ok((home.to_path_buf(), None));
    }
    let top = mount_top(path).ok_or("no mount top")?;
    let admin = top.join(".Trash");
    if let Ok(m) = fs::symlink_metadata(&admin)
        && m.is_dir()
        && m.permissions().mode() & 0o1000 != 0
    {
        let mine = admin.join(uid().to_string());
        if ensure_dir(&mine).is_ok() {
            return Ok((mine, Some(top)));
        }
    }
    Ok((top.join(format!(".Trash-{}", uid())), Some(top)))
}

/// Percent-encode a path for `Path=` (everything but unreserved characters and `/`).
fn encode(p: &Path) -> String {
    let mut out = String::new();
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn now_local() -> String {
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// Move `path` to the trash. Returns where it went.
pub fn trash(path: &Path) -> Result<PathBuf, String> {
    trash_with(path, &home_trash())
}

fn trash_with(path: &Path, home: &Path) -> Result<PathBuf, String> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_err(|e| e.to_string())?.join(path)
    };
    let (dir, top) = trash_for(&path, home)?;
    let files = dir.join("files");
    let info = dir.join("info");
    ensure_dir(&files)
        .and_then(|_| ensure_dir(&info))
        .map_err(|e| format!("this drive has no trash ({e}); Satchel can delete it for good"))?;
    let shown = match &top {
        Some(t) => path.strip_prefix(t).unwrap_or(&path).to_path_buf(),
        None => path.clone(),
    };
    let text = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode(&shown),
        now_local()
    );
    let base = path.file_name().ok_or("no name")?.to_os_string();
    for n in 1..10_000u32 {
        let name = if n == 1 {
            base.clone()
        } else {
            let mut s = base.clone();
            s.push(format!(".{n}"));
            s
        };
        let mut info_name = name.clone();
        info_name.push(".trashinfo");
        let info_file = info.join(&info_name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&info_file)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(text.as_bytes()) {
                    let _ = fs::remove_file(&info_file);
                    return Err(e.to_string());
                }
                let target = files.join(&name);
                if target.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&info_file);
                    continue;
                }
                return match fs::rename(&path, &target) {
                    Ok(()) => Ok(target),
                    Err(e) => {
                        let _ = fs::remove_file(&info_file);
                        Err(match e.raw_os_error() {
                            Some(libc::EXDEV) => {
                                "it's on another drive than its trash; Satchel can delete it".into()
                            }
                            _ => e.to_string(),
                        })
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("too many files of that name in the trash".into())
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
    let from_c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let to_c = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r == 0 {
        return Ok(to);
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EEXIST) => Err(format!("{name} is already there")),
        // Filesystems without RENAME_NOREPLACE: check, then rename.
        Some(libc::EINVAL) | Some(libc::ENOSYS) => {
            if to.symlink_metadata().is_ok() {
                return Err(format!("{name} is already there"));
            }
            fs::rename(path, &to).map(|_| to).map_err(|e| e.to_string())
        }
        _ => Err(e.to_string()),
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

fn file_uri(p: &Path) -> String {
    format!("file://{}", encode(p))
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
