//! The dither: a 2x2 checker of one ink over another, the design system's stand-in for every
//! shade. The veil under a modal, dithered placeholders (`.dith`) and the cloud line of the rain
//! widget are all [`Checker`]s. It is laid out of nearest-neighbour tiles of at most [`TILE`], made
//! once and kept, so a veil over a whole screen costs a few dozen textured quads and no picture of
//! the screen's size.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::Layout;
use iced::advanced::image::{self, Renderer as _};
use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, Widget};
use iced::{Color, Element, Length, Rectangle, Size, mouse};

use crate::access;
use crate::draw::{self, Renderer};
use crate::tokens::{DITHER_TILE, Ink, VEIL_HEAVY};

/// A tile's side. A multiple of both cells' period, so tiles side by side make one checker, and of
/// 120: a compositor's scales are 120ths, so a tile is a whole number of pixels at each of them.
const TILE: u32 = 240;

/// A checker image's size, cell and inks.
type TileKey = (u32, u32, u32, [u8; 4], [u8; 4]);

thread_local! {
    static TILES: RefCell<HashMap<TileKey, image::Handle>> =
        RefCell::new(HashMap::new());
}

fn rgba(c: Color) -> [u8; 4] {
    c.into_rgba8()
}

/// The checker as an image `w` by `h` texels, each square `cell` texels: `on` where
/// (x / cell + y / cell) is even, `off` elsewhere. Kept for the life of the thread.
pub fn checker_image(w: u32, h: u32, cell: u32, on: Color, off: Color) -> image::Handle {
    let key = (w, h, cell, rgba(on), rgba(off));
    TILES.with(|tiles| {
        let mut tiles = tiles.borrow_mut();
        // sizes come and go with window sizes; keep the cache from growing without end
        if tiles.len() > 48 && !tiles.contains_key(&key) {
            tiles.clear();
        }
        tiles
            .entry(key)
            .or_insert_with(|| {
                let (a, b) = (rgba(on), rgba(off));
                let mut px = Vec::with_capacity((w * h * 4) as usize);
                for y in 0..h {
                    for x in 0..w {
                        let even = (x / cell.max(1) + y / cell.max(1)).is_multiple_of(2);
                        px.extend_from_slice(if even { &a } else { &b });
                    }
                }
                image::Handle::from_rgba(w, h, px)
            })
            .clone()
    })
}

/// A rectangle filled with the 2x2 checker of `on` over `off`.
pub struct Checker {
    on: Color,
    off: Color,
    cell: f32,
    width: Length,
    height: Length,
    opacity: f32,
}

/// A checker of `on` over `off`, filling what it is given.
pub fn checker(on: impl Into<Color>, off: impl Into<Color>) -> Checker {
    Checker {
        on: on.into(),
        off: off.into(),
        cell: DITHER_TILE / 2.,
        width: Length::Fill,
        height: Length::Fill,
        opacity: 1.,
    }
}

impl Checker {
    /// The box's width.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// The box's height.
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Both sides.
    pub fn size(self, w: f32, h: f32) -> Self {
        self.width(w).height(h)
    }

    /// `.dith.big`: 4px squares instead of 2.
    pub fn big(mut self) -> Self {
        self.cell = DITHER_TILE;
        self
    }

    /// Drawn at an opacity (a disabled part).
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }
}

/// One side of a box cut into tiles: where each starts, how long it is, and its texels. The last
/// one takes what is left, a box that isn't a whole number long included.
fn tiles(length: f32) -> impl Iterator<Item = (f32, f32, u32)> + Clone {
    let texels = length.round().max(1.) as u32;
    (0..texels.div_ceil(TILE)).map(move |i| {
        let from = i * TILE;
        let last = from + TILE >= texels;
        let long = if last { length - from as f32 } else { TILE as f32 };
        (from as f32, long, TILE.min(texels - from))
    })
}

/// Paints a checker into `bounds` straight away (for parts that draw themselves).
pub fn paint(renderer: &mut Renderer, bounds: Rectangle, on: Color, off: Color, cell: f32) {
    let cell = cell.round().max(1.) as u32;
    let columns = tiles(bounds.width);
    for (y, height, h) in tiles(bounds.height) {
        for (x, width, w) in columns.clone() {
            let at = Rectangle {
                x: bounds.x + x,
                y: bounds.y + y,
                width,
                height,
            };
            let handle = checker_image(w, h, cell, on, off);
            renderer.draw_image(
                image::Image {
                    filter_method: image::FilterMethod::Nearest,
                    snap: true,
                    ..image::Image::new(handle)
                },
                at,
                at,
            );
        }
    }
}

impl<M> Widget<M, iced::Theme, Renderer> for Checker {
    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(self.width, self.height, Size::ZERO))
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let b = layout.bounds();
        let on = crate::tokens::alpha(self.on, self.opacity);
        let off = crate::tokens::alpha(self.off, self.opacity);
        paint(renderer, b, on, off, self.cell);
    }
}

impl<'a, M: 'a> From<Checker> for Element<'a, M> {
    fn from(c: Checker) -> Self {
        Element::new(c)
    }
}

/// The veil: the 2x2 checker of base over what is behind, which dims it. `heavy` adds base at
/// 55% under the checker, for a panel that covers the whole screen (dashboard, session menu).
/// Never a blur and never a fade. Under stronger contrast it is flat, and hides more.
pub fn veil(heavy: bool) -> Checker {
    if access::strong() {
        let base = crate::tokens::alpha(Ink::Base.color(), if heavy { 0.9 } else { 0.75 });
        return checker(base, base);
    }
    checker(Ink::Base, if heavy { VEIL_HEAVY } else { Color::TRANSPARENT })
}

/// Which `.dith` placeholder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dith {
    /// Muted on base: app art, covers that have not loaded.
    #[default]
    Muted,
    /// Highlight-med on base (`.dith.lo`): quieter.
    Low,
    /// Pine on base (`.dith.pine`): a tray icon with no haiiro version, an avatar.
    Pine,
}

/// A dithered placeholder square or box (`.dith`): app art, an icon with no haiiro version.
/// Under stronger contrast it is flat highlight-med.
pub fn dith(kind: Dith) -> Checker {
    if access::strong() {
        return checker(Ink::HighlightMed, Ink::HighlightMed);
    }
    let on = match kind {
        Dith::Muted => Ink::Muted,
        Dith::Low => Ink::HighlightMed,
        Dith::Pine => Ink::Pine,
    };
    checker(on, Ink::Base)
}

/// A dashed hairline one pixel high (`.ruled` lines, the 2x2 checker at one row). Solid under
/// stronger contrast.
pub fn dashed_line(renderer: &mut Renderer, x: f32, y: f32, width: f32, color: Color) {
    if access::strong() {
        return draw::hline(renderer, x, y, width, color);
    }
    let mut at = x;
    while at < x + width {
        draw::rect(
            renderer,
            Rectangle::new(
                iced::Point::new(at, y),
                Size::new(2f32.min(x + width - at), access::px(1.)),
            ),
            color,
        );
        at += 4.;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_a_side_once() {
        for length in [1., 7., 240., 241., 799.6, 1080., 1920., 2560., 0.] {
            let cut: Vec<_> = tiles(length).collect();
            let mut end = 0.;
            for &(from, long, texels) in &cut {
                assert_eq!(from, end, "{length}");
                assert!(texels <= TILE && (long - texels as f32).abs() <= 1., "{length}");
                end = from + long;
            }
            assert_eq!(end, length);
            assert_eq!(
                cut.iter().map(|c| c.2).sum::<u32>(),
                length.round().max(1.) as u32
            );
        }
    }

    /// Each tile starts on the same square, for both cells (2 and 4).
    #[test]
    fn tiles_join_into_one_checker() {
        for cell in [DITHER_TILE / 2., DITHER_TILE] {
            assert_eq!(TILE % (2 * cell as u32), 0);
        }
        assert_eq!(TILE % 120, 0);
    }

    /// A veil over a screen, a second screen and a panel: small pictures only.
    #[test]
    fn a_veil_keeps_no_picture_of_the_screen() {
        for (w, h) in [(1920., 1080.), (2560., 1440.), (793., 611.)] {
            for (_, _, h) in tiles(h) {
                for (_, _, w) in tiles(w) {
                    checker_image(w, h, 2, Color::BLACK, Color::TRANSPARENT);
                }
            }
        }
        let texels: u32 = TILES.with(|t| t.borrow().keys().map(|k| k.0 * k.1).sum());
        assert!(texels < 12 * TILE * TILE, "{texels}");
    }
}
