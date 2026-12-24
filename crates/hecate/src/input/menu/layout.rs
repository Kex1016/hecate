//! Where the window menu's parts go. All in the menu's own units, which larger text stretches,
//! from the top left of its screen.

use smithay::utils::{Logical, Point, Rectangle, Size};

use crate::alttab::layout::KEYCAP_H;

pub type Rect = Rectangle<i32, Logical>;

/// The menu and what opens beside it.
pub const WIDTH: i32 = 320;
pub const SUB_WIDTH: i32 = 290;
pub const ROW_H: i32 = 24;
/// The box's line, and the room above and below the rows.
const EDGE: i32 = 1 + 4;
/// A rule between rows, with its room.
const RULE_H: i32 = 4 + 1 + 4;
/// The hairline over the key hints, and their line.
const FOOT_H: i32 = 4 + 1 + KEYCAP_H + 2;
/// How far the box beside the menu lies over it.
const OVERLAP: i32 = 4;

/// One box of rows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Block {
    pub panel: Rect,
    /// By row; None for one that is scrolled out of view.
    pub rows: Vec<Option<Rect>>,
    pub rules: Vec<Rect>,
    /// The key hints, their hairline included.
    pub foot: Option<Rect>,
}

/// What a box holds: for each row whether a rule goes above it, and whether there are key hints.
#[derive(Debug, Clone, Copy)]
pub struct Shape<'a> {
    pub ruled: &'a [bool],
    pub width: i32,
    pub foot: bool,
}

impl Shape<'_> {
    fn row_height(&self, i: usize, first: usize) -> i32 {
        // No rule above the first row in view.
        ROW_H + if self.ruled[i] && i > first { RULE_H } else { 0 }
    }

    fn chrome(&self) -> i32 {
        2 * EDGE + if self.foot { FOOT_H } else { 0 }
    }

    /// How many rows fit in `room` from `first` on: at least one.
    fn fit(&self, first: usize, room: i32) -> usize {
        let mut left = room - self.chrome();
        (first..self.ruled.len())
            .take_while(|i| {
                left -= self.row_height(*i, first);
                left >= 0
            })
            .count()
            .max(1)
    }

    /// The first row to show so that `at` is in view, moving as little as possible from `first`.
    pub fn scroll(&self, first: usize, at: Option<usize>, room: i32) -> usize {
        let count = self.ruled.len();
        let mut first = first.min(count.saturating_sub(1));
        if let Some(at) = at {
            first = first.min(at);
            while first < at && first + self.fit(first, room) <= at {
                first += 1;
            }
        }
        // Nothing left empty at the end.
        while first > 0 && first - 1 + self.fit(first - 1, room) >= count {
            first -= 1;
        }
        first
    }

    fn size(&self, first: usize, room: i32) -> Size<i32, Logical> {
        let shown = first..first + self.fit(first, room);
        let rows: i32 = shown
            .take_while(|i| *i < self.ruled.len())
            .map(|i| self.row_height(i, first))
            .sum();
        (self.width, rows + self.chrome()).into()
    }

    /// The box with its top left at `at`, moved to stay in `area`.
    fn at(&self, first: usize, at: Point<i32, Logical>, area: Rect) -> Block {
        let size = self.size(first, area.size.h);
        let panel = Rect::new(crate::wm::geometry::clamp_into(area, Rect::new(at, size)), size);
        let (x, w) = (panel.loc.x + 1, size.w - 2);
        let mut y = panel.loc.y + EDGE;
        let shown = first..first + self.fit(first, area.size.h);
        let mut rules = Vec::new();
        let rows = (0..self.ruled.len())
            .map(|i| {
                shown.contains(&i).then(|| {
                    if self.row_height(i, first) > ROW_H {
                        rules.push(Rect::new((x, y + 4).into(), (w, 1).into()));
                        y += RULE_H;
                    }
                    y += ROW_H;
                    Rect::new((x, y - ROW_H).into(), (w, ROW_H).into())
                })
            })
            .collect();
        let foot = Rect::new((x, y + 4).into(), (w, FOOT_H - 4).into());
        Block {
            panel,
            rows,
            rules,
            foot: self.foot.then_some(foot),
        }
    }

    /// The menu for the pointer at `at`: just below its tip, or above it near the bottom.
    pub fn at_pointer(&self, first: usize, at: Point<i32, Logical>, area: Rect) -> Block {
        let h = self.size(first, area.size.h).h;
        let below = at.y + 6;
        let above = at.y - 6 - h;
        let y = if below + h > area.loc.y + area.size.h && above >= area.loc.y {
            above
        } else {
            below
        };
        self.at(first, (at.x - 8, y).into(), area)
    }

    /// The menu hanging from a window's label, `corner` being the frame's top left.
    pub fn at_label(&self, first: usize, corner: Point<i32, Logical>, area: Rect) -> Block {
        self.at(first, corner + Point::new(20, 20), area)
    }

    /// The box beside `row` of the menu `menu`: on its right, else on its left, else over it. Its
    /// first row is level with `row`, so the pointer can go straight across.
    pub fn beside(&self, first: usize, menu: Rect, row: Rect, area: Rect) -> Block {
        let right = menu.loc.x + menu.size.w - OVERLAP;
        let left = menu.loc.x + OVERLAP - self.width;
        let x = if right + self.width > area.loc.x + area.size.w && left >= area.loc.x {
            left
        } else {
            right
        };
        self.at(first, (x, row.loc.y - EDGE).into(), area)
    }
}

impl Block {
    pub fn row_at(&self, at: Point<f64, Logical>) -> Option<usize> {
        let on = |r: &Option<Rect>| r.is_some_and(|r| r.to_f64().contains(at));
        self.rows.iter().position(on)
    }

    pub fn contains(&self, at: Point<f64, Logical>) -> bool {
        self.panel.to_f64().contains(at)
    }

    /// Whether a pointer that went from `from` to `to` is on its way to this box: inside the
    /// triangle between where it was and the box's near side. The rows it crosses then don't
    /// open what is theirs.
    pub fn aimed_at(&self, from: Point<f64, Logical>, to: Point<f64, Logical>) -> bool {
        let p = self.panel.to_f64();
        let near = if from.x < p.loc.x + p.size.w / 2. {
            p.loc.x
        } else {
            p.loc.x + p.size.w
        };
        let (whole, gone) = (near - from.x, to.x - from.x);
        if whole == 0. || gone == 0. || gone.signum() != whole.signum() || gone.abs() > whole.abs() {
            return false;
        }
        let part = gone / whole;
        let edge = |corner: f64| from.y + (corner - from.y) * part;
        (edge(p.loc.y)..=edge(p.loc.y + p.size.h)).contains(&to.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect::new((0, 40).into(), (1920, 1040).into())
    }

    fn shape(ruled: &[bool], width: i32) -> Shape<'_> {
        Shape {
            ruled,
            width,
            foot: false,
        }
    }

    #[test]
    fn rows_follow_each_other_with_rules_between() {
        let b = shape(&[false, true, false], WIDTH).at_pointer(0, (100, 100).into(), area());
        assert_eq!(
            b.panel,
            Rect::new((92, 106).into(), (320, 2 * 5 + 3 * 24 + 9).into())
        );
        let ys: Vec<i32> = b.rows.iter().map(|r| r.unwrap().loc.y).collect();
        assert_eq!(ys, [111, 111 + 24 + 9, 111 + 48 + 9]);
        assert_eq!(b.rules, [Rect::new((93, 139).into(), (318, 1).into())]);
        assert_eq!(b.row_at((200., 112.).into()), Some(0));
        assert_eq!(b.row_at((200., 140.).into()), None, "on the rule");
    }

    #[test]
    fn it_stays_on_the_screen() {
        let ruled = [false; 10];
        let s = shape(&ruled, WIDTH);
        let b = s.at_pointer(0, (1910, 1070).into(), area());
        assert_eq!(b.panel.loc.x + b.panel.size.w, 1920);
        assert!(b.panel.loc.y + b.panel.size.h <= 1070, "above the pointer");
        // The box beside it goes to the other side.
        let row = b.rows[6].unwrap();
        let sub = shape(&ruled, SUB_WIDTH).beside(0, b.panel, row, area());
        assert!(sub.panel.loc.x < b.panel.loc.x);
        // Room for neither: over the menu, still whole.
        let small = Rect::new((0, 40).into(), (400, 400).into());
        let b = s.at_pointer(0, (30, 60).into(), small);
        let sub = shape(&ruled, SUB_WIDTH).beside(0, b.panel, b.rows[6].unwrap(), small);
        assert!(small.contains_rect(sub.panel) && small.contains_rect(b.panel));
    }

    #[test]
    fn a_long_list_scrolls_to_the_row() {
        let ruled = [false; 40];
        let s = shape(&ruled, WIDTH);
        let small = Rect::new((0, 0).into(), (400, 10 + 5 * 24).into());
        assert_eq!(s.scroll(0, Some(4), small.size.h), 0);
        assert_eq!(s.scroll(0, Some(7), small.size.h), 3);
        assert_eq!(s.scroll(3, Some(2), small.size.h), 2);
        assert_eq!(s.scroll(39, None, small.size.h), 35, "nothing empty at the end");
        let b = s.at_pointer(3, (0, 0).into(), small);
        let shown: Vec<usize> = (0..40).filter(|i| b.rows[*i].is_some()).collect();
        assert_eq!(shown, [3, 4, 5, 6, 7]);
        assert!(small.contains_rect(b.panel));
    }

    #[test]
    fn the_way_to_the_box_beside_it() {
        let block = Block {
            panel: Rect::new((400, 100).into(), (290, 240).into()),
            ..Default::default()
        };
        let from = (200., 110.).into();
        assert!(block.aimed_at(from, (210., 114.).into()));
        assert!(!block.aimed_at(from, (202., 130.).into()), "down the menu");
        assert!(!block.aimed_at(from, (190., 110.).into()), "away from it");
        assert!(!block.aimed_at(from, (200., 120.).into()));
    }
}
