//! Freezing the screens: one `grim` capture per output (`TempScreenshotProcess`), then the
//! content regions N6a's `find_regions` sees in it.
//!
//! The captures go to a directory only the user can open, `$XDG_RUNTIME_DIR/hecate-shell/capture`
//! (0700), not the QML shell's `/tmp/quickshell/media/screenshot`: another local user could
//! create that first, then read every capture or point one at the user's files for `grim` to
//! overwrite (R5 #7). Whoever takes a capture removes it when done.

use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use haiiro_iced::iced::widget::image;

use super::geometry::Rect;
use crate::services::images::regions::{Params, find_regions};

/// Where the captures go: `$XDG_RUNTIME_DIR/hecate-shell/capture`, else under the cache.
pub fn dir() -> PathBuf {
    dir_in(
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

fn dir_in(runtime: Option<PathBuf>, cache: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    let base = runtime
        .filter(|p| p.is_absolute())
        .or_else(|| cache.filter(|p| p.is_absolute()))
        .unwrap_or_else(|| home.unwrap_or_else(|| "/".into()).join(".cache"));
    base.join("hecate-shell").join("capture")
}

/// Make `dir` (0700, whatever made it before).
fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// What to capture.
#[derive(Debug, Clone)]
pub struct Want {
    pub output: String,
    /// Logical size.
    pub width: f32,
    pub height: f32,
    pub content: bool,
}

/// One frozen output.
#[derive(Debug, Clone)]
pub struct Capture {
    pub output: String,
    pub path: String,
    pub handle: image::Handle,
    /// Pixels of the capture.
    pub px_width: u32,
    pub px_height: u32,
    /// Content regions, logical, not filtered yet.
    pub content: Vec<Rect>,
}

/// A new file for a capture of `output`: whoever takes a capture has the file to itself, so
/// the selector and the screen translator don't write or remove each other's.
fn path(output: &str) -> String {
    static TAKEN: AtomicU64 = AtomicU64::new(0);
    let n = TAKEN.fetch_add(1, Ordering::Relaxed);
    let name = format!("image-{}-{n}-{output}.png", std::process::id());
    dir().join(name).display().to_string()
}

/// Remove what a shell that ended in the middle of a capture left in `dir`.
fn sweep(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("image-") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Capture every output at once; a failed one is left out (and said so, as the QML shell).
pub async fn all(wants: Vec<Want>) -> Vec<Capture> {
    let rt = crate::services::hub::runtime();
    let jobs: Vec<_> = wants.into_iter().map(|w| rt.spawn(one(w))).collect();
    let mut out = Vec::new();
    for job in jobs {
        if let Ok(Some(c)) = job.await {
            out.push(c);
        }
    }
    out
}

async fn one(want: Want) -> Option<Capture> {
    let path = path(&want.output);
    if let Err(e) = private_dir(&dir()) {
        tracing::warn!("capture: {}: {e}", dir().display());
        return None;
    }
    static SWEPT: Once = Once::new();
    SWEPT.call_once(|| sweep(&dir()));
    // -l 0: no compression, so writing and reading it back is quick.
    let child = tokio::process::Command::new("grim")
        .args(["-l", "0", "-o", &want.output, &path])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    // the shell's own capture: the bar's dot and Lens don't list it
    let _helper = child.id().map(crate::services::capture_helpers::register);
    let out = child.wait_with_output().await.ok()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).replace('\n', " ");
        crate::panels::launcher::apps::spawn(&[
            "notify-send".into(),
            "-a".into(),
            "Screen Snip".into(),
            "-i".into(),
            "image-x-generic".into(),
            "Screenshot failed".into(),
            format!("grim could not capture {}: {err}", want.output),
        ]);
        let _ = tokio::fs::remove_file(&path).await;
        return None;
    }
    let p = path.clone();
    let read = tokio::task::spawn_blocking(move || decode(want, p))
        .await
        .ok()
        .flatten();
    if read.is_none() {
        let _ = tokio::fs::remove_file(&path).await;
    }
    read
}

fn decode(want: Want, path: String) -> Option<Capture> {
    let img = ::image::open(&path).ok()?;
    let (pw, ph) = (img.width(), img.height());
    let content = if want.content {
        let scale = pw as f32 / want.width.max(1.);
        // the QML's falsePositivePreventionRatio: nothing over half the screen
        let params = Params {
            max_width: Some((pw as f32 * 0.5).round() as i32),
            max_height: Some((ph as f32 * 0.5).round() as i32),
            ..Params::default()
        };
        find_regions(&img.to_rgb8(), &params)
            .into_iter()
            .map(|r| Rect::new(r.x as f32, r.y as f32, r.width as f32, r.height as f32).scaled(1. / scale))
            .collect()
    } else {
        Vec::new()
    };
    let rgba = img.into_rgba8();
    Some(Capture {
        output: want.output,
        path,
        handle: image::Handle::from_rgba(pw, ph, rgba.into_raw()),
        px_width: pw,
        px_height: ph,
        content,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_go_to_the_runtime_dir_else_the_cache() {
        let p = |r: Option<&str>, c: Option<&str>| {
            dir_in(r.map(Into::into), c.map(Into::into), Some("/home/kex".into()))
        };
        assert_eq!(
            p(Some("/run/user/1000"), None),
            PathBuf::from("/run/user/1000/hecate-shell/capture")
        );
        assert_eq!(
            p(None, Some("/home/kex/.c")),
            PathBuf::from("/home/kex/.c/hecate-shell/capture")
        );
        assert_eq!(
            p(Some("relative"), None),
            PathBuf::from("/home/kex/.cache/hecate-shell/capture")
        );
    }

    #[test]
    fn the_capture_dir_is_private_even_when_it_was_there_before() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("r5-capture-{}", std::process::id()));
        let d = root.join("hecate-shell/capture");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        private_dir(&d).unwrap();
        let mode = std::fs::metadata(&d).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn two_captures_of_one_screen_are_two_files() {
        assert_ne!(path("DP-1"), path("DP-1"));
    }

    #[test]
    fn the_sweep_takes_captures_only() {
        let d = std::env::temp_dir().join(format!("capture-sweep-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["image-DP-1.png", "image-7-0-DP-1.png.crop", "other.png"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        sweep(&d);
        let left: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(left, ["other.png"]);
    }
}
