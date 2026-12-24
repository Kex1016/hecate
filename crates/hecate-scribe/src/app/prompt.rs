//! The prompt line: what Scribe asks in place of (or above) the status line. The `:` line, go
//! to line, find and replace (ScribeFind board), and the two questions that answer with a key:
//! leaving with unsaved tabs (ScribeNix board) and saving over a file that changed on disk.

use std::time::{Duration, Instant};

use crate::widget::Query;

/// How long a question ignores answers after it appears: the Enter or `d` that was already on
/// its way (held, or pressed twice) must not answer it unread (X2 #1/#14).
const ARM: Duration = Duration::from_millis(400);

/// When a question that comes up now takes answers. A slow key arrives later than it was pressed,
/// so the wait is longer by as much.
pub fn armed_at() -> Instant {
    Instant::now() + ARM + hecate_ipc::slow_keys_delay()
}

/// A line being typed: the text and a cursor (a byte offset on a char boundary).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub cursor: usize,
}

impl Line {
    pub fn new(text: impl Into<String>) -> Line {
        let text = text.into();
        Line {
            cursor: text.len(),
            text,
        }
    }

    pub fn insert(&mut self, s: &str) {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        self.text.insert_str(self.cursor, &s);
        self.cursor += s.len();
    }

    fn prev(&self, at: usize) -> usize {
        self.text[..at].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next(&self, at: usize) -> usize {
        self.text[at..]
            .chars()
            .next()
            .map_or(self.text.len(), |c| at + c.len_utf8())
    }

    pub fn left(&mut self) {
        self.cursor = self.prev(self.cursor);
    }

    pub fn right(&mut self) {
        self.cursor = self.next(self.cursor);
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.text.len();
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let p = self.prev(self.cursor);
            self.text.replace_range(p..self.cursor, "");
            self.cursor = p;
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            let n = self.next(self.cursor);
            self.text.replace_range(self.cursor..n, "");
        }
    }

    /// Ctrl+W: the word before the cursor.
    pub fn kill_word(&mut self) {
        let mut at = self.cursor;
        while at > 0 && self.text[..at].ends_with(char::is_whitespace) {
            at = self.prev(at);
        }
        while at > 0 && !self.text[..at].ends_with(char::is_whitespace) {
            at = self.prev(at);
        }
        self.text.replace_range(at..self.cursor, "");
        self.cursor = at;
    }

    /// Ctrl+U: everything before the cursor.
    pub fn kill_start(&mut self) {
        self.text.replace_range(..self.cursor, "");
        self.cursor = 0;
    }

    pub fn set(&mut self, text: impl Into<String>) {
        *self = Line::new(text);
    }

    /// The text before and after the cursor, for drawing it.
    pub fn split(&self) -> (&str, &str) {
        self.text.split_at(self.cursor)
    }
}

/// Which field of the find prompt has the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Find,
    /// Typing the replacement.
    Replace,
    /// Stepping through matches: Enter replaces this one, `a` all, `n` skips, `u` undoes.
    Step,
}

/// The find (and replace) prompt.
#[derive(Clone, Debug)]
pub struct Find {
    pub find: Line,
    pub replace: Line,
    pub field: Field,
    pub regex: bool,
    pub case: bool,
    pub word: bool,
    pub backwards: bool,
    /// Replacements made from this prompt, for `u` to step back through.
    pub replaced: usize,
}

impl Find {
    pub fn new(backwards: bool) -> Find {
        Find {
            find: Line::default(),
            replace: Line::default(),
            field: Field::Find,
            regex: true,
            case: false,
            word: false,
            backwards,
            replaced: 0,
        }
    }

    pub fn query(&self) -> Query {
        Query {
            pattern: self.find.text.clone(),
            regex: self.regex,
            case: self.case,
            word: self.word,
        }
    }

    /// The replace row shows once the replacement has words or keys.
    pub fn replacing(&self) -> bool {
        self.field != Field::Find || !self.replace.text.is_empty()
    }
}

/// What a leave question leads to once answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// Close the tab at this index.
    CloseTab(usize),
    /// Quit the app.
    Quit,
}

#[derive(Clone, Debug)]
pub enum Prompt {
    /// `:`.
    Command {
        line: Line,
        history: Option<usize>,
    },
    /// `g l`, Ctrl+G.
    Goto {
        line: Line,
    },
    Find(Find),
    /// Tabs with changes would be lost: `s` saves them, `d` leaves them, Esc stays.
    Leave {
        tabs: Vec<usize>,
        names: Vec<String>,
        after: After,
        armed: Instant,
    },
    /// The file changed on disk since it was opened: `y` saves over it, `r` reads it again,
    /// Esc keeps the text unsaved.
    Changed {
        tab: usize,
        root: bool,
        armed: Instant,
    },
}

impl Prompt {
    pub fn command(text: &str) -> Prompt {
        Prompt::Command {
            line: Line::new(text),
            history: None,
        }
    }

    /// Whether a question may take an answer yet.
    pub fn armed(&self, now: Instant) -> bool {
        match self {
            Prompt::Leave { armed, .. } | Prompt::Changed { armed, .. } => now >= *armed,
            _ => true,
        }
    }

    /// Whether it replaces the status line (the find prompt and the questions sit above it).
    pub fn replaces_status(&self) -> bool {
        matches!(self, Prompt::Command { .. } | Prompt::Goto { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_edits_on_char_boundaries() {
        let mut l = Line::new("héllo");
        l.left();
        l.left();
        l.backspace();
        assert_eq!(l.text, "hélo");
        l.home();
        l.right();
        l.right();
        l.insert("x\ty");
        assert_eq!(l.text, "héxylo", "control characters are dropped");
        l.end();
        l.insert(" world");
        l.kill_word();
        assert_eq!(l.text, "héxylo ");
        l.kill_start();
        assert_eq!(l.text, "");
    }

    #[test]
    fn questions_are_armed_after_a_moment() {
        let now = Instant::now();
        let p = Prompt::Leave {
            tabs: vec![0],
            names: vec!["a".into()],
            after: After::Quit,
            armed: now + ARM,
        };
        assert!(!p.armed(now));
        assert!(p.armed(now + ARM));
        assert!(Prompt::command("w").armed(now));
    }
}
