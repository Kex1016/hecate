//! Small panels hecate draws itself over the finished picture, for the accessibility helpers:
//! the zoomed screen's map, and the bar that fills while a slow key is held.

use std::cell::RefCell;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::{Logical, Size, Transform};

use super::filter::Filter;
use super::label::{self, NOTCH_PAD_X, NOTCH_PAD_Y};
use crate::config::Color;

pub const BASE: Color = Color::rgb(0x19, 0x17, 0x24);
pub const SURFACE: Color = Color::rgb(0x1f, 0x1d, 0x2e);
pub const MUTED: Color = Color::rgb(0x6e, 0x6a, 0x86);
pub const TEXT: Color = Color::rgb(0xe0, 0xde, 0xf4);
pub const GOLD: Color = Color::rgb(0xf6, 0xc1, 0x77);
pub const ROSE: Color = Color::rgb(0xeb, 0xbc, 0xba);
pub const PINE: Color = Color::rgb(0x31, 0x74, 0x8f);
pub const HIGHLIGHT: Color = Color::rgb(0x52, 0x4f, 0x67);

/// A line of text's height.
pub const LINE: i32 = 16;

/// Pixels to draw on, in logical units of `zoom` buffer pixels.
pub struct Plate {
    size: Size<i32, Logical>,
    zoom: i32,
    pixels: Vec<u8>,
    filter: Option<Filter>,
}

impl Plate {
    pub fn new(size: Size<i32, Logical>, zoom: i32, filter: Option<Filter>) -> Plate {
        let zoom = zoom.max(1);
        let bytes = (size.w * zoom) as usize * (size.h * zoom) as usize * 4;
        Plate {
            size,
            zoom,
            pixels: vec![0; bytes],
            filter,
        }
    }

    fn color(&self, c: Color) -> [u8; 4] {
        let c = self.filter.map_or(c, |f| f.apply(c));
        let [r, g, b, a] = c
            .premultiplied()
            .map(|v| (v * 255.).round().clamp(0., 255.) as u8);
        [b, g, r, a]
    }

    /// `c` replaces what is there.
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: Color) {
        let c = self.color(c);
        let z = self.zoom;
        let stride = self.size.w * z;
        for py in (y.max(0) * z)..((y + h).min(self.size.h) * z) {
            for px in (x.max(0) * z)..((x + w).min(self.size.w) * z) {
                let o = ((py * stride + px) * 4) as usize;
                self.pixels[o..o + 4].copy_from_slice(&c);
            }
        }
    }

    /// The outline of a box, `width` wide, inside it.
    pub fn outline(&mut self, (x, y, w, h): (i32, i32, i32, i32), width: i32, c: Color) {
        self.fill(x, y, w, width, c);
        self.fill(x, y + h - width, w, width, c);
        self.fill(x, y, width, h, c);
        self.fill(x + w - width, y, width, h, c);
    }

    /// How wide `text` is; 0 when a character has no glyph.
    pub fn text_width(text: &str) -> i32 {
        label::layout(text, usize::MAX).map_or(0, |l| l.width as i32)
    }

    /// `text` with its top left corner at (x, y), on `bg`.
    pub fn text(&mut self, x: i32, y: i32, text: &str, fg: Color, bg: Color) {
        let Some(line) = label::layout(text, usize::MAX) else {
            return;
        };
        let recolor = |c| self.filter.map_or(c, |f| f.apply(c));
        let z = self.zoom as usize;
        let (glyphs, w, h) = label::rasterize_line(&line, recolor(fg), recolor(bg), z);
        let (pad_x, pad_y) = (NOTCH_PAD_X * z, NOTCH_PAD_Y * z);
        let stride = self.size.w as usize * z;
        let rows = self.size.h as usize * z;
        for gy in pad_y..h - pad_y {
            for gx in pad_x..w - pad_x {
                let px = x as isize * z as isize + (gx - pad_x) as isize;
                let py = y as isize * z as isize + (gy - pad_y) as isize;
                if px < 0 || py < 0 || px as usize >= stride || py as usize >= rows {
                    continue;
                }
                let o = (py as usize * stride + px as usize) * 4;
                let i = (gy * w + gx) * 4;
                self.pixels[o..o + 4].copy_from_slice(&glyphs[i..i + 4]);
            }
        }
    }

    pub fn into_buffer(self) -> MemoryRenderBuffer {
        MemoryRenderBuffer::from_slice(
            &self.pixels,
            Fourcc::Argb8888,
            (self.size.w * self.zoom, self.size.h * self.zoom),
            self.zoom,
            Transform::Normal,
            None,
        )
    }
}

/// The last panel drawn and what it was drawn from, so it is only drawn again when that changes.
#[derive(Debug)]
pub struct PlateCache<K>(RefCell<Option<(K, MemoryRenderBuffer)>>);

impl<K> Default for PlateCache<K> {
    fn default() -> Self {
        PlateCache(RefCell::new(None))
    }
}

impl<K: PartialEq> PlateCache<K> {
    pub fn get(&self, key: K, draw: impl FnOnce(&K) -> Plate) -> MemoryRenderBuffer {
        let mut kept = self.0.borrow_mut();
        if let Some((k, buffer)) = kept.as_ref()
            && *k == key
        {
            return buffer.clone();
        }
        let buffer = draw(&key).into_buffer();
        *kept = Some((key, buffer.clone()));
        buffer
    }
}
