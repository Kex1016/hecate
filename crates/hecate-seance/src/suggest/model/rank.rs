//! How well a row fits what is typed, and what comes before what.

use std::cmp::Reverse;
use std::ops::Range;

use nucleo_matcher::{Config, Matcher, Utf32Str, chars};

use crate::suggest::{Kind, Row, Suggestion};

/// Lines of the history in one list.
pub const MOST_LINES: usize = 5;

/// Where a row stands in the list. The smallest is first, and equal ones stay as their source sent them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rank {
    group: u8,
    /// Later is before.
    used: Reverse<u64>,
    score: Reverse<u16>,
}

impl Rank {
    /// Behind all others, unless it is the whole word already.
    pub fn later(&mut self) {
        if self.group > 0 {
            self.group = 4;
        }
    }
}

/// What is typed of a word.
pub struct Typing<'a> {
    /// As it stands in the line.
    word: &'a str,
    /// What is looked for: without an opening quote, in small letters without accents.
    letters: Vec<char>,
}

impl<'a> Typing<'a> {
    pub fn new(word: &'a str) -> Typing<'a> {
        Typing {
            word,
            letters: plain(word).collect(),
        }
    }

    /// `label` begins with it.
    pub fn begins(&self, label: &str) -> bool {
        let mut label = plain(label);
        self.letters.iter().all(|c| label.next() == Some(*c))
    }

    /// How well it fits `label` and by which letters, if all of it is there in this order.
    pub fn find(&self, matcher: &mut Matcher, label: &str) -> Option<(u16, Vec<Range<usize>>)> {
        if self.letters.is_empty() {
            return Some((0, vec![]));
        }
        // letter by letter: nucleo's own way counts a letter and its accents as one
        let (places, letters): (Vec<usize>, Vec<char>) = label.char_indices().unzip();
        let mut found = vec![];
        let score = matcher.fuzzy_indices(
            Utf32Str::Unicode(&letters),
            Utf32Str::Unicode(&self.letters),
            &mut found,
        )?;
        found.sort_unstable();
        found.dedup();
        let mut lit: Vec<Range<usize>> = vec![];
        for at in found.into_iter().map(|at| at as usize) {
            let letter = places[at]..places[at] + letters[at].len_utf8();
            match lit.last_mut() {
                Some(last) if last.end == letter.start => last.end = letter.end,
                _ => lit.push(letter),
            }
        }
        Some((score, lit))
    }

    /// What is used often comes first, if it begins with what is typed. Somebody who wrote the whole
    /// word means just that, and before there is a word the lines of the history say the most.
    pub fn rank(&self, row: &Suggestion, score: u16, used: Option<u64>) -> Rank {
        let empty = self.letters.is_empty();
        let used = used.filter(|_| self.begins(&row.label));
        let group = match row.kind {
            Kind::History if empty => 0,
            _ if *row.text == *self.word => 0,
            Kind::History => 2,
            _ if used.is_some() => 1,
            _ => 3,
        };
        Rank {
            group,
            used: Reverse(used.unwrap_or(0)),
            // the history is in its order already
            score: Reverse(if row.kind == Kind::History { 0 } else { score }),
        }
    }
}

fn plain(text: &str) -> impl Iterator<Item = char> {
    text.trim_start_matches(['"', '\'', '`'])
        .chars()
        .map(|c| chars::normalize(chars::to_lower_case(c)))
}

pub fn matcher() -> Matcher {
    let mut config = Config::DEFAULT;
    config.prefer_prefix = true;
    Matcher::new(config)
}

/// The best first.
pub fn sort(mut rows: Vec<(Rank, Row)>) -> Vec<Row> {
    rows.sort_by_key(|(rank, _)| *rank);
    rows.into_iter().map(|(_, row)| row).collect()
}
