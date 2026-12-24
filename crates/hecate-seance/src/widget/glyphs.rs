//! Letters as pixels. The faces are drawn on the cell's own grid, so a glyph is sixteen rows of bits,
//! and a larger size is the same bits repeated.

use std::sync::{Arc, OnceLock};

use haiiro_iced::fonts;
use haiiro_iced::iced::advanced::graphics::text::{cosmic_text, font_system};
use rustc_hash::FxHashMap;
use swash::scale::{Render, ScaleContext, Source};
use swash::text::Codepoint;
use swash::zeno::Format;

use super::sprites;

/// How much is kept at most: a glyph and a letter that is known count as one, and so do every sixteen bytes of
/// a letter with marks. A screen has a few hundred; a program that prints all of Unicode starts over.
const MOST: usize = 20_000;

/// Sixteen rows; the topmost bit is the leftmost pixel, and one cell is the upper half of them.
pub(super) type Mask = [u16; 16];

/// The room a glyph has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Room {
    /// Its cell; a wider glyph is pressed into it.
    One,
    /// Its cell and the next, because it is a letter of two or nothing is there.
    Two,
}

struct Face {
    font: Arc<cosmic_text::Font>,
    /// Rows above the baseline.
    ascent: i32,
}

/// The faces a letter is looked for in, in order: VGA, then Unifont's two.
fn faces() -> &'static [Face] {
    static FACES: OnceLock<Vec<Face>> = OnceLock::new();
    FACES.get_or_init(|| {
        use cosmic_text::fontdb::{Family, Query, Weight};
        let Ok(mut system) = font_system().write() else {
            return Vec::new();
        };
        let system = system.raw();
        let mut out = Vec::new();
        for name in [fonts::MONO_FAMILY, fonts::FALLBACK[0], fonts::FALLBACK[1]] {
            let asked = Query {
                families: &[Family::Name(name)],
                ..Query::default()
            };
            let font = system
                .db()
                .query(&asked)
                .and_then(|id| system.get_font(id, Weight::NORMAL));
            let Some(font) = font else {
                tracing::warn!("no {name}: some letters are drawn as boxes");
                continue;
            };
            let metrics = font.as_swash().metrics(&[]).scale(16.);
            out.push(Face {
                font,
                ascent: metrics.ascent.round() as i32,
            });
        }
        out
    })
}

pub(super) struct Glyphs {
    scale: ScaleContext,
    single: FxHashMap<(char, Room), u32>,
    broad: FxHashMap<char, bool>,
    many: FxHashMap<(Box<str>, Room), u32>,
    masks: Vec<Mask>,
    /// Everything that was put into the four above. A program chooses what that is, and much of it may draw
    /// nothing, so the masks alone don't say how much there is.
    weight: usize,
}

impl Glyphs {
    pub fn new() -> Glyphs {
        Glyphs {
            scale: ScaleContext::new(),
            single: FxHashMap::default(),
            broad: FxHashMap::default(),
            many: FxHashMap::default(),
            masks: vec![[0; 16]],
            weight: 0,
        }
    }

    /// Starts over when there are too many. Numbers given before are void then.
    pub fn tidy(&mut self) -> bool {
        let full = self.weight > MOST;
        if full {
            *self = Glyphs::new();
        }
        full
    }

    #[cfg(test)]
    pub fn weight(&self) -> usize {
        self.weight
    }

    pub fn mask(&self, n: u32) -> &Mask {
        &self.masks[n as usize]
    }

    /// The number of a letter's glyph, 0 for one that shows nothing.
    pub fn letter(&mut self, c: char, room: Room) -> u32 {
        if let Some(n) = self.single.get(&(c, room)) {
            return *n;
        }
        let mask = self.draw(c, room);
        let n = self.keep(mask);
        self.single.insert((c, room), n);
        self.weight += 1;
        n
    }

    /// The glyph is wider than a cell, though the letter has only one: arrows and signs, mostly.
    pub fn is_broad(&mut self, c: char) -> bool {
        if c.is_ascii() {
            return false;
        }
        if let Some(broad) = self.broad.get(&c) {
            return *broad;
        }
        let broad = self.draw(c, Room::Two).iter().any(|row| row & 0xff != 0);
        self.broad.insert(c, broad);
        self.weight += 1;
        broad
    }

    /// The same for a letter with marks on it.
    pub fn cluster(&mut self, text: &str, room: Room) -> u32 {
        if let Some(n) = self.many.get(&(Box::from(text), room)) {
            return *n;
        }
        let mut chars = text.chars();
        let mut base = chars.next().unwrap_or(' ');
        let mut marks = Vec::new();
        for c in chars {
            match char::compose(base, c) {
                Some(whole) if marks.is_empty() => base = whole,
                // joiners, and which look an emoji should have
                _ if matches!(c, '\u{200b}'..='\u{200f}' | '\u{fe00}'..='\u{fe0f}') => {
                    if c == '\u{200d}' {
                        // what is joined to an emoji changes it, and there is no glyph for that
                        break;
                    }
                }
                _ => marks.push(c),
            }
        }
        let mut mask = self.draw(base, room);
        for mark in marks {
            for (row, over) in mask.iter_mut().zip(self.draw(mark, Room::One)) {
                *row |= over;
            }
        }
        let n = self.keep(mask);
        self.many.insert((text.into(), room), n);
        self.weight += 1 + text.len() / 16;
        n
    }

    fn keep(&mut self, mask: Mask) -> u32 {
        if mask == [0; 16] {
            return 0;
        }
        self.masks.push(mask);
        self.weight += 1;
        (self.masks.len() - 1) as u32
    }

    fn draw(&mut self, c: char, room: Room) -> Mask {
        if c <= ' ' || c == '\u{a0}' {
            return [0; 16];
        }
        if let Some(bits) = sprites::draw(c) {
            return bits.map(|b| u16::from(b) << 8);
        }
        faces()
            .iter()
            .find_map(|face| self.face(face, c, room))
            .unwrap_or_else(|| missing(room))
    }

    /// A letter as the VGA face has it, if it does.
    #[cfg(test)]
    pub fn vga(&mut self, c: char) -> Option<Mask> {
        self.face(faces().first()?, c, Room::One)
    }

    fn face(&mut self, face: &Face, c: char, room: Room) -> Option<Mask> {
        let font = face.font.as_swash();
        let glyph = font.charmap().map(c);
        if glyph == 0 {
            return None;
        }
        let mut scaler = self.scale.builder(font).size(16.).hint(false).build();
        let image = Render::new(&[Source::Outline])
            .format(Format::Alpha)
            .render(&mut scaler, glyph)?;
        let at = image.placement;
        // a mark is drawn back over the letter before it
        let left = if at.left < 0 { at.left + 8 } else { at.left };
        let mut wide = [0u32; 16];
        for (n, alpha) in image.data.iter().enumerate() {
            let x = left + (n as u32 % at.width) as i32;
            let y = face.ascent - at.top + (n as u32 / at.width) as i32;
            if *alpha >= 128 && (0..32).contains(&x) && (0..16).contains(&y) {
                wide[y as usize] |= 1 << (31 - x);
            }
        }
        let fits = wide.iter().all(|row| row & 0x00ff_ffff == 0);
        Some(wide.map(|row| match room {
            Room::One if fits => (row >> 16) as u16,
            Room::One => pressed(row),
            Room::Two => (row >> 16) as u16,
        }))
    }
}

/// Sixteen pixels in the room of eight: two make one.
fn pressed(row: u32) -> u16 {
    (0..8).fold(0, |bits, x| {
        let two = row >> (30 - 2 * x) & 3;
        if two != 0 { bits | 0x8000 >> x } else { bits }
    })
}

/// A box for a letter no face has.
fn missing(room: Room) -> Mask {
    let (edge, side) = match room {
        Room::One => (0x7e00, 0x4200),
        Room::Two => (0x7ffe, 0x4002),
    };
    std::array::from_fn(|y| match y {
        2 | 12 => edge,
        3..=11 => side,
        _ => 0,
    })
}
