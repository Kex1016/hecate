//! The wallpaper under the widgets (`Background.qml`'s wallpaper mode) and what the
//! compositor is told about its blobs.
//!
//! In "blobs" mode the layer is clear and hecate's blobs show through. In "wallpaper" mode
//! each output shows its picture (`background.perMonitor` and `monitorWallpapers`, else
//! `wallpaperPath`); with `background.dither` it is the copy pressed into two haiiro tones,
//! made by the same ImageMagick script as `Wallpapers.qml` into the same cache, so both shells
//! share the copies. Once every output shows a picture, hecate is told to stop the blobs
//! nobody sees; reduced motion makes the blobs one still frame.

use std::path::{Path, PathBuf};

use serde_json::Value;
use tokio::process::Command;

use crate::config::Config;

/// The picture an output should show: `None` in blobs mode or with no picture set.
pub fn path_for(config: &Config, output: &str) -> Option<String> {
    let bg = &config.background;
    if bg.mode != "wallpaper" {
        return None;
    }
    let own = bg
        .per_monitor
        .then(|| {
            bg.monitor_wallpapers.iter().find_map(|e| {
                (e.get("monitor").and_then(Value::as_str) == Some(output))
                    .then(|| e.get("path").and_then(Value::as_str).map(str::to_owned))
                    .flatten()
            })
        })
        .flatten()
        .filter(|p| !p.is_empty());
    own.or_else(|| Some(bg.wallpaper_path.clone()))
        .map(|p| p.strip_prefix("file://").map(str::to_owned).unwrap_or(p))
        .filter(|p| !p.is_empty())
}

/// `Wallpapers.ditherDir`.
pub fn dither_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| super::state::home().join(".cache"))
        .join("quickshell/wallpapers/dithered")
}

/// `Wallpapers.ditherScript`: $1 picture, $2 width, $3 height, $4 cell, $5 dark, $6 light,
/// $7 cache dir. Prints "ok <file>" or "error <why>". Keeps the 48 newest copies.
const DITHER: &str = r#"src=$1; w=$2; h=$3; cell=$4; dark=$5; light=$6; dir=$7
mt=$(stat -c %Y "$src" 2>/dev/null) || { echo "error missing"; exit 1; }
key=$(printf "%s|%s|%sx%s|%s|%s|%s|1" "$src" "$mt" "$w" "$h" "$cell" "$dark" "$light" | sha1sum | cut -c1-20)
out="$dir/$key.png"
if [ -s "$out" ]; then touch "$out"; echo "ok $out"; exit 0; fi
mkdir -p "$dir" || { echo "error mkdir"; exit 1; }
sw=$(( (w + cell - 1) / cell )); sh=$(( (h + cell - 1) / cell ))
tmp="$dir/.$key.$$.png"
if magick "$src[0]" -auto-orient -gravity center -crop "${sw}:${sh}" +repage \
    -resize "${sw}x${sh}^" -extent "${sw}x${sh}" \
    -colorspace Gray -auto-level -ordered-dither o4x4 -clamp \
    +level-colors "$dark,$light" -scale "$((cell * 100))%" -extent "${w}x${h}" \
    "PNG8:$tmp" 2>/dev/null; then mv -f "$tmp" "$out"; else rm -f "$tmp"; echo "error magick"; exit 1; fi
ls -1t "$dir"/*.png 2>/dev/null | tail -n +49 | while read -r f; do rm -f "$f"; done
echo "ok $out""#;

/// The colour as QML prints a `color` (`#191724`).
fn qml_color(ink: haiiro_iced::Ink) -> String {
    let c = ink.color().into_rgba8();
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn script(path: &str, w: u32, h: u32, dir: &Path) -> Command {
    let cell = (haiiro_iced::tokens::DITHER_TILE / 2.).max(1.) as u32;
    let mut command = Command::new("sh");
    command.args([
        "-c",
        DITHER,
        "dither",
        path,
        &w.to_string(),
        &h.to_string(),
        &cell.to_string(),
        &qml_color(haiiro_iced::Ink::Base),
        &qml_color(haiiro_iced::Ink::Muted),
        &dir.to_string_lossy(),
    ]);
    command
}

/// The dithered copy of `path` at `w` by `h` device pixels, made if it isn't there yet.
pub async fn dither(path: String, w: u32, h: u32) -> Result<String, String> {
    let out = script(&path, w, h, &dither_dir())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    match line.strip_prefix("ok ") {
        Some(file) => Ok(file.to_owned()),
        None => Err(if line.is_empty() { "no answer".into() } else { line }),
    }
}

/// What the compositor should be told: whether the blobs are drawn, and whether they move.
pub async fn tell_compositor(blobs: bool, still: bool) {
    use hecate_ipc::{Blobs, Request, Unset};
    if crate::ipc::compositor::socket().is_none() {
        return;
    }
    if let Err(e) = crate::ipc::compositor::request(Request::Blobs(Blobs::Enable(blobs))).await {
        tracing::debug!("widgets: blobs {blobs}: {e}");
    }
    let still = if still {
        Request::Set {
            path: "background.blobs.still".into(),
            value: Value::Bool(true),
        }
    } else {
        Request::Unset(Unset::Path("background.blobs.still".into()))
    };
    if let Err(e) = crate::ipc::compositor::request(still).await {
        tracing::debug!("widgets: blobs still: {e}");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn which_picture() {
        let mut c = Config::default();
        assert_eq!(path_for(&c, "DP-1"), None);
        c.background.mode = "wallpaper".into();
        assert_eq!(path_for(&c, "DP-1"), None, "no picture set");
        c.background.wallpaper_path = "file:///w/all.png".into();
        assert_eq!(path_for(&c, "DP-1").as_deref(), Some("/w/all.png"));
        c.background.monitor_wallpapers = vec![json!({ "monitor": "DP-1", "path": "/w/one.png" })];
        assert_eq!(
            path_for(&c, "DP-1").as_deref(),
            Some("/w/all.png"),
            "per monitor is off"
        );
        c.background.per_monitor = true;
        assert_eq!(path_for(&c, "DP-1").as_deref(), Some("/w/one.png"));
        assert_eq!(path_for(&c, "HDMI-A-1").as_deref(), Some("/w/all.png"));
    }

    #[test]
    fn colours_as_qml_prints_them() {
        assert_eq!(qml_color(haiiro_iced::Ink::Base), "#191724");
        assert_eq!(qml_color(haiiro_iced::Ink::Muted), "#6e6a86");
    }

    /// Needs `magick`, which the shell's package brings. Scaling all of it before cutting wrote
    /// gigabytes of temporary files.
    #[tokio::test]
    async fn a_very_thin_picture_is_dithered_at_once() {
        if std::process::Command::new("magick")
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for (w, h) in [(60_000, 1), (1, 60_000), (40, 20)] {
            let p = dir.path().join(format!("{w}.png"));
            image::GrayImage::new(w, h).save(&p).unwrap();
            let mut command = script(p.to_str().unwrap(), 480, 300, &dir.path().join("out"));
            let out = command.env("MAGICK_DISK_LIMIT", "0").output().await.unwrap();
            let said = String::from_utf8(out.stdout).unwrap();
            let file = said
                .trim()
                .strip_prefix("ok ")
                .unwrap_or_else(|| panic!("{w}x{h}: {said}"));
            assert_eq!(image::image_dimensions(file).unwrap(), (480, 300));
        }
    }
}
