//! Marking text, with the pointer or with keys, over as many pages as it takes.

use std::ops::Range;

use haiiro_iced::iced::{Point, Task};

use super::{Kind, MAX_COPY, Message, Viewer, What};
use crate::engine::{Error, PageText, Priority, Rect};

/// The gap before a character of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Caret {
    pub page: u32,
    pub at: usize,
}

/// What is marked: from where it began to where it goes on, which may be the earlier end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Caret,
    pub head: Caret,
    /// The word or line a double or triple click began with, which stays marked.
    unit: Unit,
    end: Caret,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Char,
    Word,
    Line,
}

/// The marked part of one page, for a highlight.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub page: u32,
    pub chars: Range<usize>,
    pub rects: Vec<Rect>,
    pub text: String,
}

/// How keys move the end of a marking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Char(i32),
    Word(i32),
    Line(i32),
    LineStart,
    LineEnd,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.ends().0 == self.ends().1
    }

    /// The earlier end, then the later one.
    pub fn ends(&self) -> (Caret, Caret) {
        let from = self.anchor.min(self.head);
        (from, self.end.max(self.anchor).max(self.head))
    }

    /// The part on a page of this many characters.
    pub fn on(&self, page: u32, len: usize) -> Option<Range<usize>> {
        let (from, to) = self.ends();
        if !(from.page..=to.page).contains(&page) {
            return None;
        }
        let start = if page == from.page { from.at.min(len) } else { 0 };
        let end = if page == to.page { to.at.min(len) } else { len };
        (start < end).then_some(start..end)
    }

    pub fn between(from: Caret, to: Caret) -> Selection {
        Selection {
            anchor: from,
            head: to,
            unit: Unit::Char,
            end: from,
        }
    }
}

/// The next place for the end of a marking on one page, or which way it leaves the page.
fn step(text: &PageText, at: usize, by: Move) -> Result<usize, i32> {
    let is_word = |i: usize| text.word_at(i).is_some_and(|w| w.len() > 1 || letter(text, i));
    match by {
        Move::Char(1..) => (at < text.len()).then_some(at + 1).ok_or(1),
        Move::Char(_) => at.checked_sub(1).ok_or(-1),
        Move::Word(1..) => {
            let mut i = at;
            while i < text.len() && !is_word(i) {
                i += 1;
            }
            if i >= text.len() {
                return if at < text.len() { Ok(text.len()) } else { Err(1) };
            }
            Ok(text.word_at(i).map_or(i + 1, |w| w.end))
        }
        Move::Word(_) => {
            let mut i = at;
            while i > 0 && !is_word(i - 1) {
                i -= 1;
            }
            if i == 0 {
                return if at > 0 { Ok(0) } else { Err(-1) };
            }
            Ok(text.word_at(i - 1).map_or(i - 1, |w| w.start))
        }
        Move::Line(by) => {
            let lines: Vec<(Range<usize>, Rect)> = text.lines().collect();
            let i = lines
                .partition_point(|(r, _)| r.end < at)
                .min(lines.len().saturating_sub(1));
            let to = i as i64 + i64::from(by);
            let Some((_, rect)) = usize::try_from(to).ok().and_then(|to| lines.get(to)) else {
                return Err(by.signum());
            };
            let x = caret_x(text, &lines[i].0, at);
            text.position_at(x, (rect.top + rect.bottom) / 2.)
                .ok_or(by.signum())
        }
        Move::LineStart | Move::LineEnd => {
            let line = text.lines().find(|(r, _)| r.end >= at).map(|(r, _)| r);
            Ok(line.map_or(at, |r| if by == Move::LineStart { r.start } else { r.end }))
        }
    }
}

fn letter(text: &PageText, i: usize) -> bool {
    text.text(i..i + 1)
        .chars()
        .next()
        .is_some_and(char::is_alphanumeric)
}

fn caret_x(text: &PageText, line: &Range<usize>, at: usize) -> f32 {
    let on = |i: usize| text.rects(i..i + 1).first().copied();
    if at < line.end
        && let Some(r) = on(at)
    {
        return r.left;
    }
    at.checked_sub(1).and_then(on).map_or(0., |r| r.right)
}

impl Viewer {
    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref().filter(|s| !s.is_empty())
    }

    /// Where the end that moves is, also when nothing is marked yet.
    pub fn caret(&self) -> Option<Caret> {
        self.selection.map(|s| s.head)
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    pub fn select(&mut self, selection: Selection) {
        self.selection = Some(selection);
    }

    /// The marked part of a page on screen.
    pub(crate) fn selected_on(&self, page: u32) -> Option<Range<usize>> {
        let text = self.texts.get(&page)?;
        self.selection?.on(page, text.len())
    }

    /// Characters and lines marked, when the pages' text is at hand.
    pub fn selected_size(&self) -> Option<(usize, usize)> {
        let (from, to) = self.selection()?.ends();
        let mut size = (0, 0);
        for page in from.page..=to.page {
            let text = self.texts.get(&page)?;
            let Some(range) = self.selection?.on(page, text.len()) else {
                continue;
            };
            size.0 += text.text(range.clone()).chars().filter(|c| *c != '\n').count();
            size.1 += text
                .lines()
                .filter(|(l, _)| l.start < range.end && l.end > range.start)
                .count();
        }
        Some(size)
    }

    /// The marked text of one page.
    pub fn selected_text(&self, page: u32) -> Option<String> {
        Some(self.texts.get(&page)?.text(self.selected_on(page)?))
    }

    /// What is marked, page by page. `None` when a page's text isn't at hand.
    pub fn selected_parts(&self) -> Option<Vec<Part>> {
        let (from, to) = self.selection()?.ends();
        let mut parts = vec![];
        for page in from.page..=to.page {
            let text = self.texts.get(&page)?;
            if let Some(chars) = self.selection?.on(page, text.len()) {
                parts.push(Part {
                    page,
                    rects: text.rects(chars.clone()),
                    text: text.text(chars.clone()),
                    chars,
                });
            }
        }
        Some(parts)
    }

    fn caret_near(&self, at: Point) -> Option<Caret> {
        let (page, x, y) = self.page_under(at, true)?;
        let at = self.texts.get(&page)?.position_at(x, y)?;
        Some(Caret { page, at })
    }

    /// False where there is no text to mark.
    pub(super) fn start_selecting(&mut self, at: Point, count: u8, extend: bool) -> bool {
        if extend && let Some(old) = self.selection {
            self.selection = Some(Selection {
                unit: Unit::Char,
                end: old.anchor,
                ..old
            });
            self.select_to(at);
            return true;
        }
        let Some((page, x, y)) = self.page_under(at, false) else {
            return false;
        };
        let Some(text) = self.texts.get(&page).filter(|t| !t.is_empty()) else {
            return false;
        };
        let unit = match count {
            1 => Unit::Char,
            2 => Unit::Word,
            _ => Unit::Line,
        };
        let range = match unit {
            Unit::Char => None,
            Unit::Word => text.char_at(x, y).and_then(|i| text.word_at(i)),
            Unit::Line => text.char_at(x, y).and_then(|i| text.line_at(i)),
        };
        let Some(range) = range.or_else(|| text.position_at(x, y).map(|i| i..i)) else {
            return false;
        };
        let caret = |at| Caret { page, at };
        self.selection = Some(Selection {
            anchor: caret(range.start),
            head: caret(range.end),
            unit,
            end: caret(range.end),
        });
        true
    }

    pub(super) fn select_to(&mut self, at: Point) {
        let (Some(head), Some(old)) = (self.caret_near(at), self.selection) else {
            return;
        };
        let text = &self.texts[&head.page];
        let around = |i: usize| match old.unit {
            Unit::Char => i..i,
            Unit::Word => text.word_at(i).unwrap_or(i..i),
            Unit::Line => text.line_at(i).unwrap_or(i..i),
        };
        let at = if head < old.anchor {
            around(head.at).start
        } else {
            let last = around(head.at.saturating_sub(1));
            last.end.max(head.at)
        };
        self.selection = Some(Selection {
            head: Caret { at, ..head },
            ..old
        });
    }

    /// Begins marking with keys, at the first line on screen. False when there is no text there.
    pub fn start_caret(&mut self) -> bool {
        if self.selection.is_some() {
            return true;
        }
        let Some(caret) = self.caret_near(Point::new(1., 1.)).or_else(|| {
            let page = *self.visible().iter().find(|p| self.has_text(**p))?;
            Some(Caret { page, at: 0 })
        }) else {
            return false;
        };
        // a page that begins above the stage: its first line on screen, not one half seen
        let top = self.first_line(caret).unwrap_or(caret);
        self.selection = Some(Selection::between(top, top));
        true
    }

    fn has_text(&self, page: u32) -> bool {
        self.texts.get(&page).is_some_and(|t| !t.is_empty())
    }

    fn first_line(&self, caret: Caret) -> Option<Caret> {
        let place = self.geometry.place(caret.page);
        self.texts
            .get(&caret.page)?
            .lines()
            .find(|(_, r)| place.y + f64::from(self.geometry.on_page(caret.page, *r).top) >= self.y)
            .map(|(r, _)| Caret { at: r.start, ..caret })
    }

    /// Moves the end of the marking, and the pages with it. With `mark` off the marking moves as a
    /// whole: there is only a caret.
    pub fn move_caret(&mut self, by: Move, mark: bool) -> Task<Message> {
        let Some(old) = self.selection else {
            return Task::none();
        };
        let Some(text) = self.texts.get(&old.head.page) else {
            // its page was let go; it comes back when it is read again
            let Some(document) = self.document().cloned() else {
                return Task::none();
            };
            return self.ask(&document, What::Text, old.head.page, Priority::Now);
        };
        let head = match step(text, old.head.at, by) {
            Ok(at) => Caret { at, ..old.head },
            Err(way) => {
                let Some(page) = old
                    .head
                    .page
                    .checked_add_signed(way)
                    .filter(|p| *p < self.page_count())
                else {
                    return Task::none();
                };
                let Some(next) = self.texts.get(&page) else {
                    return self.bring_in(page, None);
                };
                let at = if way > 0 { 0 } else { next.len() };
                Caret { page, at }
            }
        };
        self.selection = Some(if mark {
            Selection {
                head,
                unit: Unit::Char,
                end: old.anchor,
                ..old
            }
        } else {
            Selection::between(head, head)
        });
        let text = &self.texts[&head.page];
        let around = [head.at, head.at.saturating_sub(1)];
        let rect = around
            .into_iter()
            .find_map(|i| text.rects(i..i + 1).first().copied());
        self.bring_in(head.page, rect)
    }

    /// Marks everything on the pages on screen.
    pub fn select_page(&mut self) {
        let pages = self.shown_pages();
        let (Some(first), Some(last)) = (
            pages.clone().find(|p| self.has_text(*p)),
            pages.rev().find(|p| self.has_text(*p)),
        ) else {
            return;
        };
        let end = Caret {
            page: last,
            at: self.texts[&last].len(),
        };
        self.selection = Some(Selection::between(Caret { page: first, at: 0 }, end));
    }

    /// Gathers the marked text, which comes as [`Event::Copied`](super::Event::Copied).
    pub fn copy(&self) -> Task<Message> {
        let (Some(selection), Some(document)) = (self.selection().copied(), self.document().cloned()) else {
            return Task::none();
        };
        let generation = self.generation;
        let (from, to) = selection.ends();
        let gather = async move {
            let mut out = String::new();
            for page in from.page..=to.page {
                let text = document.text(page, Priority::Now).await?;
                let Some(range) = selection.on(page, text.len()) else {
                    continue;
                };
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&text.text(range));
                if out.len() > MAX_COPY {
                    break;
                }
            }
            Ok::<_, Error>(out)
        };
        Task::perform(gather, move |r| Message {
            generation,
            kind: Kind::Copied(r),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caret(page: u32, at: usize) -> Caret {
        Caret { page, at }
    }

    #[test]
    fn a_marking_covers_the_pages_between_its_ends() {
        let s = Selection::between(caret(4, 10), caret(2, 5));
        assert_eq!(s.ends(), (caret(2, 5), caret(4, 10)));
        assert_eq!(s.on(1, 100), None);
        assert_eq!(s.on(2, 100), Some(5..100));
        assert_eq!(s.on(3, 100), Some(0..100));
        assert_eq!(s.on(4, 100), Some(0..10));
        assert_eq!(s.on(4, 6), Some(0..6), "the page has less text than it had");
        assert_eq!(s.on(3, 0), None);
        assert!(Selection::between(caret(1, 1), caret(1, 1)).is_empty());
    }
}
