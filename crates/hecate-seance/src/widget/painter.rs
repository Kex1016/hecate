//! Makes frames: what the terminal core says about its cells, as pixels and colours to draw.

use std::any::Any;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use haiiro_iced::iced::advanced::image::Handle;
use rustc_hash::{FxHashMap, FxHasher};

use super::engine::{Core, Guest};
use super::frame::{
    CELL, Cursor, CursorShape, Deco, Frame, Line, Look, Picture, Rgb, Scroll, Size, mix, rgb,
};
use super::glyphs::{Glyphs, Room};
use super::pictures::Pictures;
use super::term::Limits;
use crate::vt::mode::Mode;
use crate::vt::mouse;
use crate::vt::render::{
    CellIteration, CellIterator, Colors as Shades, Dirty, ImageIterator, RenderState, RowId, RowIterator,
};
use crate::vt::screen::{CellContentTag, CellWide, RowSemanticPrompt};
use crate::vt::style::{Id as StyleId, Style, StyleColor, Underline};
use crate::vt::terminal::CursorStyle;
use crate::vt::unicode::codepoint_width;

/// The part of iris over what is selected, from the boards.
const SELECTED: f32 = 0.32;
/// What is left of faint text.
const FAINT: f32 = 0.41;
/// What is left of a row that steps back.
const DIMMED: f32 = 0.45;

/// What a [`Guest`] puts over cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Over {
    /// Another colour behind the text.
    Back(Rgb),
    /// Another colour of the text.
    Ink(Rgb),
    Block {
        back: Rgb,
        ink: Rgb,
    },
    /// Other text in the place of what is there, one cell a letter.
    Text {
        text: String,
        back: Rgb,
        ink: Rgb,
    },
}

/// What a [`Guest`] adds to the frame that is about to be made. Rows are those of the whole screen, and
/// what isn't in view is passed over. Later ones lie on earlier ones.
pub struct Paint {
    pub scroll: Scroll,
    pub size: Size,
    cells: Vec<(u16, Range<u16>, Over)>,
    backs: Vec<(u16, Rgb)>,
    dimmed: Vec<Range<u64>>,
    no_cursor: bool,
    attached: Option<Arc<dyn Any + Send + Sync>>,
}

impl Paint {
    fn new(scroll: Scroll, size: Size) -> Paint {
        Paint {
            scroll,
            size,
            cells: Vec::new(),
            backs: Vec::new(),
            dimmed: Vec::new(),
            no_cursor: false,
            attached: None,
        }
    }

    /// The rows in view.
    pub fn rows(&self) -> Range<u64> {
        self.scroll.top..self.scroll.top + u64::from(self.scroll.rows)
    }

    fn row(&self, row: u64) -> Option<u16> {
        self.rows().contains(&row).then(|| (row - self.scroll.top) as u16)
    }

    pub fn over(&mut self, row: u64, cols: Range<u16>, over: Over) {
        if let Some(row) = self.row(row) {
            self.cells.push((row, cols, over));
        }
    }

    /// Colours a row from one edge of the window to the other.
    pub fn row_back(&mut self, row: u64, back: Rgb) {
        if let Some(row) = self.row(row) {
            self.backs.push((row, back));
        }
    }

    /// Lets rows step back behind the others.
    pub fn dim(&mut self, rows: Range<u64>) {
        self.dimmed.push(rows);
    }

    pub fn hide_cursor(&mut self) {
        self.no_cursor = true;
    }

    /// Sends something along with the frame, for what the window draws over it: [`Frame::guest`].
    pub fn attach(&mut self, what: impl Any + Send + Sync) {
        self.attached = Some(Arc::new(what));
    }
}

pub(super) struct Painter {
    state: RenderState<'static>,
    rows: RowIterator<'static>,
    cells: CellIterator<'static>,
    images: ImageIterator<'static>,
    glyphs: Glyphs,
    pictures: Pictures,
    /// The cells of the rows in view as the program left them.
    plain: FxHashMap<RowId, Arc<[Look]>>,
    /// The rows of the last frame, by what is in them.
    drawn: FxHashMap<u64, Arc<Line>>,
    letter: Option<((u32, Rgb, u16), Handle)>,
    shades: Option<Shades>,
    factor: u16,
    began: Instant,
}

/// The colours cells are worked out with.
struct Tones {
    back: Rgb,
    ink: Rgb,
    link: Rgb,
}

impl Painter {
    pub fn new() -> super::VtResult<Painter> {
        Ok(Painter {
            state: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            images: ImageIterator::new()?,
            glyphs: Glyphs::new(),
            pictures: Pictures::default(),
            plain: FxHashMap::default(),
            drawn: FxHashMap::default(),
            letter: None,
            shades: None,
            factor: 1,
            began: Instant::now(),
        })
    }

    /// The next frame, and when the one after it is due for a picture that moves.
    pub fn frame(
        &mut self,
        core: &mut Core,
        guest: Option<&mut (dyn Guest + 'static)>,
        seq: u64,
        now: Instant,
    ) -> super::VtResult<(Frame, Option<Instant>)> {
        let size = core.size;
        let place = |core: &Core| {
            core.term.scrollbar().map(|bar| Scroll {
                total: bar.total,
                top: bar.offset,
                rows: size.rows,
            })
        };
        let mut paint = Paint::new(place(core)?, size);
        if let Some(guest) = guest {
            guest.paint(core, &mut paint);
            // a guest that scrolled while it painted is drawn right the next time
            if place(core)? != paint.scroll {
                paint = Paint::new(place(core)?, size);
                guest.paint(core, &mut paint);
            }
        }
        let scroll = place(core)?;

        let ticked = (now.saturating_duration_since(self.began)).as_millis() as u64;
        let mut moves = None;
        if !self.pictures.is_empty() {
            moves = core.term.kitty_graphics()?.tick_animation(ticked)?;
        }

        let factor = size.zoom.times() * core.density;
        let snap = self.state.update(&core.term)?;
        let shades = snap.colors()?;
        let recolored = self.shades.as_ref() != Some(&shades);
        let all = snap.dirty()? == Dirty::Full || recolored;
        if self.glyphs.tidy() || recolored || factor != self.factor {
            self.plain.clear();
            self.drawn.clear();
            self.letter = None;
        }
        self.factor = factor;
        // a reversed screen has its two colours swapped here already
        let tones = Tones {
            back: rgb(shades.background),
            ink: rgb(shades.foreground),
            link: core.colors.link,
        };
        self.shades = Some(shades);

        let mut lines = Vec::with_capacity(size.rows.into());
        let mut plain = FxHashMap::default();
        let mut drawn = FxHashMap::default();
        let mut prompts = Vec::with_capacity(size.rows.into());
        let mut own = Vec::new();
        {
            let mut rows = self.rows.update(&snap)?;
            while let Some(row) = rows.next() {
                let y = lines.len() as u16;
                if y == size.rows {
                    break;
                }
                let raw = row.raw_row()?;
                prompts.push(raw.semantic_prompt()? != RowSemanticPrompt::None);
                let id = row.id()?;
                let looks = match self.plain.get(&id) {
                    Some(looks) if !all && !row.dirty()? => looks.clone(),
                    _ => {
                        let mut cells = self.cells.update(row)?;
                        read_row(&mut cells, &mut self.glyphs, &tones, &mut own)?;
                        Arc::from(&own[..])
                    }
                };
                plain.insert(id, looks.clone());

                own.clear();
                own.extend_from_slice(&looks);
                if let Some(selected) = row.selection()? {
                    let to = (usize::from(selected.end_x) + 1).min(own.len());
                    for look in own.get_mut(selected.start_x.into()..to).unwrap_or_default() {
                        look.back = Some(mix(
                            core.colors.selection,
                            look.back.unwrap_or(tones.back),
                            SELECTED,
                        ));
                    }
                }
                let full = paint.lay(y, &mut own, &mut self.glyphs, &tones);

                let mut hasher = FxHasher::default();
                (&own[..], full).hash(&mut hasher);
                let key = hasher.finish();
                let same = |line: &&Arc<Line>| *line.looks == own[..] && line.full == full;
                let line = match drawn.get(&key).or(self.drawn.get(&key)).filter(same) {
                    Some(line) => line.clone(),
                    None => Arc::new(Line {
                        backs: backs(&own),
                        ink: ink(&own, &self.glyphs, factor),
                        full,
                        looks: own.as_slice().into(),
                    }),
                };
                drawn.insert(key, line.clone());
                lines.push(line);
            }
        }
        self.plain = plain;
        self.drawn = drawn;

        let mut pictures = Vec::new();
        self.pictures.begin();
        {
            let mut images = self.images.update(&snap)?;
            while let Some(image) = images.next() {
                match self.pictures.place(&core.term, image, size) {
                    Ok(Some(picture)) => {
                        pictures.push((image.z().unwrap_or(0), picture));
                        if pictures.len() >= 4 * Limits::PLACEMENTS {
                            front(&mut pictures);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => tracing::debug!("a picture isn't drawn: {error}"),
                }
            }
        }
        self.pictures.end();
        front(&mut pictures);

        let at = snap.cursor()?;
        let cursor = at.viewport.map(|place| {
            let looks = lines
                .get(usize::from(place.y))
                .map_or(&[][..], |line| &line.looks);
            let mut col = place.x;
            if place.at_wide_tail {
                col = col.saturating_sub(1);
            }
            let look = looks.get(usize::from(col)).copied().unwrap_or_default();
            let wide = place.at_wide_tail || look.deco.wide;
            let shape = match at.visual_style {
                _ if !core.focused => CursorShape::Hollow,
                CursorStyle::Bar => CursorShape::Bar,
                CursorStyle::Underline => CursorShape::Underline,
                CursorStyle::BlockHollow => CursorShape::Hollow,
                _ => CursorShape::Block,
            };
            let ink_under = look.back.unwrap_or(tones.back);
            let letter = (shape == CursorShape::Block && look.glyph != 0).then(|| {
                let key = (look.glyph, ink_under, factor);
                match &self.letter {
                    Some((k, handle)) if *k == key => Some(handle.clone()),
                    _ => {
                        let handle = ink(
                            &[
                                Look {
                                    ink: ink_under,
                                    ..look
                                },
                                Look::default(),
                            ][..if wide { 2 } else { 1 }],
                            &self.glyphs,
                            factor,
                        );
                        self.letter = handle.clone().map(|h| (key, h));
                        handle
                    }
                }
            });
            Cursor {
                col,
                row: place.y,
                wide,
                shape,
                color: at_color(self.shades.as_ref(), tones.ink),
                hidden: !at.visible || paint.no_cursor,
                letter: letter.flatten(),
            }
        });
        let secret = at.password_input;
        snap.clean()?;

        let alternate = core.alternate();
        let mut marks = Vec::new();
        if !alternate {
            marks = core.marks.within(scroll.top, size.rows);
            // A cleared screen has its rows still, but no command in them.
            marks.retain(|(row, _)| prompts.get(usize::from(*row)) == Some(&true));
        }
        let frame = Frame {
            seq,
            size,
            background: tones.back,
            foreground: tones.ink,
            lines,
            cursor,
            scroll,
            marks,
            pictures: pictures.into_iter().map(|(_, picture)| picture).collect(),
            mouse: core.term.is_mouse_tracking()?,
            motion: core.term.mode(Mode::ANY_MOUSE)?,
            pointer: core.term.mouse_shape().unwrap_or(mouse::Shape::Text),
            alternate,
            secret: secret || core.secret(),
            guest: paint.attached,
        };
        let next = moves.map(|at| self.began + std::time::Duration::from_millis(at.max(ticked + 10)));
        Ok((frame, next))
    }
}

/// Puts pictures in order from the back, and keeps those in front if there are too many.
fn front(pictures: &mut Vec<(i32, Picture)>) {
    pictures.sort_by_key(|(z, picture)| (picture.layer, *z));
    pictures.drain(..pictures.len().saturating_sub(Limits::PLACEMENTS));
}

fn at_color(shades: Option<&Shades>, ink: Rgb) -> Rgb {
    shades.and_then(|s| s.cursor).map_or(ink, rgb)
}

impl Paint {
    /// Lays what was painted over one row, and gives the colour of the whole of it.
    fn lay(&self, y: u16, looks: &mut [Look], glyphs: &mut Glyphs, tones: &Tones) -> Option<Rgb> {
        let full = self
            .backs
            .iter()
            .rev()
            .find(|(row, _)| *row == y)
            .map(|(_, c)| *c);
        for (_, cols, over) in self.cells.iter().filter(|(row, ..)| *row == y) {
            let to = usize::from(cols.end).min(looks.len());
            let Some(cells) = looks.get_mut(usize::from(cols.start)..to) else {
                continue;
            };
            let mut letters = match over {
                Over::Text { text, .. } => text.chars(),
                _ => "".chars(),
            };
            for look in cells {
                match over {
                    Over::Back(back) => look.back = Some(*back),
                    Over::Ink(ink) => look.ink = *ink,
                    Over::Block { back, ink } => {
                        look.back = Some(*back);
                        look.ink = *ink;
                    }
                    Over::Text { back, ink, .. } => {
                        *look = Look {
                            glyph: letters.next().map_or(0, |c| glyphs.letter(c, Room::One)),
                            ink: *ink,
                            back: Some(*back),
                            ..Look::default()
                        };
                    }
                }
            }
        }
        let row = self.scroll.top + u64::from(y);
        if self.dimmed.iter().any(|rows| rows.contains(&row)) {
            let behind = full.unwrap_or(tones.back);
            for look in looks {
                look.ink = mix(look.ink, behind, DIMMED);
                look.line = mix(look.line, behind, DIMMED);
                look.back = look.back.map(|back| mix(back, behind, DIMMED));
            }
        }
        full
    }
}

/// Works out how the cells of a row look.
fn read_row(
    cells: &mut CellIteration<'_, '_>,
    glyphs: &mut Glyphs,
    tones: &Tones,
    out: &mut Vec<Look>,
) -> super::VtResult<()> {
    out.clear();
    let mut text = String::new();
    // most cells look like the one before them
    let mut last: Option<(StyleId, Style, Option<Rgb>, Option<Rgb>)> = None;
    // a wide glyph that waits for the next cell to say whether there is room
    let mut waits: Option<(usize, char)> = None;
    while let Some(cell) = cells.next() {
        let raw = cell.raw_cell()?;
        let tag = raw.content_tag()?;
        let c = match tag {
            CellContentTag::Codepoint | CellContentTag::CodepointGrapheme => raw.codepoint()?,
            _ => '\0',
        };
        let wide = raw.wide()?;
        if let Some((at, c)) = waits.take()
            && c != '\0'
        {
            let free = wide == CellWide::Narrow && matches!(self::free(tag, raw.codepoint()), Some(true));
            out[at].glyph = glyphs.letter(c, if free { Room::Two } else { Room::One });
        }
        let mut look = Look {
            ink: tones.ink,
            line: tones.ink,
            ..Look::default()
        };
        look.deco.wide = wide == CellWide::Wide;
        let mut hidden = false;
        let backed = !matches!(tag, CellContentTag::Codepoint | CellContentTag::CodepointGrapheme);
        if raw.has_styling()? {
            let id = raw.style_id()?;
            let (style, ink, back) = match last {
                Some((of, style, ink, back)) if of == id => (style, ink, back),
                _ => {
                    let (style, ink, back) = (cell.style()?, cell.fg_color()?, cell.bg_color()?);
                    let (ink, back) = (ink.map(rgb), back.map(rgb));
                    last = Some((id, style, ink, back));
                    (style, ink, back)
                }
            };
            hidden = style.invisible;
            wear(&mut look, &style, ink, back, tones);
        } else if backed {
            look.back = cell.bg_color()?.map(rgb);
        }
        if raw.has_hyperlink()? {
            if look.ink == tones.ink {
                look.ink = tones.link;
                look.line = tones.link;
            }
            look.deco.bits |= Deco::UNDER;
        }
        if look.back == Some(tones.back) {
            look.back = None;
        }
        if !hidden && c > ' ' && wide != CellWide::SpacerTail {
            let room = if look.deco.wide { Room::Two } else { Room::One };
            if tag == CellContentTag::CodepointGrapheme {
                text.clear();
                cell.graphemes_utf8(&mut text)?;
                look.glyph = glyphs.cluster(&text, room);
            } else if room == Room::One && glyphs.is_broad(c) {
                waits = Some((out.len(), c));
            } else {
                look.glyph = glyphs.letter(c, room);
            }
        }
        out.push(look);
    }
    if let Some((at, c)) = waits {
        out[at].glyph = glyphs.letter(c, Room::One);
    }
    Ok(())
}

fn free(tag: CellContentTag, c: super::VtResult<char>) -> Option<bool> {
    Some(tag == CellContentTag::Codepoint && c.ok()? <= ' ')
}

/// Dresses a cell in its style.
fn wear(look: &mut Look, style: &Style, ink: Option<Rgb>, back: Option<Rgb>, tones: &Tones) {
    look.back = back;
    look.ink = ink.unwrap_or(tones.ink);
    if style.bold {
        // There is one weight, so bold is a brighter ink.
        look.ink = match ink {
            None => 0xff_ffff,
            Some(ink) => mix(0xff_ffff, ink, 0.35),
        };
    }
    if style.inverse {
        let behind = look.back.unwrap_or(tones.back);
        // brighter text on what was text would only be a paler block
        let front = if style.bold {
            ink.unwrap_or(tones.ink)
        } else {
            look.ink
        };
        look.back = Some(front);
        look.ink = behind;
    }
    if style.faint {
        look.ink = mix(look.ink, look.back.unwrap_or(tones.back), FAINT);
    }
    look.line = match style.underline_color {
        StyleColor::Rgb(c) => rgb(c),
        _ => look.ink,
    };
    let mut bits = match style.underline {
        Underline::None => 0,
        Underline::Double => Deco::DOUBLE,
        Underline::Curly => Deco::CURLY,
        Underline::Dotted => Deco::DOTTED,
        Underline::Dashed => Deco::DASHED,
        _ => Deco::UNDER,
    };
    for (on, bit) in [
        (style.strikethrough, Deco::STRUCK),
        (style.overline, Deco::OVER),
        (style.italic, Deco::LEANS),
    ] {
        if on {
            bits |= bit;
        }
    }
    look.deco.bits = bits;
}

/// Text that isn't the program's yet: what an input method has so far.
pub(super) struct Unsent {
    pub cols: u16,
    /// The cells of the part that is being changed.
    pub part: Range<u16>,
    pub ink: Option<Handle>,
}

impl Unsent {
    pub fn new(text: &str, part: Option<&Range<usize>>, ink_color: Rgb, factor: u16) -> Unsent {
        let mut glyphs = Glyphs::new();
        let mut looks: Vec<Look> = Vec::new();
        let mut inside = 0..0;
        let mut chars = text.char_indices().peekable();
        while let Some((from, c)) = chars.next() {
            let mut to = from + c.len_utf8();
            while let Some((at, mark)) = chars.next_if(|(_, c)| codepoint_width(*c) == 0) {
                to = at + mark.len_utf8();
            }
            let cells = usize::from(codepoint_width(c)).clamp(1, 2);
            let look = Look {
                ink: ink_color,
                line: ink_color,
                deco: Deco {
                    bits: Deco::UNDER,
                    wide: cells == 2,
                },
                ..Look::default()
            };
            let room = if cells == 2 { Room::Two } else { Room::One };
            let at = looks.len();
            looks.resize(at + cells, look);
            looks[at].glyph = glyphs.cluster(&text[from..to], room);
            if part.is_some_and(|part| part.contains(&from)) {
                if inside.is_empty() {
                    inside.start = at as u16;
                }
                inside.end = looks.len() as u16;
            }
        }
        Unsent {
            cols: looks.len() as u16,
            part: inside,
            ink: ink(&looks, &glyphs, factor),
        }
    }
}

/// The coloured stretches of a row.
fn backs(looks: &[Look]) -> Vec<(u16, u16, Rgb)> {
    let mut out: Vec<(u16, u16, Rgb)> = Vec::new();
    for (x, look) in looks.iter().enumerate() {
        let Some(back) = look.back else { continue };
        let x = x as u16;
        match out.last_mut() {
            Some((_, to, color)) if *to == x && *color == back => *to += 1,
            _ => out.push((x, x + 1, back)),
        }
    }
    out
}

/// The text of a row as one picture, each pixel of the faces `factor` pixels wide and high.
fn ink(looks: &[Look], glyphs: &Glyphs, factor: u16) -> Option<Handle> {
    const LINES: u8 = !Deco::LEANS;
    let (cw, ch) = (usize::from(CELL.0), usize::from(CELL.1));
    if looks.iter().all(|l| l.glyph == 0 && l.deco.bits & LINES == 0) {
        return None;
    }
    let factor = usize::from(factor.max(1));
    let width = looks.len() * cw;
    let across = width * factor * 4;
    let mut pixels = vec![0u8; across * ch * factor];
    for (y, rows) in pixels.chunks_exact_mut(across * factor).enumerate() {
        let (first, rest) = rows.split_at_mut(across);
        let mut dot = |x: usize, ink: Rgb| {
            let [b, g, r, _] = ink.to_le_bytes();
            let at = x * factor * 4;
            // a glyph of two cells can reach past the last one
            let pixels = first.get_mut(at..at + factor * 4).unwrap_or_default();
            for pixel in pixels.as_chunks_mut::<4>().0 {
                *pixel = [r, g, b, 0xff];
            }
        };
        for (n, look) in looks.iter().enumerate() {
            let x = n * cw;
            if look.glyph != 0 {
                let mut bits = u32::from(glyphs.mask(look.glyph)[y]) << 16;
                if y < 7 && look.deco.has(Deco::LEANS) {
                    bits >>= 1;
                }
                while bits != 0 {
                    let at = bits.leading_zeros();
                    bits &= !(0x8000_0000 >> at);
                    dot(x + at as usize, look.ink);
                }
            }
            if look.deco.bits & LINES != 0 {
                for i in (0..cw).filter(|i| look.deco.at(*i, y)) {
                    dot(x + i, look.line);
                }
            }
        }
        for row in rest.chunks_exact_mut(across) {
            row.copy_from_slice(first);
        }
    }
    Some(Handle::from_rgba(
        (width * factor) as u32,
        (ch * factor) as u32,
        pixels,
    ))
}
