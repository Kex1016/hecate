//! Pictures programs send over kitty's protocol.

use haiiro_iced::iced::advanced::image::Handle;
use haiiro_iced::iced::{Point, Rectangle, Size as Area};
use rustc_hash::FxHashMap;

use super::frame::{Picture, PictureLayer, Shown, Size};
use crate::vt::Terminal;
use crate::vt::alloc::{Allocator, Bytes};
use crate::vt::kitty::graphics::ImageFormat;
use crate::vt::render::{ImageIteration, ImageLayer, ImageProtocol};
use crate::vt::sys::{DecodePng, DecodedImage, RustPngDecoder};

/// Pixels a side. What a small file unpacks to is only known when it is too late to ask.
pub(super) const MOST: u32 = 4096;

/// The first bytes of a picture that stands in for one over the limit; its size follows. A program can
/// send the same bytes by itself and gets the same box.
const STAND_IN: &[u8; 16] = b"seance: too big!";

/// The library's decoder, which leaves pictures over the limit packed. They get a small empty stand-in
/// of the same shape, so the place in the text is still taken and can say why it is empty.
pub(super) struct Decoder;

impl DecodePng for Decoder {
    fn decode_png<'a>(&self, alloc: &'a Allocator<'_>, data: &[u8]) -> Option<DecodedImage<'a>> {
        // The header is always first: eight bytes of signature, a length, a name, then the size.
        let number = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
        let (width, height) = (number(16)?, number(20)?);
        if width.max(height) <= MOST {
            return RustPngDecoder::new().decode_png(alloc, data);
        }
        let shrink = f64::from(width.max(height)) / 512.;
        let small = |n: u32| ((f64::from(n) / shrink) as u32).max(16);
        let (w, h) = (small(width), small(height));
        let mut pixels = Bytes::new_zeroed_in(alloc, w as usize * h as usize * 4).ok()?;
        pixels[..16].copy_from_slice(STAND_IN);
        pixels[16..20].copy_from_slice(&width.to_be_bytes());
        pixels[20..24].copy_from_slice(&height.to_be_bytes());
        Some(DecodedImage {
            width: w,
            height: h,
            data: pixels,
        })
    }
}

/// Pictures in view, unpacked once for as long as they stay there.
#[derive(Default)]
pub(super) struct Pictures {
    kept: FxHashMap<(u32, u64), Kept>,
}

#[derive(Clone)]
struct Kept {
    handle: Option<Handle>,
    size: (u32, u32),
    used: bool,
}

impl Pictures {
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }

    pub fn begin(&mut self) {
        for kept in self.kept.values_mut() {
            kept.used = false;
        }
    }

    /// Lets go of the ones that aren't in view any more.
    pub fn end(&mut self) {
        self.kept.retain(|_, kept| kept.used);
    }

    pub fn place(
        &mut self,
        term: &Terminal<'static>,
        at: &ImageIteration<'_, '_>,
        size: Size,
    ) -> super::VtResult<Option<Picture>> {
        if !matches!(at.protocol(), Ok(ImageProtocol::Kitty)) {
            return Ok(None);
        }
        let key = (at.image_id()?, at.image_generation()?);
        let kept = match self.kept.get_mut(&key) {
            Some(kept) => kept,
            None => {
                let Some(kept) = unpack(term, key.0)? else {
                    return Ok(None);
                };
                self.kept.entry(key).or_insert(kept)
            }
        };
        kept.used = true;
        let (cw, ch) = size.cell();
        let corner = Point::new(
            at.viewport_col()? as f32 * f32::from(cw) + at.cell_offset_x()? as f32,
            at.viewport_row()? as f32 * f32::from(ch) + at.cell_offset_y()? as f32,
        );
        let area = Area::new(at.pixel_width()? as f32, at.pixel_height()? as f32);
        let part = Area::new(at.source_width()? as f32, at.source_height()? as f32);
        if area.width < 1. || area.height < 1. || part.width < 1. || part.height < 1. {
            return Ok(None);
        }
        let bounds = Rectangle::new(corner, area);
        let (sx, sy) = (area.width / part.width, area.height / part.height);
        let image = kept.handle.clone().map(|handle| Shown {
            handle,
            whole: Rectangle::new(
                Point::new(
                    corner.x - at.source_x().unwrap_or(0) as f32 * sx,
                    corner.y - at.source_y().unwrap_or(0) as f32 * sy,
                ),
                Area::new(kept.size.0 as f32 * sx, kept.size.1 as f32 * sy),
            ),
        });
        Ok(Some(Picture {
            layer: match at.layer()? {
                ImageLayer::BelowBackground => PictureLayer::BelowBackground,
                ImageLayer::BelowText => PictureLayer::BelowText,
                ImageLayer::AboveText => PictureLayer::AboveText,
            },
            bounds,
            image,
            size: kept.size,
        }))
    }
}

fn unpack(term: &Terminal<'static>, id: u32) -> super::VtResult<Option<Kept>> {
    let store = term.kitty_graphics()?;
    let Some(image) = store.image(id) else {
        return Ok(None);
    };
    let (width, height) = (image.width()?, image.height()?);
    let Some(data) = image.data()? else {
        return Ok(None);
    };
    let kept = |handle, size| {
        Ok(Some(Kept {
            handle,
            size,
            used: true,
        }))
    };
    if data.starts_with(STAND_IN) && data.len() >= 24 {
        let number = |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        return kept(None, (number(16), number(20)));
    }
    if width.max(height) > MOST {
        return kept(None, (width, height));
    }
    let all = width as usize * height as usize;
    let pixels: Vec<u8> = match image.format()? {
        ImageFormat::Rgba => data.to_vec(),
        ImageFormat::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        ImageFormat::GrayAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        ImageFormat::Gray => data.iter().flat_map(|p| [*p, *p, *p, 255]).collect(),
        _ => return Ok(None),
    };
    // the renderer trusts the size, so a picture that isn't whole is none
    if all == 0 || pixels.len() != all * 4 {
        return Ok(None);
    }
    kept(Some(Handle::from_rgba(width, height, pixels)), (width, height))
}
