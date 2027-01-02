//! The lines that ran before. They stay in memory and are never logged.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use rustc_hash::FxHashSet;

use super::words::parts;
use crate::suggest::{MOST_HISTORY, Past, Ran, Typed};

/// Words that are remembered with the time they were used.
const MOST_WORDS: usize = 50_000;
/// Bytes of a line that is kept, and of a word.
const LINE: usize = 4096;
const WORD: usize = 200;

#[derive(Default)]
pub struct History {
    /// The newest last, each once, and only those that can be typed again as they are.
    lines: VecDeque<Past>,
    /// The newest of them isn't over yet.
    running: bool,
    /// When a word was last used, by the first word of its command. Commands themselves are under "".
    words: HashMap<String, HashMap<String, u64>>,
    /// Counts the lines.
    now: u64,
}

impl History {
    /// `lines` with the newest last.
    pub fn new(lines: Vec<Past>) -> History {
        let mut history = History::default();
        for past in &lines {
            history.remember(&past.line);
        }
        let mut seen = FxHashSet::default();
        for past in lines.iter().rev().filter(|past| can_be_kept(&past.line)) {
            if history.lines.len() < MOST_HISTORY && seen.insert(&past.line) {
                history.lines.push_front(past.clone());
            }
        }
        history
    }

    /// A line starts to run. `None` is one that isn't kept.
    pub fn add(&mut self, past: Option<Past>) {
        self.running = false;
        let Some(past) = past else { return };
        self.remember(&past.line);
        if can_be_kept(&past.line) {
            self.lines.retain(|old| old.line != past.line);
            self.lines.push_back(past);
            if self.lines.len() > MOST_HISTORY {
                self.lines.pop_front();
            }
            self.running = true;
        }
    }

    /// The line that was added last is over.
    pub fn ended(&mut self, took: Duration, status: Option<i32>) {
        if std::mem::take(&mut self.running)
            && let Some(past) = self.lines.back_mut()
        {
            (past.ran.took, past.ran.status) = (Some(took), status);
        }
    }

    /// What followed `start` in the lines that began with it, the newest first.
    pub fn rests<'a>(&'a self, start: &'a str) -> impl Iterator<Item = (Typed, &'a Ran)> + 'a {
        self.lines.iter().rev().filter_map(move |past| {
            let rest = past.line.strip_prefix(start).filter(|rest| !rest.is_empty())?;
            Some((Typed::whole(rest)?, &past.ran))
        })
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

    fn past(line: &str) -> Past {
        Past {
            line: line.to_owned(),
            ..Past::default()
        }
    }

    fn history(lines: &[&str]) -> History {
        History::new(lines.iter().map(|l| past(l)).collect())
    }

    fn rests(history: &History, start: &str) -> Vec<String> {
        history.rests(start).map(|(rest, _)| rest.to_string()).collect()
    }

    #[test]
    fn the_newest_line_comes_first_and_each_only_once() {
        let mut history = history(&["git log", "git push", "ls", "git log"]);
        assert_eq!(rests(&history, "git "), ["log", "push"]);
        history.add(Some(past("git push")));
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
            history.add(Some(past(&format!("run a{n} b{n} c{n}"))));
        }
        assert_eq!(history.rests("run").count(), MOST_HISTORY);
        assert!(history.size() <= MOST_WORDS, "{}", history.size());
        let newest = format!("a{}", 3 * MOST_HISTORY - 1);
        assert!(history.used("run", &newest).is_some());
        assert_eq!(history.used("run", "a0"), None);
    }
}
