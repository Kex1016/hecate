//! Pictures for the desktop: album covers and wallpapers, decoded off the UI thread and cut to
//! the box they fill (`fillMode: PreserveAspectCrop`), so nothing large is kept or scaled each
//! frame.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use haiiro_iced::iced::advanced::image::Handle;
use hecate_preview::decode::{Error, Format, Options, decode};
use image::imageops::FilterType;
use image::{DynamicImage, RgbaImage};
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::services::{hub, images};

/// The largest picture file that is read, and the largest that is downloaded.
const MOST_BYTES: u64 = 64 << 20;
const MOST_DOWNLOAD: u64 = 20_000_000;
/// The most memory one picture may take to decode: two 4K screens side by side fit four times.
const MOST_MEMORY: u64 = 256 << 20;

/// The path in a `file://` URL or a plain path.
fn local(url: &str) -> Option<PathBuf> {
    if let Some(path) = url.strip_prefix("file://") {
        let path = percent_encoding::percent_decode_str(path).decode_utf8().ok()?;
        return Some(PathBuf::from(path.into_owned()));
    }
    url.starts_with('/').then(|| PathBuf::from(url))
}

/// A plain file of a sane size. Other programs choose these paths: a pipe or a device is never
/// waited for, nor read until the memory is gone.
fn read(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    // opening some devices does something already
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MOST_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MOST_BYTES).then_some(bytes)
}

/// The bytes of a `file://` URL, a path or an `http(s)://` URL.
pub async fn fetch(url: &str) -> Option<Vec<u8>> {
    if let Some(path) = local(url) {
        let read = hub::runtime().spawn_blocking(move || read(&path));
        return read.await.ok().flatten();
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        let url = url.to_owned();
        return hub::runtime().spawn(download(url)).await.ok().flatten();
    }
    None
}

async fn download(url: String) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let most = MOST_DOWNLOAD.to_string();
    let mut curl = Command::new("curl")
        .args(["-sfL", "--max-time", "15", "--max-filesize", &most, "--", &url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    // curl only keeps to its limit when the server says how much is coming
    let out = curl.stdout.take()?;
    out.take(MOST_DOWNLOAD + 1).read_to_end(&mut bytes).await.ok()?;
    if bytes.len() as u64 > MOST_DOWNLOAD {
        return None;
    }
    curl.wait().await.ok()?.success().then_some(bytes)
}

/// A picture another program sent or named, within [`MOST_MEMORY`].
pub fn decoded(bytes: &[u8]) -> Option<DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MOST_MEMORY);
    reader.limits(limits);
    reader.decode().ok()
}

/// [`fetch`], [`decoded`], then `draw` with the picture. One at a time: many covers or
/// notifications at once don't add up.
pub async fn foreign<T: Send + 'static>(
    url: &str,
    draw: impl FnOnce(DynamicImage) -> T + Send + 'static,
) -> Option<T> {
    static ONE: Semaphore = Semaphore::const_new(1);
    let bytes = fetch(url).await?;
    let _turn = ONE.acquire().await.ok()?;
    hub::runtime()
        .spawn_blocking(move || decoded(&bytes).map(draw))
        .await
        .ok()
        .flatten()
}

/// Decoded and cut to `w` by `h`: scaled to cover the box, the middle kept. `exact` takes a
/// picture already that size as it is (a dithered wallpaper: no filtering).
pub fn cover(bytes: &[u8], w: u32, h: u32, exact: bool) -> Option<(u32, u32, Vec<u8>)> {
    let img = decoded(bytes)?;
    let img = if exact && img.width() == w && img.height() == h {
        img
    } else if exact {
        images::fill(&img, w, h, FilterType::Nearest)
    } else {
        images::fill(&img, w, h, FilterType::Triangle)
    };
    let rgba = img.into_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// [`fetch`] then [`cover`], on a blocking thread for the decode.
pub async fn load(url: String, w: u32, h: u32, exact: bool) -> Option<Handle> {
    let bytes = fetch(&url).await?;
    let (w, h, px) = tokio::task::spawn_blocking(move || cover(&bytes, w, h, exact))
        .await
        .ok()??;
    Some(Handle::from_rgba(w, h, px))
}

/// A picture file as it is, turned the way it was taken and cut to `w` by `h`: every kind the
/// wallpaper folder shows (`services::wallpapers::EXTENSIONS`).
pub async fn picture(path: String, w: u32, h: u32) -> Option<Handle> {
    let file = path.clone();
    let read = tokio::task::spawn_blocking(move || still(Path::new(&file), w, h));
    let (w, h, px) = match read.await.ok()? {
        Ok(picture) => picture,
        // AVIF: the shell doesn't link libheif, ImageMagick (which dithers) does
        Err(Error::Unsupported) => {
            let png = avif(&path, w, h).await?;
            tokio::task::spawn_blocking(move || cover(&png, w, h, false))
                .await
                .ok()??
        }
        Err(e) => {
            tracing::debug!("widgets: {path}: {e}");
            return None;
        }
    };
    Some(Handle::from_rgba(w, h, px))
}

fn still(path: &Path, w: u32, h: u32) -> Result<(u32, u32, Vec<u8>), Error> {
    let mut options = Options::default();
    if Format::from_name(path) == Some(Format::Svg) {
        // drawn once small for its shape, then as large as it takes to cover the box
        options.fit = Some((16, 16));
        let (sw, sh) = decode(path, &options)?.source_size;
        let scale = (w as f32 / sw.max(1) as f32).max(h as f32 / sh.max(1) as f32);
        options.fit = Some((
            (sw as f32 * scale).ceil() as u32,
            (sh as f32 * scale).ceil() as u32,
        ));
    }
    let s = decode(path, &options)?;
    let img = RgbaImage::from_raw(s.width, s.height, s.rgba).ok_or(Error::Unsupported)?;
    let img = images::fill(&DynamicImage::from(img), w, h, FilterType::Triangle);
    Ok((img.width(), img.height(), img.into_rgba8().into_raw()))
}

/// Cut and scaled in `magick`, so what comes back is no larger than the box, within the limits the
/// dithering script has.
async fn avif(path: &str, w: u32, h: u32) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let out = Command::new("magick")
        .args([
            "-limit", "memory", "2GiB", "-limit", "map", "2GiB", "-limit", "disk", "0",
        ])
        .args(["avif:-[0]", "-auto-orient", "+repage", "-gravity", "center"])
        .args(["-crop", &format!("{w}:{h}"), "+repage"])
        .args(["-resize", &format!("{w}x{h}^"), "png:-"])
        .stdin(file)
        .output()
        .await
        .ok()?;
    out.status.success().then_some(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colours in the middle of the top and bottom rows of the picture at `path`.
    async fn ends(path: &std::path::Path, w: u32, h: u32) -> Option<[[u8; 3]; 2]> {
        let handle = picture(path.to_str().unwrap().into(), w, h).await?;
        let Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = &handle
        else {
            panic!("not pixels")
        };
        assert_eq!((*width, *height), (w, h));
        let at = |y: u32| {
            let i = ((y * w + w / 2) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        Some([at(0), at(h - 1)])
    }

    /// Red over blue, within what JPEG and AVIF lose.
    fn red_over_blue([top, bottom]: [[u8; 3]; 2]) -> bool {
        top[0] > 200 && top[2] < 60 && bottom[2] > 200 && bottom[0] < 60
    }

    #[tokio::test]
    async fn an_svg_wallpaper_covers_the_screen() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.svg");
        std::fs::write(
            &p,
            "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='20'>\
             <rect width='10' height='10' fill='#f00'/><rect y='10' width='10' height='10' fill='#00f'/></svg>",
        )
        .unwrap();
        // the same shape, then wider: the middle is kept
        for size in [(100, 200), (300, 200)] {
            assert!(red_over_blue(ends(&p, size.0, size.1).await.expect("an SVG")));
        }
    }

    /// Scaling all of it before cutting took 93 GB and ended the shell, at every start.
    #[tokio::test]
    async fn a_very_thin_picture_is_cut_before_it_is_scaled() {
        let dir = tempfile::tempdir().unwrap();
        for (w, h) in [(60_000, 1), (1, 60_000)] {
            let p = dir.path().join(format!("{w}.png"));
            image::GrayImage::new(w, h).save(&p).unwrap();
            assert!(ends(&p, 1920, 1080).await.is_some());
            let bytes = std::fs::read(&p).unwrap();
            for exact in [false, true] {
                let (w, h, px) = cover(&bytes, 1920, 1080, exact).unwrap();
                assert_eq!((w, h, px.len()), (1920, 1080, 1920 * 1080 * 4));
            }
        }
    }

    #[tokio::test]
    async fn a_photo_taken_sideways_is_turned() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jpg");
        let img = image::RgbImage::from_fn(40, 20, |x, _| {
            image::Rgb(if x < 20 { [255, 0, 0] } else { [0, 0, 255] })
        });
        let mut jpg = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
            .unwrap();
        // an EXIF block that says "turn it a quarter to the right" (orientation 6)
        let exif =
            b"\xff\xe1\x00\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        jpg.splice(2..2, exif.iter().copied());
        std::fs::write(&p, &jpg).unwrap();
        assert!(red_over_blue(ends(&p, 20, 40).await.unwrap()));
    }

    /// Needs `magick`, which the shell's package brings.
    #[tokio::test]
    async fn an_avif_wallpaper_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.avif");
        let made = std::process::Command::new("magick")
            .args(["-size", "64x32", "xc:red", "-size", "64x32", "xc:blue", "-append"])
            .arg(&p)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        assert!(red_over_blue(ends(&p, 64, 64).await.expect("an AVIF")));
        let broken = dir.path().join("b.avif");
        std::fs::write(&broken, b"nope").unwrap();
        assert!(ends(&broken, 64, 64).await.is_none());
    }

    /// A player names its cover itself, and the shell read whatever that was to the end.
    #[tokio::test]
    async fn only_a_picture_sized_plain_file_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| dir.path().join(n).to_string_lossy().into_owned();
        let soon = |url: String| async move {
            tokio::time::timeout(std::time::Duration::from_secs(5), fetch(&url))
                .await
                .expect("waits for nobody")
        };
        // a pipe nobody writes to
        nix_mkfifo(&at("pipe"));
        assert!(soon(at("pipe")).await.is_none());
        assert!(soon(format!("file://{}", at("pipe"))).await.is_none());
        assert!(soon(dir.path().to_string_lossy().into_owned()).await.is_none());
        // larger than any cover (the file is sparse)
        std::fs::File::create(at("big"))
            .unwrap()
            .set_len(MOST_BYTES + 1)
            .unwrap();
        assert!(soon(at("big")).await.is_none());
        std::fs::write(at("a b.png"), b"bytes").unwrap();
        assert_eq!(soon(at("a b.png")).await.as_deref(), Some(&b"bytes"[..]));
        let url = format!("file://{}", at("a%20b.png"));
        assert_eq!(soon(url).await.as_deref(), Some(&b"bytes"[..]));
        // a link to one is fine
        std::os::unix::fs::symlink(at("a b.png"), at("link")).unwrap();
        assert!(soon(at("link")).await.is_some());
    }

    fn nix_mkfifo(path: &str) {
        let path = std::ffi::CString::new(path).unwrap();
        // SAFETY: a valid C string, and nothing else
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }

    /// An address may answer without an end.
    #[tokio::test]
    async fn a_download_without_an_end_is_dropped() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/cover", server.local_addr().unwrap());
        let sent = tokio::spawn(async move {
            let (mut s, _) = server.accept().await.unwrap();
            let _ = s.read(&mut [0u8; 4096]).await;
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").await;
            let block = vec![0u8; 1 << 20];
            let mut sent = 0u64;
            while sent < 400 << 20 && s.write_all(&block).await.is_ok() {
                sent += 1 << 20;
            }
            sent
        });
        assert!(fetch(&url).await.is_none());
        let sent = tokio::time::timeout(std::time::Duration::from_secs(20), sent).await;
        assert!(sent.unwrap().unwrap() < 200 << 20, "stopped at the limit");
    }

    #[test]
    fn covers_the_box() {
        let mut png = Vec::new();
        let img = image::RgbaImage::from_pixel(40, 20, image::Rgba([10, 20, 30, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (w, h, px) = cover(&png, 16, 16, false).unwrap();
        assert_eq!((w, h, px.len()), (16, 16, 16 * 16 * 4));
        let (w, h, _) = cover(&png, 40, 20, true).unwrap();
        assert_eq!((w, h), (40, 20));
        assert!(cover(b"nope", 4, 4, false).is_none());
    }
}
