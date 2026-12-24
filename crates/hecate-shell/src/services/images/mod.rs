//! Image helpers: what `thumbgen.py`, `find_regions.py` and `text_color.py` did, in Rust, so
//! numpy, opencv and PyGObject's GnomeDesktop leave the shell's closure and no call pays
//! Python's start-up.
//!
//! - [`thumbs`]: freedesktop thumbnail cache (`~/.cache/thumbnails/<size>/<md5 of uri>.png`)
//! - [`regions`]: selective search for the region selector's image regions
//! - [`color`]: background and text colour of a cropped screenshot
//! - [`cli`]: the old scripts' command lines and output, for the QML shell until its call
//!   sites move to the native panels

use image::DynamicImage;
use image::imageops::FilterType;

pub mod cli;
pub mod color;
pub mod regions;
pub mod thumbs;

/// The middle of a `sw` by `sh` picture in the shape of a `w` by `h` box: x, y, width, height.
pub fn middle(sw: u32, sh: u32, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let (sw64, sh64, w, h) = (
        u64::from(sw),
        u64::from(sh),
        u64::from(w.max(1)),
        u64::from(h.max(1)),
    );
    // never more than the picture has, so both fit in 32 bits
    let cw = (sh64 * w).div_ceil(h).min(sw64) as u32;
    let ch = (sw64 * h).div_ceil(w).min(sh64) as u32;
    ((sw - cw) / 2, (sh - ch) / 2, cw, ch)
}

/// `img` scaled to cover `w` by `h`, the middle kept. Unlike `resize_to_fill` it cuts before it
/// scales: a picture one pixel thin would otherwise need more memory than there is, which ends
/// the program.
pub fn fill(img: &DynamicImage, w: u32, h: u32, filter: FilterType) -> DynamicImage {
    let (x, y, cw, ch) = middle(img.width(), img.height(), w, h);
    img.crop_imm(x, y, cw, ch)
        .resize_exact(w.max(1), h.max(1), filter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_has_the_boxs_shape() {
        assert_eq!(middle(40, 20, 16, 16), (10, 0, 20, 20));
        assert_eq!(middle(20, 40, 16, 16), (0, 10, 20, 20));
        assert_eq!(middle(40, 20, 80, 40), (0, 0, 40, 20));
        assert_eq!(middle(60_000, 1, 1920, 1080), (29_999, 0, 2, 1));
        assert_eq!(middle(1, 60_000, 1920, 1080), (0, 29_999, 1, 1));
        assert_eq!(
            middle(u32::MAX, u32::MAX, u32::MAX, 1),
            (0, u32::MAX / 2, u32::MAX, 1)
        );
    }
}
