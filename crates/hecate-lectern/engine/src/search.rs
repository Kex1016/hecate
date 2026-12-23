//! Finding text the way a person means it: letters match whatever their case, accent or
//! ligature, any space matches any space, and a word split over two lines is still one word.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::model::{Match, one_line};
use crate::text::{SOFT_HYPHEN, is_word};

/// The longest text that is searched for.
const MAX_QUERY: usize = 200;
/// The most matches given for one page.
pub const MAX_MATCHES: usize = 10_000;
/// How much of the line around a match is given, in characters a side.
const AROUND: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchOptions {
    pub match_case: bool,
    pub whole_words: bool,
}

pub(crate) struct Query {
    folded: Vec<char>,
    options: SearchOptions,
}

/// A character of the page after folding, and the index of the one it came from.
type Folded = (char, u32);

impl Query {
    /// `None` when there is nothing to look for.
    pub fn new(text: &str, options: SearchOptions) -> Option<Query> {
        let plain: String = text.trim().chars().take(MAX_QUERY).collect();
        let folded: Vec<char> = fold(&plain, options.match_case)
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        (!folded.is_empty()).then_some(Query { folded, options })
    }

    pub fn find(&self, page: &str) -> Vec<Match> {
        let text = fold(page, self.options.match_case);
        let mut out = Vec::new();
        let mut chars: Vec<char> = Vec::new();
        let mut from = 0;
        while from < text.len() && out.len() < MAX_MATCHES {
            let Some(end) = self.matches_at(&text, from) else {
                from += 1;
                continue;
            };
            if chars.is_empty() {
                chars = page.chars().collect();
            }
            let range = text[from].1 as usize..text[end - 1].1 as usize + 1;
            let line = |c: &&char| **c != '\n';
            let before: Vec<char> = chars[..range.start]
                .iter()
                .rev()
                .take(AROUND)
                .take_while(line)
                .copied()
                .collect();
            let after: String = chars[range.end..].iter().take(AROUND).take_while(line).collect();
            out.push(Match {
                before: excerpt(&before.iter().rev().collect::<String>()),
                hit: excerpt(&chars[range.clone()].iter().collect::<String>()),
                after: excerpt(&after),
                range,
            });
            from = end;
        }
        out
    }

    /// The end of a match that starts at `from`.
    fn matches_at(&self, text: &[Folded], from: usize) -> Option<usize> {
        let mut at = from;
        for want in &self.folded {
            // the hyphen of a split word may be searched for or not
            if text.get(at)?.0 == SOFT_HYPHEN && *want != '-' && at > from {
                at += 1;
            }
            let have = text.get(at)?.0;
            if have != *want && !(have == SOFT_HYPHEN && *want == '-') {
                return None;
            }
            at += 1;
        }
        if self.options.whole_words {
            let word = |i: usize| text.get(i).is_some_and(|(c, _)| is_word(*c));
            if (from > 0 && word(from - 1) && word(from)) || (word(at - 1) && word(at)) {
                return None;
            }
        }
        Some(at)
    }
}

fn excerpt(text: &str) -> String {
    let ends = |c: Option<char>| {
        if c.is_some_and(char::is_whitespace) {
            " "
        } else {
            ""
        }
    };
    let line = one_line(&text.replace(SOFT_HYPHEN, ""), 2 * AROUND);
    if line.is_empty() {
        return ends(text.chars().next()).into();
    }
    format!(
        "{}{line}{}",
        ends(text.chars().next()),
        ends(text.chars().next_back())
    )
}

fn fold(text: &str, match_case: bool) -> Vec<Folded> {
    let mut out: Vec<Folded> = Vec::with_capacity(text.len());
    let mut after_hyphen = false;
    for (i, c) in text.chars().enumerate() {
        let i = i as u32;
        if c.is_whitespace() {
            // the line break of a split word isn't a space
            if !after_hyphen && out.last().is_none_or(|(last, _)| *last != ' ') {
                out.push((' ', i));
            }
            continue;
        }
        after_hyphen = c == SOFT_HYPHEN;
        if c.is_ascii() {
            out.push((if match_case { c } else { c.to_ascii_lowercase() }, i));
        } else if after_hyphen {
            out.push((c, i));
        } else {
            for part in std::iter::once(c).nfkd().filter(|c| !is_combining_mark(*c)) {
                let part = match part {
                    '‘' | '’' => '\'',
                    '“' | '”' => '"',
                    '‐' | '‑' | '–' | '—' => '-',
                    part => part,
                };
                if match_case {
                    out.push((part, i));
                } else {
                    // lower case can bring a mark of its own, as in İ
                    out.extend(
                        part.to_lowercase()
                            .filter(|c| !is_combining_mark(*c))
                            .map(|c| (c, i)),
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init, reason = "one match is one range")]
mod tests {
    use super::*;

    fn ranges(query: &str, page: &str, options: SearchOptions) -> Vec<std::ops::Range<usize>> {
        Query::new(query, options).map_or(vec![], |q| q.find(page).into_iter().map(|m| m.range).collect())
    }

    fn found(query: &str, page: &str) -> Vec<std::ops::Range<usize>> {
        ranges(query, page, SearchOptions::default())
    }

    #[test]
    fn letters_match_whatever_their_shape() {
        assert_eq!(found("resume", "My RÉSUMÉ"), [3..9]);
        assert_eq!(found("résumé", "my resume"), [3..9]);
        assert_eq!(found("office", "the o\u{fb03}ce"), [4..8], "a ligature");
        assert_eq!(found("don't", "don’t"), [0..5]);
        assert_eq!(found("istanbul", "İstanbul"), [0..8]);
        assert_eq!(
            found("سلام", "\u{feb3}\u{fefc}\u{fee1}"),
            [0..3],
            "drawn forms of the letters"
        );
        assert_eq!(found("محمد", "مُحَمَّد"), [0..8], "vowel marks");
        assert_eq!(found("e", "e\u{301}e"), [0..1, 2..3]);
    }

    #[test]
    fn spaces_and_split_words() {
        assert_eq!(found("two  words", "two\nwords"), [0..9]);
        assert_eq!(found("syntax", "a syn\u{ad}\ntax b"), [2..10]);
        assert_eq!(found("syntax", "a syn\u{ad}tax b"), [2..9]);
        assert_eq!(found("well-known", "well\u{ad}\nknown"), [0..11]);
        assert_eq!(found("well-known", "well-known"), [0..10]);
        assert_eq!(found("tax", "syn\u{ad}tax"), [4..7]);
    }

    #[test]
    fn case_and_whole_words() {
        let case = SearchOptions {
            match_case: true,
            whole_words: false,
        };
        let word = SearchOptions {
            match_case: false,
            whole_words: true,
        };
        assert_eq!(ranges("Moon", "moon Moon", case), [5..9]);
        assert_eq!(ranges("moon", "Moonlake moon, moons", word), [9..13]);
        assert_eq!(ranges("c++", "c++ c++x", word), [0..3, 4..7]);
        assert_eq!(
            ranges("tax", "syn\u{ad}\ntax", word),
            [] as [std::ops::Range<usize>; 0]
        );
    }

    #[test]
    fn matches_do_not_overlap_and_are_counted_out() {
        assert_eq!(found("aa", "aaaaa"), [0..2, 2..4]);
        assert_eq!(found("a", &"a".repeat(MAX_MATCHES + 50)).len(), MAX_MATCHES);
        assert!(found("", "abc").is_empty());
        assert!(found("  \n", "abc").is_empty());
        assert!(found("\u{301}", "abc").is_empty());
        assert!(found("abcd", "abc").is_empty());
    }

    #[test]
    fn a_match_brings_its_line() {
        let q = Query::new("moon", SearchOptions::default()).unwrap();
        let m = q.find("first\nand a second Moon lay\nlast").remove(0);
        assert_eq!(
            (&*m.before, &*m.hit, &*m.after),
            ("and a second ", "Moon", " lay")
        );
        let long = format!("{}moon", "word ".repeat(100));
        assert!(q.find(&long).remove(0).before.chars().count() <= AROUND + 2);
    }

    #[test]
    fn a_large_page_is_searched_in_a_blink() {
        // what a hostile page would do to a matcher that starts over at every letter
        let page = "a".repeat(200_000);
        let query = Query::new(
            &format!("{}b", "a".repeat(MAX_QUERY - 1)),
            SearchOptions::default(),
        )
        .unwrap();
        let start = std::time::Instant::now();
        assert!(query.find(&page).is_empty());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
    }
}
