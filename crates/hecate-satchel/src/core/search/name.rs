use globset::GlobBuilder;
use regex::bytes::RegexBuilder;

use super::run::QueryError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Any,
    File,
    Dir,
}

#[derive(Clone, Debug)]
enum Matcher {
    All,
    Regex(regex::bytes::Regex),
    Glob(globset::GlobMatcher),
}

/// What to find by name. fd's rules: the pattern is a regex unless it says otherwise, case is
/// smart (ignored unless the pattern has a capital), and it matches the file's name, or the
/// path from the search root when the pattern contains a `/`.
#[derive(Clone, Debug)]
pub struct NameQuery {
    matcher: Matcher,
    full_path: bool,
    pub kind: Kind,
}

impl NameQuery {
    /// `input` as typed in the prompt. A prefix picks the syntax: `glob:*.png`, `re:^img_\d+`,
    /// `lit:a.b` (the text as it is). With none it is a regex; an empty pattern matches
    /// everything.
    pub fn parse(input: &str, kind: Kind) -> Result<NameQuery, QueryError> {
        let (mode, pat) = match input.split_once(':') {
            Some(("glob", p)) => ("glob", p),
            Some(("re", p)) => ("re", p),
            Some(("lit", p)) => ("lit", p),
            _ => ("re", input),
        };
        if pat.is_empty() {
            return Ok(NameQuery {
                matcher: Matcher::All,
                full_path: false,
                kind,
            });
        }
        let insensitive = !has_capital(pat, mode == "re");
        let full_path = pat.contains('/');
        let matcher = match mode {
            "glob" => {
                let g = GlobBuilder::new(pat)
                    .case_insensitive(insensitive)
                    .literal_separator(true)
                    .build()
                    .map_err(|e| QueryError::Pattern(e.to_string()))?;
                Matcher::Glob(g.compile_matcher())
            }
            _ => {
                let text = if mode == "lit" {
                    regex::escape(pat)
                } else {
                    pat.to_string()
                };
                let re = RegexBuilder::new(&text)
                    .case_insensitive(insensitive)
                    .unicode(true)
                    .size_limit(1 << 22)
                    .build()
                    .map_err(|e| QueryError::Pattern(first_line(&e.to_string())))?;
                Matcher::Regex(re)
            }
        };
        Ok(NameQuery {
            matcher,
            full_path,
            kind,
        })
    }

    /// `name` is the file name, `rel` the path from the search root; both as bytes.
    pub fn is_match(&self, name: &[u8], rel: &std::path::Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        match &self.matcher {
            Matcher::All => true,
            Matcher::Regex(r) => r.is_match(if self.full_path {
                rel.as_os_str().as_bytes()
            } else {
                name
            }),
            Matcher::Glob(g) => {
                if self.full_path {
                    g.is_match(rel)
                } else {
                    g.is_match(std::path::Path::new(std::ffi::OsStr::from_bytes(name)))
                }
            }
        }
    }
}

/// fd's smart case: any capital in the pattern turns case-insensitivity off. In a regex a
/// capital after a backslash (`\S`, `\W`) is syntax, not text.
fn has_capital(p: &str, is_regex: bool) -> bool {
    let mut it = p.chars();
    while let Some(c) = it.next() {
        if is_regex && c == '\\' {
            it.next();
            continue;
        }
        if c.is_uppercase() {
            return true;
        }
    }
    false
}

fn first_line(s: &str) -> String {
    s.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(s)
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    fn m(q: &NameQuery, rel: &str) -> bool {
        let name = Path::new(rel).file_name().unwrap().as_encoded_bytes();
        q.is_match(name, Path::new(rel))
    }

    #[test]
    fn regex_with_smart_case() {
        let q = NameQuery::parse("^img_\\d+", Kind::Any).unwrap();
        assert!(m(&q, "a/IMG_001.jpg"), "no capital: case-insensitive");
        assert!(!m(&q, "a/photo_img_1.jpg"));
        let q = NameQuery::parse("Readme", Kind::Any).unwrap();
        assert!(
            m(&q, "Readme.md") && !m(&q, "readme.md"),
            "a capital: case-sensitive"
        );
        // \S is syntax, not a capital.
        let q = NameQuery::parse("a\\S", Kind::Any).unwrap();
        assert!(m(&q, "AB"));
    }

    #[test]
    fn globs_and_literals() {
        let q = NameQuery::parse("glob:*.png", Kind::Any).unwrap();
        assert!(m(&q, "d/x.PNG") && m(&q, "x.png") && !m(&q, "x.jpg"));
        let q = NameQuery::parse("lit:a.b", Kind::Any).unwrap();
        assert!(m(&q, "xa.bx") && !m(&q, "xaxb"));
        let q = NameQuery::parse("glob:src/*.rs", Kind::Any).unwrap();
        assert!(m(&q, "src/main.rs") && !m(&q, "src/a/main.rs") && !m(&q, "lib/main.rs"));
        // A regex with a slash matches the path.
        let q = NameQuery::parse("src/.*\\.rs$", Kind::Any).unwrap();
        assert!(m(&q, "x/src/a.rs"));
    }

    #[test]
    fn empty_matches_everything_and_bad_patterns_are_errors() {
        assert!(m(&NameQuery::parse("", Kind::Any).unwrap(), "x"));
        assert!(m(&NameQuery::parse("glob:", Kind::Any).unwrap(), "x"));
        assert!(matches!(
            NameQuery::parse("(", Kind::Any),
            Err(QueryError::Pattern(_))
        ));
        assert!(matches!(
            NameQuery::parse("glob:[", Kind::Any),
            Err(QueryError::Pattern(_))
        ));
        // A colon that is not a prefix is part of the pattern.
        assert!(m(&NameQuery::parse("a:b", Kind::Any).unwrap(), "xa:b"));
    }

    #[test]
    fn non_utf8_names_match_on_their_bytes() {
        let q = NameQuery::parse("lit:caf", Kind::Any).unwrap();
        let name = b"caf\xe9.txt";
        assert!(q.is_match(name, Path::new(std::ffi::OsStr::from_bytes(name))));
    }

    #[test]
    fn huge_regexes_are_refused_not_compiled() {
        let q = NameQuery::parse("(a{1000}){1000}", Kind::Any);
        assert!(q.is_err());
    }
}
