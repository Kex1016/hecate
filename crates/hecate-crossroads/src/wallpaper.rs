//! `org.freedesktop.impl.portal.Wallpaper`: an app asks to set the desktop's picture.
//!
//! Always asked, preview or not (the spec lets the portal show one when it wasn't asked
//! for): the shell's dialog (`portal ask`, kind `wallpaper`) shows the picture as it would
//! look, which screen, whether to dither it, and that it leaves blobs mode. When the person
//! says yes the shell's wallpaper service sets it (it copies the picture into the wallpaper
//! folder first, so it outlives the app's document portal), then answers.
//!
//! Only local files are taken. The lock screen always shows the blobs, so `set-on`
//! `lockscreen` alone is refused without asking, and `both` sets the desktop only (the dialog
//! says so).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value as Json, json};
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedValue};
use zbus::{Connection, interface};

use crate::shell::{self, Outcome};

/// Pictures the wallpaper service can show (`services/wallpapers::EXTENSIONS`).
pub const EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "avif", "bmp", "svg"];

/// Largest picture taken, in bytes.
pub const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// `%xx` decoding of a URI path.
fn unescape(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

/// The local file a `file://` URI names (`file:///p`, `file://localhost/p`).
pub fn local_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let bytes = unescape(rest)?;
    if bytes.contains(&0) {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

/// Why a picture can't be used, or `None` when it can.
pub fn unusable(path: &Path) -> Option<String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !EXTENSIONS.contains(&ext.as_str()) {
        return Some(format!("{} isn't a picture the desktop can show", path.display()));
    }
    match std::fs::metadata(path) {
        Err(e) => Some(format!("{}: {e}", path.display())),
        Ok(m) if !m.is_file() => Some(format!("{} isn't a file", path.display())),
        Ok(m) if m.len() > MAX_BYTES => Some(format!("{} is larger than 256 MiB", path.display())),
        Ok(_) => None,
    }
}

pub fn question(app_id: &str, parent_window: &str, path: &Path, set_on: &str) -> Json {
    let entry = crate::desktop::find(app_id).unwrap_or_default();
    json!({
        "kind": "wallpaper",
        "app_id": app_id,
        "app_name": crate::desktop::display_name(app_id),
        "app_icon": entry.icon,
        "parent_window": parent_window,
        "path": path.to_string_lossy(),
        "name": path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        "set_on": set_on,
    })
}

pub struct Interface {
    pub requests: crate::request::Registry,
}

#[interface(name = "org.freedesktop.impl.portal.Wallpaper")]
impl Interface {
    #[allow(clippy::too_many_arguments)]
    #[zbus(name = "SetWallpaperURI")]
    async fn set_wallpaper_uri(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        uri: &str,
        options: HashMap<String, OwnedValue>,
    ) -> u32 {
        let set_on = options
            .get("set-on")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_else(|| "background".into());
        if set_on == "lockscreen" {
            tracing::info!("wallpaper: {app_id} asked for the lock screen, which always shows the blobs");
            return 2;
        }
        let path = match local_path(uri) {
            Some(p) => p,
            None => {
                tracing::info!("wallpaper: {app_id}: not a local file: {uri}");
                return 2;
            }
        };
        if let Some(why) = unusable(&path) {
            tracing::info!("wallpaper: {app_id}: {why}");
            return 2;
        }
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("wallpaper: {e}");
                return 2;
            }
        };
        let out = match shell::ask(&request, question(app_id, parent_window, &path, &set_on)).await {
            Outcome::Answered(answer) => shell::response(&answer),
            Outcome::Closed => 2,
            Outcome::Refused(why) => {
                crate::refuse::tell(conn, app_id, "to change the wallpaper", &why.0).await;
                2
            }
        };
        request.finish().await;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris() {
        assert_eq!(
            local_path("file:///home/k/a%20b.jpg"),
            Some(PathBuf::from("/home/k/a b.jpg"))
        );
        assert_eq!(
            local_path("file://localhost/x.png"),
            Some(PathBuf::from("/x.png"))
        );
        assert_eq!(local_path("https://example.com/x.png"), None);
        assert_eq!(local_path("file://host/x.png"), None);
        assert_eq!(local_path("file:///x%00.png"), None);
        assert_eq!(local_path("file:///x%zz.png"), None);
    }

    #[test]
    fn pictures() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.PNG");
        std::fs::write(&p, b"png").unwrap();
        assert_eq!(unusable(&p), None);
        assert!(unusable(&dir.path().join("b.png")).is_some());
        let t = dir.path().join("t.txt");
        std::fs::write(&t, b"x").unwrap();
        assert!(unusable(&t).unwrap().contains("isn't a picture"));
        assert!(unusable(dir.path()).is_some());
    }
}
