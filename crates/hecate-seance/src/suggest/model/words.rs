//! Where commands and words begin, near enough to rank by. What a line means is for the shell to say.

use std::ops::Range;

/// The words of every command in `line`. The last word of a command is empty if nothing of it was typed
/// yet, so there is always one.
pub fn parts(line: &str) -> Vec<Vec<Range<usize>>> {
    let mut parts = vec![];
    let mut words = vec![];
    let mut word = 0..0;
    let mut quote = None;
    let mut escaped = false;
    for (at, c) in line.char_indices() {
        let next = at + c.len_utf8();
        match c {
            _ if quote.is_some() => {
                if quote == Some(c) && !escaped {
                    quote = None;
                }
                escaped = c == '\\' && quote == Some('"') && !escaped;
            }
            '"' | '\'' | '`' if word.is_empty() => quote = Some(c),
            '|' | ';' | '(' | ')' | '{' | '}' | '\n' => {
                words.push(word);
                parts.push(std::mem::take(&mut words));
                word = next..next;
                continue;
            }
            c if c.is_whitespace() => {
                if !word.is_empty() {
                    words.push(word);
                }
                word = next..next;
                continue;
            }
            _ => {}
        }
        word.end = next;
    }
    words.push(word);
    parts.push(words);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(line: &str) -> Vec<Vec<&str>> {
        let words = |words: Vec<Range<usize>>| words.into_iter().map(|w| &line[w]).collect();
        parts(line).into_iter().map(words).collect()
    }

    #[test]
    fn a_line_is_cut_into_commands_and_words() {
        assert_eq!(split(""), [[""]]);
        assert_eq!(split("ls -l"), [["ls", "-l"]]);
        assert_eq!(split("  ls | so"), [vec!["ls", ""], vec!["so"]]);
        assert_eq!(split("git "), [["git", ""]]);
        assert_eq!(
            split("echo (ls é)"),
            [vec!["echo", ""], vec!["ls", "é"], vec![""]]
        );
        assert_eq!(split("a; b\nc"), [["a"], ["b"], ["c"]]);
    }

    #[test]
    fn quotes_hold_a_word_together() {
        assert_eq!(split("open 'a | b' c"), [["open", "'a | b'", "c"]]);
        assert_eq!(split(r#"echo "a\" b" x"#), [["echo", r#""a\" b""#, "x"]]);
        assert_eq!(split("open `my f"), [["open", "`my f"]]);
        // only at the start of a word, or it's an apostrophe
        assert_eq!(split("echo don't stop"), [["echo", "don't", "stop"]]);
    }
}
