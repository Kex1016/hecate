//! Pictures for the desktop: album covers and wallpapers, decoded off the UI thread and cut to
//! the box they fill (`fillMode: PreserveAspectCrop`), so nothing large is kept or scaled each
//! frame.

use haiiro_iced::iced::advanced::image::Handle;
use tokio::process::Command;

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
        img.resize_to_fill(w.max(1), h.max(1), image::imageops::FilterType::Nearest)
    } else {
        img.resize_to_fill(w.max(1), h.max(1), image::imageops::FilterType::Triangle)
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

#[cfg(test)]
mod tests {
    use super::*;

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
