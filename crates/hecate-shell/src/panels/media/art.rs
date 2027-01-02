//! Album art the haiiro way (`DitherArt.qml`): two inks of the palette (base and muted),
//! ordered-dithered at 96x96 cells and scaled up with nearest-neighbour, so every art pixel is
//! a whole number of screen pixels.

use haiiro_iced::iced::widget::image;
use haiiro_iced::tokens::palette;

use crate::panels::widgets::art;

pub const CELLS: u32 = 96;

/// The longest side that is scaled in one go.
const MOST_SIDE: u32 = 8192;

/// The 8x8 Bayer matrix, thresholds 0..63.
const BAYER: [u8; 64] = [
    0, 32, 8, 40, 2, 34, 10, 42, 48, 16, 56, 24, 50, 18, 58, 26, 12, 44, 4, 36, 14, 46, 6, 38, 60, 28, 52,
    20, 62, 30, 54, 22, 3, 35, 11, 43, 1, 33, 9, 41, 51, 19, 59, 27, 49, 17, 57, 25, 15, 47, 7, 39, 13, 45,
    5, 37, 63, 31, 55, 23, 61, 29, 53, 21,
];

fn rgb(hex: u32) -> [u8; 3] {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

/// `cells` x `cells` RGBA: the picture stretched to the square, grey, stretched to the full
/// range, then compared with the matrix. Light cells are `light`, the rest `dark`.
pub fn dither(img: &::image::DynamicImage, cells: u32, dark: [u8; 3], light: [u8; 3]) -> Vec<u8> {
    // The resize keeps a row of cells for the whole length of the other side, so a very long
    // picture is brought down first.
    let long = img.width() > MOST_SIDE || img.height() > MOST_SIDE;
    let short;
    let img = if long {
        short = img.thumbnail_exact(img.width().min(MOST_SIDE), img.height().min(MOST_SIDE));
        &short
    } else {
        img
    };
    let small = img
        .resize_exact(cells, cells, ::image::imageops::FilterType::Triangle)
        .to_rgba8();
    let gray: Vec<f32> = small
        .pixels()
        .map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32)
        .collect();
    let lo = gray.iter().cloned().fold(255., f32::min);
    let hi = gray.iter().cloned().fold(0., f32::max);
    let span = (hi - lo).max(1.);
    let mut out = Vec::with_capacity((cells * cells * 4) as usize);
    for y in 0..cells {
        for x in 0..cells {
            let level = (gray[(y * cells + x) as usize] - lo) / span * 64.;
            let on = level > BAYER[((y & 7) * 8 + (x & 7)) as usize] as f32 + 0.5;
            let c = if on { light } else { dark };
            out.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    out
}

/// The art for a player's `mpris:artUrl`: a file, or an http(s) address fetched with curl.
pub async fn load(url: String) -> Option<image::Handle> {
    let px = art::foreign(&url, |img| {
        dither(&img, CELLS, rgb(palette::BASE), rgb(palette::MUTED))
    });
    Some(image::Handle::from_rgba(CELLS, CELLS, px.await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient() -> ::image::DynamicImage {
        let mut img = ::image::RgbaImage::new(64, 64);
        for (x, _y, p) in img.enumerate_pixels_mut() {
            let v = (x * 4) as u8;
            *p = ::image::Rgba([v, v, v, 255]);
        }
        ::image::DynamicImage::ImageRgba8(img)
    }

    #[test]
    fn only_the_two_inks_come_out() {
        let (dark, light) = ([1, 2, 3], [250, 251, 252]);
        let px = dither(&gradient(), 32, dark, light);
        assert_eq!(px.len(), 32 * 32 * 4);
        assert!(px.chunks(4).all(|c| c[..3] == dark || c[..3] == light));
        assert!(px.chunks(4).any(|c| c[..3] == dark) && px.chunks(4).any(|c| c[..3] == light));
    }

    #[test]
    fn dark_left_light_right() {
        let (dark, light) = ([0, 0, 0], [255, 255, 255]);
        let px = dither(&gradient(), 32, dark, light);
        let lit = |x0: usize, x1: usize| -> usize {
            (0..32usize)
                .flat_map(|y| (x0..x1).map(move |x| (y, x)))
                .filter(|(y, x)| px[(y * 32 + x) * 4] == 255)
                .count()
        };
        assert!(lit(0, 8) < lit(24, 32));
    }

    /// Scaling one side first asks for as many rows of the whole other side as there are cells.
    #[test]
    fn a_very_thin_picture_takes_no_more_memory() {
        for (w, h) in [(30_000_000, 1), (1, 30_000_000)] {
            let img = ::image::DynamicImage::ImageLuma8(::image::GrayImage::new(w, h));
            let started = std::time::Instant::now();
            assert_eq!(
                dither(&img, CELLS, [0; 3], [255; 3]).len(),
                (CELLS * CELLS * 4) as usize
            );
            assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
        }
    }

    #[test]
    fn a_flat_picture_is_one_ink() {
        let img = ::image::DynamicImage::ImageRgba8(::image::RgbaImage::from_pixel(
            16,
            16,
            ::image::Rgba([90, 90, 90, 255]),
        ));
        let px = dither(&img, 16, [0, 0, 0], [255, 255, 255]);
        // no range to stretch: everything sits at the bottom of the matrix
        let lit = px.chunks(4).filter(|c| c[0] == 255).count();
        assert!(lit < 16 * 16 / 2);
    }
}
