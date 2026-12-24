//! The layouts the picker offers, the zones they cut a screen into, and where the picker's
//! parts go. All in logical pixels, from the Snap boards of the desktop canvas.

use smithay::utils::{Logical, Point, Rectangle, Size};

use crate::alttab::layout::{FOOTER_H, FRAME, LINE_H};
use crate::config::action::Edge;
use crate::render::look::Look;

/// A screen's whole width or height. Halves, thirds and quarters of it are whole numbers, and a
/// pixel of any screen turned into a share of it and back is the same pixel.
pub const UNIT: i32 = 30240;

/// A part of a screen's usable area, as shares of it (0 to [`UNIT`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zone {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

const HALF: i32 = UNIT / 2;
const THIRD: i32 = UNIT / 3;
const QUARTER: i32 = UNIT / 4;

const fn zone(x0: i32, y0: i32, x1: i32, y1: i32) -> Zone {
    Zone { x0, y0, x1, y1 }
}

/// A column from top to bottom.
const fn column(x0: i32, x1: i32) -> Zone {
    zone(x0, 0, x1, UNIT)
}

/// Where the share `at` of `len` pixels from `start` falls, when zones are `gap` apart: the
/// start of what comes after it. What comes before ends a gap earlier.
fn to_px(at: i32, start: i32, len: i32, gap: i32) -> i32 {
    start + (at as f64 * (len + gap) as f64 / UNIT as f64).round() as i32
}

/// The share of `len` pixels from `start` that [`to_px`] puts at `px`.
pub fn to_share(px: i32, start: i32, len: i32, gap: i32) -> i32 {
    let share = (px - start) as f64 * UNIT as f64 / (len + gap).max(1) as f64;
    (share.round() as i32).clamp(0, UNIT)
}

impl Zone {
    pub const WHOLE: Zone = zone(0, 0, UNIT, UNIT);

    /// The zone's pixels in `area`, `gap` away from its edges and from other zones.
    pub fn rect(self, area: Rectangle<i32, Logical>, gap: i32) -> Rectangle<i32, Logical> {
        let a = crate::wm::geometry::shrink(area, gap);
        let (x0, x1) = (
            to_px(self.x0, a.loc.x, a.size.w, gap),
            to_px(self.x1, a.loc.x, a.size.w, gap) - gap,
        );
        let (y0, y1) = (
            to_px(self.y0, a.loc.y, a.size.h, gap),
            to_px(self.y1, a.loc.y, a.size.h, gap) - gap,
        );
        Rectangle::new((x0, y0).into(), ((x1 - x0).max(1), (y1 - y0).max(1)).into())
    }
}

impl From<Edge> for Zone {
    fn from(edge: Edge) -> Zone {
        match edge {
            Edge::Left => column(0, HALF),
            Edge::Right => column(HALF, UNIT),
            Edge::Top => zone(0, 0, UNIT, HALF),
            Edge::Bottom => zone(0, HALF, UNIT, UNIT),
            Edge::TopLeft => zone(0, 0, HALF, HALF),
            Edge::TopRight => zone(HALF, 0, UNIT, HALF),
            Edge::BottomLeft => zone(0, HALF, HALF, UNIT),
            Edge::BottomRight => zone(HALF, HALF, UNIT, UNIT),
        }
    }
}

/// What the landing frame calls an edge's zone.
pub fn edge_name(edge: Edge) -> &'static str {
    match edge {
        Edge::Left => "the left half",
        Edge::Right => "the right half",
        Edge::Top => "the top half",
        Edge::Bottom => "the bottom half",
        Edge::TopLeft => "the top left quarter",
        Edge::TopRight => "the top right quarter",
        Edge::BottomLeft => "the bottom left quarter",
        Edge::BottomRight => "the bottom right quarter",
    }
}

/// A way to cut a screen.
#[derive(Debug, PartialEq)]
pub struct Layout {
    pub name: &'static str,
    /// Each zone and what the landing frame calls it, in the order of their numbers.
    pub zones: &'static [(Zone, &'static str)],
}

pub const WHOLE_NAME: &str = "the whole screen";

const HALVES: Layout = Layout {
    name: "halves",
    zones: &[
        (column(0, HALF), "the left half"),
        (column(HALF, UNIT), "the right half"),
    ],
};
const THIRDS: Layout = Layout {
    name: "thirds",
    zones: &[
        (column(0, THIRD), "the left third"),
        (column(THIRD, 2 * THIRD), "the middle third"),
        (column(2 * THIRD, UNIT), "the right third"),
    ],
};
const WHOLE: Layout = Layout {
    name: "whole screen",
    zones: &[(Zone::WHOLE, WHOLE_NAME)],
};

const LAYOUTS: [Layout; 6] = [
    HALVES,
    THIRDS,
    Layout {
        name: "wide and narrow",
        zones: &[
            (column(0, 2 * THIRD), "the wide zone"),
            (column(2 * THIRD, UNIT), "the narrow zone"),
        ],
    },
    Layout {
        name: "main and stack",
        zones: &[
            (column(0, HALF), "the main zone"),
            (zone(HALF, 0, UNIT, HALF), "the top of the stack"),
            (zone(HALF, HALF, UNIT, UNIT), "the bottom of the stack"),
        ],
    },
    Layout {
        name: "quarters",
        zones: &[
            (zone(0, 0, HALF, HALF), "the top left quarter"),
            (zone(HALF, 0, UNIT, HALF), "the top right quarter"),
            (zone(0, HALF, HALF, UNIT), "the bottom left quarter"),
            (zone(HALF, HALF, UNIT, UNIT), "the bottom right quarter"),
        ],
    },
    WHOLE,
];

const WIDE_LAYOUTS: [Layout; 6] = [
    THIRDS,
    Layout {
        name: "middle and sides",
        zones: &[
            (column(0, QUARTER), "the left side"),
            (column(QUARTER, 3 * QUARTER), "the middle"),
            (column(3 * QUARTER, UNIT), "the right side"),
        ],
    },
    Layout {
        name: "four columns",
        zones: &[
            (column(0, QUARTER), "the first column"),
            (column(QUARTER, HALF), "the second column"),
            (column(HALF, 3 * QUARTER), "the third column"),
            (column(3 * QUARTER, UNIT), "the last column"),
        ],
    },
    HALVES,
    Layout {
        name: "main and stack",
        zones: &[
            (column(0, 2 * THIRD), "the main zone"),
            (zone(2 * THIRD, 0, UNIT, HALF), "the top of the stack"),
            (zone(2 * THIRD, HALF, UNIT, UNIT), "the bottom of the stack"),
        ],
    },
    WHOLE,
];

/// The layouts for a screen of this size: 21:9 and wider has its own.
pub fn layouts_for(screen: Size<i32, Logical>) -> &'static [Layout] {
    if screen.w * 9 >= screen.h * 21 {
        &WIDE_LAYOUTS
    } else {
        &LAYOUTS
    }
}

/// From the usable area's top to the picker of a drag.
const DRAG_TOP: i32 = 12;
/// From the usable area's top to the picker of the key, as a share of its height.
const KEY_TOP: f64 = 0.25;
/// Around the rows inside the frame.
const PAD: i32 = 16;
/// A tile's outline is this far outside its zones.
pub const OUTLINE: i32 = 4;
/// Between two tiles.
const TILE_GAP: i32 = 16;
/// Between the rows.
const ROW_GAP: i32 = 12;
/// The gap between zones in a tile.
const CUT: i32 = 4;
/// How far the pointer may leave a drag's picker before it is put back.
const REACH: i32 = 48;

/// Where the picker's parts are on one output, in global logical coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    pub panel: Rectangle<i32, Logical>,
    /// Each layout as a small screen, in the order of the list.
    pub tiles: Vec<Rectangle<i32, Logical>>,
    /// The line saying what is placed (key only).
    pub prompt: Point<i32, Logical>,
    /// The hint under the tiles (drag), or the key hints' row.
    pub footer: Rectangle<i32, Logical>,
}

impl Geometry {
    /// The picker on a `screen` with this usable `area`, for a key press or for a drag. No
    /// narrower than `footer_w`, if there is room.
    pub fn new(
        screen: Rectangle<i32, Logical>,
        area: Rectangle<i32, Logical>,
        key: bool,
        count: usize,
        footer_w: i32,
        look: Look,
    ) -> Geometry {
        let px = |length| look.px(length);
        let (pad, tile_gap, row_gap, line_h) = (px(PAD), px(TILE_GAP), px(ROW_GAP), px(LINE_H));
        let n = count.max(1) as i32;
        let chrome = 2 * (FRAME + pad + OUTLINE) + (n - 1) * tile_gap;
        // The tiles have the screen's shape: this long, or as long as fits.
        let long = px(if key { 192 } else { 120 });
        let long = long.min((area.size.w - chrome) / n).max(16);
        let (w, h) = (screen.size.w.max(1), screen.size.h.max(1));
        let tile = if w >= h {
            Size::from((long, (long * h / w).max(16)))
        } else {
            Size::from((long * w / h, long))
        };
        let row_w = n * tile.w + (n - 1) * tile_gap;
        let sides = 2 * (FRAME + pad);
        let panel_w = footer_w.min(area.size.w - sides).max(row_w + 2 * OUTLINE) + sides;
        // Rows, from the panel's top.
        let prompt_y = FRAME + pad;
        let tiles_y = OUTLINE
            + if key {
                prompt_y + line_h + row_gap
            } else {
                FRAME + pad
            };
        let below = tiles_y + tile.h + OUTLINE;
        let (footer_y, footer_h) = if key {
            // The names, then the hints on their line.
            (below + row_gap / 2 + line_h + row_gap, px(FOOTER_H))
        } else {
            (below + row_gap, line_h)
        };
        let panel_h = footer_y + footer_h + if key { px(5) } else { row_gap } + FRAME;
        let x = area.loc.x + (area.size.w - panel_w) / 2;
        let y = area.loc.y
            + if key {
                (area.size.h as f64 * KEY_TOP).round() as i32
            } else {
                px(DRAG_TOP)
            };
        // Too tall for a tiny screen: keep it on.
        let y = y.min(area.loc.y + (area.size.h - panel_h).max(0));
        let first = x + (panel_w - row_w) / 2;
        let side = FRAME + if key { px(5) } else { pad };
        Geometry {
            panel: Rectangle::new((x, y).into(), (panel_w, panel_h).into()),
            tiles: (0..count as i32)
                .map(|i| Rectangle::new((first + i * (tile.w + tile_gap), y + tiles_y).into(), tile))
                .collect(),
            prompt: (x + FRAME + pad, y + prompt_y).into(),
            footer: Rectangle::new(
                (x + side, y + footer_y).into(),
                (panel_w - 2 * side, footer_h).into(),
            ),
        }
    }

    /// The tile and the zone in it under `at`: every pixel of a tile belongs to a zone.
    pub fn hit(&self, layouts: &[Layout], at: Point<f64, Logical>) -> Option<(usize, usize)> {
        let i = self.tiles.iter().position(|t| {
            Rectangle::new(
                (t.loc.x - OUTLINE, t.loc.y - OUTLINE).into(),
                (t.size.w + 2 * OUTLINE, t.size.h + 2 * OUTLINE).into(),
            )
            .to_f64()
            .contains(at)
        })?;
        let t = self.tiles[i];
        let share = |p: f64, start: i32, len: i32| {
            ((p - start as f64) / len as f64 * UNIT as f64).clamp(0., (UNIT - 1) as f64) as i32
        };
        let (x, y) = (share(at.x, t.loc.x, t.size.w), share(at.y, t.loc.y, t.size.h));
        let zone = layouts
            .get(i)?
            .zones
            .iter()
            .position(|(z, _)| (z.x0..z.x1).contains(&x) && (z.y0..z.y1).contains(&y))?;
        Some((i, zone))
    }

    /// Whether a drag's pointer is still near the picker, that came out when the pointer was at
    /// `from`: near the panel, or on the way to it along the top edge.
    pub fn in_reach(&self, from: Point<f64, Logical>, at: Point<f64, Logical>) -> bool {
        let p = self.panel.to_f64();
        let reach = REACH as f64;
        let left = p.loc.x.min(from.x) - reach;
        let right = (p.loc.x + p.size.w).max(from.x) + reach;
        (left..right).contains(&at.x) && at.y < p.loc.y + p.size.h + reach
    }
}

/// A zone's box in its tile.
pub fn zone_in_tile(zone: Zone, tile: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let outer = Rectangle::new(
        (tile.loc.x - CUT, tile.loc.y - CUT).into(),
        (tile.size.w + 2 * CUT, tile.size.h + 2 * CUT).into(),
    );
    zone.rect(outer, CUT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
        Rectangle::new((x, y).into(), (w, h).into())
    }

    #[test]
    fn zones_keep_the_gap() {
        let area = r(0, 0, 1000, 800);
        let edge = |e: Edge, gap| Zone::from(e).rect(area, gap);
        assert_eq!(edge(Edge::Left, 0), r(0, 0, 500, 800));
        assert_eq!(edge(Edge::Right, 0), r(500, 0, 500, 800));
        assert_eq!(edge(Edge::BottomRight, 0), r(500, 400, 500, 400));
        assert_eq!(edge(Edge::Left, 10), r(10, 10, 485, 780));
        assert_eq!(edge(Edge::Right, 10), r(505, 10, 485, 780));
    }

    #[test]
    fn every_layout_covers_the_screen_once() {
        for layouts in [&LAYOUTS, &WIDE_LAYOUTS] {
            for l in layouts {
                for (w, h, gap) in [(1920, 1040, 8), (1366, 737, 0), (3440, 1401, 5)] {
                    let area = r(0, 40, w, h);
                    let rects: Vec<_> = l.zones.iter().map(|(z, _)| z.rect(area, gap)).collect();
                    for (i, a) in rects.iter().enumerate() {
                        for b in &rects[i + 1..] {
                            assert!(!a.overlaps(*b), "{}: {a:?} {b:?}", l.name);
                        }
                    }
                    let shares: i64 = l
                        .zones
                        .iter()
                        .map(|(z, _)| i64::from(z.x1 - z.x0) * i64::from(z.y1 - z.y0))
                        .sum();
                    assert_eq!(shares, i64::from(UNIT) * i64::from(UNIT), "{}", l.name);
                }
            }
        }
    }

    #[test]
    fn a_pixel_survives_as_a_share() {
        for (len, gap) in [(1920, 0), (1904, 8), (7680, 3), (1367, 1)] {
            for px in 0..=len {
                assert_eq!(to_px(to_share(px, 0, len, gap), 0, len, gap), px, "{px} of {len}");
            }
        }
    }

    #[test]
    fn wide_screens_have_their_own_layouts() {
        assert_eq!(layouts_for((1920, 1080).into())[0].name, "halves");
        assert_eq!(layouts_for((1080, 1920).into())[0].name, "halves");
        assert_eq!(layouts_for((2560, 1080).into())[0].name, "thirds");
        assert_eq!(layouts_for((3440, 1440).into())[2].name, "four columns");
    }

    #[test]
    fn the_picker_fits_and_every_zone_can_be_hit() {
        for (w, h) in [(1920, 1080), (3440, 1440), (1080, 1920), (1280, 720), (800, 600)] {
            for key in [true, false] {
                let screen = r(100, 0, w, h);
                let area = r(100, 40, w, h - 40);
                let layouts = layouts_for(screen.size);
                let g = Geometry::new(screen, area, key, layouts.len(), 0, Look::default());
                assert!(area.contains_rect(g.panel), "{w}x{h} {key}: {:?}", g.panel);
                for (i, l) in layouts.iter().enumerate() {
                    for (j, (z, _)) in l.zones.iter().enumerate() {
                        let c = crate::wm::geometry::center(zone_in_tile(*z, g.tiles[i]));
                        assert_eq!(g.hit(layouts, c.to_f64()), Some((i, j)), "{w}x{h} {}", l.name);
                    }
                }
                assert_eq!(g.hit(layouts, g.panel.loc.to_f64()), None);
            }
        }
    }
}
