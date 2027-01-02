//! The lines that ran before. They stay in memory and are never logged.

use std::collections::{HashMap, VecDeque};

use rustc_hash::FxHashSet;

use super::words::parts;
use crate::suggest::{MOST_HISTORY, Typed};

/// Words that are remembered with the time they were used.
const MOST_WORDS: usize = 50_000;
/// Bytes of a line that is kept, and of a word.
const LINE: usize = 4096;
const WORD: usize = 200;

#[derive(Default)]
pub struct History {
    /// The newest last, each once, and only those that can be typed again as they are.
    lines: VecDeque<String>,
    /// When a word was last used, by the first word of its command. Commands themselves are under "".
    words: HashMap<String, HashMap<String, u64>>,
    /// Counts the lines.
    now: u64,
}

impl History {
    /// `lines` with the newest last.
    pub fn new(lines: Vec<String>) -> History {
        let mut history = History::default();
        for line in &lines {
            history.remember(line);
        }
        let mut seen = FxHashSet::default();
        for line in lines.iter().rev().filter(|line| can_be_kept(line)) {
            if history.lines.len() < MOST_HISTORY && seen.insert(line) {
                history.lines.push_front(line.clone());
            }
        }
        history
    }

    pub fn add(&mut self, line: &str) {
        self.remember(line);
        if can_be_kept(line) {
            self.lines.retain(|old| old != line);
            self.lines.push_back(line.to_owned());
            if self.lines.len() > MOST_HISTORY {
                self.lines.pop_front();
            }
        }
    }

    /// What followed `start` in the lines that began with it, the newest first.
    pub fn rests<'a>(&'a self, start: &'a str) -> impl Iterator<Item = Typed> + 'a {
        self.lines
            .iter()
            .rev()
            .filter_map(move |line| line.strip_prefix(start))
            .filter(|rest| !rest.is_empty())
            .filter_map(Typed::whole)
    }

    /// How lately `word` was used, in a command that begins with `command`, or as a command if that is
    /// empty. More is later.
    pub fn used(&self, command: &str, word: &str) -> Option<u64> {
        self.words.get(command)?.get(word).copied()
    }

    fn remember(&mut self, line: &str) {
        self.now += 1;
        if line.len() > LINE {
            return;
        }
        for words in parts(line) {
            let first = &line[words[0].clone()];
            if first.is_empty() {
                continue;
            }
            // a command can be up to three words (`str trim`)
            for last in words.iter().take(3).filter(|word| !word.is_empty()) {
                self.note("", &line[words[0].start..last.end]);
            }
            for word in words[1..].iter().filter(|word| !word.is_empty()) {
                self.note(first, &line[word.clone()]);
            }
        }
        if self.size() > MOST_WORDS {
            self.forget();
        }
    }

    fn note(&mut self, command: &str, word: &str) {
        if command.len() > WORD || word.len() > WORD {
            return;
        }
        if !self.words.contains_key(command) {
            self.words.insert(command.to_owned(), HashMap::new());
        }
        if let Some(words) = self.words.get_mut(command) {
            words.insert(word.to_owned(), self.now);
        }
    }

    fn size(&self) -> usize {
        self.words.values().map(HashMap::len).sum()
    }

    /// The older half goes.
    fn forget(&mut self) {
        let mut times: Vec<u64> = self.words.values().flat_map(HashMap::values).copied().collect();
        let middle = times.len() / 2;
        let (_, middle, _) = times.select_nth_unstable(middle);
        let middle = *middle;
        self.words.retain(|_, words| {
            words.retain(|_, time| *time > middle);
            !words.is_empty()
        });
    }
}

fn can_be_kept(line: &str) -> bool {
    line.len() <= LINE && !line.trim().is_empty() && Typed::whole(line).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suggest::MOST_HISTORY;

    fn history(lines: &[&str]) -> History {
        History::new(lines.iter().map(|l| (*l).to_owned()).collect())
    }

    fn rests(history: &History, start: &str) -> Vec<String> {
        history.rests(start).map(|rest| rest.to_string()).collect()
    }

    #[test]
    fn the_newest_line_comes_first_and_each_only_once() {
        let mut history = history(&["git log", "git push", "ls", "git log"]);
        assert_eq!(rests(&history, "git "), ["log", "push"]);
        history.add("git push");
        assert_eq!(rests(&history, "git "), ["push", "log"]);
        assert_eq!(rests(&history, "git log"), [""; 0]);
        assert_eq!(rests(&history, "Git"), [""; 0]);
    }

    #[test]
    fn a_line_with_breaks_is_not_offered_but_its_words_count() {
        let history = history(&["for x in 1..2 {\n sort-by x\n}", "for x\u{1b}[201~"]);
        assert_eq!(rests(&history, "for"), [""; 0]);
        assert!(history.used("", "sort-by").is_some());
    }

    #[test]
    fn words_know_their_command() {
        let history = history(&["git switch main", "ls | str trim --left", "cargo switch"]);
        assert!(history.used("git", "switch") < history.used("cargo", "switch"));
        assert!(history.used("git", "switch").is_some());
        assert!(history.used("", "str trim").is_some());
        assert!(history.used("str", "--left").is_some());
        assert_eq!(history.used("", "switch"), None);
        assert_eq!(history.used("git", "git"), None);
    }

    #[test]
    fn it_does_not_grow_without_end() {
        let mut history = History::default();
        for n in 0..3 * MOST_HISTORY {
            history.add(&format!("run a{n} b{n} c{n}"));
        }
        assert_eq!(history.rests("run").count(), MOST_HISTORY);
        assert!(history.size() <= MOST_WORDS, "{}", history.size());
        let newest = format!("a{}", 3 * MOST_HISTORY - 1);
        assert!(history.used("run", &newest).is_some());
        assert_eq!(history.used("run", "a0"), None);
    }
}
