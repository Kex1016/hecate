//! The mark of the system the shell runs on: a distribution's own logo when the system gives
//! one, else hecate's triple moon.
//!
//! hecate carries no distribution's logo. A distribution that wants its mark in the shell
//! installs a PNG at [`PATH`] (the NixOS option `programs.hecate.distroLogo` does), drawn at 1x on
//! a pixel grid: it is only ever scaled by whole multiples, nearest-neighbour.
//! `HECATE_DISTRO_LOGO` points somewhere else (tests, screenshots).
//!
//! Shown in Settings › about (the distribution's logo, else the moon) and on the login screen
//! (the distribution's logo only, bottom left; nothing without one).

use std::sync::OnceLock;

use iced::widget::image;
use iced::{Element, Length};

pub const PATH: &str = "/etc/hecate/distro-logo.png";

/// hecate's own mark, 22x12 (assets/logo/hecate.svg in pixels).
const MOON: &[u8] = include_bytes!("../../../../resources/logo/hecate.png");

pub struct Logo {
    pub handle: image::Handle,
    pub width: u32,
    pub height: u32,
}

fn decode(bytes: &[u8]) -> Option<Logo> {
    let img = ::image::load_from_memory_with_format(bytes, ::image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let (width, height) = img.dimensions();
    (width > 0 && height > 0).then(|| Logo {
        handle: image::Handle::from_rgba(width, height, img.into_raw()),
        width,
        height,
    })
}

/// The distribution's logo, read once; `None` when there is none (or it isn't a PNG).
pub fn distro() -> Option<&'static Logo> {
    static LOGO: OnceLock<Option<Logo>> = OnceLock::new();
    LOGO.get_or_init(|| {
        let path = std::env::var("HECATE_DISTRO_LOGO").unwrap_or_else(|_| PATH.to_owned());
        std::fs::read(path).ok().and_then(|b| decode(&b))
    })
    .as_ref()
}

/// hecate's triple moon.
pub fn moon() -> &'static Logo {
    static LOGO: OnceLock<Logo> = OnceLock::new();
    LOGO.get_or_init(|| decode(MOON).expect("the bundled moon is a PNG"))
}

/// The largest whole multiple that keeps `logo` within `max_height` pixels (at least 1, at
/// most `max_scale`).
pub fn scale_for(logo: &Logo, max_height: f32, max_scale: u32) -> u32 {
    ((max_height / logo.height as f32).floor() as u32).clamp(1, max_scale)
}

/// `logo` at `scale`, nearest-neighbour.
pub fn view<'a, M: 'a>(logo: &Logo, scale: u32) -> Element<'a, M> {
    image(logo.handle.clone())
        .filter_method(image::FilterMethod::Nearest)
        .width(Length::Fixed((logo.width * scale) as f32))
        .height(Length::Fixed((logo.height * scale) as f32))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_moon_decodes_at_its_pixel_size() {
        let m = moon();
        assert_eq!((m.width, m.height), (22, 12));
    }

    #[test]
    fn scales_are_whole_and_bounded() {
        let card = Logo {
            handle: image::Handle::from_rgba(1, 1, vec![0; 4]),
            width: 22,
            height: 30,
        };
        assert_eq!(scale_for(&card, 96., 4), 3);
        assert_eq!(scale_for(&card, 10., 4), 1);
        assert_eq!(scale_for(moon(), 96., 4), 4);
    }

    #[test]
    fn a_file_that_isnt_a_png_is_no_logo() {
        assert!(decode(b"not a png").is_none());
    }
}
