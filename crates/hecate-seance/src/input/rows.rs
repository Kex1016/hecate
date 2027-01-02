//! Text off the grid, and rows that keep their number.

use std::ops::Range;

use crate::vt::fmt::{Format, Formatter};
use crate::vt::grid_ref::{GridRef, TrackedGridRef};
use crate::vt::point::{Coordinate, Point, Space};
use crate::vt::screen::{CellSemanticContent, CellWide, Screen};
use crate::vt::selection::Selection;
use crate::vt::{self, Terminal};

type VtResult<T> = Result<T, vt::Error>;

/// Rows of one line that are read as one. A program can print megabytes without a new line.
pub const LONGEST: u64 = 64;

pub fn screen(col: u16, row: u64) -> Point {
    Point::Screen(Coordinate {
        x: col,
        y: u32::try_from(row).unwrap_or(u32::MAX),
    })
}

/// The column and the row of the whole screen of a place that moves with its text. `None` when the
/// text isn't kept any more.
pub fn place(of: &TrackedGridRef<'static>) -> Option<(u16, u64)> {
    let at = of.point(Space::Screen).ok()??;
    Some((at.x, u64::from(at.y)))
}

pub fn point(vt: &Terminal<'static>, at: GridRef<'_>) -> Option<(u16, u64)> {
    let at = vt.point_from_grid_ref(at, Space::Screen).ok()??;
    Some((at.x, u64::from(at.y)))
}

pub fn total(vt: &Terminal<'static>) -> u64 {
    vt.total_rows().unwrap_or(0) as u64
}

pub fn cols(vt: &Terminal<'static>) -> u16 {
    vt.cols().unwrap_or(1).max(1)
}

/// The line goes on in the next row, because the window was too narrow for it.
pub fn goes_on(vt: &Terminal<'static>, row: u64) -> bool {
    vt.grid_ref(screen(0, row))
        .and_then(|at| at.row()?.is_wrapped())
        .unwrap_or(false)
}

/// The rows of the line that `row` is part of, at most [`LONGEST`].
pub fn line_around(vt: &Terminal<'static>, row: u64) -> Range<u64> {
    let mut from = row;
    while from > 0 && row - from + 1 < LONGEST && goes_on(vt, from - 1) {
        from -= 1;
    }
    let total = total(vt);
    let mut to = row + 1;
    while to < total && to - from < LONGEST && goes_on(vt, to - 1) {
        to += 1;
    }
    from..to
}

/// What was typed at a prompt in these rows, as far as the shell marked it, and no more than a line.
pub fn typed(vt: &Terminal<'static>, rows: Range<u64>) -> String {
    let mut out = String::new();
    for row in rows.take(4) {
        for col in 0..cols(vt) {
            let Ok(cell) = vt.grid_ref(screen(col, row)).and_then(|at| at.cell()) else {
                continue;
            };
            if matches!(cell.semantic_content(), Ok(CellSemanticContent::Input))
                && !matches!(cell.wide(), Ok(CellWide::SpacerTail | CellWide::SpacerHead))
            {
                out.push(cell.codepoint().ok().filter(|c| *c != '\0').unwrap_or(' '));
            }
        }
    }
    out.trim().to_owned()
}

/// The last `most` cells before the cursor, over the edge into the rows that its line began in, and if the
/// cursor is on the last column.
pub fn before(vt: &Terminal<'static>, most: usize) -> VtResult<(String, bool)> {
    let cols = cols(vt);
    let (mut col, mut row) = (
        vt.cursor_x()?,
        vt.scrollback_rows()? as u64 + u64::from(vt.cursor_y()?),
    );
    let edge = col + 1 == cols;
    let mut letters = ['\0'; 32];
    // from the cursor to the left
    let mut out: Vec<String> = Vec::with_capacity(most);
    while out.len() < most {
        if col == 0 {
            // a line that fills its row leaves the cursor below it, and nushell moves it there by itself
            let full = |row| -> VtResult<bool> {
                let last = vt.grid_ref(screen(cols - 1, row))?.cell()?;
                let text = last.codepoint().is_ok_and(|c| !matches!(c, '\0' | ' '));
                Ok(text || last.wide()? == CellWide::SpacerTail)
            };
            if row == 0 || !(goes_on(vt, row - 1) || out.is_empty() && full(row - 1)?) {
                break;
            }
            (col, row) = (cols, row - 1);
        }
        col -= 1;
        let at = vt.grid_ref(screen(col, row))?;
        let cell = at.cell()?;
        if matches!(cell.wide()?, CellWide::SpacerTail | CellWide::SpacerHead) {
            continue;
        }
        out.push(match at.graphemes(&mut letters) {
            Ok(n) if n > 0 && letters[0] != '\0' => letters[..n].iter().collect(),
            _ => cell.codepoint().ok().filter(|c| *c != '\0').unwrap_or(' ').into(),
        });
    }
    out.reverse();
    Ok((out.concat(), edge))
}

/// A line of text and where on the grid each letter of it is.
#[derive(Debug)]
pub struct Text {
    pub rows: Range<u64>,
    pub text: String,
    cols: u16,
    /// Where each letter starts in the text, and its cell counted from the first row's start. `None`
    /// when every letter is one byte and one cell.
    cells: Option<Vec<(usize, u32)>>,
}

impl Text {
    pub fn read(vt: &Terminal<'static>, rows: Range<u64>) -> VtResult<Text> {
        let cols = cols(vt);
        let mut text = String::new();
        for row in rows.clone() {
            let last = row + 1 == rows.end;
            match plain_row(vt, row, cols)? {
                Some(row) => {
                    text.push_str(&row);
                    if !last {
                        text.extend(std::iter::repeat_n(
                            ' ',
                            usize::from(cols).saturating_sub(row.len()),
                        ));
                    }
                }
                None => return Text::by_cell(vt, rows, cols),
            }
        }
        Ok(Text {
            rows,
            text,
            cols,
            cells: None,
        })
    }

    fn by_cell(vt: &Terminal<'static>, rows: Range<u64>, cols: u16) -> VtResult<Text> {
        let mut text = String::new();
        let mut cells = Vec::new();
        let mut letters = ['\0'; 32];
        for row in rows.clone() {
            for col in 0..cols {
                let at = vt.grid_ref(screen(col, row))?;
                let cell = at.cell()?;
                if matches!(cell.wide()?, CellWide::SpacerTail | CellWide::SpacerHead) {
                    continue;
                }
                cells.push((
                    text.len(),
                    (row - rows.start) as u32 * u32::from(cols) + u32::from(col),
                ));
                let some = match at.graphemes(&mut letters) {
                    Ok(n) => n,
                    // more marks on one letter than anybody writes
                    Err(vt::Error::OutOfSpace { .. }) => {
                        letters[0] = cell.codepoint()?;
                        1
                    }
                    Err(error) => return Err(error),
                };
                if some == 0 || letters[0] == '\0' {
                    text.push(' ');
                } else {
                    text.extend(&letters[..some]);
                }
            }
        }
        text.truncate(text.trim_end_matches(' ').len());
        cells.truncate(cells.partition_point(|(at, _)| *at < text.len()));
        Ok(Text {
            rows,
            text,
            cols,
            cells: Some(cells),
        })
    }

    /// The row and column of the letter with this byte in it.
    pub fn at(&self, byte: usize) -> (u64, u16) {
        let cell = match &self.cells {
            None => byte as u64,
            Some(cells) => {
                let after = cells.partition_point(|(at, _)| *at <= byte);
                cells
                    .get(after.saturating_sub(1))
                    .map_or(0, |(_, cell)| u64::from(*cell))
            }
        };
        let cols = u64::from(self.cols);
        (self.rows.start + cell / cols, (cell % cols) as u16)
    }

    /// The cells of a part of the text, a stretch for each row.
    pub fn stretches(&self, part: Range<usize>, width: impl Fn(u64, u16) -> u16) -> Vec<(u64, Range<u16>)> {
        if part.is_empty() {
            return Vec::new();
        }
        let from = self.at(part.start);
        let (row, col) = self.at(part.end - 1);
        between(from, (row, col + width(row, col).max(1) - 1), self.cols)
    }
}

/// The rows from one cell to another, both included, each with its columns.
pub fn between(from: (u64, u16), to: (u64, u16), cols: u16) -> Vec<(u64, Range<u16>)> {
    (from.0..=to.0)
        .map(|row| {
            let start = if row == from.0 { from.1 } else { 0 };
            let end = if row == to.0 { to.1 + 1 } else { cols };
            (row, start..end.min(cols))
        })
        .collect()
}

/// How many cells the letter on this one takes.
pub fn width(vt: &Terminal<'static>, row: u64, col: u16) -> u16 {
    let wide = vt.grid_ref(screen(col, row)).and_then(|at| at.cell()?.wide());
    1 + u16::from(matches!(wide, Ok(CellWide::Wide)))
}

/// A row without the blanks at its end, or `None` when it has more in it than ASCII.
fn plain_row(vt: &Terminal<'static>, row: u64, cols: u16) -> VtResult<Option<String>> {
    let from = vt.grid_ref(screen(0, row))?;
    let to = vt.grid_ref(screen(cols - 1, row))?;
    let mut plain = Formatter::new(vt)?;
    plain
        .set_format(Format::Plain)?
        .set_trim(true)?
        .set_unwrap(false)?
        .set_selection(Some(Selection::new(vt, from, to, false)))?;
    let mut bytes = vec![0; usize::from(cols) * 4 + 16];
    let some = match plain.format_buf(&mut bytes) {
        Ok(n) => n,
        Err(vt::Error::OutOfSpace { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    bytes.truncate(some);
    if !bytes.is_ascii() || some > usize::from(cols) {
        return Ok(None);
    }
    Ok(String::from_utf8(bytes).ok())
}

/// Rows of the whole screen are counted from the oldest line kept, so their numbers fall as old lines
/// are thrown away. This counts those, for a number that stays with its row.
#[derive(Default)]
pub struct Ledger {
    /// How many were thrown away.
    gone: u64,
    /// A row above the screen, which no program can reach any more, and its number.
    anchor: Option<(u64, TrackedGridRef<'static>)>,
    shape: Option<(u16, bool)>,
}

impl Ledger {
    /// Looks how the rows moved. `false` when the numbers from before mean nothing now: the lines were
    /// broken anew for another width, thrown away altogether, or belong to the other screen.
    pub fn sync(&mut self, vt: &Terminal<'static>) -> bool {
        let shape = Some((cols(vt), matches!(vt.active_screen(), Ok(Screen::Alternate))));
        let mut same = self.shape == shape;
        if same && let Some((number, anchor)) = &self.anchor {
            match place(anchor).and_then(|(_, row)| number.checked_sub(row)) {
                Some(gone) => self.gone = gone,
                None => same = false,
            }
        }
        if !same {
            *self = Ledger {
                shape,
                ..Ledger::default()
            };
        }
        let above = vt.scrollback_rows().unwrap_or(0) as u64;
        if above == 0 {
            self.anchor = None;
        } else if self
            .anchor
            .as_ref()
            .is_none_or(|(n, _)| *n != self.number(above - 1))
        {
            self.anchor = vt
                .track_grid_ref(screen(0, above - 1))
                .ok()
                .map(|place| (self.number(above - 1), place));
        }
        same
    }

    /// The number that stays, of a row of the whole screen.
    pub fn number(&self, row: u64) -> u64 {
        row + self.gone
    }

    /// The row with this number, if it is still kept.
    pub fn row(&self, number: u64) -> Option<u64> {
        number.checked_sub(self.gone)
    }

    /// The number of the oldest row.
    pub fn first(&self) -> u64 {
        self.gone
    }
}
