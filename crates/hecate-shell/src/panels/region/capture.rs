//! Freezing the screens: one `grim` capture per output (`TempScreenshotProcess`), at the paths
//! the QML shell uses, then the content regions N6a's `find_regions` sees in it.

use haiiro_iced::iced::widget::image;

use super::geometry::Rect;
use crate::services::images::regions::{Params, find_regions};

pub const DIR: &str = "/tmp/quickshell/media/screenshot";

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

pub fn path(output: &str) -> String {
    format!("{DIR}/image-{output}.png")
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
    let _ = tokio::fs::create_dir_all(DIR).await;
    // -l 0: no compression, so writing and reading it back is quick.
    let out = tokio::process::Command::new("grim")
        .args(["-l", "0", "-o", &want.output, &path])
        .output()
        .await
        .ok()?;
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
    tokio::task::spawn_blocking(move || decode(want, p)).await.ok()?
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
