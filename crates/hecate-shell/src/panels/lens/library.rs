//! What Lens does with a file of its library: thumbnails, open, show in the file manager, copy
//! and move to the trash. Every action takes a path the panel read from its own folders and
//! checks it again ([`super::model::actionable`]) before it acts: the list is older than the
//! key, and a name in a folder is not proof of a file.

use std::path::{Path, PathBuf};

use haiiro_iced::iced::widget::image::Handle;
use hecate_preview::thumbs::{self, Outcome, Rendered, Size};

use super::model::{self, Folders};

/// Thumbnails are made at this cache size and shown at 190 pixels wide.
const SIZE: Size = Size::Large;

/// A tile's picture, from the freedesktop thumbnail cache (made on a miss). A screenshot is
/// decoded natively; a video's frame comes from `ffmpegthumbnailer` when it is installed, so
/// without it a video has no picture (`None`: the tile shows its dither). Blocks: runs on the
/// services' runtime.
pub async fn thumbnail(path: PathBuf, video: bool) -> Option<Handle> {
    crate::services::hub::runtime()
        .spawn_blocking(move || {
            let root = thumbs::cache_root();
            let made =
                thumbs::make_thumbnail_with(
                    &root,
                    SIZE,
                    &path,
                    |file, max| {
                        if video { poster(file, max) } else { None }
                    },
                );
            if !matches!(made, Outcome::Made | Outcome::Fresh) {
                return None;
            }
            let cached = thumbs::lookup(&root, SIZE, &path)?;
            let img = image::ImageReader::open(cached)
                .ok()?
                .with_guessed_format()
                .ok()?
                .decode()
                .ok()?
                .to_rgba8();
            Some(Handle::from_rgba(img.width(), img.height(), img.into_raw()))
        })
        .await
        .ok()
        .flatten()
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// How long `ffmpegthumbnailer` may take for one poster.
const POSTER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// Waits for `child` to succeed, killing it when it takes longer than `deadline`.
pub(super) fn wait_for(child: &mut std::process::Child, deadline: std::time::Duration) -> bool {
    let end = std::time::Instant::now() + deadline;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if std::time::Instant::now() < end => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Where a poster is written, made for this user only. `None` without a folder of the user's own
/// (`run`): in a shared one somebody else could read it, or have made it first.
fn poster_dir(run: Option<std::ffi::OsString>) -> Option<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let dir =
        PathBuf::from(run.filter(|r| !r.is_empty())?).join(format!("hecate-lens-{}", std::process::id()));
    let mut private = std::fs::DirBuilder::new();
    private.recursive(true).mode(0o700).create(&dir).ok()?;
    Some(dir)
}

/// A frame of a video through `ffmpegthumbnailer`, `max` pixels on its long side.
fn poster(file: &Path, max: u32) -> Option<Rendered> {
    let exe = on_path("ffmpegthumbnailer")?;
    let dir = poster_dir(std::env::var_os("XDG_RUNTIME_DIR"))?;
    let out = dir.join(format!("poster-{:x}.png", {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut h = DefaultHasher::new();
        file.hash(&mut h);
        h.finish()
    }));
    // A FIFO or device swapped in for the video would park the thumbnailer (and this thread)
    // for good: only a regular file, opened without blocking or following a link, is passed on.
    {
        use std::os::unix::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(file)
            .ok()?;
        if !f.metadata().ok()?.file_type().is_file() {
            return None;
        }
    }
    let mut child = std::process::Command::new(exe)
        .arg("-i")
        .arg(file)
        .arg("-o")
        .arg(&out)
        .args(["-s", &max.to_string(), "-c", "png", "-q", "8", "-t", "10%"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let ok = wait_for(&mut child, POSTER_DEADLINE);
    let bytes = ok.then(|| std::fs::read(&out).ok()).flatten();
    let _ = std::fs::remove_file(&out);
    let rgba = image::load_from_memory(&bytes?).ok()?.into_rgba8();
    Some(Rendered {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

/// Why a file can't be acted on.
const GONE: &str = "that file is no longer in its folder";

/// Open it in Scry (`hecate-scry`) when that is installed, else whatever `xdg-open` picks.
pub fn open(folders: &Folders, path: &Path) -> Result<(), String> {
    check(folders, path)?;
    let program = if on_path("hecate-scry").is_some() {
        "hecate-scry"
    } else {
        "xdg-open"
    };
    crate::panels::launcher::apps::spawn(&[program.into(), path.display().to_string()]);
    Ok(())
}

/// Show it in the file manager (Satchel, through `FileManager1`).
pub async fn show(folders: Folders, path: PathBuf) -> Result<(), String> {
    check(&folders, &path)?;
    crate::services::recorder::show_in_folder(&path.display().to_string()).await;
    Ok(())
}

/// Put the file on the clipboard as a file (what a file manager pastes).
pub fn copy(folders: &Folders, path: &Path) -> Result<(), String> {
    check(folders, path)?;
    let uri = thumbs::file_uri(path);
    crate::panels::launcher::apps::sh_args(
        "printf '%s\\r\\n' \"$1\" | wl-copy --type text/uri-list",
        &[&uri],
    );
    Ok(())
}

/// Move it to the trash (`gio trash`: the same trash the file manager reads, with the right
/// one for the file's disk). Nothing is deleted outright.
pub async fn trash(folders: Folders, path: PathBuf) -> Result<(), String> {
    check(&folders, &path)?;
    let status = tokio::process::Command::new("gio")
        .args(["trash", "--"])
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map_err(|e| format!("gio: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("the trash refused it".into())
    }
}

fn check(folders: &Folders, path: &Path) -> Result<(), String> {
    if path.is_absolute() && model::actionable(folders, path) {
        Ok(())
    } else {
        Err(GONE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poster_goes_to_a_folder_of_the_users_own_or_nowhere() {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(poster_dir(None), None);
        assert_eq!(poster_dir(Some("".into())), None);
        let run = tempfile::tempdir().unwrap();
        let dir = poster_dir(Some(run.path().into())).unwrap();
        assert!(dir.starts_with(run.path()));
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }
}
