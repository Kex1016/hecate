//! What the preview shows of a file mpv would play, without starting mpv (plan part 10d: "moving
//! the focus through a folder never starts mpv"):
//!
//! - audio: tags, stream facts and the embedded cover (lofty), else a cover file in the folder;
//! - video: a poster frame from the freedesktop thumbnail cache (shared with Satchel, Dolphin
//!   and GTK), made on a miss by a [`PosterFn`] (by default `ffmpegthumbnailer`, when it is
//!   installed) and written back to the cache.
//!
//! Everything here blocks; callers run it off the UI thread.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hecate_preview::decode::{self, Format, Still};
use hecate_preview::thumbs::{self, Rendered};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::PictureType;
use lofty::tag::{Accessor, ItemKey};

/// Makes a poster of `file` at most `max_side` pixels on its longer side.
pub type PosterFn = Arc<dyn Fn(&Path, u32) -> Option<Rendered> + Send + Sync>;

/// An audio file's tags and stream.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u16>,
    pub track: Option<u32>,
    pub track_total: Option<u32>,
    pub disc: Option<u32>,
    pub duration: Option<Duration>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
    pub bit_depth: Option<u8>,
    /// kbit/s
    pub bitrate: Option<u32>,
    /// The container, lower case (`flac`, `mpeg`, `opus`).
    pub codec: Option<String>,
    /// ReplayGain as written in the tags (`-6.2 dB`).
    pub album_gain: Option<String>,
    pub track_gain: Option<String>,
    /// The front cover (or the first picture), still encoded.
    pub cover: Option<Vec<u8>>,
}

/// Read the tags and stream facts of an audio file. `None` when lofty can't read it.
pub fn audio_meta(path: &Path) -> Option<AudioMeta> {
    let file = lofty::read_from_path(path).ok()?;
    let p = file.properties();
    let mut m = AudioMeta {
        duration: Some(p.duration()).filter(|d| !d.is_zero()),
        sample_rate: p.sample_rate(),
        channels: p.channels(),
        bit_depth: p.bit_depth(),
        bitrate: p.audio_bitrate().or(p.overall_bitrate()),
        codec: Some(format!("{:?}", file.file_type()).to_lowercase()),
        ..Default::default()
    };
    if let Some(tag) = file.primary_tag().or(file.first_tag()) {
        let s =
            |v: Option<std::borrow::Cow<'_, str>>| v.map(|c| c.trim().to_owned()).filter(|t| !t.is_empty());
        m.title = s(tag.title());
        m.artist = s(tag.artist());
        m.album = s(tag.album());
        m.genre = s(tag.genre());
        m.year = tag.date().map(|d| d.year).filter(|y| *y > 0);
        m.track = tag.track();
        m.track_total = tag.track_total();
        m.disc = tag.disk();
        m.album_gain = tag.get_string(ItemKey::ReplayGainAlbumGain).map(str::to_owned);
        m.track_gain = tag.get_string(ItemKey::ReplayGainTrackGain).map(str::to_owned);
    }
    m.cover = file
        .tags()
        .iter()
        .flat_map(|t| t.pictures())
        .min_by_key(|pic| {
            if pic.pic_type() == PictureType::CoverFront {
                0
            } else {
                1
            }
        })
        .map(|pic| pic.data().to_vec());
    Some(m)
}

/// A cover image beside `file` (`cover`, `folder`, `front`, `album`; jpg, png, webp, any
/// case), as music players look for it.
pub fn folder_cover(file: &Path) -> Option<PathBuf> {
    const STEMS: [&str; 4] = ["cover", "folder", "front", "album"];
    const EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];
    let dir = file.parent()?;
    let mut found: Vec<(usize, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_lowercase();
            let ext = p.extension()?.to_str()?.to_lowercase();
            let rank = STEMS.iter().position(|s| *s == stem)?;
            EXTS.contains(&ext.as_str()).then_some((rank, p))
        })
        .collect();
    found.sort();
    found.into_iter().next().map(|(_, p)| p)
}

/// The cover of an audio file as a still at most `max_side` pixels: embedded, else beside it.
pub fn cover_still(path: &Path, meta: Option<&AudioMeta>, max_side: u32) -> Option<Still> {
    if let Some(bytes) = meta.and_then(|m| m.cover.as_deref())
        && let Some(s) = still_from_bytes(bytes, path, max_side)
    {
        return Some(s);
    }
    let file = folder_cover(path)?;
    decode::decode(
        &file,
        &decode::Options {
            fit: Some((max_side, max_side)),
            ..Default::default()
        },
    )
    .ok()
}

/// Encoded image bytes (a cover, a thumbnail) as a still fitting `max_side`.
pub fn still_from_bytes(bytes: &[u8], path: &Path, max_side: u32) -> Option<Still> {
    let img = image::load_from_memory(bytes).ok()?;
    let source_size = (img.width(), img.height());
    let img = if img.width().max(img.height()) > max_side {
        img.thumbnail(max_side, max_side)
    } else {
        img
    };
    let rgba = img.into_rgba8();
    Some(Still {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
        format: Format::from_content(bytes).unwrap_or(Format::Png),
        source_size,
        path: path.to_path_buf(),
    })
}

/// A poster frame for a video: a fresh thumbnail from the cache in `root` at `size` or larger,
/// else one made by `render` and saved there. `None` when there is none to be had (no renderer,
/// or it failed before).
pub fn poster(root: &Path, size: thumbs::Size, path: &Path, render: Option<&PosterFn>) -> Option<Still> {
    let cached = thumbs::lookup(root, size, path).or_else(|| {
        let render = render?;
        if thumbs::failed_before(root, path) {
            return None;
        }
        match thumbs::make_thumbnail_with(root, size, path, |f, max| render(f, max)) {
            thumbs::Outcome::Made | thumbs::Outcome::Fresh => thumbs::lookup(root, size, path),
            _ => None,
        }
    })?;
    let bytes = std::fs::read(cached).ok()?;
    let mut s = still_from_bytes(&bytes, path, size.pixels())?;
    // The thumbnail's size isn't the video's; say so by keeping its own.
    s.source_size = (s.width, s.height);
    Some(s)
}

/// The default [`PosterFn`]: `ffmpegthumbnailer` when it is on `PATH` (the program GNOME and
/// many file managers use; not mpv). `None` when it isn't installed.
pub fn ffmpegthumbnailer() -> Option<PosterFn> {
    let exe = find_in_path(OsStr::new("ffmpegthumbnailer"))?;
    Some(Arc::new(move |file: &Path, max: u32| {
        thumbnail(&exe, file, &["-s", &max.to_string(), "-c", "png", "-q", "8"])
    }))
}

/// How long one `ffmpegthumbnailer` run may take before it is killed.
pub const THUMBNAILER_DEADLINE: Duration = Duration::from_secs(10);

/// A picture of the video `file` by `ffmpegthumbnailer` (`exe`) with `args` after its input and
/// output. Blocks for at most [`THUMBNAILER_DEADLINE`]. Every caller in Scry (the poster, the
/// app's seek preview) goes through here:
/// - only a regular file is passed on (opened without blocking first, so a FIFO or device
///   named `x.mp4` can't park the thread);
/// - the picture goes to a fresh folder only the user can enter, removed afterwards;
/// - a run that stalls is killed at the deadline.
pub fn thumbnail(exe: &Path, file: &Path, args: &[&str]) -> Option<Rendered> {
    {
        use std::os::unix::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(file)
            .ok()?;
        if !f.metadata().ok()?.file_type().is_file() {
            return None;
        }
    }
    let dir = tempdir()?;
    let out = dir.join("picture.png");
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("-i")
        .arg(file)
        .arg("-o")
        .arg(&out)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let r = run_until(cmd, THUMBNAILER_DEADLINE)
        .then(|| std::fs::read(&out).ok())
        .flatten()
        .and_then(|b| image::load_from_memory(&b).ok())
        .map(|img| {
            let rgba = img.into_rgba8();
            Rendered {
                width: rgba.width(),
                height: rgba.height(),
                rgba: rgba.into_raw(),
            }
        });
    let _ = std::fs::remove_dir_all(&dir);
    r
}

/// Runs `cmd` and says whether it succeeded, killing it when it takes longer than `deadline`.
fn run_until(mut cmd: std::process::Command, deadline: Duration) -> bool {
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let end = std::time::Instant::now() + deadline;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn find_in_path(name: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn tempdir() -> Option<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join(format!(
        "hecate-scry-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    // never an existing folder (one planted in /tmp under the same name is not used)
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&dir)
        .ok()?;
    Some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture};
    use lofty::prelude::TagExt;
    use lofty::tag::{Tag, TagType};

    // X4 #4: a stalled thumbnailer is killed at its deadline
    #[test]
    fn a_run_that_stalls_is_killed_at_its_deadline() {
        let mut cmd = std::process::Command::new("sleep");
        cmd.arg("30");
        let t = std::time::Instant::now();
        assert!(!run_until(cmd, Duration::from_millis(200)));
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        let mut ok = std::process::Command::new("sleep");
        ok.arg("0");
        assert!(run_until(ok, Duration::from_secs(5)));
    }

    // a FIFO named like a video is never handed to the thumbnailer (it would block opening it)
    #[test]
    fn a_fifo_is_not_thumbnailed() {
        let d = tempfile::tempdir().unwrap();
        let fifo = d.path().join("x.mp4");
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let t = std::time::Instant::now();
        // `sleep` as the "thumbnailer": it would stall to the deadline if it were started
        assert!(thumbnail(Path::new("sleep"), &fifo, &[]).is_none());
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    }

    /// A short silent WAV.
    fn wav(path: &Path) {
        let rate = 8000u32;
        let data = vec![0u8; rate as usize]; // 0.5 s, 16-bit mono
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        std::fs::write(path, b).unwrap();
    }

    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 90, 255]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn tags_stream_and_embedded_cover() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("rain-on-pines.wav");
        wav(&f);
        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title("rain on pines".into());
        tag.set_artist("cakes".into());
        tag.set_album("field recordings, autumn".into());
        tag.set_track(1);
        tag.set_track_total(6);
        tag.push_picture(
            Picture::unchecked(png_bytes(40, 20))
                .pic_type(PictureType::CoverFront)
                .mime_type(MimeType::Png)
                .build(),
        );
        tag.save_to_path(&f, WriteOptions::default()).unwrap();
        let m = audio_meta(&f).expect("readable");
        assert_eq!(m.title.as_deref(), Some("rain on pines"));
        assert_eq!(m.artist.as_deref(), Some("cakes"));
        assert_eq!((m.track, m.track_total), (Some(1), Some(6)));
        assert_eq!(m.sample_rate, Some(8000));
        assert_eq!(m.channels, Some(1));
        assert_eq!(m.codec.as_deref(), Some("wav"));
        let d = m.duration.unwrap().as_millis();
        assert!((490..=510).contains(&d), "{d}");
        let c = cover_still(&f, Some(&m), 16).expect("cover");
        assert_eq!((c.width, c.height, c.source_size), (16, 8, (40, 20)));
    }

    #[test]
    fn a_cover_beside_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("01.wav");
        wav(&f);
        assert!(folder_cover(&f).is_none());
        std::fs::write(dir.path().join("Folder.PNG"), png_bytes(8, 8)).unwrap();
        std::fs::write(dir.path().join("cover.jpg.txt"), "no").unwrap();
        assert_eq!(folder_cover(&f).unwrap().file_name().unwrap(), "Folder.PNG");
        std::fs::write(dir.path().join("cover.png"), png_bytes(4, 4)).unwrap();
        assert_eq!(folder_cover(&f).unwrap().file_name().unwrap(), "cover.png");
        let m = audio_meta(&f).unwrap();
        assert!(m.cover.is_none() && m.title.is_none());
        assert_eq!(cover_still(&f, Some(&m), 64).unwrap().width, 4);
    }

    #[test]
    fn posters_come_from_the_cache_or_the_renderer_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("thumbnails");
        let video = dir.path().join("timelapse.mkv");
        std::fs::write(&video, b"not really a video").unwrap();
        assert!(poster(&root, thumbs::Size::Large, &video, None).is_none());
        let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let c = calls.clone();
        let render: PosterFn = Arc::new(move |_, max| {
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(Rendered {
                width: max,
                height: max / 2,
                rgba: vec![255; (max * max / 2 * 4) as usize],
            })
        });
        let p = poster(&root, thumbs::Size::Large, &video, Some(&render)).expect("made");
        assert_eq!((p.width, p.height), (256, 128));
        // The second time it comes from the cache (the large one, fitted to the size asked).
        let p = poster(&root, thumbs::Size::Normal, &video, Some(&render)).expect("cached");
        assert_eq!((p.width, p.height), (128, 64));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
