//! Where the parts of the popover are. Everything is counted in `u`, the width of a cell, so the list is the
//! same at every size of the text.

use std::path::Path;
use std::time::SystemTime;

use haiiro_iced::access::px;
use haiiro_iced::iced::{Point, Rectangle, Size};
use haiiro_iced::text::cells;

use super::say::{self, Block};
use crate::suggest::{Act, Enter, MOST_ROWS, Popover};
use crate::widget::{Grid, Zoom};

/// The most rows in sight.
pub const ROWS: usize = 8;
/// Rows that stay in sight before the details under them go.
const KEPT: usize = 4;

// all in cells
const LIST: f32 = 47.;
const INFO: f32 = 50.;
const ROW: f32 = 2.75;
/// A line of the details and the arguments.
pub const LINE: f32 = 2.5;
const FOOT: f32 = 3.;
/// From the edge of the list to the names, and to its own words.
pub const NAME: f32 = 5.5;
pub const WORDS: f32 = 1.5;
/// At the right end of the rows, and at both ends of the foot.
pub const SIDE: f32 = 1.25;
/// Above and under the arguments.
pub const ARGS: (f32, f32) = (0.5, 0.625);

/// What the popover is drawn for.
#[derive(Clone, Copy, Debug)]
pub struct Look<'a> {
    pub zoom: Zoom,
    /// The cell of the cursor, in view.
    pub cursor: (u16, u16),
    /// How far the grid is moved up.
    pub lift: f32,
    /// How much at the bottom something else covers.
    pub covered: f32,
    /// The keys are named elsewhere (by gamepad).
    pub no_foot: bool,
    /// The last press was a finger's.
    pub touch: bool,
    pub enter: Enter,
    pub home: &'a Path,
    pub now: SystemTime,
}

/// A key in the foot, what it does, and the same with the mouse.
#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub key: &'static str,
    pub does: String,
    pub act: Option<Act>,
    /// From the edge of the window's part, as all rectangles here.
    pub at: Rectangle,
}

/// Every part with its place, from the corner of the widget.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub u: f32,
    /// With its border.
    pub frame: Rectangle,
    /// It opens upwards.
    pub up: bool,
    /// The words at the right say what a row is.
    pub kinds: bool,
    pub arguments: Option<(Rectangle, Block)>,
    pub rows: Rectangle,
    /// How high a row is, how many are in sight, and how many there are. The last can be a word about rows
    /// that are missing.
    pub row: f32,
    pub shown: usize,
    pub total: usize,
    /// The last of them is that word.
    pub noted: bool,
    /// Only a program knows what fits.
    pub only: Option<Rectangle>,
    pub foot: Option<(Rectangle, Vec<Hint>)>,
    pub info: Option<(Rectangle, Vec<Block>)>,
}

/// How many rows up the line begins that has the cursor in this column.
fn above(list: &Popover, col: u16, cols: usize) -> usize {
    let before = list.told.before();
    let last = before.rsplit('\n').next().unwrap_or_default();
    let more = cells(last).saturating_sub(usize::from(col));
    before.matches('\n').count() + more.div_ceil(cols.max(1))
}

fn height(blocks: &[Block], u: f32) -> f32 {
    let lines: usize = blocks.iter().map(Vec::len).sum();
    (lines as f32 * LINE + blocks.len().saturating_sub(1) as f32 + 2.) * u
}

/// Takes lines away from the end until the rest is no higher than `room`.
fn shorten(mut blocks: Vec<Block>, room: f32, u: f32) -> Vec<Block> {
    while height(&blocks, u) > room {
        let Some(last) = blocks.last_mut() else {
            break;
        };
        last.pop();
        if last.is_empty() {
            blocks.pop();
        }
    }
    blocks
}

fn foot(list: &Popover, look: &Look<'_>, narrow: bool) -> Vec<(&'static str, String, Option<Act>)> {
    let take = || Some(Act::Take(list.id(list.chosen)));
    let say = |key, does: &str, act| (key, does.to_owned(), act);
    if list.asking && list.only.is_some() {
        return vec![say("esc", "stop asking", Some(Act::Close))];
    }
    let ask = list.only.as_ref().map(|program| format!("ask {}", &**program));
    let fold = match &ask {
        Some(ask) => say("ctrl space", ask, Some(Act::Ask)),
        None => say(
            "ctrl space",
            if list.details { "less" } else { "more" },
            Some(Act::Details),
        ),
    };
    let mut out = match (&ask, list.moved) {
        _ if list.rows.is_empty() => match &ask {
            Some(ask) => {
                return vec![
                    say("tab", ask, Some(Act::Ask)),
                    say("esc", "close", Some(Act::Close)),
                ];
            }
            None => return vec![],
        },
        (_, true) => {
            let key = if look.enter == Enter::Chosen {
                "enter"
            } else {
                "tab"
            };
            vec![say(key, "take", take()), say("↑↓", "choose", None), fold]
        }
        (None, false) => vec![say("tab", "take", take()), say("↓", "choose", None), fold],
        (Some(ask), false) => vec![
            say("tab", ask, Some(Act::Ask)),
            say("↓", "choose", None),
            say("esc", "close", Some(Act::Close)),
        ],
    };
    if narrow && ask.is_none() {
        // there is no room for the details
        out.pop();
    }
    out
}

impl Plan {
    /// The places in a part of a window as large as `area`.
    pub fn new(list: &Popover, look: &Look<'_>, area: Size) -> Plan {
        let grid = Grid::at(Point::new(0., -look.lift), look.zoom);
        let u = grid.cell.width;
        let hair = px(1.);
        let cols = ((area.width - 2. * grid.origin.x) / u).max(1.) as usize;
        let (col, line) = look.cursor;

        // how wide, and what is beside what
        let most = area.width - u;
        let narrow = area.width < LIST * u + 2. * hair;
        let wants = list.details && !narrow && !list.rows.is_empty();
        let beside = wants && (LIST + INFO) * u + 2. * hair <= most;
        let wide = if narrow { area.width } else { LIST * u + 2. * hair };
        let inner = wide - 2. * hair;
        let in_cells = |width: f32| (width / u).max(1.) as usize;

        let arguments = list.arguments.as_ref().map(|arguments| {
            let block = say::arguments(arguments, in_cells(inner - (WORDS + SIDE) * u));
            let high = (block.len() as f32 * LINE + ARGS.0 + ARGS.1) * u + hair;
            (high, block)
        });
        let args = arguments.as_ref().map_or(0., |a| a.0);
        let row = if look.touch { 2. * ROW } else { ROW } * u;
        let only = list.only.is_some();
        let note = if only { row } else { 0. };
        let noted = list.more && !list.rows.is_empty();
        let total = list.rows.len() + usize::from(noted);
        let hints = if look.no_foot || look.touch {
            vec![]
        } else {
            foot(list, look, narrow)
        };
        let mut foot_high = if hints.is_empty() { 0. } else { FOOT * u };

        // above or under the line: by a full list, so that it stays where it is while it gets shorter
        let under = grid.origin.y + f32::from(line + 1) * grid.cell.height;
        let over = under - (1 + above(list, col, cols)) as f32 * grid.cell.height;
        let (room_under, room_over) = (area.height - look.covered - under, over);
        let full = ROWS as f32 * row + args + note + foot_high + 2. * hair;
        let up = room_under < full && room_over > room_under;
        let room = (if up { room_over } else { room_under }) - 2. * hair;

        let blocks = |cols, brief| say::details(list, look.home, look.now, cols, brief);
        let mut info = vec![];
        if beside {
            info = blocks(in_cells((INFO - 2. * WORDS) * u - hair), false);
            let high = (ROWS as f32 * ROW + FOOT) * u + args;
            info = shorten(info, high.min(room), u);
        } else if wants {
            info = blocks(in_cells(inner - 2. * WORDS * u), true);
        }
        let mut stacked = if wants && !beside {
            height(&info, u) + hair
        } else {
            0.
        };
        let fits = |stacked: f32, foot: f32| {
            let left = room - args - note - foot - stacked;
            total.min(ROWS).min((left / row).max(0.) as usize)
        };
        let mut shown = fits(stacked, foot_high);
        if stacked > 0. && shown < total.min(KEPT) {
            (stacked, info) = (0., vec![]);
            shown = fits(0., foot_high);
        }
        let mut hints = hints;
        if shown == 0 && total > 0 {
            // a window of a few lines: a row is worth more than the keys
            (foot_high, hints) = (0., vec![]);
            shown = 1;
        }

        let listed = args + shown as f32 * row + note + foot_high;
        let is_beside = beside && !info.is_empty();
        let high = if is_beside {
            listed.max(height(&info, u))
        } else {
            listed + stacked
        };
        let size = Size::new(if is_beside { wide + INFO * u } else { wide }, high + 2. * hair);
        let names = if list.rows.is_empty() { WORDS } else { NAME };
        // the word began on the row above if the line is broken inside it
        let word = list.told.before().get(list.under..).map_or(0, cells);
        let start = f32::from(col.saturating_sub(word.min(usize::from(u16::MAX)) as u16));
        let x = grid.origin.x + (start - names) * u - hair;
        let x = if narrow {
            0.
        } else {
            x.min(most - size.width).max(0.)
        };
        let y = if up { over - size.height } else { under };
        // in a window of two lines there is no place that is free
        let y = y.min(area.height - look.covered - size.height).max(0.);
        let frame = Rectangle::new(Point::new(x, y), size);

        // the parts, from the top down
        let left = x + hair;
        let part = |y, high| Rectangle::new(Point::new(left, y), Size::new(inner, high));
        let info_at = if is_beside {
            Rectangle::new(Point::new(left + inner, y + hair), Size::new(INFO * u, high))
        } else if up {
            part(y + hair, stacked)
        } else {
            part(y + hair + listed, stacked)
        };
        let mut at = y + hair + if up && !is_beside { stacked } else { 0. };
        let bottom = if is_beside { y + hair + high } else { at + listed };
        let arguments = arguments.map(|(high, block)| (part(at, high), block));
        at += args;
        let rows = part(at, shown as f32 * row);
        at += rows.height;
        let only = only.then(|| part(at, row));
        let foot = (!hints.is_empty()).then(|| {
            let all = part(bottom - foot_high, foot_high);
            let end = all.x + all.width - SIDE * u;
            let mut from = all.x + SIDE * u;
            let mut out = vec![];
            for (key, does, act) in hints {
                let wide = (cells(key) + 1 + cells(&does)) as f32 * u;
                if from + wide > end {
                    break;
                }
                let at = Rectangle::new(Point::new(from, all.y), Size::new(wide, all.height));
                out.push(Hint { key, does, act, at });
                from += wide + 2. * u;
            }
            (all, out)
        });
        Plan {
            u,
            frame,
            up,
            kinds: !narrow,
            arguments,
            rows,
            row,
            shown,
            total,
            noted,
            only,
            foot,
            info: (!info.is_empty()).then_some((info_at, info)),
        }
    }

    /// The first row in sight, when `first` was it and `chosen` must be.
    pub fn scrolled(&self, first: usize, chosen: Option<usize>) -> usize {
        // the word that there are more comes into sight with the last row
        let last = |chosen: usize| chosen + 2 == self.total && self.noted && self.shown > 1;
        let end = chosen.map(|chosen| if last(chosen) { chosen + 1 } else { chosen });
        let first = match end {
            Some(chosen) if chosen < first => chosen,
            Some(chosen) if chosen >= first + self.shown => chosen + 1 - self.shown,
            _ => first,
        };
        first.min(self.total - self.shown)
    }

    /// Where the row in this place, counted from the first in sight, is.
    pub fn row_at(&self, place: usize) -> Rectangle {
        Rectangle {
            y: self.rows.y + place as f32 * self.row,
            height: self.row,
            ..self.rows
        }
    }

    /// The thin line at the right of the rows: all of it, and the part that is in sight.
    pub fn bar(&self, first: usize) -> Option<(Rectangle, Rectangle)> {
        if self.total <= self.shown {
            return None;
        }
        let wide = 0.375 * self.u;
        let all = Rectangle {
            x: self.rows.x + self.rows.width - wide,
            width: wide,
            ..self.rows
        };
        let part = |n: usize| all.height * n as f32 / self.total as f32;
        let high = part(self.shown).max(self.u);
        let y = all.y + part(first).min(all.height - high);
        Some((
            all,
            Rectangle {
                y,
                height: high,
                ..all
            },
        ))
    }
}

/// What the last row says when there are more than these.
pub fn more(list: &Popover) -> String {
    format!("{} shown: ", list.rows.len().min(MOST_ROWS))
}
