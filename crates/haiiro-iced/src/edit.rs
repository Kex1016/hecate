//! The editing model behind [`crate::TextInput`] and [`crate::TextArea`]: a caret and an anchor as
//! byte offsets into the text, moved by grapheme, word, row and line. The faces are fixed-width,
//! so a position on screen is a count of cells, never a measurement.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use zeroize::Zeroizing;

/// Which characters a field takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    /// Anything printable.
    #[default]
    Any,
    /// 0-9 only (ports, sizes, PINs).
    Digits,
    /// Letters, digits, `-`, `_` and `.` (host names, user names, buckets).
    Name,
    /// Anything but whitespace (tokens, keys).
    NoSpace,
}

impl Filter {
    /// Whether the filter lets `c` through.
    pub fn allows(self, c: char) -> bool {
        match self {
            Filter::Any => !c.is_control() || c == '\n',
            Filter::Digits => c.is_ascii_digit(),
            Filter::Name => c.is_alphanumeric() || matches!(c, '-' | '_' | '.'),
            Filter::NoSpace => !c.is_whitespace() && !c.is_control(),
        }
    }
}

/// The width of a grapheme in cells: 2 for a wide (CJK) glyph, else 1.
pub fn grapheme_cells(g: &str) -> usize {
    if g == "\n" {
        0
    } else {
        UnicodeWidthStr::width(g).max(1)
    }
}

/// The caret and the other end of the selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    /// Where the caret is.
    pub cursor: usize,
    /// Where the selection started; equal to `cursor` when nothing is selected.
    pub anchor: usize,
}

impl Edit {
    /// The caret at `at`, nothing selected.
    pub fn at(at: usize) -> Self {
        Self {
            cursor: at,
            anchor: at,
        }
    }

    /// The selection, start first.
    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    /// Whether anything is selected.
    pub fn has_selection(&self) -> bool {
        self.cursor != self.anchor
    }

    /// Keeps both ends inside `text` and on character boundaries.
    pub fn clamp(&mut self, text: &str) {
        self.cursor = floor_boundary(text, self.cursor);
        self.anchor = floor_boundary(text, self.anchor);
    }

    /// Moves the caret; with `select`, the anchor stays where it was.
    pub fn move_to(&mut self, to: usize, select: bool) {
        self.cursor = to;
        if !select {
            self.anchor = to;
        }
    }
}

/// `offset`, or the nearest character boundary of `text` before it.
pub fn floor_boundary(text: &str, offset: usize) -> usize {
    let mut at = offset.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The grapheme boundary before `offset`.
pub fn prev_boundary(text: &str, offset: usize) -> usize {
    text[..offset]
        .grapheme_indices(true)
        .next_back()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// The grapheme boundary after `offset`.
pub fn next_boundary(text: &str, offset: usize) -> usize {
    text[offset..]
        .graphemes(true)
        .next()
        .map(|g| offset + g.len())
        .unwrap_or(text.len())
}

/// The start of the word before `offset` (skipping spaces first).
pub fn prev_word(text: &str, offset: usize) -> usize {
    let mut at = offset;
    let before: Vec<(usize, &str)> = text[..offset].grapheme_indices(true).collect();
    let mut it = before.iter().rev().peekable();
    while let Some((i, g)) = it.peek() {
        if g.chars().all(char::is_whitespace) {
            at = *i;
            it.next();
        } else {
            break;
        }
    }
    for (i, g) in it {
        if g.chars().all(char::is_whitespace) {
            break;
        }
        at = *i;
    }
    at
}

/// The end of the word after `offset` (skipping spaces first).
pub fn next_word(text: &str, offset: usize) -> usize {
    let mut at = offset;
    let mut seen_word = false;
    for (i, g) in text[offset..].grapheme_indices(true) {
        let space = g.chars().all(char::is_whitespace);
        if space && seen_word {
            break;
        }
        if !space {
            seen_word = true;
        }
        at = offset + i + g.len();
    }
    at
}

/// The rows text is shown in: byte ranges, without their line break. A logical line longer
/// than `cols` cells breaks at the last space that fits, else mid-word. `cols == 0` never wraps.
pub fn rows(text: &str, cols: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len();
        if cols == 0 {
            out.push(start..end);
        } else {
            let mut row_start = start;
            let mut width = 0;
            let mut last_space: Option<usize> = None;
            for (i, g) in line.grapheme_indices(true) {
                let at = start + i;
                let w = grapheme_cells(g);
                if width + w > cols && at > row_start {
                    let cut = match last_space {
                        Some(s) if s > row_start => s,
                        _ => at,
                    };
                    out.push(row_start..cut);
                    row_start = cut;
                    width = cells_between(text, row_start, at);
                    last_space = None;
                }
                width += w;
                if g == " " {
                    last_space = Some(at + 1);
                }
            }
            out.push(row_start..end);
        }
        start = end + 1;
    }
    out
}

/// Cells taken by `text[from..to]`.
pub fn cells_between(text: &str, from: usize, to: usize) -> usize {
    text[from..to].graphemes(true).map(grapheme_cells).sum()
}

/// The row an offset is on. An offset at a soft break belongs to the row it starts.
pub fn row_of(rows: &[Range<usize>], offset: usize) -> usize {
    for (i, r) in rows.iter().enumerate() {
        let next_starts_here = rows.get(i + 1).is_some_and(|n| n.start == offset);
        if offset >= r.start && offset <= r.end && !next_starts_here {
            return i;
        }
    }
    rows.len().saturating_sub(1)
}

/// The offset in `row` nearest to `col` cells from its start.
pub fn offset_at_col(text: &str, row: &Range<usize>, col: usize) -> usize {
    let mut width = 0;
    for (i, g) in text[row.clone()].grapheme_indices(true) {
        let w = grapheme_cells(g);
        if width + w > col {
            // nearer the right edge of a wide glyph goes after it
            return if col * 2 >= width * 2 + w {
                row.start + i + g.len()
            } else {
                row.start + i
            };
        }
        width += w;
    }
    row.end
}

/// Replaces the selection with `insert`, after the filter and the length limit (in characters).
/// Returns whether the text changed. The text may be a password, so whatever this copies it to is
/// wiped, `text`'s old buffer included.
pub fn replace(
    text: &mut String,
    edit: &mut Edit,
    insert: &str,
    filter: Filter,
    max_len: Option<usize>,
    multiline: bool,
) -> bool {
    let sel = edit.selection();
    let kept = text.chars().count() - text[sel.clone()].chars().count();
    let room = max_len.map_or(usize::MAX, |max| max.saturating_sub(kept));
    // Never longer than what it is made from: a buffer that grew would leave its old one behind.
    let mut clean = Zeroizing::new(String::with_capacity(insert.len()));
    clean.extend(
        insert
            .chars()
            .map(|c| if c == '\r' { '\n' } else { c })
            .filter(|&c| (c != '\n' || multiline) && filter.allows(c))
            .take(room),
    );
    if clean.is_empty() && sel.is_empty() {
        return false;
    }
    let mut next = Zeroizing::new(String::with_capacity(text.len() - sel.len() + clean.len()));
    next.push_str(&text[..sel.start]);
    next.push_str(&clean);
    next.push_str(&text[sel.end..]);
    std::mem::swap(text, &mut *next);
    *edit = Edit::at(sel.start + clean.len());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        let t = "nix build .#hecate";
        assert_eq!(prev_word(t, t.len()), 10);
        assert_eq!(prev_word(t, 10), 4);
        assert_eq!(next_word(t, 0), 3);
        assert_eq!(next_word(t, 3), 9);
    }

    #[test]
    fn rows_wrap_at_spaces() {
        let t = "one two three\nfour";
        let r = rows(t, 8);
        let shown: Vec<&str> = r.iter().map(|r| &t[r.clone()]).collect();
        assert_eq!(shown, ["one two ", "three", "four"]);
        assert_eq!(row_of(&r, 8), 1);
        assert_eq!(row_of(&r, 3), 0);
        assert_eq!(offset_at_col(t, &r[1], 2), 10);
    }

    #[test]
    fn rows_break_long_words() {
        let t = "abcdefghij";
        let shown: Vec<&str> = rows(t, 4).iter().map(|r| &t[r.clone()]).collect();
        assert_eq!(shown, ["abcd", "efgh", "ij"]);
    }

    #[test]
    fn filters_and_limits() {
        let mut t = String::from("80");
        let mut e = Edit::at(2);
        assert!(replace(&mut t, &mut e, "8a0", Filter::Digits, Some(4), false));
        assert_eq!(t, "8080");
        assert!(!replace(&mut t, &mut e, "1", Filter::Digits, Some(4), false));
        assert!(Filter::Name.allows('-'));
        assert!(!Filter::NoSpace.allows(' '));
    }

    #[test]
    fn offsets_inside_a_glyph_fall_back_to_its_start() {
        assert_eq!(floor_boundary("你好", 4), 3);
        assert_eq!(floor_boundary("你好", 40), 6);
    }

    #[test]
    fn wide_glyphs_take_two_cells() {
        assert_eq!(cells_between("灰色x", 0, 7), 5);
    }
}
