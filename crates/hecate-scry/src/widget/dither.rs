//! The haiiro dither view of a still (stills only; Satchel's "dithered to haiiro" preview
//! setting): the picture shrunk to a grid of art pixels, ordered-dithered there (4x4 Bayer) to
//! the nearest colour of the whole palette, and scaled back up with nearest neighbour.
//!
//! The same rule as the shell's game art (`services/games/art.rs::dither_haiiro`, the mockup's
//! `covers.py`), so a dithered photo in Scry matches the covers in the games library.

use haiiro_iced::tokens::palette;
use image::imageops::{self, FilterType};
use image::{Rgba, RgbaImage};

const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// How far the Bayer threshold moves a channel.
const SPREAD: f32 = 72.0;

/// About this many art pixels along the picture's longer side.
pub const GRID: u32 = 320;

fn rgba(hex: u32) -> Rgba<u8> {
    Rgba([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255])
}

fn palette_rgb() -> [[f32; 3]; 15] {
    let mut out = [[0.0; 3]; 15];
    for (o, (_, hex)) in out.iter_mut().zip(palette::ALL.iter()) {
        *o = [
            (hex >> 16 & 0xff) as f32,
            (hex >> 8 & 0xff) as f32,
            (hex & 0xff) as f32,
        ];
    }
    out
}

/// The art pixel size for a picture `w` by `h`: about [`GRID`] cells along the longer side.
pub fn cell_for(w: u32, h: u32) -> u32 {
    (w.max(h) / GRID).max(1)
}

/// `img` as haiiro art at `cell` image pixels per art pixel. Transparent pixels count as the
/// base colour. The result has the size of `img`.
pub fn dither_haiiro(img: &RgbaImage, cell: u32) -> RgbaImage {
    let cell = cell.max(1);
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return img.clone();
    }
    let (gw, gh) = (w.div_ceil(cell), h.div_ceil(cell));
    let mut flat = RgbaImage::from_pixel(w, h, rgba(palette::BASE));
    imageops::overlay(&mut flat, img, 0, 0);
    let small = if (gw, gh) == (w, h) {
        flat
    } else {
        imageops::resize(&flat, gw, gh, FilterType::Triangle)
    };
    let pal = palette_rgb();
    let mut grid = RgbaImage::new(gw, gh);
    for (x, y, p) in small.enumerate_pixels() {
        let t = (BAYER[(y % 4) as usize][(x % 4) as usize] as f32 + 0.5) / 16.0 - 0.5;
        let c = [
            p[0] as f32 + t * SPREAD,
            p[1] as f32 + t * SPREAD,
            p[2] as f32 + t * SPREAD,
        ];
        let mut best = 0;
        let mut best_d = f32::MAX;
        for (i, q) in pal.iter().enumerate() {
            let d = (c[0] - q[0]).powi(2) + (c[1] - q[1]).powi(2) + (c[2] - q[2]).powi(2);
            if d < best_d {
                best = i;
                best_d = d;
            }
        }
        grid.put_pixel(x, y, rgba(palette::ALL[best].1));
    }
    RgbaImage::from_fn(w, h, |x, y| *grid.get_pixel(x / cell, y / cell))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_palette_colours_in_blocks() {
        let img = RgbaImage::from_fn(37, 21, |x, y| Rgba([(x * 7) as u8, (y * 11) as u8, 128, 255]));
        let out = dither_haiiro(&img, 3);
        assert_eq!(out.dimensions(), (37, 21));
        let colours: Vec<Rgba<u8>> = palette::ALL.iter().map(|(_, h)| rgba(*h)).collect();
        for (x, y, p) in out.enumerate_pixels() {
            assert!(colours.contains(p));
            assert_eq!(p, out.get_pixel(x / 3 * 3, y / 3 * 3));
        }
        // Clear reads as the night sky: only its dark neighbours, dithered.
        let clear = dither_haiiro(&RgbaImage::new(4, 4), 1);
        let dark = [
            palette::BASE,
            palette::SURFACE,
            palette::OVERLAY,
            palette::HIGHLIGHT_LOW,
            palette::HIGHLIGHT_MED,
        ]
        .map(rgba);
        assert!(clear.pixels().all(|p| dark.contains(p)));
        assert_eq!(cell_for(3840, 2400), 12);
        assert_eq!(cell_for(100, 80), 1);
    }
}
