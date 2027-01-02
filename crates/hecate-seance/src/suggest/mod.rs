//! Suggestions while a command is typed: what the parts that make them, rank them and draw them tell
//! each other.
//!
//! ```text
//! nushell ──Hello, Told, Ran──► Listener ──► model ──Popover──► view
//!    ▲   ◄──Reply──────────────────┘          ▲  ▲               │
//!    └──List────────(wire)────────────────────┘  └──────Act──────┘
//!                      quiet::look ──List──► model
//! ```
//!
//! - `shell/` (the program's own module) has nushell's script and the socket. It reads and writes [`wire`],
//!   and calls a [`Listener`].
//! - [`model`] is behind that [`Listener`]: it numbers the lines, keeps the newest, ranks, and says
//!   what is to be seen ([`Popover`]) and typed ([`Typed`]).
//! - [`quiet`] finds what can be known without running anything of the folder's.
//! - [`view`] draws a [`Popover`] and answers with an [`Act`].
//!
//! Two rules are kept by types. What is drawn is [`Words`], which went through the cleaner of
//! [`plain`]. What is typed into the shell is [`Typed`], which can't hold a line break, so taking a
//! row never runs anything.
//!
//! Places in a line are counted in bytes, as nushell does.

pub mod model;
pub mod quiet;
pub mod view;
pub mod wire;

use std::ops::{Deref, Range};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::widget::plain;

/// Rows in one [`List`].
pub const MOST_ROWS: usize = 200;
/// Lines of history that are kept.
pub const MOST_HISTORY: usize = 5000;
/// How long the shell waits for a [`Reply`] while a key is held up by it. After one miss it doesn't
/// wait again until the next prompt.
pub const REPLY_WAIT: Duration = Duration::from_millis(50);
/// The key that makes nushell tell its line once more, changing nothing: F20, which the script binds to
/// a repaint. It is sent to the shell to ask for a [`Look::Asked`].
pub const TELL_AGAIN: &str = "\x1b[57383u";

/// When the list opens (`suggestions`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum When {
    /// `"typing"`
    #[default]
    Typing,
    /// `"asked"`: with Tab and Ctrl+Space.
    Asked,
    /// `"never"`: nushell keeps its own menu, and nothing is set up in it.
    Never,
}

/// What Enter does (`suggestion_enter`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Enter {
    /// `"chosen"`: takes the row once you moved in the list, and doesn't run it. Before that it runs
    /// the line as typed.
    #[default]
    Chosen,
    /// `"run"`: always runs the line as typed.
    Run,
}

/// The settings of the suggestions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub when: When,
    /// The details are open at first (`suggestion_details`).
    pub details: bool,
    pub enter: Enter,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            when: When::default(),
            details: true,
            enter: Enter::default(),
        }
    }
}

/// Text fit to be drawn: one line, without characters nobody sees, and not too long.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Words(String);

impl Words {
    /// No longer than `max` characters.
    pub fn new(text: &str, max: usize) -> Words {
        Words(plain(text, max))
    }
}

impl Deref for Words {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// Text fit to be typed into the shell: without line breaks and control characters, so it can neither
/// run nor end the paste it is sent in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Typed(String);

impl Typed {
    /// `text` without what may not be in it.
    pub fn new(text: &str) -> Typed {
        Typed(text.chars().filter(|c| Typed::takes(*c)).collect())
    }

    /// `text`, if nothing has to be left out. For a line that would mean something else without its
    /// breaks, such as one from the history.
    pub fn whole(text: &str) -> Option<Typed> {
        text.chars().all(Typed::takes).then(|| Typed(text.to_owned()))
    }

    fn takes(c: char) -> bool {
        !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}')
    }
}

impl Deref for Typed {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// When, where and how a line ran, as far as somebody knows. nushell does if its history is SQLite, and
/// Seance does for what ran in this tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ran {
    pub when: Option<SystemTime>,
    pub folder: Option<Words>,
    pub took: Option<Duration>,
    /// The exit code.
    pub status: Option<i32>,
}

impl Ran {
    /// `folder` as it is drawn.
    pub fn folder(folder: &Path) -> Words {
        Words::new(&folder.to_string_lossy(), Suggestion::LABEL)
    }
}

/// A line that ran before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Past {
    pub line: String,
    pub ran: Ran,
}

/// What the shell says once, when it starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hello {
    /// nushell's version.
    pub nushell: String,
    /// Lines that ran before, the newest last, at most [`MOST_HISTORY`].
    pub history: Vec<Past>,
}

/// The line as it stands in the shell. It is told at every change of the line or the cursor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Told {
    line: String,
    pos: usize,
    /// The folder the shell is in.
    pub folder: PathBuf,
}

impl Told {
    /// `None` if `pos` isn't a place in the line.
    pub fn new(line: impl Into<String>, pos: usize, folder: impl Into<PathBuf>) -> Option<Told> {
        let line = line.into();
        line.is_char_boundary(pos).then(|| Told {
            line,
            pos,
            folder: folder.into(),
        })
    }

    pub fn line(&self) -> &str {
        &self.line
    }

    /// Where the cursor is.
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// The part that suggestions are for.
    pub fn before(&self) -> &str {
        &self.line[..self.pos]
    }
}

/// Which lookup the shell may do for a line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    /// None.
    #[default]
    No,
    /// nushell's own completions. The user's external completer is not called.
    Quiet,
    /// Somebody asked: the external completer too, which may run programs.
    Asked,
}

/// The answer to a [`Told`]. A key waits for it, so it comes from what is in memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    /// The number of this line, never used twice in a tab. A [`List`] for it carries it back.
    pub number: u64,
    /// The grey rest of an earlier line. nushell draws it behind the cursor and types it itself.
    pub rest: Option<Typed>,
    pub look: Look,
}

/// Hears the shell of one tab. The calls come from the socket's threads, one at a time.
///
/// None of them may wait: not for a lookup, a disk, or a lock that somebody draws or reads under.
pub trait Listener: Send + Sync {
    fn hello(&self, hello: Hello);
    fn told(&self, told: Told) -> Reply;
    fn list(&self, list: List);
    /// A line starts to run. `None` is one that nushell doesn't keep (it begins with a space, say).
    fn ran(&self, line: Option<String>);
}

/// What a row is. The picture and the word at its right go by this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    Command,
    /// A command that is part of the language.
    Keyword,
    Alias,
    /// A program on the `PATH`.
    Program,
    Flag,
    File,
    Folder,
    Variable,
    /// Of a record.
    Field,
    Module,
    Operator,
    Branch,
    Tag,
    Remote,
    /// Of a Makefile.
    Target,
    /// The rest of a line that ran before.
    History,
    /// Anything else.
    #[default]
    Value,
}

/// Something that could stand in the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// What is typed.
    pub text: Typed,
    /// The same as it is drawn. Letters are looked for, and lit, in this.
    pub label: Words,
    pub kind: Kind,
    /// One sentence, or nothing.
    pub about: Words,
    /// The part of the line it stands in for. It ends at the cursor.
    pub replaces: Range<usize>,
    /// A space belongs behind it.
    pub space: bool,
    /// Of a command, when there was room to send it.
    pub signature: Option<Box<Signature>>,
    /// Of a [`Kind::History`]: the last time it ran.
    pub ran: Option<Box<Ran>>,
    /// What else its source knows, a word for each and what it says, in the order they are drawn:
    /// `size`, `3.1 kB`. At most [`Suggestion::FACTS`] are. A value that may be a secret is never one.
    pub facts: Vec<(Words, Words)>,
}

impl Suggestion {
    /// The longest label, and the longest sentence.
    pub const LABEL: usize = 200;
    pub const ABOUT: usize = 400;
    /// The most facts, and the longest word for one and what it says.
    pub const FACTS: usize = 6;
    pub const FACT: (usize, usize) = (12, 200);

    pub fn new(text: &str, kind: Kind, replaces: Range<usize>) -> Suggestion {
        Suggestion {
            text: Typed::new(text),
            label: Words::new(text, Self::LABEL),
            kind,
            about: Words::default(),
            replaces,
            space: false,
            signature: None,
            ran: None,
            facts: vec![],
        }
    }

    pub fn about(mut self, text: &str) -> Suggestion {
        self.about = Words::new(text, Self::ABOUT);
        self
    }

    /// One more fact, unless there are enough.
    pub fn fact(mut self, word: &str, says: &str) -> Suggestion {
        if self.facts.len() < Self::FACTS {
            let (word_, says_) = Self::FACT;
            self.facts
                .push((Words::new(word, word_), Words::new(says, says_)));
        }
        self
    }
}

/// Who a [`List`] is from. A newer list for the same line takes the place of the one from the same
/// source, and leaves the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Shell,
    Quiet,
}

/// What one source knows about a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct List {
    /// [`Reply::number`] of the line.
    pub number: u64,
    pub source: Source,
    /// The best first, at most [`MOST_ROWS`].
    pub rows: Vec<Suggestion>,
    /// There were more than fit.
    pub more: bool,
    /// Where in the command the cursor is. From the shell only, and not before nushell 0.117.
    pub place: Option<Place>,
    /// Of the command the cursor is in. From the shell only.
    pub signature: Option<Signature>,
    /// The program that would have to be run to know (`make`), so that waits for an [`Look::Asked`].
    /// From [`quiet`] only.
    pub only: Option<Words>,
}

impl List {
    pub fn new(number: u64, source: Source) -> List {
        List {
            number,
            source,
            rows: vec![],
            more: false,
            place: None,
            signature: None,
            only: None,
        }
    }

    /// Without what can't stand in `told`, and no longer than a list may be. After this every part
    /// that the list names can be cut out of the line.
    pub fn fit(mut self, told: &Told) -> List {
        let fits = |part: &Range<usize>| part.end == told.pos && told.line.get(part.clone()).is_some();
        self.rows
            .retain(|row| fits(&row.replaces) && !row.text.is_empty());
        self.place = self.place.filter(|place| fits(&place.word));
        self.more |= self.rows.len() > MOST_ROWS;
        self.rows.truncate(MOST_ROWS);
        self
    }
}

/// What is expected where the cursor is, by nushell's own reading of the line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub kind: PlaceKind,
    /// The command and its words up to the cursor. The first can be two words (`str trim`), the last is
    /// the one being typed and can be empty. They are as written, quotes included, but an alias is
    /// followed to what it stands for.
    pub command: Vec<String>,
    /// The part of the line being typed.
    pub word: Range<usize>,
    /// What fits there, in nushell's words (`directory`).
    pub shape: Option<Words>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlaceKind {
    /// The name of a command.
    Command,
    /// The name of a flag.
    Flag,
    /// The value of the flag with this long name.
    FlagValue(String),
    /// The argument with this number, flags not counted.
    Positional(usize),
    /// The argument with this number of a program nushell knows nothing about, flags counted.
    External(usize),
    #[default]
    Other,
}

/// What a command takes and gives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signature {
    pub name: Words,
    pub about: Words,
    /// In nushell's order.
    pub parameters: Vec<Parameter>,
    /// What goes in and what comes out then, in nushell's words.
    pub types: Vec<(Words, Words)>,
}

impl Signature {
    /// The parameter that `place` is at.
    pub fn at(&self, place: &Place) -> Option<usize> {
        match &place.kind {
            PlaceKind::FlagValue(flag) => self.parameters.iter().position(|p| {
                matches!(p.kind, ParameterKind::Named | ParameterKind::Switch) && *p.name == **flag
            }),
            PlaceKind::Positional(number) => {
                let mut places = self
                    .parameters
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.kind == ParameterKind::Positional);
                let rest = || self.parameters.iter().position(|p| p.kind == ParameterKind::Rest);
                places.nth(*number).map(|(at, _)| at).or_else(rest)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterKind {
    Positional,
    /// Any number of them, at the end.
    Rest,
    /// A flag with a value.
    Named,
    /// A flag without one.
    Switch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    /// Without dashes and dots.
    pub name: Words,
    pub kind: ParameterKind,
    /// The one letter of a flag.
    pub short: Option<char>,
    /// What fits, in nushell's words.
    pub shape: Option<Words>,
    pub optional: bool,
    pub about: Words,
}

/// The list as it is to be drawn. While there is nothing to see, there is none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Popover {
    /// The number of this list: a new one whenever a row comes, goes or moves. See [`RowId`].
    pub list: u64,
    /// The line it is for. Like the folder in it and the rows, it is private: none of it goes to a log.
    pub told: Told,
    /// Where in the line the list stands: under this byte.
    pub under: usize,
    pub rows: Vec<Row>,
    /// The row that Tab takes, and whose details are shown. It is the first until somebody moves.
    pub chosen: usize,
    /// Somebody moved in the list, so Enter may take the row ([`Enter::Chosen`]).
    pub moved: bool,
    /// There are more than these.
    pub more: bool,
    /// The details are open.
    pub details: bool,
    /// Of the command that is being written, above the rows.
    pub arguments: Option<Arguments>,
    /// Only this program knows what fits. The foot offers to ask it ([`Act::Ask`]).
    pub only: Option<Words>,
    /// It was asked, and the answer isn't there yet.
    pub asking: bool,
}

impl Popover {
    pub fn id(&self, row: usize) -> RowId {
        RowId { list: self.list, row }
    }

    /// The row a press went down on, unless the list changed since.
    pub fn row(&self, id: RowId) -> Option<&Row> {
        (id.list == self.list).then(|| self.rows.get(id.row)).flatten()
    }

    pub fn chosen(&self) -> Option<&Row> {
        self.rows.get(self.chosen)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub suggestion: Suggestion,
    /// The letters that matched, as bytes of its label, in order.
    pub lit: Vec<Range<usize>>,
}

/// The command that is being written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Arguments {
    pub signature: Signature,
    /// The parameter the cursor is at.
    pub at: Option<usize>,
}

/// A row of one list. A press keeps it until it is let go: in a list that changed meanwhile it names
/// nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RowId {
    list: u64,
    row: usize,
}

/// What somebody did in the popover with the mouse or a finger. Keys and the gamepad go to the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Take(RowId),
    /// The program in [`Popover::only`] may be asked.
    Ask,
    /// Shows or folds the details.
    Details,
    Close,
}

#[cfg(test)]
mod tests;
