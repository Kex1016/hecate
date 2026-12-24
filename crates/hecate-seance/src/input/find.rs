//! Finding text in everything the terminal keeps.
//!
//! The newest lines come first, a few milliseconds at a time, so what is typed next never waits. Lines
//! above the screen can't change any more and are looked through once; those on it are looked through
//! again after every output.

use std::collections::VecDeque;
use std::ops::Range;
use std::time::{Duration, Instant};

use regex::{Regex, RegexBuilder};

use super::rows::{self, Ledger, Text};
use crate::vt::Terminal;

/// One piece of work.
const PIECE: Duration = Duration::from_millis(3);
/// Places remembered. The letter e in ten thousand lines isn't something anybody steps through.
const MOST: usize = 100_000;

/// What to look for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    /// It is a regular expression.
    pub regex: bool,
    /// Large and small letters differ.
    pub case: bool,
    /// Only where no word goes on at either end.
    pub word: bool,
}

impl Query {
    /// The words the regex library has for what is wrong, on one line, or the pattern.
    fn pattern(&self) -> Result<Option<Regex>, String> {
        if self.text.is_empty() {
            return Ok(None);
        }
        let mut pattern = if self.regex {
            self.text.clone()
        } else {
            regex::escape(&self.text)
        };
        if self.word {
            pattern = format!(r"\b{{start-half}}(?:{pattern})\b{{end-half}}");
        }
        RegexBuilder::new(&pattern)
            .case_insensitive(!self.case)
            .size_limit(1 << 20)
            .build()
            .map(Some)
            .map_err(|error| match error {
                regex::Error::CompiledTooBig(_) => "too large a pattern".into(),
                error => error
                    .to_string()
                    .lines()
                    .last()
                    .unwrap_or_default()
                    .trim_start_matches("error: ")
                    .to_owned(),
            })
    }
}

/// A place it was found: the first and the last cell, with the rows' lasting numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hit {
    pub from: (u64, u16),
    pub to: (u64, u16),
}

pub struct Finder {
    pub query: Query,
    pattern: Option<Regex>,
    /// What is wrong with the pattern.
    pub wrong: Option<String>,
    /// The rows that were looked through, by their lasting numbers.
    seen: Range<u64>,
    /// From here on a program can still change them.
    loose: u64,
    /// From the oldest to the newest.
    hits: VecDeque<Hit>,
    pub at: Option<Hit>,
    /// The search began here: the nearest place above is the first.
    from: u64,
    done: bool,
}

impl Finder {
    /// `from` is the lasting number of the lowest row that is looked at.
    pub fn new(query: Query, from: u64) -> Finder {
        let (pattern, wrong) = match query.pattern() {
            Ok(pattern) => (pattern, None),
            Err(wrong) => (None, Some(wrong)),
        };
        Finder {
            query,
            pattern,
            wrong,
            seen: 0..0,
            loose: 0,
            hits: VecDeque::new(),
            at: None,
            from,
            done: false,
        }
    }

    /// The same search for something else, from where it began.
    pub fn change(&mut self, query: Query) {
        *self = Finder::new(query, self.from);
    }

    /// Everything from before is void, as after [`Ledger::sync`] said no.
    pub fn restart(&mut self, from: u64) {
        *self = Finder::new(std::mem::take(&mut self.query), from);
    }

    /// There was output, or the window changed: the rows on the screen aren't what they were.
    pub fn output(&mut self, vt: &Terminal<'static>, ledger: &Ledger) {
        if self.seen.is_empty() {
            return;
        }
        let top = ledger.number(vt.scrollback_rows().unwrap_or(0) as u64);
        let mut end = self.seen.end.min(self.loose).min(top);
        // a line that goes on in a loose row is looked through anew as a whole
        if let Some(row) = ledger.row(end) {
            end = ledger.number(rows::line_around(vt, row).start);
        }
        self.seen.end = end.max(self.seen.start);
        while self.hits.back().is_some_and(|h| h.to.0 >= self.seen.end) {
            self.hits.pop_back();
        }
        let first = ledger.first();
        while self.hits.front().is_some_and(|h| h.from.0 < first) {
            self.hits.pop_front();
        }
        self.seen.start = self.seen.start.max(first).min(self.seen.end);
    }

    /// Looks through some more. `true` when that wasn't all.
    pub fn step(&mut self, vt: &Terminal<'static>, ledger: &Ledger) -> bool {
        let Some(pattern) = self.pattern.take() else {
            self.done = true;
            return false;
        };
        let began = Instant::now();
        let total = ledger.number(rows::total(vt));
        let first = ledger.first();
        if self.seen.is_empty() && self.hits.is_empty() {
            self.seen = total..total;
        }
        if self.seen.end < total {
            self.loose = ledger.number(vt.scrollback_rows().unwrap_or(0) as u64);
        }
        while self.seen.end < total && began.elapsed() < PIECE {
            let row = self.seen.end - first;
            let line = row..rows::line_around(vt, row).end.max(row + 1);
            self.seen.end = first + line.end;
            for hit in found(vt, &pattern, line, first) {
                self.hits.push_back(hit);
            }
            while self.hits.len() > MOST {
                self.hits.pop_front();
            }
        }
        let mut full = self.hits.len() >= MOST;
        while self.seen.end >= total && self.seen.start > first && !full && began.elapsed() < PIECE {
            if self.seen.is_empty() {
                self.loose = ledger.number(vt.scrollback_rows().unwrap_or(0) as u64);
            }
            let row = self.seen.start - first - 1;
            let line = rows::line_around(vt, row).start..row + 1;
            self.seen.start = first + line.start;
            for hit in found(vt, &pattern, line, first).into_iter().rev() {
                self.hits.push_front(hit);
            }
            full = self.hits.len() >= MOST;
        }
        self.pattern = Some(pattern);
        self.done = self.seen.end >= total && (self.seen.start <= first || full);
        self.settle();
        !self.done
    }

    /// Sees that there is a place to be at, and that it is still one.
    fn settle(&mut self) {
        if let Some(at) = self.at {
            if self.seen.contains(&at.from.0) && self.hits.binary_search(&at).is_err() {
                self.from = at.from.0;
                self.at = None;
            } else {
                return;
            }
        }
        let above = self.hits.partition_point(|h| h.from.0 <= self.from);
        self.at = match above.checked_sub(1) {
            Some(n) => self.hits.get(n).copied(),
            None if self.done => self.hits.front().copied(),
            None => None,
        };
    }

    /// Goes to the next older place, or a newer one. The ends meet.
    pub fn go(&mut self, older: bool) {
        let last = self.hits.len().checked_sub(1);
        let Some((at, last)) = self.index().zip(last) else {
            return;
        };
        let to = match older {
            true if at == 0 => last,
            true => at - 1,
            false if at == last => 0,
            false => at + 1,
        };
        self.at = self.hits.get(to).copied();
    }

    fn index(&self) -> Option<usize> {
        self.hits.binary_search(&self.at?).ok()
    }

    /// How far down the list the place is, counted from the newest, from 1.
    pub fn nth(&self) -> Option<usize> {
        Some(self.hits.len() - self.index()?)
    }

    pub fn count(&self) -> usize {
        self.hits.len()
    }

    /// Everything was looked through, or as much as is worth it.
    pub fn done(&self) -> bool {
        self.done
    }

    pub fn full(&self) -> bool {
        self.hits.len() >= MOST
    }

    /// Those that touch these rows.
    pub fn within(&self, rows: Range<u64>) -> impl Iterator<Item = &Hit> {
        let from = self.hits.partition_point(|h| h.to.0 < rows.start);
        self.hits.range(from..).take_while(move |h| h.from.0 < rows.end)
    }

    pub fn all(&self) -> impl Iterator<Item = &Hit> {
        self.hits.iter()
    }
}

fn found(vt: &Terminal<'static>, pattern: &Regex, rows: Range<u64>, first: u64) -> Vec<Hit> {
    let text = match Text::read(vt, rows) {
        Ok(text) => text,
        Err(error) => {
            tracing::debug!("a line isn't searched: {error}");
            return Vec::new();
        }
    };
    pattern
        .find_iter(&text.text)
        .filter(|m| !m.is_empty())
        .map(|m| {
            let (row, col) = text.at(m.start());
            let (last, end) = text.at(m.end() - 1);
            Hit {
                from: (first + row, col),
                to: (first + last, end + rows::width(vt, last, end) - 1),
            }
        })
        .collect()
}
