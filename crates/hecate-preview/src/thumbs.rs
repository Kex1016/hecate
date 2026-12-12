//! Thumbnails in the freedesktop thumbnail cache, the same files GnomeDesktop's factory and
//! KDE write: `$XDG_CACHE_HOME/thumbnails/<size>/<md5 of the file URI>.png`, a PNG that carries
//! `Thumb::URI` and `Thumb::MTime` text chunks. A thumbnail whose recorded mtime matches the
//! file is fresh and left alone. Stills are made with the native decoder ([`crate::decode`]:
//! EXIF orientation applied, HEIC, JPEG XL and SVG too); other files (video frames, PDF pages)
//! can be rendered by the caller through [`make_thumbnail_with`]. A file that fails gets a
//! `fail/hecate-preview-<version>/` entry, as the spec asks, so it isn't tried again until it
//! changes.
//!
//! Moved here from the shell's `services/images/thumbs.rs` (V1), which re-exports it.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Normal,
    Large,
    XLarge,
    XXLarge,
}

impl Size {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "normal" => Self::Normal,
            "large" => Self::Large,
            "x-large" => Self::XLarge,
            "xx-large" => Self::XXLarge,
            _ => return None,
        })
    }
    pub fn dir(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Large => "large",
            Self::XLarge => "x-large",
            Self::XXLarge => "xx-large",
        }
    }
    pub fn pixels(self) -> u32 {
        match self {
            Self::Normal => 128,
            Self::Large => 256,
            Self::XLarge => 512,
            Self::XXLarge => 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Made,
    Fresh,
    Unsupported,
    Failed,
}

const IMAGE_SUFFIXES: [&str; 4] = [".jpg", ".jpeg", ".png", ".gif"];

/// The `fail/` subdirectory this crate writes its failures to.
pub const FAIL_DIR: &str = concat!("fail/hecate-preview-", env!("CARGO_PKG_VERSION"));

/// Pixels handed back by a caller's renderer: RGBA8, straight alpha, at most the size asked.
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn cache_root() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("thumbnails")
}

/// `g_filename_to_uri`: `file://` plus the path, escaping everything but unreserved
/// characters, `/` and the path-safe reserved ones.
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn thumbnail_path(root: &Path, size: Size, uri: &str) -> PathBuf {
    root.join(size.dir())
        .join(format!("{:x}.png", md5::compute(uri.as_bytes())))
}

fn mtime_secs(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Whether the thumbnail at `thumb` records `uri` and `mtime`.
fn is_fresh(thumb: &Path, uri: &str, mtime: u64) -> bool {
    let Ok(file) = File::open(thumb) else { return false };
    let Ok(reader) = png::Decoder::new(std::io::BufReader::new(file)).read_info() else {
        return false;
    };
    let info = reader.info();
    let get = |key: &str| {
        info.uncompressed_latin1_text
            .iter()
            .find(|c| c.keyword == key)
            .map(|c| c.text.clone())
            .or_else(|| {
                info.compressed_latin1_text
                    .iter()
                    .find(|c| c.keyword == key)
                    .and_then(|c| c.get_text().ok())
            })
    };
    get("Thumb::MTime").and_then(|t| t.trim().parse::<u64>().ok()) == Some(mtime)
        && get("Thumb::URI").is_none_or(|u| u == uri)
}

/// The path of the failure entry for `uri`.
pub fn fail_path(root: &Path, uri: &str) -> PathBuf {
    root.join(FAIL_DIR)
        .join(format!("{:x}.png", md5::compute(uri.as_bytes())))
}

/// A fresh thumbnail of `file` at `size` or a larger size, without making one.
pub fn lookup(root: &Path, size: Size, file: &Path) -> Option<PathBuf> {
    let mtime = mtime_secs(file)?;
    let uri = file_uri(file);
    [Size::Normal, Size::Large, Size::XLarge, Size::XXLarge]
        .into_iter()
        .filter(|s| s.pixels() >= size.pixels())
        .map(|s| thumbnail_path(root, s, &uri))
        .find(|t| is_fresh(t, &uri, mtime))
}

/// Whether a fresh failure entry says not to try `file` again.
pub fn failed_before(root: &Path, file: &Path) -> bool {
    let uri = file_uri(file);
    mtime_secs(file).is_some_and(|m| is_fresh(&fail_path(root, &uri), &uri, m))
}

/// Make the thumbnail of one file in `root` (a thumbnail cache directory). Stills only.
pub fn make_thumbnail(root: &Path, size: Size, file: &Path) -> Outcome {
    make_thumbnail_with(root, size, file, |_, _| None)
}

/// Like [`make_thumbnail`], with `render(file, max_side)` for what the native decoder doesn't
/// take (a video frame through mpv, a PDF page). `render` returning `None` means unsupported.
pub fn make_thumbnail_with(
    root: &Path,
    size: Size,
    file: &Path,
    render: impl FnOnce(&Path, u32) -> Option<Rendered>,
) -> Outcome {
    let Some(mtime) = mtime_secs(file) else {
        return Outcome::Failed;
    };
    let uri = file_uri(file);
    let thumb = thumbnail_path(root, size, &uri);
    if is_fresh(&thumb, &uri, mtime) {
        return Outcome::Fresh;
    }
    if is_fresh(&fail_path(root, &uri), &uri, mtime) {
        return Outcome::Failed;
    }
    let limit = size.pixels();
    let native = crate::decode::Format::from_name(file).is_some_and(|f| f.native());
    let pixels = if native {
        // Never enlarge: a small image is its own thumbnail.
        let opts = crate::decode::Options {
            fit: Some((limit, limit)),
            ..Default::default()
        };
        match crate::decode::decode(file, &opts) {
            Ok(s) => Ok(Rendered {
                width: s.width,
                height: s.height,
                rgba: s.rgba,
            }),
            Err(e) => Err(e.to_string()),
        }
    } else {
        match render(file, limit) {
            Some(r) => Ok(r),
            None => return Outcome::Unsupported,
        }
    };
    let result = pixels.and_then(|p| write_png(&thumb, &p, &uri, mtime).map_err(|e| e.to_string()));
    match result {
        Ok(()) => Outcome::Made,
        Err(e) => {
            tracing::debug!("thumbnail of {uri}: {e}");
            let fail = Rendered {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
            };
            let _ = write_png(&fail_path(root, &uri), &fail, &uri, mtime);
            Outcome::Failed
        }
    }
}

fn write_png(thumb: &Path, rgba: &Rendered, uri: &str, mtime: u64) -> std::io::Result<()> {
    let dir = thumb.parent().expect("thumbnail path has a parent");
    {
        use std::os::unix::fs::DirBuilderExt;
        // The spec wants the cache private.
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let tmp = dir.join(format!(
        ".hecate-{}-{}.tmp",
        std::process::id(),
        thumb.file_name().unwrap().to_string_lossy()
    ));
    let result = (|| -> std::io::Result<()> {
        let mut enc = png::Encoder::new(BufWriter::new(File::create(&tmp)?), rgba.width, rgba.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.add_text_chunk("Thumb::URI".into(), uri.into())?;
        enc.add_text_chunk("Thumb::MTime".into(), mtime.to_string())?;
        enc.add_text_chunk("Software".into(), "hecate".into())?;
        let mut w = enc.write_header()?;
        w.write_image_data(&rgba.rgba)?;
        w.finish()?;
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&tmp, thumb)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Files of `dir`, sorted, files only (`rglob("*")` or `glob("*")` of the script).
pub fn list_files(dir: &Path, recursive: bool) -> std::io::Result<Vec<PathBuf>> {
    fn walk(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                if recursive {
                    let _ = walk(&path, recursive, out);
                }
            } else if path.is_file() {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, recursive, &mut out)?;
    out.sort();
    Ok(out)
}

/// The script kept only `.jpg .jpeg .png .gif`, case-sensitively.
pub fn only_images(files: Vec<PathBuf>) -> Vec<PathBuf> {
    files
        .into_iter()
        .filter(|f| {
            f.to_str()
                .is_some_and(|s| IMAGE_SUFFIXES.iter().any(|suf| s.ends_with(suf)))
        })
        .collect()
}

/// Thumbnail `files` with `workers` threads. `progress(done, total, file)` is called in file
/// order as results come in, like `Pool.imap`.
pub fn thumbnail_files(
    root: &Path,
    size: Size,
    files: &[PathBuf],
    workers: usize,
    mut progress: impl FnMut(usize, usize, &Path),
) -> Vec<Outcome> {
    let total = files.len();
    let next = AtomicUsize::new(0);
    let slots: Mutex<Vec<Option<Outcome>>> = Mutex::new(vec![None; total]);
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let mut results = Vec::with_capacity(total);
    std::thread::scope(|s| {
        for _ in 0..workers.clamp(1, total.max(1)) {
            let tx = tx.clone();
            let (next, slots) = (&next, &slots);
            s.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= total {
                        break;
                    }
                    let out = make_thumbnail(root, size, &files[i]);
                    slots.lock().unwrap()[i] = Some(out);
                    let _ = tx.send(());
                }
            });
        }
        drop(tx);
        let mut reported = 0;
        while reported < total && rx.recv().is_ok() {
            // Report every leading finished file, in order.
            loop {
                let slot = slots.lock().unwrap().get(reported).copied().flatten();
                let Some(out) = slot else { break };
                results.push(out);
                reported += 1;
                progress(reported, total, &files[reported - 1]);
            }
        }
    });
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &Path, w: u32, h: u32) {
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8, y as u8, 7]))
            .save(path)
            .unwrap();
    }

    #[test]
    fn uri_escapes_like_glib() {
        assert_eq!(file_uri(Path::new("/a b/ü#.png")), "file:///a%20b/%C3%BC%23.png");
        assert_eq!(file_uri(Path::new("/x/it's (1).png")), "file:///x/it's%20(1).png");
    }

    #[test]
    fn known_cache_name() {
        // md5("file:///tmp/a.png"), the name every thumbnailer uses.
        let p = thumbnail_path(Path::new("/c"), Size::Large, "file:///tmp/a.png");
        assert_eq!(
            p,
            Path::new("/c/large/").join(format!("{:x}.png", md5::compute(b"file:///tmp/a.png")))
        );
    }

    #[test]
    fn makes_then_finds_fresh_then_remakes_when_touched() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let src = dir.path().join("pics");
        fs::create_dir_all(&src).unwrap();
        let file = src.join("wide.png");
        write_png(&file, 400, 100);

        assert_eq!(make_thumbnail(&cache, Size::Normal, &file), Outcome::Made);
        let thumb = thumbnail_path(&cache, Size::Normal, &file_uri(&file));
        let out = image::open(&thumb).unwrap();
        assert_eq!((out.width(), out.height()), (128, 32));
        assert_eq!(make_thumbnail(&cache, Size::Normal, &file), Outcome::Fresh);

        // A change in mtime makes it stale.
        let f = File::options().write(true).open(&file).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        assert_eq!(make_thumbnail(&cache, Size::Normal, &file), Outcome::Made);
    }

    #[test]
    fn small_images_are_not_enlarged_and_other_files_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tiny.png");
        write_png(&file, 20, 10);
        let cache = dir.path().join("c");
        assert_eq!(make_thumbnail(&cache, Size::XLarge, &file), Outcome::Made);
        let out = image::open(thumbnail_path(&cache, Size::XLarge, &file_uri(&file))).unwrap();
        assert_eq!((out.width(), out.height()), (20, 10));

        let video = dir.path().join("clip.mp4");
        fs::write(&video, b"x").unwrap();
        assert_eq!(make_thumbnail(&cache, Size::Normal, &video), Outcome::Unsupported);
        // A caller's renderer takes what the decoder doesn't.
        let out = make_thumbnail_with(&cache, Size::Normal, &video, |_, max| {
            assert_eq!(max, 128);
            Some(Rendered {
                width: 2,
                height: 2,
                rgba: vec![9; 16],
            })
        });
        assert_eq!(out, Outcome::Made);
        assert!(lookup(&cache, Size::Normal, &video).is_some());
        assert!(lookup(&cache, Size::Large, &video).is_none());
        assert_eq!(
            make_thumbnail(&cache, Size::Normal, &dir.path().join("gone.png")),
            Outcome::Failed
        );
    }

    #[test]
    fn failures_are_remembered_until_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("c");
        let file = dir.path().join("broken.png");
        fs::write(&file, b"\x89PNG\r\n\x1a\nnope").unwrap();
        assert_eq!(make_thumbnail(&cache, Size::Normal, &file), Outcome::Failed);
        assert!(failed_before(&cache, &file));
        assert!(fail_path(&cache, &file_uri(&file)).starts_with(cache.join("fail")));
        write_png(&file, 10, 10);
        let f = File::options().write(true).open(&file).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        assert!(!failed_before(&cache, &file));
        assert_eq!(make_thumbnail(&cache, Size::Normal, &file), Outcome::Made);
    }

    #[test]
    fn folder_progress_is_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("p");
        fs::create_dir_all(src.join("sub")).unwrap();
        for n in ["a.png", "b.png", "sub/c.png"] {
            write_png(&src.join(n), 30, 30);
        }
        fs::write(src.join("notes.txt"), b"x").unwrap();
        assert_eq!(only_images(list_files(&src, false).unwrap()).len(), 2);
        let files = only_images(list_files(&src, true).unwrap());
        assert_eq!(files.len(), 3);

        let mut seen = Vec::new();
        let out = thumbnail_files(
            &dir.path().join("c"),
            Size::Normal,
            &files,
            3,
            |done, total, f| {
                seen.push((done, total, f.to_path_buf()));
            },
        );
        assert_eq!(out, vec![Outcome::Made; 3]);
        assert_eq!(seen.iter().map(|s| s.0).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(seen[2].2, files[2]);
    }
}
