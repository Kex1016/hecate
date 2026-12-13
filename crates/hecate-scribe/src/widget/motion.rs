//! Cursor motions over the text, by char index: words the way vim's `w`, `b` and `e` see them,
//! the first non-blank of a line, and the matching bracket.

use super::document::Document;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Blank,
    Word,
    Punct,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Blank
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// `w`: the start of the next word. An empty line counts as a word.
pub fn word_forward(doc: &Document, pos: usize) -> usize {
    let r = doc.rope();
    let n = r.len_chars();
    if pos >= n {
        return n;
    }
    let first = class(r.char(pos));
    let mut i = pos + 1;
    if first != Class::Blank {
        while i < n && class(r.char(i)) == first {
            i += 1;
        }
    }
    while i < n && class(r.char(i)) == Class::Blank {
        if r.char(i) == '\n' && i + 1 < n && r.char(i + 1) == '\n' {
            return i + 1;
        }
        i += 1;
    }
    i
}

/// `e`: the end of this word, or of the next one when already at an end.
pub fn word_end(doc: &Document, pos: usize) -> usize {
    let r = doc.rope();
    let n = r.len_chars();
    if n == 0 {
        return 0;
    }
    let mut i = (pos + 1).min(n);
    while i < n && class(r.char(i)) == Class::Blank {
        i += 1;
    }
    if i >= n {
        return n - 1;
    }
    let c = class(r.char(i));
    while i + 1 < n && class(r.char(i + 1)) == c {
        i += 1;
    }
    i
}

/// `b`: the start of this word, or of the one before when already at a start.
pub fn word_back(doc: &Document, pos: usize) -> usize {
    let r = doc.rope();
    if pos == 0 {
        return 0;
    }
    let mut i = pos.min(r.len_chars()) - 1;
    while i > 0 && class(r.char(i)) == Class::Blank {
        if r.char(i) == '\n' && r.char(i - 1) == '\n' {
            return i;
        }
        i -= 1;
    }
    let c = class(r.char(i));
    while i > 0 && class(r.char(i - 1)) == c {
        i -= 1;
    }
    i
}

/// The word around `pos` (for a double click, `*`), as a char range.
pub fn word_at(doc: &Document, pos: usize) -> std::ops::Range<usize> {
    let r = doc.rope();
    let n = r.len_chars();
    if pos >= n {
        return n..n;
    }
    let c = class(r.char(pos));
    let (mut s, mut e) = (pos, pos + 1);
    while s > 0 && class(r.char(s - 1)) == c && r.char(s - 1) != '\n' {
        s -= 1;
    }
    while e < n && class(r.char(e)) == c && r.char(e) != '\n' {
        e += 1;
    }
    s..e
}

/// `^`: the first non-blank char of a line (its end when it is all blank).
pub fn first_nonblank(doc: &Document, line: usize) -> usize {
    let start = doc.line_start(line);
    let text = doc.line_text(line);
    let off = text.chars().take_while(|c| *c == ' ' || *c == '\t').count();
    start + off
}

/// How far `%` looks for the other bracket, in chars.
const BRACKET_SCAN: usize = 200_000;

fn pair(c: char) -> Option<(char, char, bool)> {
    Some(match c {
        '(' => ('(', ')', true),
        '[' => ('[', ']', true),
        '{' => ('{', '}', true),
        ')' => ('(', ')', false),
        ']' => ('[', ']', false),
        '}' => ('{', '}', false),
        _ => return None,
    })
}

/// The bracket matching the one at `pos`, if `pos` is on one.
pub fn matching_bracket(doc: &Document, pos: usize) -> Option<usize> {
    let r = doc.rope();
    let n = r.len_chars();
    if pos >= n {
        return None;
    }
    let (open, close, forward) = pair(r.char(pos))?;
    let mut depth = 0usize;
    if forward {
        for (k, c) in r.chars_at(pos).enumerate().take(BRACKET_SCAN) {
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
                if depth == 0 {
                    return Some(pos + k);
                }
            }
        }
    } else {
        let mut it = r.chars_at(pos + 1);
        let mut i = pos + 1;
        for _ in 0..BRACKET_SCAN {
            let c = it.prev()?;
            i -= 1;
            if c == close {
                depth += 1;
            } else if c == open {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

/// `%`: the matching bracket of the one under the cursor, or of the first bracket after it on
/// the line.
pub fn bracket_jump(doc: &Document, pos: usize) -> Option<usize> {
    let end = doc.line_end(doc.line_of(pos));
    let r = doc.rope();
    (pos..end)
        .find(|&i| pair(r.char(i)).is_some())
        .and_then(|i| matching_bracket(doc, i))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Document {
        Document::from_text(s)
    }

    #[test]
    fn words_like_vim() {
        let doc = d("foo.bar  baz\n\nqux");
        assert_eq!(word_forward(&doc, 0), 3); // foo -> .
        assert_eq!(word_forward(&doc, 3), 4); // . -> bar
        assert_eq!(word_forward(&doc, 4), 9); // bar -> baz
        assert_eq!(word_forward(&doc, 9), 13); // baz -> the empty line
        assert_eq!(word_forward(&doc, 13), 14); // empty line -> qux
        assert_eq!(word_end(&doc, 0), 2);
        assert_eq!(word_end(&doc, 2), 3);
        assert_eq!(word_back(&doc, 9), 4);
        assert_eq!(word_back(&doc, 4), 3);
        assert_eq!(word_back(&doc, 14), 13);
        assert_eq!(word_at(&doc, 5), 4..7);
    }

    #[test]
    fn brackets() {
        let doc = d("a { b [c] (d) }");
        assert_eq!(matching_bracket(&doc, 2), Some(14));
        assert_eq!(matching_bracket(&doc, 14), Some(2));
        assert_eq!(matching_bracket(&doc, 6), Some(8));
        assert_eq!(bracket_jump(&doc, 0), Some(14));
        assert_eq!(matching_bracket(&doc, 0), None);
        assert_eq!(matching_bracket(&d("{ {"), 0), None);
    }

    #[test]
    fn first_nonblank_skips_indent() {
        let doc = d("x\n  \t y\n   ");
        assert_eq!(first_nonblank(&doc, 1), 2 + 4);
        assert_eq!(first_nonblank(&doc, 2), doc.line_end(2));
    }
}
