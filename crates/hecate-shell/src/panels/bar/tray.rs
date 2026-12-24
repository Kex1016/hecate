//! Tray icons as the QML bar draws them: 16px, dithered to text and muted because no app ships
//! a haiiro icon, or in their own colours with `tray.monochromeIcons` off. Icons named only by
//! theme name (no pixmap) get the dithered placeholder.

use std::collections::HashMap;
use std::sync::Arc;

use iced::widget::image;

use crate::services::tray::{Icon, Pixmap};

const SIDE: u32 = 16;

/// 4x4 Bayer thresholds, 0..16.
const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// The pixmap nearest 16px, scaled to 16x16 (nearest neighbour), pressed into two inks with
/// an ordered dither. Transparent stays transparent. RGBA out.
pub fn dither(p: &Pixmap, light: [u8; 3], dark: [u8; 3]) -> Vec<u8> {
    let mut out = vec![0u8; (SIDE * SIDE * 4) as usize];
    if p.width == 0 || p.height == 0 || p.rgba.len() / 4 < p.width as usize * p.height as usize {
        return out;
    }
    for y in 0..SIDE {
        for x in 0..SIDE {
            let sx = (x * p.width / SIDE).min(p.width - 1);
            let sy = (y * p.height / SIDE).min(p.height - 1);
            let i = ((sy * p.width + sx) * 4) as usize;
            let (r, g, b, a) = (p.rgba[i], p.rgba[i + 1], p.rgba[i + 2], p.rgba[i + 3]);
            if a < 128 {
                continue;
            }
            let luma = (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000;
            let threshold = (BAYER[(y % 4) as usize][(x % 4) as usize] as u32 * 16) + 8;
            let ink = if luma > threshold { light } else { dark };
            let o = ((y * SIDE + x) * 4) as usize;
            out[o..o + 3].copy_from_slice(&ink);
            out[o + 3] = 255;
        }
    }
    out
}

/// The pixmap to draw: the smallest at least 16px, else the largest.
pub fn pick(icon: &Icon) -> Option<&Pixmap> {
    let ok = icon.pixmaps.iter().filter(|p| p.width > 0 && p.height > 0);
    ok.clone()
        .filter(|p| p.width >= SIDE)
        .min_by_key(|p| p.width)
        .or_else(|| ok.max_by_key(|p| p.width))
}

/// The pixels the bar uploads for a pixmap: two inks, or the icon as the app drew it.
pub fn pixels(p: &Pixmap, mono: bool) -> (u32, u32, Vec<u8>) {
    let whole = (p.width as usize) * (p.height as usize) * 4;
    if !mono && whole > 0 && p.rgba.len() >= whole {
        return (p.width, p.height, p.rgba[..whole].to_vec());
    }
    let c = |i: haiiro_iced::Ink| {
        let c = i.color().into_rgba8();
        [c[0], c[1], c[2]]
    };
    let rgba = dither(p, c(haiiro_iced::Ink::Text), c(haiiro_iced::Ink::Muted));
    (SIDE, SIDE, rgba)
}

/// Icons by item, kept while the item's pixmap is the same buffer and drawn the same way, so
/// a redraw never uploads a new texture.
#[derive(Default)]
pub struct Icons(HashMap<String, (Arc<Vec<u8>>, bool, image::Handle)>);

impl Icons {
    /// The item's icon and how to scale it: dithered art keeps its pixels, colour is smoothed.
    pub fn get(
        &mut self,
        key: &str,
        icon: &Icon,
        mono: bool,
    ) -> Option<(image::Handle, image::FilterMethod)> {
        let p = pick(icon)?;
        let filter = if mono {
            image::FilterMethod::Nearest
        } else {
            image::FilterMethod::Linear
        };
        if let Some((buf, was, handle)) = self.0.get(key)
            && Arc::ptr_eq(buf, &p.rgba)
            && *was == mono
        {
            return Some((handle.clone(), filter));
        }
        let (w, h, rgba) = pixels(p, mono);
        let handle = image::Handle::from_rgba(w, h, rgba);
        self.0
            .insert(key.to_owned(), (p.rgba.clone(), mono, handle.clone()));
        Some((handle, filter))
    }

    /// Forget items that left the tray.
    pub fn retain(&mut self, keys: &[&str]) {
        self.0.retain(|k, _| keys.contains(&k.as_str()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_inks_and_holes() {
        // 2x2: white, black, transparent, white.
        let p = Pixmap {
            width: 2,
            height: 2,
            rgba: Arc::new(vec![
                255, 255, 255, 255, 0, 0, 0, 255, 9, 9, 9, 0, 255, 255, 255, 255,
            ]),
        };
        let out = dither(&p, [1, 1, 1], [2, 2, 2]);
        assert_eq!(out.len(), 16 * 16 * 4);
        assert_eq!(&out[0..4], &[1, 1, 1, 255]);
        // top right quadrant: black -> dark
        assert_eq!(&out[(8 * 4)..(8 * 4 + 4)], &[2, 2, 2, 255]);
        // bottom left: transparent
        assert_eq!(out[(8 * 16) * 4 + 3], 0);
    }

    #[test]
    fn colour_keeps_the_pixels() {
        let p = Pixmap {
            width: 2,
            height: 1,
            rgba: Arc::new(vec![200, 10, 10, 255, 10, 200, 10, 128]),
        };
        assert_eq!(pixels(&p, false), (2, 1, p.rgba.to_vec()));
        let (w, h, mono) = pixels(&p, true);
        assert_eq!((w, h), (16, 16));
        assert_ne!(&mono[0..3], &[200, 10, 10]);
        // switching the row redraws the same pixmap
        let icon = Icon {
            pixmaps: vec![p],
            ..Default::default()
        };
        let mut icons = Icons::default();
        let (a, _) = icons.get("x", &icon, true).unwrap();
        let (b, _) = icons.get("x", &icon, false).unwrap();
        let (c, _) = icons.get("x", &icon, false).unwrap();
        assert_ne!(a.id(), b.id());
        assert_eq!(b.id(), c.id());
    }

    #[test]
    fn picks_the_nearest_16() {
        let px = |w| Pixmap {
            width: w,
            height: w,
            rgba: Arc::new(vec![0; (w * w * 4) as usize]),
        };
        let icon = Icon {
            pixmaps: vec![px(64), px(22), px(8)],
            ..Default::default()
        };
        assert_eq!(pick(&icon).map(|p| p.width), Some(22));
        let small = Icon {
            pixmaps: vec![px(8), px(12)],
            ..Default::default()
        };
        assert_eq!(pick(&small).map(|p| p.width), Some(12));
    }
}
