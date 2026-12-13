//! Find and replace: plain or regex, case and whole-word switches, every match in the text (lit
//! while the search is on), and replacements with `$1` groups that are previewed before they
//! happen. The search runs over the whole text, so its result is cached per document revision.

use std::ops::Range;

use regex::{Regex, RegexBuilder};

use super::document::{Change, Document};

/// The most matches found; the count says "10000+" past it.
pub const MAX_MATCHES: usize = 10_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub pattern: String,
    /// The pattern is a regular expression (else it is matched literally).
    pub regex: bool,
    /// Upper and lower case differ.
    pub case: bool,
    /// Only whole words match.
    pub word: bool,
}

impl Query {
    pub fn literal(pattern: impl Into<String>) -> Self {
        Query {
            pattern: pattern.into(),
            ..Query::default()
        }
    }

    pub fn build(&self) -> Result<Regex, regex::Error> {
        let mut p = if self.regex {
            self.pattern.clone()
        } else {
            regex::escape(&self.pattern)
        };
        if self.word {
            p = format!(r"\b(?:{p})\b");
        }
        RegexBuilder::new(&p)
            .case_insensitive(!self.case)
            .multi_line(true)
            .size_limit(1 << 22)
            .build()
    }
}

/// The current search.
#[derive(Debug)]
pub struct Find {
    query: Query,
    regex: Option<Regex>,
    error: Option<String>,
    /// Match char ranges, start order, and the document revision they belong to.
    matches: Vec<Range<usize>>,
    more: bool,
    rev: Option<u64>,
}

/// One match's replacement, as it would read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub line: usize,
    /// The whole line after the replacement.
    pub text: String,
    /// Where the replacement sits in `text`, in bytes.
    pub replaced: Range<usize>,
}

impl Find {
    pub fn new(query: Query) -> Self {
        let (regex, error) = if query.pattern.is_empty() {
            (None, None)
        } else {
            match query.build() {
                Ok(r) => (Some(r), None),
                Err(e) => (None, Some(short_error(&e))),
            }
        };
        Find {
            query,
            regex,
            error,
            matches: Vec::new(),
            more: false,
            rev: None,
        }
    }

    pub fn query(&self) -> &Query {
        &self.query
    }

    /// Why the pattern doesn't compile, for the prompt line.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Finds every match if the text changed since the last time.
    pub fn refresh(&mut self, doc: &Document) {
        if self.rev == Some(doc.rev()) {
            return;
        }
        self.rev = Some(doc.rev());
        self.matches.clear();
        self.more = false;
        let Some(re) = &self.regex else {
            return;
        };
        let text = doc.rope().to_string();
        let rope = doc.rope();
        for m in re.find_iter(&text) {
            if m.start() == m.end() {
                continue;
            }
            if self.matches.len() == MAX_MATCHES {
                self.more = true;
                break;
            }
            self.matches
                .push(rope.byte_to_char(m.start())..rope.byte_to_char(m.end()));
        }
    }

    /// Every match (call [`Find::refresh`] first).
    pub fn matches(&self) -> &[Range<usize>] {
        &self.matches
    }

    /// "4", or "10000+".
    pub fn count_text(&self) -> String {
        if self.more {
            format!("{}+", self.matches.len())
        } else {
            self.matches.len().to_string()
        }
    }

    /// The matches that touch the chars `range` (the visible ones).
    pub fn within(&self, range: Range<usize>) -> &[Range<usize>] {
        let lo = self.matches.partition_point(|m| m.end <= range.start);
        let hi = self.matches.partition_point(|m| m.start < range.end);
        &self.matches[lo..hi.max(lo)]
    }

    /// The match at the cursor, if the cursor is on the start of one.
    pub fn at(&self, cursor: usize) -> Option<usize> {
        let i = self.matches.partition_point(|m| m.start < cursor);
        (self.matches.get(i).map(|m| m.start) == Some(cursor)).then_some(i)
    }

    /// The first match after `cursor` (wrapping), and whether it wrapped.
    pub fn next(&self, cursor: usize) -> Option<(usize, bool)> {
        if self.matches.is_empty() {
            return None;
        }
        let i = self.matches.partition_point(|m| m.start <= cursor);
        if i < self.matches.len() {
            Some((i, false))
        } else {
            Some((0, true))
        }
    }

    /// The last match before `cursor` (wrapping).
    pub fn prev(&self, cursor: usize) -> Option<(usize, bool)> {
        if self.matches.is_empty() {
            return None;
        }
        let i = self.matches.partition_point(|m| m.start < cursor);
        if i > 0 {
            Some((i - 1, false))
        } else {
            Some((self.matches.len() - 1, true))
        }
    }

    /// The first match at or after `cursor` (where a new search lands).
    pub fn from(&self, cursor: usize) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        let i = self.matches.partition_point(|m| m.start < cursor);
        Some(if i < self.matches.len() { i } else { 0 })
    }

    /// The text match `i` becomes with `template` (`$1` groups in regex mode).
    pub fn replacement(&self, doc: &Document, i: usize, template: &str) -> Option<String> {
        let re = self.regex.as_ref()?;
        let m = self.matches.get(i)?;
        if !self.query.regex {
            return Some(template.to_string());
        }
        // Match again in the match's own line(s) so groups and anchors see the same context.
        let (l0, l1) = (doc.line_of(m.start), doc.line_of(m.end));
        let (s, e) = (doc.line_start(l0), doc.line_end(l1));
        let hay = doc.slice(s, e);
        let off = doc.rope().char_to_byte(m.start) - doc.rope().char_to_byte(s);
        let caps = re.captures_at(&hay, off)?;
        let whole = caps.get(0)?;
        if whole.start() != off {
            return None;
        }
        let mut out = String::new();
        caps.expand(template, &mut out);
        Some(out)
    }

    /// How match `i`'s line reads after replacing it.
    pub fn preview(&self, doc: &Document, i: usize, template: &str) -> Option<Preview> {
        let m = self.matches.get(i)?.clone();
        let with = self.replacement(doc, i, template)?;
        let line = doc.line_of(m.start);
        let (s, e) = (doc.line_start(line), doc.line_end(doc.line_of(m.end)));
        let before = doc.slice(s, m.start);
        let after = doc.slice(m.end, e);
        let start = before.len();
        Some(Preview {
            line,
            replaced: start..start + with.len(),
            text: format!("{before}{with}{after}"),
        })
    }

    /// The change replacing match `i`.
    pub fn change(&self, doc: &Document, i: usize, template: &str) -> Option<Change> {
        let m = self.matches.get(i)?;
        Some(Change {
            start: m.start,
            end: m.end,
            text: self.replacement(doc, i, template)?,
        })
    }

    /// The changes replacing every match, last first so each one's indexes stay right.
    pub fn changes_all(&self, doc: &Document, template: &str) -> Vec<Change> {
        (0..self.matches.len())
            .rev()
            .filter_map(|i| self.change(doc, i, template))
            .collect()
    }
}

fn short_error(e: &regex::Error) -> String {
    match e {
        regex::Error::Syntax(s) => s
            .lines()
            .last()
            .unwrap_or(s)
            .trim()
            .trim_start_matches("error: ")
            .to_string(),
        regex::Error::CompiledTooBig(_) => "the pattern is too big".into(),
        _ => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NIX: &str =
        "fileManager = \"moe.haiiro.satchel.desktop\";\nimageViewer = \"moe.haiiro.scry.desktop\";\n";

    fn find(doc: &Document, q: Query) -> Find {
        let mut f = Find::new(q);
        f.refresh(doc);
        f
    }

    #[test]
    fn regex_groups_preview_and_replace() {
        let doc = Document::from_text(NIX);
        let q = Query {
            pattern: r"moe\.haiiro\.(\w+)".into(),
            regex: true,
            ..Query::default()
        };
        let f = find(&doc, q);
        assert_eq!(f.matches().len(), 2);
        let p = f.preview(&doc, 0, "hecate-$1").unwrap();
        assert_eq!(p.line, 0);
        assert_eq!(p.text, "fileManager = \"hecate-satchel.desktop\";");
        assert_eq!(&p.text[p.replaced.clone()], "hecate-satchel");
        let mut doc = doc;
        let all = f.changes_all(&doc, "hecate-$1");
        doc.apply(&all, 0, 0).unwrap();
        assert_eq!(
            doc.rope().to_string(),
            NIX.replace("moe.haiiro.satchel", "hecate-satchel")
                .replace("moe.haiiro.scry", "hecate-scry")
        );
        // One undo step takes both back.
        doc.undo().unwrap();
        assert_eq!(doc.rope().to_string(), NIX);
    }

    #[test]
    fn literal_case_and_word() {
        let doc = Document::from_text("Foo foo food $1 a.b");
        assert_eq!(find(&doc, Query::literal("foo")).matches().len(), 3);
        let case = Query {
            case: true,
            ..Query::literal("foo")
        };
        assert_eq!(find(&doc, case).matches(), &[4..7, 8..11]);
        let word = Query {
            word: true,
            ..Query::literal("foo")
        };
        assert_eq!(find(&doc, word).matches().len(), 2);
        // Literal mode: the pattern and the template are text.
        let f = find(&doc, Query::literal("a.b"));
        assert_eq!(f.matches().len(), 1);
        assert_eq!(f.replacement(&doc, 0, "$1").unwrap(), "$1");
    }

    #[test]
    fn next_and_prev_wrap() {
        let doc = Document::from_text("ab ab ab");
        let f = find(&doc, Query::literal("ab"));
        assert_eq!(f.next(0), Some((1, false)));
        assert_eq!(f.next(6), Some((0, true)));
        assert_eq!(f.prev(0), Some((2, true)));
        assert_eq!(f.prev(3), Some((0, false)));
        assert_eq!(f.at(3), Some(1));
        assert_eq!(f.within(4..5).to_vec(), vec![3..5]);
    }

    #[test]
    fn a_bad_pattern_says_why() {
        let f = Find::new(Query {
            pattern: "(".into(),
            regex: true,
            ..Query::default()
        });
        assert!(f.error().is_some());
        assert!(f.matches().is_empty());
    }

    #[test]
    fn non_ascii_text_maps_to_chars() {
        let doc = Document::from_text("őrző őr");
        let f = find(&doc, Query::literal("őr"));
        assert_eq!(f.matches(), &[0..2, 5..7]);
    }
}
