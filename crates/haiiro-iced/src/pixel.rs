//! Pixel shapes: squares on the 8px grid, pictures drawn in art pixels, and the shell's small
//! meters (cells, ring, battery, day ruler, rain, sparks, moon, sun path, play line). Square
//! everywhere; nothing thinner than 1px, no anti-aliased curves.

use iced::widget::{Column, Row, Space, row};
use iced::{Color, Element, Length, Point, Rectangle, Size};

use crate::deco::deco;
use crate::dither;
use crate::draw::{self, Renderer};
use crate::press::Message;
use crate::press::{Ring, press};
use crate::text::{free, text};
use crate::tokens::{Ink, PIXEL_CELL, PIXEL_GAP, Role, SHADOW_FREE};

/// A box of `w` by `h` that paints itself.
pub fn shape<'a, M: 'a>(w: f32, h: f32, paint: impl Fn(&mut Renderer, Rectangle) + 'a) -> Element<'a, M> {
    deco(Space::new().width(w).height(h))
        .width(w)
        .height(h)
        .under(paint)
        .into()
}

fn sq(r: &mut Renderer, x: f32, y: f32, w: f32, h: f32, c: impl Into<Color>) {
    draw::rect(r, Rectangle::new(Point::new(x, y), Size::new(w, h)), c);
}

/// The ink of an art pixel character, as the QML kit's PixelArt reads it:
/// `#` text, `+` subtle, `h` highlight-high, `o` highlight-med, `.` overlay, `m` muted,
/// `F` foam, `P` pine, `G` gold, `L` love, `R` rose, `I` iris, `B` base; a space is nothing.
pub fn art_ink(ch: char, dim: bool) -> Option<Ink> {
    if ch == ' ' {
        return None;
    }
    if dim {
        return Some(match ch {
            '.' => Ink::Overlay,
            '#' => Ink::HighlightHigh,
            _ => Ink::HighlightMed,
        });
    }
    Some(match ch {
        '#' => Ink::Text,
        '+' => Ink::Subtle,
        'h' => Ink::HighlightHigh,
        'o' => Ink::HighlightMed,
        '.' => Ink::Overlay,
        'm' => Ink::Muted,
        'F' => Ink::Foam,
        'P' => Ink::Pine,
        'G' => Ink::Gold,
        'L' => Ink::Love,
        'R' => Ink::Rose,
        'I' => Ink::Iris,
        _ => Ink::Base,
    })
}

/// A small picture on a pixel grid, one string per row and one character per art pixel (see
/// [`art_ink`]). Each art pixel is `cell` pixels; runs of one ink are drawn as one rectangle.
pub struct PixelArt {
    rows: Vec<String>,
    cell: f32,
    shadow: bool,
    dim: bool,
    mirror: bool,
}

/// A [`PixelArt`] from rows, 4px art pixels, with the 2px base shadow.
pub fn pixel_art(rows: impl IntoIterator<Item = impl Into<String>>) -> PixelArt {
    PixelArt {
        rows: rows.into_iter().map(Into::into).collect(),
        cell: 4.,
        shadow: true,
        dim: false,
        mirror: false,
    }
}

impl PixelArt {
    /// Logical pixels per art pixel.
    pub fn cell(mut self, cell: f32) -> Self {
        self.cell = cell;
        self
    }
    /// The 2px base shadow (on by default, for the blobs).
    pub fn shadow(mut self, shadow: bool) -> Self {
        self.shadow = shadow;
        self
    }
    /// The dim set (a part that is away): highlight-high and highlight-med.
    pub fn dim(mut self, dim: bool) -> Self {
        self.dim = dim;
        self
    }
    /// Flipped left to right.
    pub fn mirror(mut self, mirror: bool) -> Self {
        self.mirror = mirror;
        self
    }

    fn cols(&self) -> usize {
        self.rows.iter().map(|r| r.chars().count()).max().unwrap_or(0)
    }

    /// `(x, y, w, ink)` runs in art pixels.
    fn runs(&self) -> Vec<(usize, usize, usize, Ink)> {
        let cols = self.cols();
        let mut out = Vec::new();
        for (y, row) in self.rows.iter().enumerate() {
            let mut chars: Vec<char> = row.chars().collect();
            chars.resize(cols, ' ');
            if self.mirror {
                chars.reverse();
            }
            let mut x = 0;
            while x < cols {
                let Some(ink) = art_ink(chars[x], self.dim) else {
                    x += 1;
                    continue;
                };
                let start = x;
                while x < cols && art_ink(chars[x], self.dim) == Some(ink) {
                    x += 1;
                }
                out.push((start, y, x - start, ink));
            }
        }
        out
    }
}

impl<'a, M: 'a> From<PixelArt> for Element<'a, M> {
    fn from(a: PixelArt) -> Self {
        let runs = a.runs();
        let u = a.cell;
        let drop = if a.shadow { SHADOW_FREE } else { 0. };
        let (w, h) = (a.cols() as f32 * u + drop, a.rows.len() as f32 * u + drop);
        shape(w, h, move |r, b| {
            let (bx, by) = (b.x.round(), b.y.round());
            if drop > 0. {
                for &(x, y, n, _) in &runs {
                    sq(
                        r,
                        bx + x as f32 * u + drop,
                        by + y as f32 * u + drop,
                        n as f32 * u,
                        u,
                        Ink::Base,
                    );
                }
            }
            for &(x, y, n, ink) in &runs {
                sq(r, bx + x as f32 * u, by + y as f32 * u, n as f32 * u, u, ink);
            }
        })
    }
}

/// The kit's named pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    /// A cloud (weather).
    Cloud,
    /// A gold bell (notifications).
    Bell,
    /// A switch, off.
    ToggleOff,
    /// A switch, on.
    ToggleOn,
    /// A clipboard.
    Clipboard,
    /// Transport: previous.
    Prev,
    /// Transport: play.
    Play,
    /// Transport: pause.
    Pause,
    /// Transport: next.
    Next,
}

impl Glyph {
    /// The rows of the picture.
    pub fn rows(self) -> &'static [&'static str] {
        match self {
            Glyph::Cloud => &[
                "       ####         ",
                "     ########       ",
                "    ##########      ",
                "  ###############   ",
                " ################## ",
                "####################",
                "###################+",
                " #################+ ",
                "  ++++++++++++++++  ",
            ],
            Glyph::Bell => &[
                "     GG     ",
                "   GGGGGG   ",
                "  GGGGGGGG  ",
                "  GGGGGGGG  ",
                "  GGGGGGGG  ",
                "  GGGGGGGG  ",
                " GGGGGGGGGG ",
                "GGGGGGGGGGGG",
                "     GG     ",
            ],
            Glyph::ToggleOff => &[
                " hhhhhhhhhh ",
                "hh........hh",
                "h.+++......h",
                "h.+++......h",
                "h.+++......h",
                "hh........hh",
                " hhhhhhhhhh ",
            ],
            Glyph::ToggleOn => &[
                " FFFFFFFFFF ",
                "FFPPPPPPPPFF",
                "FPPPPPP###PF",
                "FPPPPPP###PF",
                "FPPPPPP###PF",
                "FFPPPPPPPPFF",
                " FFFFFFFFFF ",
            ],
            Glyph::Clipboard => &[
                "   +++++   ",
                "###+###+###",
                "#.........#",
                "#.++++++..#",
                "#.........#",
                "#.++++....#",
                "#.........#",
                "#.+++++++.#",
                "#.........#",
                "#.+++.....#",
                "#.........#",
                "###########",
            ],
            Glyph::Prev => &[
                " #    # ", " #   ## ", " #  ### ", " # #### ", " # #### ", " #  ### ", " #   ## ",
                " #    # ",
            ],
            Glyph::Play => &[
                " #      ", " ##     ", " ###    ", " ####   ", " ####   ", " ###    ", " ##     ",
                " #      ",
            ],
            Glyph::Pause => &[
                " ##  ## ", " ##  ## ", " ##  ## ", " ##  ## ", " ##  ## ", " ##  ## ", " ##  ## ",
                " ##  ## ",
            ],
            Glyph::Next => &[
                " #    # ", " ##   # ", " ###  # ", " #### # ", " #### # ", " ###  # ", " ##   # ",
                " #    # ",
            ],
        }
    }

    /// The picture at its usual size (bell 5px art pixels, the rest 4px, transport 2px).
    pub fn art(self) -> PixelArt {
        let cell = match self {
            Glyph::Bell => 5.,
            Glyph::Prev | Glyph::Play | Glyph::Pause | Glyph::Next => 2.,
            _ => 4.,
        };
        pixel_art(self.rows().iter().copied()).cell(cell)
    }
}

/// Paints a glyph in one ink at `(x, y)`, `cell` pixels per art pixel.
pub fn paint_glyph(r: &mut Renderer, g: Glyph, cell: f32, x: f32, y: f32, ink: Color) {
    for (gy, row) in g.rows().iter().enumerate() {
        for (gx, ch) in row.chars().enumerate() {
            if ch != ' ' {
                sq(r, x + gx as f32 * cell, y + gy as f32 * cell, cell, cell, ink);
            }
        }
    }
}

/// A glyph drawn in one ink.
pub fn glyph_in<'a, M: 'a>(g: Glyph, cell: f32, ink: Color) -> Element<'a, M> {
    let rows = g.rows();
    let n = rows.len();
    let w = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let cells: Vec<(usize, usize)> = rows
        .iter()
        .enumerate()
        .flat_map(|(y, r)| {
            r.chars()
                .enumerate()
                .filter(|(_, c)| *c != ' ')
                .map(move |(x, _)| (x, y))
        })
        .collect();
    shape(w as f32 * cell, n as f32 * cell, move |r, b| {
        for &(x, y) in &cells {
            sq(
                r,
                b.x.round() + x as f32 * cell,
                b.y.round() + y as f32 * cell,
                cell,
                cell,
                ink,
            );
        }
    })
}

/// PixelCells: one square per unit, `filled` of them lit in `ink`, the rest highlight-med.
pub struct Cells {
    count: usize,
    filled: usize,
    lit: Option<usize>,
    ink: Ink,
    large: bool,
    wrap: usize,
}

/// `count` squares, `filled` of them lit.
pub fn cells(count: usize, filled: usize) -> Cells {
    Cells {
        count,
        filled,
        lit: None,
        ink: Ink::Text,
        large: false,
        wrap: 0,
    }
}

impl Cells {
    /// The lit ink (text by default; gold, foam, love by job).
    pub fn ink(mut self, ink: Ink) -> Self {
        self.ink = ink;
        self
    }
    /// 10px squares.
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }
    /// Squares per row.
    pub fn wrap(mut self, per_row: usize) -> Self {
        self.wrap = per_row;
        self
    }
    /// Only square `i` lit (a stepping marker).
    pub fn lit(mut self, i: usize) -> Self {
        self.lit = Some(i);
        self
    }
}

impl<'a, M: 'a> From<Cells> for Element<'a, M> {
    fn from(c: Cells) -> Self {
        let side = if c.large { 10. } else { PIXEL_CELL };
        let pitch = side + PIXEL_GAP;
        let per = if c.wrap > 0 { c.wrap } else { c.count.max(1) };
        let rows = c.count.div_ceil(per).max(1);
        let w = per.min(c.count) as f32 * pitch - PIXEL_GAP;
        let h = rows as f32 * pitch - PIXEL_GAP;
        shape(w.max(0.), h, move |r, b| {
            for i in 0..c.count {
                let on = match c.lit {
                    Some(l) => i == l,
                    None => i < c.filled,
                };
                let ink = if on { c.ink } else { Ink::HighlightMed };
                let (x, y) = ((i % per) as f32 * pitch, (i / per) as f32 * pitch);
                sq(r, b.x.round() + x, b.y.round() + y, side, side, ink);
            }
        })
    }
}

/// PixelRing: 60 squares around a square, 16 a side, starting at the top centre; the first
/// `done` are spent (highlight-med), the rest in `ink`. A countdown or a timer.
pub fn ring<'a, M: 'a>(done: usize, ink: Ink) -> Element<'a, M> {
    let per = 16usize;
    let pitch = PIXEL_CELL + PIXEL_GAP;
    let size = per as f32 * pitch - PIXEL_GAP + 2.;
    shape(size, size, move |r, b| {
        let last = per - 1;
        for i in 0..60 {
            let k = (i + 8) % 60;
            let (x, y) = if k <= last {
                (k, 0)
            } else if k <= 2 * last {
                (last, k - last)
            } else if k <= 3 * last {
                (3 * last - k, last)
            } else {
                (0, 4 * last - k)
            };
            let c = if i < done { Ink::HighlightMed } else { ink };
            sq(
                r,
                b.x.round() + 1. + x as f32 * pitch,
                b.y.round() + 1. + y as f32 * pitch,
                PIXEL_CELL,
                PIXEL_CELL,
                c,
            );
        }
    })
}

/// PixelBattery: the battery in `cell`-pixel units (5 by default), filled in 16 steps.
pub fn battery<'a, M: 'a>(level: f32, ink: Ink, cell: f32) -> Element<'a, M> {
    let steps = 16.;
    let charge = (level.clamp(0., 1.) * steps).round();
    shape(22. * cell, 11. * cell, move |r, b| {
        let (x0, y0, u) = (b.x.round(), b.y.round(), cell);
        let part = |r: &mut Renderer, gx: f32, gy: f32, gw: f32, gh: f32, c: Ink| {
            sq(r, x0 + gx * u, y0 + gy * u, gw * u, gh * u, c)
        };
        part(r, 0., 0., 20., 1., Ink::Text);
        part(r, 0., 10., 20., 1., Ink::Text);
        part(r, 0., 0., 1., 11., Ink::Text);
        part(r, 19., 0., 1., 11., Ink::Text);
        part(r, 20., 3., 2., 5., Ink::Text);
        if charge > 0. {
            part(r, 2., 2., charge, 7., ink);
        }
        if charge < steps {
            part(r, 2. + charge, 2., steps - charge, 7., Ink::HighlightMed);
        }
    })
}

/// The moon at its phase: 24x24 art pixels of 4px, lit text on overlay, a dithered terminator.
pub fn moon(illumination: f32, waxing: bool) -> PixelArt {
    let f = illumination.clamp(0., 1.);
    let k = 1. - 2. * f;
    let rows = (0..24).map(|y| {
        let dy = y as f32 + 0.5 - 12.;
        (0..24)
            .map(|x| {
                let dx = x as f32 + 0.5 - 12.;
                if dx * dx + dy * dy > 115. {
                    return ' ';
                }
                let side = if waxing { dx } else { -dx };
                let d = side - k * (115. - dy * dy).max(0.).sqrt();
                let lit = f >= 0.985 || (f > 0.015 && (d > 0. || (d > -2. && d <= -1. && (x + y) % 2 == 0)));
                if lit { '#' } else { '.' }
            })
            .collect::<String>()
    });
    pixel_art(rows.collect::<Vec<_>>()).shadow(false)
}

/// The sun on its path: a horizon, the arc in dots and the gold sun at `progress` (0 sunrise,
/// 1 sunset); `up` flips it (the night's path under the line).
pub fn sun_path(progress: f32, up: bool) -> PixelArt {
    let mut grid = vec![vec![' '; 60]; 18];
    let mut put = |x: i32, y: i32, ch: char| {
        let gy = if up { 17 - y } else { y };
        if (0..18).contains(&gy) && (0..60).contains(&x) {
            grid[gy as usize][x as usize] = ch;
        }
    };
    for x in 0..60 {
        put(x, 2, '+');
    }
    let at = |t: f32| {
        (
            (2. + 55. * t).round() as i32,
            (3. + 12. * (std::f32::consts::PI * t).sin()).round() as i32,
        )
    };
    for i in 0..=20 {
        let (x, y) = at(i as f32 / 20.);
        put(x, y, '+');
    }
    let (sx, sy) = at(progress.clamp(0., 1.));
    for dy in -1..=1 {
        for dx in -1..=1 {
            put(sx + dx, sy + dy, 'G');
        }
    }
    pixel_art(
        grid.into_iter()
            .map(|r| r.into_iter().collect::<String>())
            .collect::<Vec<_>>(),
    )
    .shadow(false)
}

/// DayRuler: the day as 24 ticks, the past in text, now in pine (taller), every sixth hour
/// taller; with the `00 06 12 18` caption under it.
pub fn day_ruler<'a, M: 'a>(hour: usize, labels: bool) -> Element<'a, M> {
    let tick = PIXEL_CELL;
    let pitch = tick + 3.;
    let ruler = shape(24. * pitch - 3., 16., move |r, b| {
        for i in 0..24 {
            let now = i == hour;
            let h = if now {
                16.
            } else if i % 6 == 0 {
                14.
            } else {
                tick
            };
            let c = if now {
                Ink::Pine
            } else if i < hour {
                Ink::Text
            } else {
                Ink::HighlightMed
            };
            sq(
                r,
                b.x.round() + i as f32 * pitch,
                b.y.round() + 16. - h,
                tick,
                h,
                c,
            );
        }
    });
    if !labels {
        return ruler;
    }
    Column::with_children([
        ruler,
        free(Role::Code, "00    06    12    18").ink(Ink::Subtle).into(),
    ])
    .spacing(6)
    .into()
}

/// RainColumns: per hour, foam drops (up to 7 for 100%) under a dithered subtle cloud line,
/// the hour under each column. `hours` is `(label, chance 0..100)`.
pub fn rain<'a, M: 'a>(hours: Vec<(String, u8)>) -> Element<'a, M> {
    let n = hours.len();
    let (col_w, gap, col_h, cloud) = (26., 10., 92., 6.);
    let width = (n as f32 * (col_w + gap) - gap).max(0.);
    let drops: Vec<usize> = hours
        .iter()
        .map(|(_, c)| {
            let c = (*c).min(100) as f32;
            if c <= 0. {
                0
            } else {
                ((c * 7. / 100.).round() as usize).max(1)
            }
        })
        .collect();
    let art = shape(width, cloud + col_h - 18., move |r, b| {
        let (x0, y0) = (b.x.round(), b.y.round());
        dither::paint(
            r,
            Rectangle::new(Point::new(x0, y0), Size::new(width, cloud)),
            Ink::Subtle.color(),
            Color::TRANSPARENT,
            2.,
        );
        for (i, &d) in drops.iter().enumerate() {
            let cx = x0 + i as f32 * (col_w + gap);
            for k in 0..d {
                let x = if k % 2 == 1 { 6. } else { 0. };
                sq(r, cx + x, y0 + cloud + 4. + k as f32 * 10., 2., 6., Ink::Foam);
            }
        }
    });
    let labels = Row::with_children(
        hours
            .into_iter()
            .map(|(h, _)| free(Role::Caption, h).ink(Ink::Subtle).width(col_w).into()),
    )
    .spacing(gap);
    Column::with_children([art, labels.into()]).into()
}

/// A spark: 6px columns 2px apart, 40px high, in foam (or iris). Values are 0..1.
pub fn spark<'a, M: 'a>(values: Vec<f32>, iris: bool) -> Element<'a, M> {
    let ink = if iris { Ink::Iris } else { Ink::Foam };
    let w = (values.len() as f32 * 8. - 2.).max(0.);
    shape(w, 40., move |r, b| {
        for (i, v) in values.iter().enumerate() {
            let h = (v.clamp(0., 1.) * 40.).round().max(1.);
            sq(r, b.x.round() + i as f32 * 8., b.y.round() + 40. - h, 6., h, ink);
        }
    })
}

/// MirrorSpark: two series on one subtle baseline, foam going down (above the line, growing
/// up) and iris going up (below it): download and upload.
pub fn mirror<'a, M: 'a>(down: Vec<f32>, up: Vec<f32>) -> Element<'a, M> {
    let n = down.len().max(up.len());
    let w = (n as f32 * 8. - 2.).max(0.);
    shape(w, 48. + 5. + 48., move |r, b| {
        let (x0, y0) = (b.x.round(), b.y.round());
        for (i, v) in down.iter().enumerate() {
            let h = (v.clamp(0., 1.) * 48.).round();
            sq(r, x0 + i as f32 * 8., y0 + 48. - h, 6., h, Ink::Foam);
        }
        sq(r, x0, y0 + 50., w, 1., Ink::Subtle);
        for (i, v) in up.iter().enumerate() {
            let h = (v.clamp(0., 1.) * 48.).round();
            sq(r, x0 + i as f32 * 8., y0 + 53., 6., h, Ink::Iris);
        }
    })
}

/// Hourly bars: equal columns 4px apart in 56px, a foam bar over an 11px ink-muted label each.
pub fn hourly<'a, M: 'a>(bars: Vec<(String, f32)>) -> Element<'a, M> {
    Row::with_children(bars.into_iter().map(|(label, v)| {
        let bar = deco(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .under(move |r, b| {
                let h = (v.clamp(0., 1.) * b.height).round();
                sq(r, b.x, b.y + b.height - h, b.width, h, Ink::Foam);
            });
        Column::with_children([bar.into(), text(Role::Badge, label).ink(Ink::InkMuted).into()])
            .spacing(2)
            .align_x(iced::Alignment::Center)
            .width(Length::FillPortion(1))
            .into()
    }))
    .spacing(4)
    .height(56)
    .width(Length::Fill)
    .into()
}

/// PlayLine: a 2px line, solid text up to the 8px rose head, dashed subtle after it.
pub fn playline<'a, M: 'a>(fraction: f32) -> Element<'a, M> {
    deco(Space::new().width(Length::Fill).height(8))
        .width(Length::Fill)
        .height(8)
        .under(move |r, b| {
            let room = b.width - 8.;
            let at = (room * fraction.clamp(0., 1.)).round();
            let (x0, y) = (b.x.round(), b.y.round() + 3.);
            sq(r, x0, y, at, 2., Ink::Text);
            sq(r, x0 + at, b.y.round(), 8., 8., Ink::Rose);
            let x = x0 + at + 8.;
            let rest = b.x + b.width - x;
            match draw::dashes(x, rest, 2.) {
                Some(dashes) => dashes.for_each(|(x, w)| sq(r, x, y, w, 2., Ink::Subtle)),
                None => sq(r, x, y, rest, 2., Ink::Subtle),
            }
        })
        .into()
}

/// TextBar: htop's bar in text, `[|||····]`, the filled part in `ink`.
pub fn text_bar<'a, M: 'a>(value: f32, n: usize, ink: Ink) -> Element<'a, M> {
    let filled = ((value.clamp(0., 1.) * n as f32).round() as usize).min(n);
    crate::text::rich([
        crate::text::seg("[", Ink::Text),
        crate::text::seg("|".repeat(filled), ink),
        crate::text::seg("·".repeat(n - filled), Ink::HighlightHigh),
        crate::text::seg("]", Ink::Text),
    ])
}

/// The block cursor that ends a line: 8x16 in text, never blinking.
pub fn block_cursor<'a, M: 'a>() -> Element<'a, M> {
    shape(8., 16., |r, b| draw::rect(r, b, Ink::Text))
}

/// PixelCheck: the vim todo's 12px square, a pine dot ringed in base when checked; a click,
/// Enter or Space sends `on_toggle`.
pub fn pixel_check<'a, M: Message + 'a>(checked: bool, on_toggle: M) -> Element<'a, M> {
    press(Space::new().width(12).height(12))
        .on_press(on_toggle)
        .ring(Ring::Outside)
        .paint(move |r, b, _| {
            if checked {
                draw::rect(r, b, Ink::Pine);
                draw::rect(r, draw::inset(b, 1.), Ink::Base);
                draw::rect(r, draw::inset(b, 3.), Ink::Pine);
            } else {
                draw::outline(r, b, 1., Ink::Text);
            }
        })
        .into()
}

/// A todo line: the check, the words (subtle when done), 10px apart.
pub fn todo<'a, M: Message + 'a>(words: impl Into<String>, done: bool, on_toggle: M) -> Element<'a, M> {
    row![
        pixel_check(done, on_toggle),
        text(Role::Body, words).ink(if done { Ink::Subtle } else { Ink::Text }),
    ]
    .spacing(10)
    .align_y(iced::Alignment::Center)
    .height(24)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn art_merges_runs() {
        let a = pixel_art(["##..", " GG "]);
        assert_eq!(
            a.runs(),
            vec![
                (0, 0, 2, Ink::Text),
                (2, 0, 2, Ink::Overlay),
                (1, 1, 2, Ink::Gold)
            ]
        );
        assert_eq!(a.mirror(true).runs()[0], (0, 0, 2, Ink::Overlay));
    }

    #[test]
    fn moon_is_round_and_full_when_full() {
        let rows = moon(1., true).rows;
        assert_eq!(rows.len(), 24);
        assert!(rows[12].contains('#') && !rows[12].contains('.'));
        assert!(moon(0., true).rows[12].chars().all(|c| c != '#'));
    }
}
