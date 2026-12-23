//! A page's text with the place of every character, and the selecting that builds on it.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::model::Rect;
use crate::proto::at_most;

/// The most characters a page's text is read to. A dense page of a phone book has 20,000.
pub const MAX_CHARS: usize = 200_000;

/// A character as the helper read it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RawChar {
    pub code: u32,
    pub rect: Rect,
    /// A hyphen that only stands there because the line ended.
    pub hyphen: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RawText {
    #[serde(deserialize_with = "at_most::<_, _, MAX_CHARS>")]
    pub chars: Vec<RawChar>,
    /// The page has more than [`MAX_CHARS`].
    pub cut: bool,
}

/// A page's text in reading order. Indices and ranges count characters.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageText {
    chars: Vec<char>,
    rects: Vec<Rect>,
    lines: Vec<Line>,
    cut: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Line {
    /// Without the line break itself.
    range: Range<usize>,
    rect: Rect,
    /// Runs up or down the page, as on a page that lies on its side.
    sideways: bool,
}

/// Stands for a hyphen at the end of a line that splits a word.
pub(crate) const SOFT_HYPHEN: char = '\u{ad}';
/// How PDFium spells the same.
const PDFIUM_HYPHENS: [u32; 2] = [0x2, 0xfffe];

impl PageText {
    pub(crate) fn new(raw: RawText) -> PageText {
        let mut text = PageText {
            cut: raw.cut || raw.chars.len() > MAX_CHARS,
            ..PageText::default()
        };
        for raw in raw.chars.into_iter().take(MAX_CHARS) {
            let c = match raw.code {
                _ if raw.hyphen => SOFT_HYPHEN,
                code if PDFIUM_HYPHENS.contains(&code) => SOFT_HYPHEN,
                // the line feed that follows it is kept
                0xd => continue,
                code => match char::from_u32(code) {
                    Some('\n') => '\n',
                    Some('\t') => ' ',
                    Some(c) if !c.is_control() => c,
                    _ => char::REPLACEMENT_CHARACTER,
                },
            };
            text.chars.push(c);
            text.rects.push(raw.rect.sane());
        }
        text.find_lines();
        text
    }

    fn find_lines(&mut self) {
        let mut start = 0;
        for i in 0..=self.chars.len() {
            let (end, next) = match self.chars.get(i) {
                None => (i, i),
                Some('\n') => (i, i + 1),
                // PDFium joins the halves of a split word without a line break between them
                Some(&SOFT_HYPHEN) if self.chars.get(i + 1).is_some_and(|c| *c != '\n') => (i + 1, i + 1),
                Some(_) => continue,
            };
            let mut shown = self.rects[start.min(end)..end]
                .iter()
                .filter(|r| !r.is_empty())
                .copied();
            if let Some(first) = shown.next() {
                let (rect, last) = shown.fold((first, first), |(all, _), r| (all.union(&r), r));
                let across = (last.left + last.right - first.left - first.right).abs();
                let down = (last.top + last.bottom - first.top - first.bottom).abs();
                self.lines.push(Line {
                    range: start..end,
                    rect,
                    sideways: down > across,
                });
            }
            start = next;
        }
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    /// True for a page with nothing to select or find, such as a scan.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// True when the page has more text than was read ([`MAX_CHARS`]).
    pub fn is_cut(&self) -> bool {
        self.cut
    }

    /// The whole text for searching, one `char` for each index.
    pub(crate) fn plain(&self) -> String {
        self.chars.iter().collect()
    }

    /// The text to copy. A word split over two lines comes out whole.
    pub fn text(&self, range: Range<usize>) -> String {
        self.chars[self.clamp(range)]
            .iter()
            .filter(|c| **c != SOFT_HYPHEN)
            .collect()
    }

    /// The boxes to paint for a selection or a match, one or more for each line it touches.
    pub fn rects(&self, range: Range<usize>) -> Vec<Rect> {
        let range = self.clamp(range);
        let mut out: Vec<Rect> = Vec::new();
        let first = self.lines.partition_point(|l| l.range.end <= range.start);
        for line in self.lines[first..]
            .iter()
            .take_while(|l| l.range.start < range.end)
        {
            let mut run: Option<Rect> = None;
            for i in range.start.max(line.range.start)..range.end.min(line.range.end) {
                let rect = self.rects[i];
                if rect.is_empty() {
                    continue;
                }
                match &mut run {
                    // neighbours; mixed directions leave gaps that must stay unmarked
                    Some(r) if touches(r, &rect, line.sideways) => *r = r.union(&rect),
                    Some(r) => out.push(std::mem::replace(r, rect)),
                    None => run = Some(rect),
                }
            }
            out.extend(run);
        }
        out
    }

    /// The character under a point.
    pub fn char_at(&self, x: f32, y: f32) -> Option<usize> {
        let near = self.lines.iter().filter(|l| l.rect.contains(x, y));
        near.flat_map(|l| l.range.clone())
            .find(|i| self.rects[*i].contains(x, y))
    }

    /// The gap between characters nearest to a point, for the ends of a selection made with
    /// the pointer: 0 is before the first character.
    pub fn position_at(&self, x: f32, y: f32) -> Option<usize> {
        let gap = |from: f32, to: f32, at: f32| (from - at).max(at - to).max(0.0);
        let away = |l: &Line| {
            let dx = gap(l.rect.left, l.rect.right, x);
            let dy = gap(l.rect.top, l.rect.bottom, y);
            // a point beside a line belongs to that line, not to the one above it
            if l.sideways { 4.0 * dx + dy } else { dx + 4.0 * dy }
        };
        let line = self.lines.iter().min_by(|a, b| away(a).total_cmp(&away(b)))?;
        let at = if line.sideways { y } else { x };
        let beside = |i: &usize| {
            let (from, to) = self.along(*i, line);
            gap(from, to, at)
        };
        let nearest = line
            .range
            .clone()
            .filter(|i| !self.rects[*i].is_empty())
            .min_by(|a, b| beside(a).total_cmp(&beside(b)))?;
        let (from, to) = self.along(nearest, line);
        let far_half = at > (from + to) / 2.0;
        Some(nearest + usize::from(far_half != self.runs_back(nearest, line)))
    }

    /// Where a character begins and ends in its line's direction.
    fn along(&self, index: usize, line: &Line) -> (f32, f32) {
        let r = &self.rects[index];
        if line.sideways {
            (r.top, r.bottom)
        } else {
            (r.left, r.right)
        }
    }

    /// Whether the text around a character runs to the left, or up in a sideways line.
    fn runs_back(&self, index: usize, line: &Line) -> bool {
        let start =
            |i: usize| (line.range.contains(&i) && !self.rects[i].is_empty()).then(|| self.along(i, line).0);
        let here = self.along(index, line).0;
        match (index.checked_sub(1).and_then(start), start(index + 1)) {
            (_, Some(next)) => next < here,
            (Some(previous), None) => here < previous,
            (None, None) => false,
        }
    }

    /// The word around a character, or the character itself between words.
    pub fn word_at(&self, index: usize) -> Option<Range<usize>> {
        let part = |i: usize| self.chars.get(i).is_some_and(|c| is_word(*c));
        self.chars.get(index)?;
        if !part(index) {
            return Some(index..index + 1);
        }
        let mut range = index..index + 1;
        loop {
            // a split word is a hyphen and perhaps a line break in the middle
            let before = range.start.checked_sub(1).filter(|i| part(*i)).or_else(|| {
                let gap = range.start.checked_sub(2)?;
                (self.chars[gap] == SOFT_HYPHEN && self.chars[gap + 1] == '\n').then_some(gap)
            });
            match before {
                Some(i) => range.start = i,
                None => break,
            }
        }
        loop {
            let last_is_hyphen = self.chars[range.end - 1] == SOFT_HYPHEN;
            if part(range.end) {
                range.end += 1;
            } else if last_is_hyphen && self.chars.get(range.end) == Some(&'\n') && part(range.end + 1) {
                range.end += 2;
            } else {
                break;
            }
        }
        Some(range)
    }

    /// The line around a character.
    pub fn line_at(&self, index: usize) -> Option<Range<usize>> {
        let i = self.lines.partition_point(|l| l.range.end <= index);
        self.lines
            .get(i)
            .map(|l| l.range.clone())
            .filter(|r| r.contains(&index))
    }

    /// The lines from top to bottom of the text, for moving a selection by line.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = (Range<usize>, Rect)> + '_ {
        self.lines.iter().map(|l| (l.range.clone(), l.rect))
    }

    fn clamp(&self, range: Range<usize>) -> Range<usize> {
        let end = range.end.min(self.chars.len());
        range.start.min(end)..end
    }
}

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(c, '_' | '\'' | '’' | SOFT_HYPHEN)
        || unicode_normalization::char::is_combining_mark(c)
}

fn touches(a: &Rect, b: &Rect, sideways: bool) -> bool {
    let across = (b.left - a.right).max(a.left - b.right);
    let down = (b.top - a.bottom).max(a.top - b.bottom);
    if sideways {
        down < 0.6 * a.width().max(b.width()) && across < 0.0
    } else {
        across < 0.6 * a.height().max(b.height()) && down < 0.0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Characters 10 wide and 12 high, lines 20 apart. `\n` starts a new line, `-\n` is what
    /// PDFium makes of a split word.
    pub fn page(text: &str) -> PageText {
        let (mut x, mut y) = (0.0, 0.0);
        let mut chars = Vec::new();
        for c in text.chars() {
            let rect = if c == '\n' {
                Rect::default()
            } else {
                Rect::new(x, y, x + 10.0, y + 12.0)
            };
            chars.push(RawChar {
                code: c as u32,
                rect,
                hyphen: c == '\u{ad}',
            });
            x += 10.0;
            if c == '\n' {
                (x, y) = (0.0, y + 20.0);
            }
        }
        PageText::new(RawText { chars, cut: false })
    }

    #[test]
    fn a_selection_is_one_box_a_line() {
        let p = page("one two\nthree");
        assert_eq!(
            p.rects(4..10),
            [Rect::new(40.0, 0.0, 70.0, 12.0), Rect::new(0.0, 20.0, 20.0, 32.0)]
        );
        assert_eq!(p.text(4..10), "two\nth");
        assert_eq!(p.rects(0..999).len(), 2);
        #[expect(clippy::reversed_empty_ranges)]
        let backwards = 9..2;
        assert!(p.rects(backwards.clone()).is_empty());
        assert_eq!(p.text(backwards), "");
    }

    #[test]
    fn gaps_stay_unmarked() {
        let at = |x: f32| RawChar {
            code: 'a' as u32,
            rect: Rect::new(x, 0.0, x + 5.0, 10.0),
            hyphen: false,
        };
        let p = PageText::new(RawText {
            chars: vec![at(0.0), at(5.0), at(100.0), at(105.0)],
            cut: false,
        });
        assert_eq!(
            p.rects(0..4),
            [
                Rect::new(0.0, 0.0, 10.0, 10.0),
                Rect::new(100.0, 0.0, 110.0, 10.0)
            ]
        );
    }

    #[test]
    fn the_pointer_finds_the_nearest_gap() {
        let p = page("abcd\nef");
        assert_eq!(p.position_at(14.0, 6.0), Some(1));
        assert_eq!(p.position_at(16.0, 6.0), Some(2));
        assert_eq!(p.position_at(900.0, 6.0), Some(4));
        assert_eq!(p.position_at(-5.0, 25.0), Some(5));
        assert_eq!(p.position_at(900.0, 900.0), Some(7));
        assert_eq!(p.char_at(14.0, 6.0), Some(1));
        assert_eq!(p.char_at(14.0, 15.0), None);
        assert_eq!(page("").position_at(1.0, 1.0), None);
    }

    #[test]
    fn right_to_left_gaps_are_mirrored() {
        let at = |x: f32| RawChar {
            code: 'א' as u32,
            rect: Rect::new(x, 0.0, x + 10.0, 10.0),
            hyphen: false,
        };
        let p = PageText::new(RawText {
            chars: vec![at(20.0), at(10.0), at(0.0)],
            cut: false,
        });
        assert_eq!(p.position_at(29.0, 5.0), Some(0));
        assert_eq!(p.position_at(21.0, 5.0), Some(1));
        assert_eq!(p.position_at(1.0, 5.0), Some(3));
    }

    #[test]
    fn sideways_lines_are_selected_like_others() {
        // a line that runs up the page, and one that runs down beside it
        let at = |x: f32, y: f32| RawChar {
            code: 'a' as u32,
            rect: Rect::new(x, y, x + 12.0, y + 10.0),
            hyphen: false,
        };
        let mut chars = vec![at(0.0, 20.0), at(0.0, 10.0), at(0.0, 0.0)];
        chars.push(RawChar {
            code: 10,
            rect: Rect::default(),
            hyphen: false,
        });
        chars.extend([at(20.0, 0.0), at(20.0, 10.0), at(20.0, 20.0)]);
        let p = PageText::new(RawText { chars, cut: false });
        assert_eq!(
            p.rects(1..6),
            [Rect::new(0.0, 0.0, 12.0, 20.0), Rect::new(20.0, 0.0, 32.0, 20.0)]
        );
        assert_eq!(p.position_at(5.0, 99.0), Some(0));
        assert_eq!(p.position_at(5.0, 11.0), Some(2));
        assert_eq!(p.position_at(25.0, 11.0), Some(5));
        assert_eq!(p.position_at(25.0, 99.0), Some(7));
    }

    #[test]
    fn a_split_word_is_one_word() {
        for text in ["a syn\u{ad}\ntax b", "a syn\u{ad}tax b"] {
            let p = page(text);
            let len = text.chars().count();
            assert_eq!(p.word_at(3), Some(2..len - 2), "{text:?}");
            assert_eq!(p.word_at(len - 4), Some(2..len - 2), "{text:?}");
            assert_eq!(p.word_at(1), Some(1..2));
            assert_eq!(p.lines().len(), 2);
        }
        assert_eq!(page("a syn\u{ad}tax b").text(0..99), "a syntax b");
        assert_eq!(page("x").word_at(5), None);
    }

    #[test]
    fn lines_and_what_is_not_text() {
        let p = page("one\ntwo");
        assert_eq!(p.line_at(5), Some(4..7));
        assert_eq!(p.line_at(3), None);
        assert!(page("").is_empty());
        assert!(page("\n\n").is_empty());
        let odd = |code| RawChar {
            code,
            rect: Rect::new(0.0, 0.0, 1.0, f32::NAN),
            hyphen: false,
        };
        let p = PageText::new(RawText {
            chars: [0xd800, 0, 0xd, 0x41, 0x11_0000].map(odd).into(),
            cut: false,
        });
        assert_eq!(p.text(0..9), "\u{fffd}\u{fffd}A\u{fffd}");
        assert!(p.rects(0..9).is_empty());
    }

    #[test]
    fn a_page_of_endless_text_is_cut() {
        let one = RawChar {
            code: 0x41,
            rect: Rect::new(0.0, 0.0, 1.0, 1.0),
            hyphen: false,
        };
        let p = PageText::new(RawText {
            chars: vec![one; MAX_CHARS + 5],
            cut: false,
        });
        assert_eq!((p.len(), p.is_cut()), (MAX_CHARS, true));
    }
}
