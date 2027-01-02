//! Letters as pixels. The faces are drawn on the cell's own grid, so a glyph is sixteen rows of bits,
//! and a larger size is the same bits repeated.

use std::sync::{Arc, OnceLock};

use haiiro_iced::fonts;
use haiiro_iced::iced::advanced::graphics::text::{cosmic_text, font_system};
use rustc_hash::FxHashMap;
use swash::FontRef;
use swash::scale::image::Image;
use swash::scale::{Render, ScaleContext, Source};
use swash::text::Codepoint;
use swash::zeno::{Format, Transform};

use super::fallback::Fallback;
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

/// Which of Cantrip's four cuts. The other faces have one, and that is never leaned or thickened to look
/// like more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Cut {
    #[default]
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

impl Cut {
    pub const ALL: [Cut; 4] = [Cut::Regular, Cut::Bold, Cut::Italic, Cut::BoldItalic];

    pub fn of(bold: bool, italic: bool) -> Cut {
        match (bold, italic) {
            (false, false) => Cut::Regular,
            (true, false) => Cut::Bold,
            (false, true) => Cut::Italic,
            (true, true) => Cut::BoldItalic,
        }
    }
}

struct Face {
    font: Arc<cosmic_text::Font>,
    /// Rows above the baseline.
    ascent: i32,
}

/// Seance's own faces. What they don't have is looked for in [`Fallback`].
#[derive(Default)]
struct Faces {
    /// Cantrip, in the order of [`Cut::ALL`].
    cuts: [Option<Face>; 4],
    /// Unifont's two, in order.
    rest: Vec<Face>,
}

fn faces() -> &'static Faces {
    static FACES: OnceLock<Faces> = OnceLock::new();
    FACES.get_or_init(|| {
        use cosmic_text::fontdb::{Family, Query, Style, Weight};
        let Ok(mut system) = font_system().write() else {
            return Faces::default();
        };
        let system = system.raw();
        let mut face = |name: &str, cut: Cut| {
            let weight = match cut {
                Cut::Bold | Cut::BoldItalic => Weight::BOLD,
                _ => Weight::NORMAL,
            };
            let asked = Query {
                families: &[Family::Name(name)],
                weight,
                style: match cut {
                    Cut::Italic | Cut::BoldItalic => Style::Italic,
                    _ => Style::Normal,
                },
                ..Query::default()
            };
            let font = system
                .db()
                .query(&asked)
                .and_then(|id| system.get_font(id, weight));
            let Some(font) = font else {
                tracing::warn!("no {name}: some letters are drawn as boxes");
                return None;
            };
            let metrics = font.as_swash().metrics(&[]).scale(16.);
            Some(Face {
                font,
                ascent: metrics.ascent.round() as i32,
            })
        };
        Faces {
            cuts: Cut::ALL.map(|cut| face(fonts::MONO_FAMILY, cut)),
            rest: fonts::FALLBACK
                .iter()
                .filter_map(|name| face(name, Cut::Regular))
                .collect(),
        }
    })
}

pub(super) struct Glyphs {
    /// Instead of the computer's fonts.
    fallback: Option<&'static Fallback>,
    scale: ScaleContext,
    single: FxHashMap<(char, Cut, Room), u32>,
    broad: FxHashMap<char, bool>,
    many: FxHashMap<(Box<str>, Cut, Room), u32>,
    masks: Vec<Mask>,
    /// Everything that was put into the four above. A program chooses what that is, and much of it may draw
    /// nothing, so the masks alone don't say how much there is.
    weight: usize,
}

impl Glyphs {
    pub fn new() -> Glyphs {
        Glyphs {
            fallback: None,
            scale: ScaleContext::new(),
            single: FxHashMap::default(),
            broad: FxHashMap::default(),
            many: FxHashMap::default(),
            masks: vec![[0; 16]],
            weight: 0,
        }
    }

    #[cfg(test)]
    pub fn with(fallback: &'static Fallback) -> Glyphs {
        Glyphs {
            fallback: Some(fallback),
            ..Glyphs::new()
        }
    }

    /// Starts over when there are too many. Numbers given before are void then.
    pub fn tidy(&mut self) -> bool {
        let full = self.weight > MOST;
        if full {
            *self = Glyphs {
                fallback: self.fallback,
                ..Glyphs::new()
            };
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
    pub fn letter(&mut self, c: char, cut: Cut, room: Room) -> u32 {
        if let Some(n) = self.single.get(&(c, cut, room)) {
            return *n;
        }
        let mask = self.draw(c, cut, room);
        let n = self.keep(mask);
        self.single.insert((c, cut, room), n);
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
        let broad = self
            .draw(c, Cut::Regular, Room::Two)
            .iter()
            .any(|row| row & 0xff != 0);
        self.broad.insert(c, broad);
        self.weight += 1;
        broad
    }

    /// The same for a letter with marks on it.
    pub fn cluster(&mut self, text: &str, cut: Cut, room: Room) -> u32 {
        if let Some(n) = self.many.get(&(Box::from(text), cut, room)) {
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
        let mut mask = self.draw(base, cut, room);
        for mark in marks {
            for (row, over) in mask.iter_mut().zip(self.draw(mark, cut, Room::One)) {
                *row |= over;
            }
        }
        let n = self.keep(mask);
        self.many.insert((text.into(), cut, room), n);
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

    fn draw(&mut self, c: char, cut: Cut, room: Room) -> Mask {
        if c <= ' ' || c == '\u{a0}' {
            return [0; 16];
        }
        // lines are the same in every cut, or a bold word in a table would break its frame
        if let Some(bits) = sprites::draw(c) {
            return bits.map(|b| u16::from(b) << 8);
        }
        let Faces { cuts, rest } = faces();
        cuts[cut as usize]
            .iter()
            .chain(rest)
            .find_map(|face| self.face(face, c, room))
            .or_else(|| self.other(c, room))
            .unwrap_or_else(|| missing(room))
    }

    /// A letter as Cantrip has it, if it does.
    #[cfg(test)]
    pub fn cantrip(&mut self, c: char, cut: Cut) -> Option<Mask> {
        self.face(faces().cuts[cut as usize].as_ref()?, c, Room::One)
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
        Some(roomed(bits(&image, face.ascent), room))
    }

    /// A letter from the computer's fonts, made to fit the cell.
    fn other(&mut self, c: char, room: Room) -> Option<Mask> {
        let fallback = self.fallback.unwrap_or_else(Fallback::system);
        fallback
            .having(c)
            .find_map(|font| self.fitted(font, c, room))
            // one too thin for these pixels is no better than none
            .filter(|mask| *mask != [0; 16])
    }

    fn fitted(&mut self, font: FontRef<'_>, c: char, room: Room) -> Option<Mask> {
        let glyph = font.charmap().map(c);
        let Some((across, down)) = icon_room(c, room) else {
            // Text stands on the line as it does in its font, only smaller if that is taller than a cell.
            let metrics = font.metrics(&[]).scale(16.);
            let size = 16. * (16. / (metrics.ascent + metrics.descent)).min(1.);
            let ascent = (metrics.ascent * size / 16.).round() as i32;
            let mut scaler = self.scale.builder(font).size(size).hint(false).build();
            let image = Render::new(&[Source::Outline])
                .format(Format::Alpha)
                .render(&mut scaler, glyph)?;
            return Some(roomed(bits(&image, ascent), room));
        };
        // Each font has its icons at another size and height, so they are measured.
        let mut scaler = self.scale.builder(font).size(256.).hint(false).build();
        let from = scaler.scale_outline(glyph)?.bounds();
        if from.is_empty() {
            return None;
        }
        let (width, height) = if is_edge(c) {
            (across, down)
        } else {
            let by = (across / from.width()).min(down / from.height());
            let whole = |length: f32| (length * by).round().max(1.);
            (whole(from.width()), whole(from.height()))
        };
        let cells = if across > 8. { 16. } else { 8. };
        let place = Transform::translation(-from.min.x, -from.min.y)
            .then_scale(width / from.width(), height / from.height())
            .then_translate(((cells - width) / 2.).floor(), ((16. - height) / 2.).floor());
        let image = Render::new(&[Source::Outline])
            .format(Format::Alpha)
            .transform(Some(place))
            .render(&mut scaler, glyph)?;
        Some(bits(&image, 16).map(|row| (row >> 16) as u16))
    }
}

/// The columns and rows an icon has. `None` for text. Over two cells it keeps a pixel free at each side, for
/// the text that is often right behind it.
fn icon_room(c: char, room: Room) -> Option<(f32, f32)> {
    match (c, room) {
        _ if is_edge(c) => Some((8., 16.)),
        // the parts of Unicode that are left to fonts
        ('\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10fffd}', Room::One) => Some((8., 14.)),
        ('\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10fffd}', Room::Two) => Some((14., 14.)),
        _ => None,
    }
}

/// The round and slanted ends of a prompt's parts, which fill their cell.
fn is_edge(c: char) -> bool {
    matches!(c, '\u{e0b4}'..='\u{e0bf}')
}

/// The pixels of a drawn glyph, the leftmost one topmost.
fn bits(image: &Image, ascent: i32) -> [u32; 16] {
    let at = image.placement;
    // a mark is drawn back over the letter before it
    let left = if at.left < 0 { at.left + 8 } else { at.left };
    let mut wide = [0u32; 16];
    for (n, alpha) in image.data.iter().enumerate() {
        let x = left + (n as u32 % at.width) as i32;
        let y = ascent - at.top + (n as u32 / at.width) as i32;
        if *alpha >= 128 && (0..32).contains(&x) && (0..16).contains(&y) {
            wide[y as usize] |= 1 << (31 - x);
        }
    }
    wide
}

fn roomed(wide: [u32; 16], room: Room) -> Mask {
    let fits = wide.iter().all(|row| row & 0x00ff_ffff == 0);
    wide.map(|row| match room {
        Room::One if !fits => pressed(row),
        _ => (row >> 16) as u16,
    })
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
