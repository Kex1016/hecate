//! Pictures for the desktop: album covers and wallpapers, decoded off the UI thread and cut to
//! the box they fill (`fillMode: PreserveAspectCrop`), so nothing large is kept or scaled each
//! frame.

use std::path::Path;

use haiiro_iced::iced::advanced::image::Handle;
use hecate_preview::decode::{Error, Format, Options, decode};
use image::imageops::FilterType;
use image::{DynamicImage, RgbaImage};
use tokio::process::Command;

use crate::services::images;

/// The bytes of a `file://` URL, a path or an `http(s)://` URL.
pub async fn fetch(url: &str) -> Option<Vec<u8>> {
    if let Some(path) = url.strip_prefix("file://") {
        let path = percent_encoding::percent_decode_str(path)
            .decode_utf8()
            .ok()?
            .into_owned();
        return tokio::fs::read(path).await.ok();
    }
    if url.starts_with('/') {
        return tokio::fs::read(url).await.ok();
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        let out = Command::new("curl")
            .args(["-sfL", "--max-time", "15", "--max-filesize", "20000000", url])
            .output()
            .await
            .ok()?;
        return out.status.success().then_some(out.stdout);
    }
    None
}

/// Decoded and cut to `w` by `h`: scaled to cover the box, the middle kept. `exact` takes a
/// picture already that size as it is (a dithered wallpaper: no filtering).
pub fn cover(bytes: &[u8], w: u32, h: u32, exact: bool) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory(bytes).ok()?;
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
