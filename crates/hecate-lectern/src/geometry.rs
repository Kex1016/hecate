//! Where every page is: one column of pages, or pairs of them with the cover alone.
//!
//! Lengths are logical pixels. `y` counts from the top of the whole document; it is an `f64`
//! because a file may have a hundred thousand pages. `x` counts from the middle of the column, so
//! pages of different widths are centred on 0.

use std::ops::Range;

use hecate_lectern_engine::{PageInfo, Rect, Rotation};

/// Between two pages, and above the first and below the last.
pub const GAP: f32 = 16.;
/// Between the two pages of a pair.
pub const PAIR_GAP: f32 = 4.;
/// Left and right of a page that fits the width.
pub const SIDE: f32 = 24.;
/// Logical pixels in a point at 100 %: 96 to the inch.
pub const ACTUAL: f32 = 96. / 72.;

/// A page's place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f64,
    pub width: f32,
    pub height: f32,
}

impl Place {
    pub fn bottom(&self) -> f64 {
        self.y + f64::from(self.height)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Geometry {
    /// In points, as the file shows them.
    sizes: Vec<(f32, f32)>,
    /// Where each row begins, and one more for the end.
    tops: Vec<f64>,
    width: f32,
    scale: f32,
    rotation: Rotation,
    pairs: bool,
}

impl Geometry {
    /// `sizes` holds a page for each page of the document.
    pub fn new(sizes: Vec<(f32, f32)>, rotation: Rotation, pairs: bool, scale: f32) -> Self {
        let mut g = Geometry {
            sizes,
            rotation,
            pairs,
            ..Geometry::default()
        };
        g.set_scale(scale);
        g
    }

    pub fn page_count(&self) -> u32 {
        self.sizes.len() as u32
    }

    pub fn rotation(&self) -> Rotation {
        self.rotation
    }

    pub fn pairs(&self) -> bool {
        self.pairs
    }

    /// Logical pixels a point.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.arrange();
    }

    pub fn set_rotation(&mut self, rotation: Rotation) {
        self.rotation = rotation;
        self.arrange();
    }

    pub fn set_pairs(&mut self, pairs: bool) {
        self.pairs = pairs;
        self.arrange();
    }

    /// Takes in what is known of the pages from `from` on. True if anything moved.
    pub fn learn(&mut self, from: u32, pages: &[PageInfo]) -> bool {
        let mut changed = false;
        for (have, page) in self.sizes.iter_mut().skip(from as usize).zip(pages) {
            changed |= *have != (page.width, page.height);
            *have = (page.width, page.height);
        }
        if changed {
            self.arrange();
        }
        changed
    }

    fn arrange(&mut self) {
        let mut tops = Vec::with_capacity(self.row_count() + 1);
        let mut y = f64::from(GAP);
        let mut width: f32 = 0.;
        for row in 0..self.row_count() {
            tops.push(y);
            let (w, h) = self.row_size(row, self.scale);
            width = width.max(w);
            y += f64::from(h + GAP);
        }
        tops.push(y);
        self.tops = tops;
        self.width = width;
    }

    /// A page's size in points, turned as the reader turned it.
    pub fn points(&self, page: u32) -> (f32, f32) {
        let (w, h) = self.unturned(page);
        if self.rotation.is_sideways() {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// A page's size in points, before the reader turned it.
    pub fn unturned(&self, page: u32) -> (f32, f32) {
        self.sizes.get(page as usize).copied().unwrap_or((612., 792.))
    }

    pub fn row_count(&self) -> usize {
        let pages = self.sizes.len();
        if self.pairs {
            pages / 2 + usize::from(pages > 0)
        } else {
            pages
        }
    }

    pub fn row_of(&self, page: u32) -> usize {
        if self.pairs {
            (page as usize).div_ceil(2)
        } else {
            page as usize
        }
    }

    pub fn pages_of(&self, row: usize) -> Range<u32> {
        let row = row as u32;
        let pages = if !self.pairs {
            row..row + 1
        } else if row == 0 {
            0..1
        } else {
            2 * row - 1..2 * row + 1
        };
        pages.start.min(self.page_count())..pages.end.min(self.page_count())
    }

    /// A row's size at `scale`.
    fn row_size(&self, row: usize, scale: f32) -> (f32, f32) {
        let mut width = 0.;
        let mut height: f32 = 0.;
        for (i, page) in self.pages_of(row).enumerate() {
            let (w, h) = self.points(page);
            width += w * scale + if i > 0 { PAIR_GAP } else { 0. };
            height = height.max(h * scale);
        }
        (width, height)
    }

    pub fn place(&self, page: u32) -> Place {
        let row = self.row_of(page);
        let (row_width, row_height) = self.row_size(row, self.scale);
        let (w, h) = self.points(page);
        let (width, height) = (w * self.scale, h * self.scale);
        let first = self.pages_of(row).start;
        let before = if page > first {
            self.points(first).0 * self.scale + PAIR_GAP
        } else {
            0.
        };
        Place {
            x: before - row_width / 2.,
            y: self.tops.get(row).copied().unwrap_or(0.) + f64::from((row_height - height) / 2.),
            width,
            height,
        }
    }

    /// The whole column, the space around it included.
    pub fn height(&self) -> f64 {
        self.tops.last().copied().unwrap_or(0.)
    }

    /// The widest row.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// From above to below a row, the space around it included.
    pub fn span(&self, row: usize) -> (f64, f64) {
        let at = |i: usize| self.tops.get(i).copied().unwrap_or_else(|| self.height());
        (at(row) - f64::from(GAP), at(row + 1))
    }

    pub fn row_width(&self, row: usize) -> f32 {
        self.row_size(row, self.scale).0
    }

    /// The row at `y`, or the nearest one.
    pub fn row_at(&self, y: f64) -> usize {
        let rows = self.row_count();
        self.tops[..rows.min(self.tops.len())]
            .partition_point(|top| *top <= y)
            .saturating_sub(1)
    }

    /// The rows that show between two heights.
    pub fn rows_between(&self, from: f64, to: f64) -> Range<usize> {
        if self.row_count() == 0 {
            return 0..0;
        }
        self.row_at(from)..self.row_at(to) + 1
    }

    /// The scale at which the row of `page` fits a stage of this size: its width, or all of it.
    pub fn fitting(&self, page: u32, width: f32, height: f32, whole: bool) -> f32 {
        let row = self.row_of(page);
        let (mut w, h) = self.row_size(row, 1.);
        let mut gaps = PAIR_GAP * (self.pages_of(row).count().max(1) - 1) as f32;
        if self.pairs && gaps == 0. && self.page_count() > 1 {
            // the cover leaves room for the page that isn't beside it, so it is as large as the rest
            gaps = PAIR_GAP;
            w = 2. * w + gaps;
        }
        let across = (width - 2. * SIDE - gaps).max(32.) / (w - gaps).max(1.);
        let down = (height - 2. * GAP).max(32.) / h.max(1.);
        if whole { across.min(down) } else { across }
    }

    /// Where a part of a page (in points, before turning) is, from the page's top left corner.
    pub fn on_page(&self, page: u32, rect: Rect) -> Rect {
        let (w, h) = self.unturned(page);
        let r = self.rotation.rect(rect, w, h);
        let s = self.scale;
        Rect::new(r.left * s, r.top * s, r.right * s, r.bottom * s)
    }

    /// The other way: a point from the page's corner on the stage to the page's own points.
    pub fn off_page(&self, page: u32, x: f32, y: f32) -> (f32, f32) {
        let (w, h) = self.unturned(page);
        let s = self.scale.max(f32::EPSILON);
        self.rotation.point_back(x / s, y / s, w, h)
    }

    /// The page at a point of the column, and the point on it. With `near` the closest page of the
    /// row at that height, else only one that is hit.
    pub fn page_at(&self, x: f32, y: f64, near: bool) -> Option<(u32, f32, f32)> {
        if self.row_count() == 0 {
            return None;
        }
        let pages = self.pages_of(self.row_at(y));
        let on = |page: u32| {
            let p = self.place(page);
            (page, x - p.x, (y - p.y) as f32, p)
        };
        let away = |x: f32, width: f32| (-x).max(x - width).max(0.);
        let (page, px, py, place) = pages
            .map(on)
            .min_by(|a, b| away(a.1, a.3.width).total_cmp(&away(b.1, b.3.width)))?;
        let hit = (0. ..place.width).contains(&px) && (0. ..place.height).contains(&py);
        (hit || near).then_some((page, px, py))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(n: usize) -> Vec<(f32, f32)> {
        vec![(100., 200.); n]
    }

    #[test]
    fn one_column() {
        let g = Geometry::new(pages(3), Rotation::None, false, 2.);
        assert_eq!(g.row_count(), 3);
        assert_eq!(
            g.place(1),
            Place {
                x: -100.,
                y: 16. + 400. + 16.,
                width: 200.,
                height: 400.
            }
        );
        assert_eq!(g.height(), 16. * 4. + 400. * 3.);
        assert_eq!(g.rows_between(0., 10.), 0..1);
        assert_eq!(g.rows_between(500., 900.), 1..3);
        assert_eq!(g.page_at(0., 20., false), Some((0, 100., 4.)));
        assert_eq!(g.page_at(0., 420., false), None, "between two pages");
        assert_eq!(g.page_at(-500., 20., true), Some((0, -400., 4.)));
    }

    #[test]
    fn the_cover_stands_alone() {
        let g = Geometry::new(pages(4), Rotation::None, true, 1.);
        assert_eq!(g.row_count(), 3);
        let rows: Vec<_> = (0..3).map(|r| g.pages_of(r)).collect();
        assert_eq!(rows, [0..1, 1..3, 3..4]);
        assert_eq!((0..4).map(|p| g.row_of(p)).collect::<Vec<_>>(), [0, 1, 1, 2]);
        assert_eq!(g.place(1).x, -102.);
        assert_eq!(g.place(2).x, 2.);
        assert_eq!(g.place(0).x, -50.);
        assert_eq!(Geometry::new(pages(1), Rotation::None, true, 1.).row_count(), 1);
        assert_eq!(Geometry::new(pages(0), Rotation::None, true, 1.).row_count(), 0);
        assert_eq!(Geometry::new(pages(3), Rotation::None, true, 1.).row_count(), 2);
    }

    #[test]
    fn fitting_leaves_the_space_around() {
        let g = Geometry::new(pages(3), Rotation::None, true, 1.);
        let s = g.fitting(1, 448. + PAIR_GAP, 1000., false);
        assert_eq!(s, 2.);
        // the cover is as large as the pages that lie side by side
        assert_eq!(g.fitting(0, 448. + PAIR_GAP, 1000., false), 2.);
        let s = g.fitting(1, 2000., 232., true);
        assert_eq!(s, 1.);
        let turned = Geometry::new(pages(1), Rotation::Quarter, false, 1.);
        assert_eq!(turned.fitting(0, 248., 9999., false), 1.);
    }

    #[test]
    fn a_point_on_a_turned_page_finds_its_way_back() {
        let g = Geometry::new(pages(1), Rotation::Quarter, false, 3.);
        let r = g.on_page(0, Rect::new(10., 20., 12., 24.));
        let (x, y) = g.off_page(0, (r.left + r.right) / 2., (r.top + r.bottom) / 2.);
        assert!((x - 11.).abs() < 1e-3 && (y - 22.).abs() < 1e-3);
    }

    #[test]
    fn sizes_that_come_later_move_what_is_below() {
        let mut g = Geometry::new(pages(3), Rotation::None, false, 1.);
        let same = PageInfo {
            width: 100.,
            height: 200.,
            label: None,
        };
        assert!(!g.learn(0, std::slice::from_ref(&same)));
        let taller = PageInfo { height: 300., ..same };
        assert!(g.learn(1, &[taller.clone(), taller]));
        assert_eq!(g.place(2).y, 16. * 3. + 200. + 300.);
    }
}
