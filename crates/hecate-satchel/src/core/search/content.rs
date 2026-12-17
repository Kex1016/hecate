use std::io;
use std::ops::Range;
use std::path::Path;

use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};

use super::run::{Hit, HitKind, QueryError};

/// The longest line text a hit carries; longer lines are cut (minified files, say).
const MAX_LINE: usize = 400;
/// The most match ranges kept for one line.
const MAX_RANGES: usize = 64;

/// What to find inside files. ripgrep's rules: a regex with smart case, binary files skipped.
#[derive(Clone, Debug)]
pub struct ContentQuery {
    matcher: RegexMatcher,
    /// Lines reported from one file at most.
    pub max_per_file: usize,
}

impl ContentQuery {
    /// `input` as typed: a regex, or `lit:text` to match the text as it is (`re:` is the
    /// default spelled out). Case is ignored unless the pattern has a capital.
    pub fn parse(input: &str) -> Result<ContentQuery, QueryError> {
        let (fixed, pat) = match input.split_once(':') {
            Some(("lit", p)) => (true, p),
            Some(("re", p)) => (false, p),
            _ => (false, input),
        };
        if pat.is_empty() {
            return Err(QueryError::Empty);
        }
        let matcher = RegexMatcherBuilder::new()
            .case_smart(true)
            .fixed_strings(fixed)
            .size_limit(1 << 22)
            .build(pat)
            .map_err(|e| {
                QueryError::Pattern(e.to_string().lines().last().unwrap_or("").trim().to_string())
            })?;
        Ok(ContentQuery {
            matcher,
            max_per_file: 1000,
        })
    }

    pub(super) fn searcher() -> Searcher {
        SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .line_number(true)
            .build()
    }

    /// Reads `path` and calls `emit` for each matching line, until it returns false or the
    /// per-file cap is reached.
    pub(super) fn search_file(
        &self,
        searcher: &mut Searcher,
        path: &Path,
        emit: &mut dyn FnMut(Hit) -> bool,
    ) -> io::Result<()> {
        let mut sink = Collect {
            matcher: &self.matcher,
            path,
            emit,
            count: 0,
            max: self.max_per_file,
        };
        searcher.search_path(&self.matcher, path, &mut sink)
    }

    /// The lines of `text` that match, as (line number from 1, text, ranges): for the preview
    /// pane and for tests.
    pub fn lines(&self, text: &[u8]) -> Vec<(u64, String, Vec<Range<usize>>)> {
        let mut out = Vec::new();
        for (i, l) in text.split(|&b| b == b'\n').enumerate() {
            let l = trim_eol(l);
            if self.matcher.is_match(l).unwrap_or(false) {
                let (t, r) = line_hit(&self.matcher, l);
                out.push((i as u64 + 1, t, r));
            }
        }
        out
    }
}

struct Collect<'a> {
    matcher: &'a RegexMatcher,
    path: &'a Path,
    emit: &'a mut dyn FnMut(Hit) -> bool,
    count: usize,
    max: usize,
}

impl Sink for Collect<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, m: &SinkMatch<'_>) -> Result<bool, io::Error> {
        let (text, ranges) = line_hit(self.matcher, trim_eol(m.bytes()));
        let hit = Hit {
            path: self.path.to_path_buf(),
            kind: HitKind::Line {
                line: m.line_number().unwrap_or(0),
                text,
                ranges,
            },
        };
        self.count += 1;
        Ok((self.emit)(hit) && self.count < self.max)
    }
}

fn trim_eol(mut l: &[u8]) -> &[u8] {
    if let Some(r) = l.strip_suffix(b"\n") {
        l = r;
    }
    if let Some(r) = l.strip_suffix(b"\r") {
        l = r;
    }
    l
}

/// The text to show for a matching line (cut to [`MAX_LINE`] bytes, invalid UTF-8 replaced)
/// and the byte ranges of the matches in that text.
fn line_hit(matcher: &RegexMatcher, line: &[u8]) -> (String, Vec<Range<usize>>) {
    let mut found: Vec<Range<usize>> = Vec::new();
    let _ = matcher.find_iter(line, |m| {
        found.push(m.start()..m.end());
        found.len() < MAX_RANGES
    });
    let cut = line.len().min(MAX_LINE);
    let shown = &line[..cut];
    let text = String::from_utf8_lossy(shown).into_owned();
    let valid = std::str::from_utf8(shown).is_ok();
    // Offsets into the lossy text: a replaced byte sequence changes the length.
    let map = |at: usize| {
        if valid {
            at
        } else {
            String::from_utf8_lossy(&shown[..at]).len()
        }
    };
    let ranges = found
        .into_iter()
        .filter(|r| r.start < cut)
        .map(|r| map(r.start)..map(r.end.min(cut)).min(text.len()))
        .collect();
    (text, ranges)
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn smart_case_and_literals() {
        let q = ContentQuery::parse("fn main").unwrap();
        assert_eq!(q.lines(b"FN MAIN\nx").len(), 1);
        let q = ContentQuery::parse("Fn").unwrap();
        assert!(q.lines(b"fn").is_empty());
        let q = ContentQuery::parse("lit:a.b(").unwrap();
        assert_eq!(q.lines(b"xa.b(y\naxb(").len(), 1);
        assert!(matches!(ContentQuery::parse(""), Err(QueryError::Empty)));
        assert!(matches!(ContentQuery::parse("lit:"), Err(QueryError::Empty)));
        assert!(matches!(ContentQuery::parse("("), Err(QueryError::Pattern(_))));
    }

    #[test]
    fn ranges_point_at_the_matches() {
        let q = ContentQuery::parse("o+").unwrap();
        let hits = q.lines(b"foo bar boo\r\nnine");
        assert_eq!(hits.len(), 1);
        let (n, text, ranges) = &hits[0];
        assert_eq!((*n, text.as_str()), (1, "foo bar boo"));
        assert_eq!(ranges, &[1..3, 9..11]);
    }

    #[test]
    fn long_lines_are_cut_and_invalid_utf8_replaced() {
        let q = ContentQuery::parse("x").unwrap();
        let mut line = vec![b'a'; 1000];
        line[10] = b'x';
        line[900] = b'x';
        let (_, text, ranges) = &q.lines(&line)[0];
        assert_eq!(text.len(), MAX_LINE);
        assert_eq!(ranges, &[10..11], "the match past the cut is dropped");
        let (_, text, ranges) = &q.lines(b"\xff\xfex!")[0];
        assert_eq!(text, "\u{fffd}\u{fffd}x!");
        let r = ranges[0].clone();
        assert_eq!(&text[r], "x");
    }
}
