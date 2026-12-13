//! `org.freedesktop.impl.portal.Screenshot` (version 2).
//!
//! - `Screenshot`, non-interactive (and the frontend checked the permission store): the
//!   focused output, through Lens (`hecate_lens::still`, no grim), saved as a PNG in
//!   `$XDG_RUNTIME_DIR/hecate-crossroads/` (0700) and handed back as a `file://` URI.
//! - `Screenshot`, interactive (or without that check): the shell's region panel
//!   (`portal ask`, kind `screenshot`): the person picks a region, a window or a screen, the
//!   panel writes the picture to the `path` the question names and answers `{"response": 0}`
//!   (1 when the person cancels). No shell: refused.
//! - `PickColor`: hecate's own picker (`hecate msg pick color`); Escape cancels.
//!
//! # The `screenshot` question (for `panels/region`)
//!
//! Besides the common fields ([`crate::shell`]): `path` (where to write the PNG; the file must
//! not exist yet) and `modal`. The answer: `{"response"}`; on 0 Crossroads checks the file is
//! there and not empty.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use hecate_ipc::{Payload, PickKind, Picked, Request};
use hecate_lens::{Source, StillOptions};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use zbus::message::Header;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use crate::shell::{self, Outcome};

/// Where screenshots go: `$XDG_RUNTIME_DIR/hecate-crossroads`.
pub fn dir() -> PathBuf {
    crate::runtime_dir().join("hecate-crossroads")
}

/// A new file name in [`dir`], made 0700 first.
pub fn new_path() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Ok(dir.join(format!(
        "screenshot-{stamp}-{}.png",
        N.fetch_add(1, Ordering::Relaxed)
    )))
}

/// `file://` URI of an absolute path, bytes outside the unreserved set escaped.
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `#rrggbb` as the portal's (ddd), 0 to 1.
pub fn color(hex: &str) -> Option<(f64, f64, f64)> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() < 6 || !h.is_ascii() {
        return None;
    }
    let c = |i: usize| {
        u8::from_str_radix(&h[i..i + 2], 16)
            .ok()
            .map(|v| f64::from(v) / 255.0)
    };
    Some((c(0)?, c(2)?, c(4)?))
}

/// The output the app most likely sits on: hecate's focused one, else the first.
async fn focused_output() -> Result<String, String> {
    match crate::compositor::request(Request::Outputs).await? {
        Payload::Outputs(outputs) => outputs
            .values()
            .filter(|o| o.logical.is_some())
            .max_by_key(|o| o.is_focused)
            .map(|o| o.name.clone())
            .ok_or_else(|| "no outputs".to_owned()),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// One still of `output`, written to a new file.
pub async fn take(output: String) -> Result<PathBuf, String> {
    let path = new_path().map_err(|e| e.to_string())?;
    let p = path.clone();
    tokio::task::spawn_blocking(move || {
        let image = hecate_lens::still(&StillOptions::new(Source::Output(output)))?;
        image.write_png(&p)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    Ok(path)
}

/// hecate's pick, with no time limit (the person takes their time).
async fn pick_color() -> Result<Option<String>, String> {
    let path = crate::compositor::sockets()
        .into_iter()
        .next()
        .ok_or_else(|| format!("{} is not set", hecate_ipc::SOCKET_ENV))?;
    let stream = tokio::net::UnixStream::connect(&path)
        .await
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_string(&Request::Pick(PickKind::Color)).map_err(|e| e.to_string())?;
    line.push('\n');
    write
        .write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(read).lines();
    let reply = tokio::time::timeout(Duration::from_secs(300), lines.next_line())
        .await
        .map_err(|_| "nobody picked".to_owned())?
        .map_err(|e| e.to_string())?
        .ok_or("hecate closed the connection")?;
    match serde_json::from_str::<hecate_ipc::Reply>(&reply).map_err(|e| e.to_string())? {
        hecate_ipc::Reply::Ok(Payload::Picked(Picked::Color { hex })) => Ok(Some(hex)),
        hecate_ipc::Reply::Ok(Payload::Picked(Picked::Cancelled)) => Ok(None),
        hecate_ipc::Reply::Ok(other) => Err(format!("unexpected answer {other:?}")),
        hecate_ipc::Reply::Error(e) => Err(e),
    }
}

fn uri_result(path: &Path) -> HashMap<String, OwnedValue> {
    HashMap::from([(
        "uri".to_owned(),
        OwnedValue::try_from(Value::from(file_uri(path))).expect("string"),
    )])
}

pub struct Interface {
    pub requests: crate::request::Registry,
}

#[interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Interface {
    async fn screenshot(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let flag = |k: &str| {
            options
                .get(k)
                .and_then(|v| bool::try_from(v.clone()).ok())
                .unwrap_or(false)
        };
        let interactive = flag("interactive");
        let checked = flag("permission_store_checked");
        let modal = options
            .get("modal")
            .and_then(|v| bool::try_from(v.clone()).ok())
            .unwrap_or(true);
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("screenshot: {e}");
                return (2, HashMap::new());
            }
        };
        let out = if !interactive && checked {
            // The frontend asked the person (or the permission store said yes) already.
            let started = std::time::Instant::now();
            let taken = match focused_output().await {
                Ok(o) => take(o).await,
                Err(e) => Err(e),
            };
            match taken {
                Ok(path) => {
                    tracing::info!("screenshot for {app_id:?} in {:?}", started.elapsed());
                    (0, uri_result(&path))
                }
                Err(e) => {
                    tracing::warn!("screenshot: {e}");
                    (2, HashMap::new())
                }
            }
        } else {
            match new_path() {
                Err(e) => {
                    tracing::warn!("screenshot: {e}");
                    (2, HashMap::new())
                }
                Ok(path) => {
                    let entry = crate::desktop::find(app_id).unwrap_or_default();
                    let q = json!({
                        "kind": "screenshot",
                        "app_id": app_id,
                        "app_name": crate::desktop::display_name(app_id),
                        "app_icon": entry.icon,
                        "parent_window": parent_window,
                        "modal": modal,
                        "path": path.display().to_string(),
                    });
                    match shell::ask(&request, q).await {
                        Outcome::Answered(a) if shell::response(&a) == 0 => {
                            if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
                                (0, uri_result(&path))
                            } else {
                                tracing::warn!(
                                    "screenshot: the shell said done, but {} is empty",
                                    path.display()
                                );
                                (2, HashMap::new())
                            }
                        }
                        Outcome::Answered(a) => (shell::response(&a), HashMap::new()),
                        Outcome::Closed => (2, HashMap::new()),
                        Outcome::Refused(why) => {
                            crate::refuse::tell(conn, app_id, "a screenshot", &why.0).await;
                            (2, HashMap::new())
                        }
                    }
                }
            }
        };
        request.finish().await;
        out
    }

    async fn pick_color(
        &self,
        #[zbus(header)] header: Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        _parent_window: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let sender = header.sender().map(|s| s.to_string());
        let request = match self.requests.export(handle, sender.as_deref()).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("pick color: {e}");
                return (2, HashMap::new());
            }
        };
        let out = tokio::select! {
            picked = pick_color() => match picked {
                Ok(Some(hex)) => match color(&hex) {
                    Some(c) => (0, HashMap::from([(
                        "color".to_owned(),
                        OwnedValue::try_from(Value::from(c)).expect("plain tuple"),
                    )])),
                    None => (2, HashMap::new()),
                },
                Ok(None) => (1, HashMap::new()),
                Err(e) => {
                    tracing::warn!("pick color for {app_id:?}: {e}");
                    (2, HashMap::new())
                }
            },
            () = request.closed() => (2, HashMap::new()),
        };
        request.finish().await;
        out
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_and_colours() {
        assert_eq!(
            file_uri(Path::new("/run/user/1000/hecate-crossroads/a b#.png")),
            "file:///run/user/1000/hecate-crossroads/a%20b%23.png"
        );
        assert_eq!(color("#ff8000"), Some((1.0, 128.0 / 255.0, 0.0)));
        assert_eq!(color("nope"), None);
    }
}
