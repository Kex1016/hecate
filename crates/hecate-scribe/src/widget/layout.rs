//! Where a line's characters land on the cell grid: graphemes, tab stops, wide glyphs, and the
//! rows a long line wraps into. The face is fixed-width (IBM VGA 8x16, Unifont for the rest), so
//! a position on screen is a count of cells, never a measurement.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// One grapheme of a line, placed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// Char offset in the line.
    pub ch: usize,
    /// Chars in the grapheme.
    pub chars: usize,
    /// Byte offset in the line's text.
    pub byte: usize,
    pub bytes: usize,
    /// First display column.
    pub col: usize,
    /// Columns it covers (a tab covers up to its stop, a wide glyph 2).
    pub width: usize,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Tab,
    Space,
    /// A control character other than tab (drawn as a mark).
    Control,
}

/// A laid-out line.
#[derive(Clone, Debug, Default)]
pub struct LineLayout {
    pub cells: Vec<Cell>,
    /// Columns the whole line covers.
    pub width: usize,
    /// Chars in the line.
    pub chars: usize,
}

impl LineLayout {
    pub fn new(text: &str, tab_width: usize) -> Self {
        let tab = tab_width.max(1);
        let mut cells = Vec::new();
        let (mut col, mut ch) = (0, 0);
        for (byte, g) in text.grapheme_indices(true) {
            let chars = g.chars().count();
            let (kind, width) = match g {
                "\t" => (Kind::Tab, tab - col % tab),
                " " => (Kind::Space, 1),
                _ if g.chars().all(char::is_control) => (Kind::Control, 1),
                _ => (Kind::Text, UnicodeWidthStr::width(g).max(1)),
            };
            cells.push(Cell {
                ch,
                chars,
                byte,
                bytes: g.len(),
                col,
                width,
                kind,
            });
            col += width;
            ch += chars;
        }
        LineLayout {
            cells,
            width: col,
            chars: ch,
        }
    }

    /// The cell holding char offset `ch` (or the end of the line).
    pub fn index_of(&self, ch: usize) -> usize {
        match self.cells.binary_search_by(|c| {
            if c.ch + c.chars <= ch {
                std::cmp::Ordering::Less
            } else if c.ch > ch {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            Ok(i) => i,
            Err(i) => i,
        }
    }

    /// The display column of char offset `ch`.
    pub fn col_of(&self, ch: usize) -> usize {
        self.cells.get(self.index_of(ch)).map_or(self.width, |c| c.col)
    }

    /// The char offset at a display column: the grapheme covering it, else the end.
    pub fn ch_at_col(&self, col: usize) -> usize {
        self.cells
            .iter()
            .find(|c| col < c.col + c.width)
            .map_or(self.chars, |c| c.ch)
    }

    /// The grapheme boundary before `ch`.
    pub fn prev(&self, ch: usize) -> usize {
        let i = self.index_of(ch);
        if i == 0 { 0 } else { self.cells[i - 1].ch }
    }

    /// The grapheme boundary after `ch`.
    pub fn next(&self, ch: usize) -> usize {
        let i = self.index_of(ch);
        self.cells.get(i).map_or(self.chars, |c| c.ch + c.chars)
    }

    /// The start of the last grapheme (where a normal-mode cursor rests at the line's end).
    pub fn last(&self) -> usize {
        self.cells.last().map_or(0, |c| c.ch)
    }

    /// Splits the line into rows of at most `cols` columns, after the last blank that fits
    /// (a word too long for a row is split between graphemes). Each row is a range of cell
    /// indexes; an empty line is one empty row.
    pub fn rows(&self, cols: usize) -> Vec<std::ops::Range<usize>> {
        let cols = cols.max(1);
        let w = |c: &Cell| {
            if c.kind == Kind::Tab {
                c.width.min(cols)
            } else {
                c.width
            }
        };
        let mut rows = Vec::new();
        let (mut start, mut used) = (0, 0);
        let mut blank: Option<usize> = None;
        for (i, c) in self.cells.iter().enumerate() {
            if used + w(c) > cols && i > start {
                let at = match blank {
                    // Not at a blank itself: blanks at the end of a row stay on it.
                    Some(b) if b + 1 < i && !matches!(c.kind, Kind::Space | Kind::Tab) => b + 1,
                    _ => i,
                };
                rows.push(start..at);
                start = at;
                used = self.cells[at..i].iter().map(w).sum();
                blank = None;
            }
            if matches!(c.kind, Kind::Space | Kind::Tab) {
                blank = Some(i);
            }
            used += w(c);
        }
        rows.push(start..self.cells.len());
        rows
    }

    /// The trailing whitespace: the first cell index after the last non-blank grapheme.
    pub fn trailing_from(&self) -> usize {
        self.cells
            .iter()
            .rposition(|c| !matches!(c.kind, Kind::Space | Kind::Tab))
            .map_or(0, |i| i + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_wide_glyphs_and_combining_marks() {
        let l = LineLayout::new("a\tb灰e\u{301}x", 4);
        let cols: Vec<_> = l.cells.iter().map(|c| (c.col, c.width)).collect();
        assert_eq!(cols, vec![(0, 1), (1, 3), (4, 1), (5, 2), (7, 1), (8, 1)]);
        assert_eq!(l.width, 9);
        assert_eq!(l.col_of(5), 7); // é is two chars, one cell
        assert_eq!(l.next(4), 6);
        assert_eq!(l.prev(6), 4);
        assert_eq!(l.prev(l.chars), 6);
        assert_eq!(l.ch_at_col(2), 1); // inside the tab
        assert_eq!(l.ch_at_col(6), 3); // second half of 灰
        assert_eq!(l.ch_at_col(50), l.chars);
    }

    #[test]
    fn rows_wrap_after_blanks_and_split_long_words() {
        let l = LineLayout::new("abcd灰ef", 5);
        assert_eq!(l.rows(5), vec![0..4, 4..7]);
        assert_eq!(LineLayout::new("", 4).rows(10), vec![0..0]);
        // "one two three": the row ends after the blank, not inside "three".
        let l = LineLayout::new("one two three", 4);
        assert_eq!(l.rows(10), vec![0..8, 8..13]);
        // A blank right at the edge starts the next row.
        let l = LineLayout::new("abcdef    gh", 4);
        assert_eq!(l.rows(6), vec![0..6, 6..12]);
    }

    #[test]
    fn trailing_whitespace() {
        assert_eq!(LineLayout::new("ab  \t", 4).trailing_from(), 2);
        assert_eq!(LineLayout::new("   ", 4).trailing_from(), 0);
    }
}
