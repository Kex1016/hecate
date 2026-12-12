//! The editor's state and everything a key, a click or the host can do to it.
//!
//! The iced widget ([`super::view`]) turns events into [`Input`]s and publishes them; the host
//! hands each back to [`Editor::update`], which returns the [`Event`]s the host acts on (an app
//! command, "open the find prompt") and a [`Task`] for the clipboard. Hosts also call methods
//! directly: Satchel scrolls its preview, Scribe's prompt line drives the search.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use haiiro_iced::iced::{self, Task};
use hecate_keys::{Action, Key, KeyCode, Keymap, Outcome};

use super::document::{Change, Document, Edited, OpenError, OpenMode, ReadOnly};
use super::find::{Find, Preview, Query};
use super::highlight::{self, Highlighter};
use super::indent::Indent;
use super::keys::{self, Cmd, Horizontal, INSERT, InsertAt, Kill, NORMAL, Settings, Vertical};
use super::layout::LineLayout;
use super::motion;

/// How long a key that could start a longer chord waits for the next one.
pub const CHORD_TIMEOUT: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Visual,
    VisualLine,
}

impl Mode {
    /// The status line's block: NOR, INS, VIS, V-L.
    pub fn short(self) -> &'static str {
        match self {
            Mode::Normal => "NOR",
            Mode::Insert => "INS",
            Mode::Visual => "VIS",
            Mode::VisualLine => "V-L",
        }
    }

    fn visual(self) -> bool {
        matches!(self, Mode::Visual | Mode::VisualLine)
    }
}

/// What the widget (or a host) feeds the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// A key press; `text` is what it types, if anything.
    Key { key: Key, text: Option<String> },
    /// Text committed by an input method.
    Text(String),
    /// A press at a line and char offset in it. `count` 2 selects a word, 3 a line; `extend`
    /// (shift) moves the cursor and keeps the other end.
    Click {
        line: usize,
        ch: usize,
        count: u8,
        extend: bool,
    },
    /// The pointer moved with the button down.
    Drag { line: usize, ch: usize },
    /// The wheel, in rows and columns.
    Scroll { rows: i32, cols: i32 },
    /// The clipboard's text, read for a paste.
    Pasted { text: Option<String>, before: bool },
    /// Time passed: a pending chord may have timed out.
    Tick,
}

/// What the host should act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The text changed.
    Changed,
    /// One of the app's commands (`:`, write, quit, goto-line, help, tabs).
    Command(Action),
    /// Open the find prompt (search backwards with `?`).
    Find { backwards: bool },
    /// An edit was refused: the document is read-only.
    Refused(ReadOnly),
}

/// The result of [`Editor::update`].
#[must_use]
pub struct Update {
    pub events: Vec<Event>,
    /// Clipboard work (a copy, the read for a paste). Map it into the host's messages.
    pub task: Task<Input>,
}

impl std::fmt::Debug for Update {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Update").field("events", &self.events).finish()
    }
}

/// A line the host marks: a failed check (love), a line to be added (foam).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub line: usize,
    pub kind: MarkKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    Error,
    Added,
}

/// The status line's facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub mode: Mode,
    pub read_only: Option<ReadOnly>,
    /// `toml`, `nix`, `text`.
    pub syntax: String,
    pub encoding: &'static str,
    pub line_ending: &'static str,
    pub indent: String,
    /// 1-based line and display column.
    pub line: usize,
    pub col: usize,
    pub lines: usize,
    pub modified: bool,
    pub changes_since_save: Option<usize>,
    /// The keys of a pending chord (`g`).
    pub pending: String,
    /// "1 of 4" while a search is lit: (current, count text).
    pub find: Option<(Option<usize>, String)>,
    pub notice: Option<String>,
}

/// The keymaps an editor uses: one for editable documents, one for read-only ones. Load once
/// and share between tabs.
#[derive(Debug, Clone)]
pub struct Keys {
    pub edit: Arc<Keymap>,
    pub read_only: Arc<Keymap>,
    pub settings: Settings,
    /// The app commands the host runs.
    pub host: Arc<[String]>,
}

impl Keys {
    /// The default keymap with the user's keymap files (`(origin, text)`) on top; `host` names
    /// the app commands the host runs ([`keys::APP_COMMANDS`]).
    pub fn load(user: &[(&str, &str)], host: &[&str]) -> Keys {
        let (edit, settings) = keys::load(user, false, host);
        let (read_only, _) = keys::load(user, true, host);
        Keys {
            edit: Arc::new(edit),
            read_only: Arc::new(read_only),
            settings,
            host: host.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// The defaults, with no app commands (a preview).
    pub fn defaults() -> &'static Keys {
        static KEYS: OnceLock<Keys> = OnceLock::new();
        KEYS.get_or_init(|| Keys::load(&[], &[]))
    }
}

/// The register yanks and cuts go to (the clipboard gets them too).
#[derive(Clone, Debug, Default)]
struct Register {
    text: String,
    linewise: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scroll {
    /// The first line shown.
    pub top: usize,
    /// With wrap on: the first row of that line shown.
    pub top_row: usize,
    /// With wrap off: the first column shown.
    pub left: usize,
}

/// One row on screen.
#[derive(Clone, Debug)]
pub struct Row {
    pub line: usize,
    /// Which row of the line (0 unless wrapped).
    pub sub: usize,
    pub layout: Rc<LineLayout>,
    /// Cell indexes in `layout` the row shows (all of them with wrap off; the widget clips to
    /// the columns from [`Scroll::left`]).
    pub cells: std::ops::Range<usize>,
}

pub struct Editor {
    doc: Document,
    keys: Keys,
    settings: Settings,
    indent: Indent,
    mode: Mode,
    cursor: usize,
    anchor: Option<usize>,
    want_col: Option<usize>,
    pending: Vec<Key>,
    pending_at: Option<Instant>,
    highlight: RefCell<Highlighter>,
    find: Option<Find>,
    find_lit: bool,
    find_backwards: bool,
    find_origin: Option<usize>,
    marks: Vec<Mark>,
    scroll: Scroll,
    view: Cell<(usize, usize)>,
    register: Register,
    notice: Option<String>,
    drag_from: Option<usize>,
    /// Non-modal: inside a run of typing (one undo step).
    typing: bool,
}

impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Editor")
            .field("path", &self.doc.path())
            .field("mode", &self.mode)
            .field("cursor", &self.cursor)
            .field("anchor", &self.anchor)
            .finish()
    }
}

/// What a command run leaves behind.
#[derive(Default)]
struct Out {
    events: Vec<Event>,
    tasks: Vec<Task<Input>>,
}

impl Editor {
    /// An editor over a document, with the keys and settings given.
    pub fn new(doc: Document, keys: &Keys) -> Editor {
        let first = doc.line_text(0);
        let syntax = highlight::detect(doc.path(), &first);
        let indent = Indent::for_document(&doc);
        let settings = keys.settings.clone();
        let mode = if settings.modal {
            Mode::Normal
        } else {
            Mode::Insert
        };
        Editor {
            highlight: RefCell::new(Highlighter::new(syntax)),
            doc,
            keys: keys.clone(),
            settings,
            indent,
            mode,
            cursor: 0,
            anchor: None,
            want_col: None,
            pending: Vec::new(),
            pending_at: None,
            find: None,
            find_lit: false,
            find_backwards: false,
            find_origin: None,
            marks: Vec::new(),
            scroll: Scroll::default(),
            view: Cell::new((40, 120)),
            register: Register::default(),
            notice: None,
            drag_from: None,
            typing: false,
        }
    }

    /// A read-only preview of a file (Satchel's pane, the file chooser): at most
    /// [`super::document::PREVIEW_BYTES`] read, the default keys, no app commands.
    pub fn preview(path: &std::path::Path) -> Result<Editor, OpenError> {
        let doc = Document::open(path, OpenMode::preview())?;
        let mut e = Editor::new(doc, Keys::defaults());
        e.mode = Mode::Normal;
        Ok(e)
    }

    /// Opens a file to edit (read-only if it is large or not UTF-8).
    pub fn open(path: &std::path::Path, keys: &Keys) -> Result<Editor, OpenError> {
        Ok(Editor::new(Document::open(path, OpenMode::Edit)?, keys))
    }

    // ---- reading -------------------------------------------------------------------------

    pub fn document(&self) -> &Document {
        &self.doc
    }

    pub fn text(&self) -> String {
        self.doc.rope().to_string()
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The cursor's line and char offset in it.
    pub fn position(&self) -> (usize, usize) {
        let l = self.doc.line_of(self.cursor);
        (l, self.cursor - self.doc.line_start(l))
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn indent(&self) -> &Indent {
        &self.indent
    }

    pub fn scroll(&self) -> Scroll {
        self.scroll
    }

    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    pub fn keymap(&self) -> &Keymap {
        if self.doc.is_read_only() {
            &self.keys.read_only
        } else {
            &self.keys.edit
        }
    }

    /// The section the next key is looked up in.
    pub fn section(&self) -> &'static str {
        if self.mode == Mode::Insert { INSERT } else { NORMAL }
    }

    /// The keys pressed so far of an unfinished chord.
    pub fn pending(&self) -> &[Key] {
        &self.pending
    }

    /// When a pending chord times out (the widget asks for a redraw then and sends a tick).
    pub fn pending_deadline(&self) -> Option<Instant> {
        self.pending_at.map(|t| t + CHORD_TIMEOUT)
    }

    /// What may follow the pending keys, for a which-key hint: (key, description, complete).
    pub fn hints(&self) -> Vec<(String, String, bool)> {
        match self.keymap().step(self.section(), &self.pending) {
            Outcome::Pending(c) => c
                .into_iter()
                .map(|c| (c.next.to_string(), c.desc.to_string(), c.complete))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The selection as a char range (inclusive of the char under the cursor in visual mode),
    /// and whether it is whole lines.
    pub fn selection(&self) -> Option<(std::ops::Range<usize>, bool)> {
        let a = self.anchor?;
        let (lo, hi) = (a.min(self.cursor), a.max(self.cursor));
        match self.mode {
            Mode::VisualLine => {
                let (l0, l1) = (self.doc.line_of(lo), self.doc.line_of(hi));
                Some((self.doc.line_start(l0)..self.doc.line_start(l1 + 1), true))
            }
            Mode::Visual => Some((
                lo..self
                    .next_grapheme(hi)
                    .max(hi + 1)
                    .min(self.doc.rope().len_chars()),
                false,
            )),
            _ => (lo != hi).then_some((lo..hi, false)),
        }
    }

    /// The search, if one is lit.
    pub fn find(&self) -> Option<&Find> {
        self.find.as_ref().filter(|_| self.find_lit)
    }

    /// The index of the match the cursor is on.
    pub fn current_match(&self) -> Option<usize> {
        self.find()?.at(self.cursor)
    }

    /// The matching bracket pair at the cursor (both ends), for drawing.
    pub fn bracket_pair(&self) -> Option<(usize, usize)> {
        motion::matching_bracket(&self.doc, self.cursor).map(|o| (self.cursor, o))
    }

    pub fn status(&self) -> Status {
        let (l, _) = self.position();
        let layout = LineLayout::new(&self.doc.line_text(l), self.indent.tab_width);
        let col = layout.col_of(self.cursor - self.doc.line_start(l)) + 1;
        Status {
            mode: self.mode,
            read_only: self.doc.read_only().cloned(),
            syntax: self.highlight.borrow().short_name(),
            encoding: self.doc.encoding().name(),
            line_ending: self.doc.line_ending().name(),
            indent: self.indent.describe(),
            line: l + 1,
            col,
            lines: self.doc.lines(),
            modified: self.doc.is_modified(),
            changes_since_save: self.doc.changes_since_save(),
            pending: self
                .pending
                .iter()
                .map(Key::to_string)
                .collect::<Vec<_>>()
                .join(" "),
            find: self
                .find()
                .map(|f| (f.at(self.cursor).map(|i| i + 1), f.count_text())),
            notice: self.notice.clone(),
        }
    }

    /// Whether highlighting is still walking the file (the widget polls while it is).
    pub fn highlight_busy(&self) -> bool {
        self.highlight.borrow().busy()
    }

    /// Highlights the lines about to be drawn; the widget calls it in `draw`.
    pub fn prepare_highlight(&self, lines: std::ops::Range<usize>) {
        self.highlight.borrow_mut().prepare(self.doc.rope(), lines);
    }

    pub fn spans(&self, line: usize) -> Option<highlight::LineSpans> {
        self.highlight.borrow().get(line)
    }

    /// Tells the editor how many rows and columns of text it shows (the widget does, on
    /// layout).
    pub fn set_view(&self, rows: usize, cols: usize) {
        self.view.set((rows.max(1), cols.max(1)));
    }

    pub fn view(&self) -> (usize, usize) {
        self.view.get()
    }

    // ---- host calls ------------------------------------------------------------------------

    /// Moves the cursor to a line and char offset (0-based), as `hecate-scribe <file>:line` does.
    pub fn goto(&mut self, line: usize, ch: usize) {
        let l = line.min(self.doc.lines().saturating_sub(1));
        self.cursor = self.doc.line_start(l) + ch.min(self.doc.line_len(l));
        self.anchor = None;
        if self.mode.visual() {
            self.mode = Mode::Normal;
        }
        self.want_col = None;
        self.settle();
        self.center();
    }

    /// Scrolls by rows without moving the cursor unless it would leave the view (Satchel's
    /// preview seek).
    pub fn scroll_by(&mut self, rows: i64) {
        self.scroll_rows(rows);
        self.keep_cursor_in_view();
    }

    pub fn set_settings(&mut self, settings: Settings) {
        if !settings.modal && self.mode == Mode::Normal {
            self.mode = Mode::Insert;
        }
        if settings.modal && self.mode == Mode::Insert && !self.settings.modal {
            self.mode = Mode::Normal;
        }
        self.settings = settings;
        self.settle();
    }

    pub fn set_wrap(&mut self, wrap: bool) {
        self.settings.wrap = wrap;
        self.scroll.left = 0;
        self.scroll.top_row = 0;
        self.settle();
    }

    /// Picks the grammar by name (`Nix`, `toml`); false when there is none by that name.
    pub fn set_syntax(&mut self, name: &str) -> bool {
        match highlight::by_name(name) {
            Some(s) => {
                self.highlight.borrow_mut().set_syntax(s);
                true
            }
            None => false,
        }
    }

    /// Marks lines (a failed check); replaces the marks there were.
    pub fn set_marks(&mut self, marks: Vec<Mark>) {
        self.marks = marks;
    }

    /// Makes the document read-only for the host's reason (`None` lifts only that).
    pub fn set_read_only(&mut self, why: Option<String>) {
        self.doc.set_host_read_only(why);
        if self.doc.is_read_only() && self.mode == Mode::Insert {
            self.mode = Mode::Normal;
        }
    }

    /// The app saved [`Document::to_bytes`]: the text is no longer "changed".
    pub fn mark_saved(&mut self) {
        self.doc.mark_saved();
    }

    /// Sets the search as the prompt is typed in: the cursor goes to the first match from
    /// where the search started, and every match is lit.
    pub fn set_find(&mut self, query: Query) {
        let origin = *self.find_origin.get_or_insert(self.cursor);
        let mut f = Find::new(query);
        f.refresh(&self.doc);
        let to = if self.find_backwards {
            f.prev(origin + 1).map(|(i, _)| i)
        } else {
            f.from(origin)
        };
        self.cursor = to.map_or(origin, |i| f.matches()[i].start);
        self.find = Some(f);
        self.find_lit = true;
        self.settle();
    }

    /// The prompt was submitted: keep the cursor where the search put it.
    pub fn find_accept(&mut self) {
        self.find_origin = None;
    }

    /// The prompt was cancelled: the cursor goes back and nothing is lit.
    pub fn find_cancel(&mut self) {
        if let Some(o) = self.find_origin.take() {
            self.cursor = o;
        }
        self.find_lit = false;
        self.settle();
    }

    /// The error in the search pattern, if any.
    pub fn find_error(&self) -> Option<&str> {
        self.find.as_ref()?.error()
    }

    /// How the current match's line reads after replacing it with `template`.
    pub fn replace_preview(&mut self, template: &str) -> Option<Preview> {
        let f = self.find.as_mut()?;
        f.refresh(&self.doc);
        let i = f.at(self.cursor).or_else(|| f.from(self.cursor))?;
        f.preview(&self.doc, i, template)
    }

    /// Replaces the match at the cursor (or the next one) and moves to the next.
    pub fn replace_current(&mut self, template: &str) -> Result<bool, ReadOnly> {
        if let Some(r) = self.doc.read_only() {
            return Err(r.clone());
        }
        let Some(f) = self.find.as_mut() else {
            return Ok(false);
        };
        f.refresh(&self.doc);
        let Some(i) = f.at(self.cursor).or_else(|| f.from(self.cursor)) else {
            return Ok(false);
        };
        let Some(c) = f.change(&self.doc, i, template) else {
            return Ok(false);
        };
        let after = c.start + c.text.chars().count();
        let before = self.cursor;
        self.doc.close_step();
        let edited = self.doc.apply(&[c], before, after)?;
        self.edited(edited);
        if let Some(f) = self.find.as_mut() {
            f.refresh(&self.doc);
            self.cursor = f.from(after).map_or(after, |j| f.matches()[j].start);
        }
        self.settle();
        Ok(true)
    }

    /// Replaces every match as one undo step; returns how many.
    pub fn replace_all(&mut self, template: &str) -> Result<usize, ReadOnly> {
        if let Some(r) = self.doc.read_only() {
            return Err(r.clone());
        }
        let Some(f) = self.find.as_mut() else {
            return Ok(0);
        };
        f.refresh(&self.doc);
        let changes = f.changes_all(&self.doc, template);
        let n = changes.len();
        if n == 0 {
            return Ok(0);
        }
        self.doc.close_step();
        let before = self.cursor;
        let edited = self.doc.apply(&changes, before, before)?;
        self.edited(edited);
        self.settle();
        Ok(n)
    }

    // ---- input -----------------------------------------------------------------------------

    /// Applies one input; the host forwards the events and runs the task.
    pub fn update(&mut self, input: Input) -> Update {
        let mut out = Out::default();
        match input {
            Input::Key { key, text } => self.key(key, text, &mut out),
            Input::Text(t) => {
                if self.mode == Mode::Insert {
                    self.type_text(&t, &mut out);
                }
            }
            Input::Click {
                line,
                ch,
                count,
                extend,
            } => self.click(line, ch, count, extend),
            Input::Drag { line, ch } => self.drag(line, ch),
            Input::Scroll { rows, cols } => {
                self.scroll_rows(rows as i64);
                if !self.settings.wrap {
                    self.scroll.left = (self.scroll.left as i64 + cols as i64).max(0) as usize;
                }
                self.keep_cursor_in_view();
                return Update {
                    events: out.events,
                    task: Task::none(),
                };
            }
            Input::Pasted { text, before } => self.paste(text, before, &mut out),
            Input::Tick => {
                if let Some(d) = self.pending_deadline()
                    && Instant::now() >= d
                {
                    self.timeout(&mut out);
                }
            }
        }
        self.settle();
        Update {
            events: out.events,
            task: Task::batch(out.tasks),
        }
    }

    /// Runs a command by its text (`find-next`, `arrow top`), as a host's `:` line might.
    pub fn run_text(&mut self, command: &str) -> Update {
        let mut out = Out::default();
        match Action::parse(command).ok().and_then(|a| keys::parse(&a).ok()) {
            Some(Cmd::App(a)) if !self.keys.host.contains(&a.name) => {
                self.notice = Some(format!("{}: not in this view", a.name));
            }
            Some(cmd) => self.run(&cmd, &mut out),
            None => self.notice = Some(format!("unknown command: {command}")),
        }
        self.settle();
        Update {
            events: out.events,
            task: Task::batch(out.tasks),
        }
    }

    fn key(&mut self, key: Key, text: Option<String>, out: &mut Out) {
        self.notice = None;
        if self.mode == Mode::Insert
            && self.pending.is_empty()
            && let Some(t) = typed(&key, text.as_deref())
        {
            if !self.settings.modal && !self.typing {
                // Without modes, a run of typing is one undo step.
                self.doc.close_step();
                self.doc.open_step();
                self.typing = true;
            }
            self.type_text(&t, out);
            return;
        }
        if self.typing {
            self.doc.close_step();
            self.typing = false;
        }
        self.pending.push(key);
        let keymap = if self.doc.is_read_only() {
            self.keys.read_only.clone()
        } else {
            self.keys.edit.clone()
        };
        let section = self.section();
        let run = match keymap.step(section, &self.pending) {
            Outcome::Run(c) => Some(c.run.clone()),
            Outcome::Pending(_) => {
                // In visual mode `d`, `y` and `c` act at once: whole-line chords make no sense
                // on a selection.
                match keymap.resolve_pending(section, &self.pending) {
                    Some(c) if self.mode.visual() => Some(c.run.clone()),
                    _ => {
                        self.pending_at = Some(Instant::now());
                        return;
                    }
                }
            }
            Outcome::None => {
                let what = self
                    .pending
                    .iter()
                    .map(Key::to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
                if let Some(i) = keymap
                    .inactive(section)
                    .iter()
                    .find(|i| i.chord.keys == self.pending)
                {
                    self.notice = Some(format!("{what}: {}", i.reason));
                    if i.reason == "read-only"
                        && let Some(r) = self.doc.read_only()
                    {
                        out.events.push(Event::Refused(r.clone()));
                    }
                }
                None
            }
        };
        self.pending.clear();
        self.pending_at = None;
        for a in run.unwrap_or_default() {
            if let Ok(cmd) = keys::parse(&a) {
                self.run(&cmd, out);
            }
        }
    }

    fn timeout(&mut self, out: &mut Out) {
        let keymap = self.keymap();
        let run = keymap
            .resolve_pending(self.section(), &self.pending)
            .map(|c| c.run.clone());
        self.pending.clear();
        self.pending_at = None;
        for a in run.unwrap_or_default() {
            if let Ok(cmd) = keys::parse(&a) {
                self.run(&cmd, out);
            }
        }
    }

    fn run(&mut self, cmd: &Cmd, out: &mut Out) {
        if cmd.edits()
            && let Some(r) = self.doc.read_only()
        {
            self.notice = Some(r.to_string());
            out.events.push(Event::Refused(r.clone()));
            return;
        }
        let keep_col = matches!(cmd, Cmd::Arrow(_) | Cmd::Scroll(_));
        match cmd {
            Cmd::Escape => self.escape(),
            Cmd::Move(h) => self.move_h(*h),
            Cmd::Arrow(v) => self.arrow(*v),
            Cmd::Forward { end } => {
                self.cursor = if *end {
                    motion::word_end(&self.doc, self.cursor)
                } else {
                    motion::word_forward(&self.doc, self.cursor)
                };
            }
            Cmd::Backward => self.cursor = motion::word_back(&self.doc, self.cursor),
            Cmd::Scroll(n) => {
                self.scroll_rows(*n);
                self.keep_cursor_in_view();
            }
            Cmd::Bracket => {
                if let Some(o) = motion::bracket_jump(&self.doc, self.cursor) {
                    self.cursor = o;
                }
            }
            Cmd::Visual { line } => {
                let want = if *line { Mode::VisualLine } else { Mode::Visual };
                if self.mode == want {
                    self.mode = Mode::Normal;
                    self.anchor = None;
                } else {
                    if !self.mode.visual() {
                        self.anchor = Some(self.cursor);
                    }
                    self.mode = want;
                }
            }
            Cmd::SelectAll => {
                let n = self.doc.rope().len_chars();
                self.anchor = Some(0);
                if self.mode == Mode::Insert {
                    self.cursor = n;
                } else {
                    self.mode = Mode::Visual;
                    self.cursor = n.saturating_sub(1);
                }
            }
            Cmd::Yank { line } => self.yank(*line, out),
            Cmd::Find { backwards } => {
                self.find_backwards = *backwards;
                self.find_origin = Some(self.cursor);
                out.events.push(Event::Find {
                    backwards: *backwards,
                });
            }
            Cmd::FindNext => self.find_step(!self.find_backwards),
            Cmd::FindPrev => self.find_step(self.find_backwards),
            Cmd::FindWord => {
                let w = motion::word_at(&self.doc, self.cursor);
                let word = self.doc.slice(w.start, w.end);
                if !word.trim().is_empty() {
                    self.find_backwards = false;
                    let mut f = Find::new(Query {
                        pattern: word,
                        regex: false,
                        case: true,
                        word: true,
                    });
                    f.refresh(&self.doc);
                    self.find = Some(f);
                    self.find_lit = true;
                    self.cursor = w.start;
                    self.find_step(true);
                }
            }
            Cmd::Insert(at) => self.insert(*at),
            Cmd::OpenLine { above } => self.open_line(*above, out),
            Cmd::Delete => self.delete(out),
            Cmd::Cut { line } => self.cut(*line, out),
            Cmd::Kill(k) => self.kill(*k, out),
            Cmd::Change { line } => self.change(*line, out),
            Cmd::Paste { before } => {
                let before = *before || self.mode == Mode::Insert;
                out.tasks
                    .push(iced::clipboard::read().map(move |text| Input::Pasted { text, before }));
            }
            Cmd::Join => self.join(out),
            Cmd::Indent => self.indent_lines(true, out),
            Cmd::Outdent => self.indent_lines(false, out),
            Cmd::Undo => self.undo_redo(true, out),
            Cmd::Redo => self.undo_redo(false, out),
            Cmd::Newline => self.newline(out),
            Cmd::Tab => {
                let unit = if self.indent.tabs {
                    "\t".to_string()
                } else {
                    let (l, _) = self.position();
                    let layout = LineLayout::new(&self.doc.line_text(l), self.indent.tab_width);
                    let col = layout.col_of(self.cursor - self.doc.line_start(l));
                    " ".repeat(self.indent.width - col % self.indent.width.max(1))
                };
                self.type_text(&unit, out);
            }
            Cmd::Backspace => self.backspace(out),
            Cmd::App(a) => out.events.push(Event::Command(a.clone())),
        }
        if !keep_col {
            self.want_col = match cmd {
                Cmd::Move(Horizontal::LineEnd) => Some(usize::MAX),
                _ => None,
            };
        }
    }

    // ---- motions ---------------------------------------------------------------------------

    fn next_grapheme(&self, at: usize) -> usize {
        let l = self.doc.line_of(at);
        let s = self.doc.line_start(l);
        if at >= self.doc.line_end(l) {
            return at + 1;
        }
        s + LineLayout::new(&self.doc.line_text(l), self.indent.tab_width).next(at - s)
    }

    fn layout_of(&self, line: usize) -> LineLayout {
        LineLayout::new(&self.doc.line_text(line), self.indent.tab_width)
    }

    fn move_h(&mut self, h: Horizontal) {
        let (l, ch) = self.position();
        let s = self.doc.line_start(l);
        let layout = self.layout_of(l);
        self.cursor = s + match h {
            Horizontal::By(n) if n < 0 => (0..n.unsigned_abs()).fold(ch, |c, _| layout.prev(c)),
            Horizontal::By(n) => (0..n as u64).fold(ch, |c, _| layout.next(c).min(layout.chars)),
            Horizontal::LineStart => 0,
            Horizontal::FirstChar => motion::first_nonblank(&self.doc, l) - s,
            Horizontal::LineEnd => layout.chars,
        };
    }

    fn arrow(&mut self, v: Vertical) {
        let (l, ch) = self.position();
        let last = self.doc.lines().saturating_sub(1);
        let rows = self.view.get().0 as i64;
        let target = match v {
            Vertical::By(n) => (l as i64 + n).clamp(0, last as i64) as usize,
            Vertical::Page(p) => {
                let n = (rows * p / 100).signum() * (rows * p / 100).abs().max(1);
                self.scroll_rows(n);
                (l as i64 + n).clamp(0, last as i64) as usize
            }
            Vertical::Top => 0,
            Vertical::Bottom => last,
        };
        if matches!(v, Vertical::Top | Vertical::Bottom) {
            self.cursor = motion::first_nonblank(&self.doc, target);
            self.want_col = None;
            return;
        }
        let col = match self.want_col {
            Some(c) => c,
            None => {
                let c = self.layout_of(l).col_of(ch);
                self.want_col = Some(c);
                c
            }
        };
        let layout = self.layout_of(target);
        let to = if col == usize::MAX {
            layout.chars
        } else {
            layout.ch_at_col(col)
        };
        self.cursor = self.doc.line_start(target) + to;
    }

    fn find_step(&mut self, forward: bool) {
        let Some(f) = self.find.as_mut() else {
            self.notice = Some("no search".into());
            return;
        };
        f.refresh(&self.doc);
        let step = if forward {
            f.next(self.cursor)
        } else {
            f.prev(self.cursor)
        };
        match step {
            Some((i, wrapped)) => {
                self.cursor = f.matches()[i].start;
                self.find_lit = true;
                self.notice = wrapped.then(|| {
                    if forward {
                        "search hit the end, from the top"
                    } else {
                        "search hit the top, from the end"
                    }
                    .to_string()
                });
            }
            None => self.notice = Some(format!("no match for {}", f.query().pattern)),
        }
        if self.mode.visual() {
            return;
        }
        self.anchor = None;
    }

    fn escape(&mut self) {
        self.pending.clear();
        self.pending_at = None;
        match self.mode {
            Mode::Insert if self.settings.modal => {
                self.doc.close_step();
                self.mode = Mode::Normal;
                self.anchor = None;
                let (l, ch) = self.position();
                if ch > 0 {
                    self.cursor = self.doc.line_start(l) + self.layout_of(l).prev(ch);
                }
            }
            Mode::Visual | Mode::VisualLine => {
                self.mode = Mode::Normal;
                self.anchor = None;
            }
            _ => {
                self.anchor = None;
                self.find_lit = false;
                self.notice = None;
            }
        }
    }

    // ---- editing ---------------------------------------------------------------------------

    /// Applies changes; the cursor goes to `after`.
    fn edit(&mut self, changes: &[Change], after: usize, out: &mut Out) -> bool {
        let before = self.cursor;
        match self.doc.apply(changes, before, after) {
            Ok(e) => {
                self.edited(e);
                self.cursor = after;
                out.events.push(Event::Changed);
                true
            }
            Err(r) => {
                self.notice = Some(r.to_string());
                out.events.push(Event::Refused(r));
                false
            }
        }
    }

    fn edited(&mut self, e: Edited) {
        self.highlight.borrow_mut().edited(e.first_line);
    }

    /// One change as its own undo step (normal-mode commands).
    fn edit_step(&mut self, changes: &[Change], after: usize, out: &mut Out) -> bool {
        if self.mode != Mode::Insert {
            self.doc.close_step();
        }
        self.edit(changes, after, out)
    }

    fn type_text(&mut self, text: &str, out: &mut Out) {
        if let Some(r) = self.doc.read_only() {
            self.notice = Some(r.to_string());
            out.events.push(Event::Refused(r.clone()));
            return;
        }
        let (start, end) = match self.selection() {
            Some((r, _)) => (r.start, r.end),
            None => (self.cursor, self.cursor),
        };
        self.anchor = None;
        let after = start + text.chars().count();
        self.edit(
            &[Change {
                start,
                end,
                text: text.to_string(),
            }],
            after,
            out,
        );
    }

    fn set_register(&mut self, text: String, linewise: bool, out: &mut Out) {
        out.tasks.push(iced::clipboard::write(text.clone()));
        self.register = Register { text, linewise };
    }

    /// The current line as a register: its text and break, and the range to delete it (taking
    /// the break before it on a last line that has none).
    fn line_range(&self, from: usize, to: usize) -> (std::ops::Range<usize>, String) {
        let s = self.doc.line_start(from);
        let e = self.doc.line_start(to + 1);
        let mut text = self.doc.slice(s, e);
        let mut range = s..e;
        if !text.ends_with('\n') {
            text.push('\n');
            if s > 0 {
                range = s - 1..e;
            }
        }
        (range, text)
    }

    fn yank(&mut self, line: bool, out: &mut Out) {
        if line {
            let l = self.doc.line_of(self.cursor);
            let (_, text) = self.line_range(l, l);
            self.set_register(text, true, out);
            return;
        }
        let Some((r, linewise)) = self.selection() else {
            return;
        };
        let mut text = self.doc.slice(r.start, r.end);
        if linewise && !text.ends_with('\n') {
            text.push('\n');
        }
        self.set_register(text, linewise, out);
        if self.mode.visual() {
            self.cursor = if linewise {
                self.cursor.min(self.anchor.unwrap_or(0))
            } else {
                r.start
            };
            self.mode = Mode::Normal;
            self.anchor = None;
        }
    }

    fn delete_selection(&mut self, out: &mut Out, keep: bool) -> bool {
        let Some((r, linewise)) = self.selection() else {
            return false;
        };
        let (range, text) = if linewise {
            let (l0, l1) = (
                self.doc.line_of(r.start),
                self.doc.line_of(r.end.saturating_sub(1).max(r.start)),
            );
            self.line_range(l0, l1)
        } else {
            (r.clone(), self.doc.slice(r.start, r.end))
        };
        if keep {
            self.set_register(text, linewise, out);
        }
        let at = range.start;
        if self.mode.visual() {
            self.mode = Mode::Normal;
        }
        self.anchor = None;
        self.edit_step(&[Change::delete(range.start, range.end)], at, out);
        if linewise {
            let l = self.doc.line_of(self.cursor.min(self.doc.rope().len_chars()));
            self.cursor = motion::first_nonblank(&self.doc, l.min(self.doc.lines().saturating_sub(1)));
        }
        true
    }

    fn delete(&mut self, out: &mut Out) {
        if self.delete_selection(out, self.mode != Mode::Insert) {
            return;
        }
        let (l, _) = self.position();
        let end = if self.cursor >= self.doc.line_end(l) {
            if self.mode == Mode::Insert && self.cursor < self.doc.rope().len_chars() {
                self.cursor + 1 // join the next line
            } else {
                return;
            }
        } else {
            self.next_grapheme(self.cursor)
        };
        if self.mode != Mode::Insert {
            let text = self.doc.slice(self.cursor, end);
            self.set_register(text, false, out);
        }
        let at = self.cursor;
        self.edit_step(&[Change::delete(at, end)], at, out);
    }

    fn cut(&mut self, line: bool, out: &mut Out) {
        if !line {
            self.delete_selection(out, true);
            return;
        }
        let l = self.doc.line_of(self.cursor);
        let (range, text) = self.line_range(l, l);
        self.set_register(text, true, out);
        self.edit_step(&[Change::delete(range.start, range.end)], range.start, out);
        let l = self
            .doc
            .line_of(self.cursor)
            .min(self.doc.lines().saturating_sub(1));
        self.cursor = motion::first_nonblank(&self.doc, l);
    }

    fn kill(&mut self, k: Kill, out: &mut Out) {
        let (l, _) = self.position();
        let (s, e) = match k {
            Kill::LineEnd => (self.cursor, self.doc.line_end(l)),
            Kill::LineStart => (self.doc.line_start(l), self.cursor),
            Kill::WordBack => (
                motion::word_back(&self.doc, self.cursor).max(self.doc.line_start(l)),
                self.cursor,
            ),
        };
        if s >= e {
            return;
        }
        if self.mode != Mode::Insert {
            let text = self.doc.slice(s, e);
            self.set_register(text, false, out);
        }
        self.edit_step(&[Change::delete(s, e)], s, out);
    }

    fn change(&mut self, line: bool, out: &mut Out) {
        if line {
            let l = self.doc.line_of(self.cursor);
            let first = motion::first_nonblank(&self.doc, l);
            let end = self.doc.line_end(l);
            let text = self.doc.slice(first, end);
            self.set_register(text, false, out);
            self.doc.close_step();
            self.doc.open_step();
            self.mode = Mode::Insert;
            self.anchor = None;
            self.edit(&[Change::delete(first, end)], first, out);
            return;
        }
        let Some((r, linewise)) = self.selection() else {
            return;
        };
        let r = if linewise {
            // Keep the last line's break: the lines are replaced, not removed.
            r.start..r.end.saturating_sub(1).max(r.start)
        } else {
            r
        };
        let text = self.doc.slice(r.start, r.end);
        self.set_register(text, false, out);
        self.doc.close_step();
        self.doc.open_step();
        self.mode = Mode::Insert;
        self.anchor = None;
        self.edit(&[Change::delete(r.start, r.end)], r.start, out);
    }

    fn paste(&mut self, text: Option<String>, before: bool, out: &mut Out) {
        if let Some(r) = self.doc.read_only() {
            out.events.push(Event::Refused(r.clone()));
            return;
        }
        let (text, linewise) = match text {
            Some(t) if !t.is_empty() => {
                let lw = self.register.linewise && t == self.register.text;
                (t, lw)
            }
            _ => (self.register.text.clone(), self.register.linewise),
        };
        if text.is_empty() {
            return;
        }
        if self.mode.visual() || (self.mode == Mode::Insert && self.anchor.is_some()) {
            let insert = self.mode == Mode::Insert;
            self.delete_selection(out, false);
            if insert {
                self.mode = Mode::Insert;
            }
            let at = self.cursor;
            self.doc.open_step();
            let after = at + text.chars().count();
            self.edit(&[Change::insert(at, text)], after, out);
            self.doc.close_step();
            return;
        }
        if self.mode == Mode::Insert {
            let at = self.cursor;
            let after = at + text.chars().count();
            self.edit(&[Change::insert(at, text)], after, out);
            return;
        }
        if linewise {
            let l = self.doc.line_of(self.cursor);
            let at_line = if before { l } else { l + 1 };
            let (at, ins) = if at_line >= self.doc.lines() && !self.ends_with_newline() {
                (
                    self.doc.rope().len_chars(),
                    format!("\n{}", text.trim_end_matches('\n')),
                )
            } else {
                (self.doc.line_start(at_line), text)
            };
            self.edit_step(&[Change::insert(at, ins)], at, out);
            let l = self
                .doc
                .line_of((at + 1).min(self.doc.rope().len_chars()))
                .max(at_line.min(self.doc.lines() - 1));
            self.cursor = motion::first_nonblank(&self.doc, l.min(at_line));
            return;
        }
        let (l, _) = self.position();
        let at = if before || self.doc.line_len(l) == 0 {
            self.cursor
        } else {
            self.next_grapheme(self.cursor).min(self.doc.line_end(l))
        };
        let n = text.chars().count();
        self.edit_step(&[Change::insert(at, text)], at + n.saturating_sub(1), out);
    }

    fn ends_with_newline(&self) -> bool {
        let n = self.doc.rope().len_chars();
        n > 0 && self.doc.rope().char(n - 1) == '\n'
    }

    fn insert(&mut self, at: InsertAt) {
        let (l, _) = self.position();
        self.cursor = match at {
            InsertAt::Before => self.cursor,
            InsertAt::After => {
                if self.doc.line_len(l) == 0 {
                    self.cursor
                } else {
                    self.next_grapheme(self.cursor).min(self.doc.line_end(l))
                }
            }
            InsertAt::LineStart => motion::first_nonblank(&self.doc, l),
            InsertAt::LineEnd => self.doc.line_end(l),
        };
        self.anchor = None;
        self.mode = Mode::Insert;
        self.doc.close_step();
        self.doc.open_step();
    }

    fn leading(&self, line: usize) -> String {
        self.doc
            .line_text(line)
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect()
    }

    fn open_line(&mut self, above: bool, out: &mut Out) {
        let (l, _) = self.position();
        let indent = self.leading(l);
        self.mode = Mode::Insert;
        self.anchor = None;
        self.doc.close_step();
        self.doc.open_step();
        if above {
            let at = self.doc.line_start(l);
            let after = at + indent.chars().count();
            self.edit(&[Change::insert(at, format!("{indent}\n"))], after, out);
        } else {
            let at = self.doc.line_end(l);
            let after = at + 1 + indent.chars().count();
            self.edit(&[Change::insert(at, format!("\n{indent}"))], after, out);
        }
    }

    fn newline(&mut self, out: &mut Out) {
        let (l, _) = self.position();
        let indent = self.leading(l);
        let indent: String = {
            // Not more than the cursor has passed (Enter inside the indent).
            let ch = self.cursor - self.doc.line_start(l);
            indent.chars().take(ch).collect()
        };
        self.type_text(&format!("\n{indent}"), out);
    }

    fn backspace(&mut self, out: &mut Out) {
        if self.selection().is_some() {
            self.delete_selection(out, false);
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let (l, ch) = self.position();
        let s = self.doc.line_start(l);
        let from = if ch == 0 {
            self.cursor - 1
        } else {
            let before = self.doc.slice(s, self.cursor);
            let spaces = before.chars().rev().take_while(|c| *c == ' ').count();
            if !self.indent.tabs && spaces > 0 && spaces == before.chars().count() {
                let w = self.indent.width.max(1);
                self.cursor - ((spaces - 1) % w + 1)
            } else {
                s + self.layout_of(l).prev(ch)
            }
        };
        self.edit(&[Change::delete(from, self.cursor)], from, out);
    }

    fn join(&mut self, out: &mut Out) {
        let (l, _) = self.position();
        if l + 1 >= self.doc.lines() {
            return;
        }
        let end = self.doc.line_end(l);
        let next = self.leading(l + 1).chars().count();
        let next_start = self.doc.line_start(l + 1);
        let following = self.doc.line_text(l + 1);
        let sep = if self.doc.line_len(l) == 0
            || following.trim_start().starts_with(')')
            || following.trim().is_empty()
        {
            ""
        } else {
            " "
        };
        self.edit_step(
            &[Change {
                start: end,
                end: next_start + next,
                text: sep.into(),
            }],
            end,
            out,
        );
    }

    fn indent_lines(&mut self, more: bool, out: &mut Out) {
        let (l0, l1) = match self.selection() {
            Some((r, _)) => (
                self.doc.line_of(r.start),
                self.doc.line_of(r.end.saturating_sub(1).max(r.start)),
            ),
            None => {
                let l = self.doc.line_of(self.cursor);
                (l, l)
            }
        };
        let unit = self.indent.unit();
        let mut changes = Vec::new();
        for l in (l0..=l1).rev() {
            let s = self.doc.line_start(l);
            if more {
                if self.doc.line_len(l) > 0 {
                    changes.push(Change::insert(s, unit.clone()));
                }
            } else {
                let lead = self.leading(l);
                let n = if lead.starts_with('\t') {
                    1
                } else {
                    lead.chars()
                        .take_while(|c| *c == ' ')
                        .count()
                        .min(self.indent.width)
                };
                if n > 0 {
                    changes.push(Change::delete(s, s + n));
                }
            }
        }
        if changes.is_empty() {
            return;
        }
        let was_insert = self.mode == Mode::Insert;
        if self.mode.visual() {
            self.mode = Mode::Normal;
            self.anchor = None;
        }
        let cursor = self.cursor;
        if self.edit_step(&changes, cursor, out) {
            self.cursor = if was_insert {
                let (l, _) = self.position();
                self.doc.line_end(l).min(cursor)
            } else {
                motion::first_nonblank(&self.doc, l0)
            };
        }
    }

    fn undo_redo(&mut self, undo: bool, out: &mut Out) {
        let r = if undo { self.doc.undo() } else { self.doc.redo() };
        match r {
            Ok(Some((cursor, e))) => {
                self.edited(e);
                self.cursor = cursor;
                if self.settings.modal {
                    self.mode = Mode::Normal;
                }
                self.anchor = None;
                out.events.push(Event::Changed);
            }
            Ok(None) => {
                self.notice = Some(
                    if undo {
                        "nothing to undo"
                    } else {
                        "nothing to redo"
                    }
                    .into(),
                )
            }
            Err(r) => out.events.push(Event::Refused(r)),
        }
    }

    // ---- mouse -----------------------------------------------------------------------------

    fn at(&self, line: usize, ch: usize) -> usize {
        let l = line.min(self.doc.lines().saturating_sub(1));
        self.doc.line_start(l) + ch.min(self.doc.line_len(l))
    }

    fn click(&mut self, line: usize, ch: usize, count: u8, extend: bool) {
        let at = self.at(line, ch);
        self.want_col = None;
        match count {
            2 => {
                let w = motion::word_at(&self.doc, at);
                if self.mode != Mode::Insert {
                    self.mode = Mode::Visual;
                }
                self.anchor = Some(w.start);
                self.cursor = if self.mode == Mode::Insert {
                    w.end
                } else {
                    w.end.saturating_sub(1).max(w.start)
                };
            }
            3 => {
                if self.mode == Mode::Insert {
                    let l = self.doc.line_of(at);
                    self.anchor = Some(self.doc.line_start(l));
                    self.cursor = self.doc.line_start(l + 1).min(self.doc.rope().len_chars());
                } else {
                    self.mode = Mode::VisualLine;
                    self.anchor = Some(at);
                    self.cursor = at;
                }
            }
            _ if extend => {
                if self.anchor.is_none() {
                    self.anchor = Some(self.cursor);
                }
                if self.mode == Mode::Normal {
                    self.mode = Mode::Visual;
                }
                self.cursor = at;
            }
            _ => {
                self.anchor = None;
                if self.mode.visual() {
                    self.mode = Mode::Normal;
                }
                self.cursor = at;
            }
        }
        self.drag_from = Some(self.anchor.unwrap_or(at));
    }

    fn drag(&mut self, line: usize, ch: usize) {
        let at = self.at(line, ch);
        let Some(from) = self.drag_from else {
            return;
        };
        if at == from && self.anchor.is_none() {
            return;
        }
        if self.anchor.is_none() {
            self.anchor = Some(from);
            if self.mode == Mode::Normal {
                self.mode = Mode::Visual;
            }
        }
        self.cursor = at;
    }

    // ---- view ------------------------------------------------------------------------------

    /// Keeps the cursor where the mode allows and in view.
    fn settle(&mut self) {
        let n = self.doc.rope().len_chars();
        self.cursor = self.cursor.min(n);
        let last = self.doc.lines().saturating_sub(1);
        let mut l = self.doc.line_of(self.cursor);
        if l > last {
            l = last;
            self.cursor = self.doc.line_end(l);
        }
        if self.mode != Mode::Insert {
            let end = self.doc.line_end(l);
            if self.cursor >= end && self.doc.line_len(l) > 0 {
                self.cursor = self.doc.line_start(l) + self.layout_of(l).last();
            }
        }
        if let Some(a) = self.anchor {
            self.anchor = Some(a.min(n));
        }
        self.ensure_visible();
    }

    fn rows_of(&self, line: usize, cols: usize) -> usize {
        if self.settings.wrap {
            self.layout_of(line).rows(cols).len()
        } else {
            1
        }
    }

    /// The cursor's row within its line (wrap on).
    fn cursor_sub(&self, cols: usize) -> usize {
        if !self.settings.wrap {
            return 0;
        }
        let (l, ch) = self.position();
        let layout = self.layout_of(l);
        let i = layout.index_of(ch);
        layout
            .rows(cols)
            .iter()
            .position(|r| i < r.end)
            .unwrap_or_else(|| layout.rows(cols).len() - 1)
    }

    /// Rows from `from` (line, row) down to `to`, `from`'s own row counting as 0; stops counting
    /// past a few screens (the caller jumps then).
    fn rows_between(&self, from: (usize, usize), to: (usize, usize), rows: usize, cols: usize) -> usize {
        if to < from {
            return 0;
        }
        if !self.settings.wrap {
            return to.0 - from.0;
        }
        let mut n = 0;
        let (mut line, mut s) = from;
        while line < to.0 {
            n += self.rows_of(line, cols) - s;
            s = 0;
            line += 1;
            if n > rows * 4 {
                return n;
            }
        }
        n + to.1 - s
    }

    fn ensure_visible(&mut self) {
        let (rows, cols) = self.view.get();
        let so = self.settings.scrolloff.min(rows.saturating_sub(1) / 2);
        let (l, ch) = self.position();
        let sub = self.cursor_sub(cols);
        let top = (self.scroll.top, self.scroll.top_row);
        if (l, sub) < top || self.rows_between(top, (l, sub), rows, cols) < so {
            // Step back `so` rows from the cursor.
            let (mut line, mut s) = (l, sub);
            for _ in 0..so {
                if s > 0 {
                    s -= 1;
                } else if line > 0 {
                    line -= 1;
                    s = self.rows_of(line, cols) - 1;
                } else {
                    break;
                }
            }
            if (line, s) < top {
                self.scroll.top = line;
                self.scroll.top_row = s;
            }
        }
        let top = (self.scroll.top, self.scroll.top_row);
        let below = self.rows_between(top, (l, sub), rows, cols);
        if below + so >= rows {
            // Step back from the cursor so it sits `so` rows above the bottom.
            let mut back = rows.saturating_sub(1 + so);
            let (mut line, mut s) = (l, sub);
            while back > 0 {
                if s > 0 {
                    s -= 1;
                } else if line > 0 {
                    line -= 1;
                    s = self.rows_of(line, cols) - 1;
                } else {
                    break;
                }
                back -= 1;
            }
            self.scroll.top = line;
            self.scroll.top_row = s;
        }
        if !self.settings.wrap {
            self.scroll.top_row = 0;
            let col = self.layout_of(l).col_of(ch);
            let margin = 4.min(cols / 4);
            if col < self.scroll.left + margin {
                self.scroll.left = col.saturating_sub(margin);
            } else if col + margin >= self.scroll.left + cols {
                self.scroll.left = col + margin + 1 - cols;
            }
        }
    }

    fn center(&mut self) {
        let (rows, _) = self.view.get();
        let (l, _) = self.position();
        self.scroll.top = l.saturating_sub(rows / 2);
        self.scroll.top_row = 0;
        self.ensure_visible();
    }

    fn scroll_rows(&mut self, n: i64) {
        let (_, cols) = self.view.get();
        let last = self.doc.lines().saturating_sub(1);
        if n > 0 {
            for _ in 0..n {
                if self.scroll.top_row + 1 < self.rows_of(self.scroll.top, cols) {
                    self.scroll.top_row += 1;
                } else if self.scroll.top < last {
                    self.scroll.top += 1;
                    self.scroll.top_row = 0;
                } else {
                    break;
                }
            }
        } else {
            for _ in 0..n.unsigned_abs() {
                if self.scroll.top_row > 0 {
                    self.scroll.top_row -= 1;
                } else if self.scroll.top > 0 {
                    self.scroll.top -= 1;
                    self.scroll.top_row = self.rows_of(self.scroll.top, cols) - 1;
                } else {
                    break;
                }
            }
        }
    }

    /// After scrolling the view: moves the cursor onto a visible line.
    fn keep_cursor_in_view(&mut self) {
        let rows = self.visible_rows();
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
            return;
        };
        let so = self.settings.scrolloff.min(rows.len().saturating_sub(1) / 2);
        let (l, _) = self.position();
        let lo = rows.get(so).map_or(first.line, |r| r.line);
        let hi = rows
            .get(rows.len().saturating_sub(1 + so))
            .map_or(last.line, |r| r.line);
        let target = if l < lo && first.line > 0 || (l < first.line) {
            Some(lo)
        } else if l > hi && last.line + 1 < self.doc.lines() || l > last.line {
            Some(hi)
        } else {
            None
        };
        if let Some(t) = target {
            let col = self.want_col.unwrap_or_else(|| {
                let (l, ch) = self.position();
                self.layout_of(l).col_of(ch)
            });
            let layout = self.layout_of(t);
            self.cursor = self.doc.line_start(t) + layout.ch_at_col(col);
            self.want_col = Some(col);
            if self.mode != Mode::Insert && self.cursor >= self.doc.line_end(t) && layout.chars > 0 {
                self.cursor = self.doc.line_start(t) + layout.last();
            }
        }
    }

    /// The rows on screen, top to bottom.
    pub fn visible_rows(&self) -> Vec<Row> {
        let (rows, cols) = self.view.get();
        let mut out = Vec::with_capacity(rows);
        let mut line = self.scroll.top;
        let mut sub = self.scroll.top_row;
        let total = self.doc.lines();
        while out.len() < rows && line < total {
            let layout = Rc::new(self.layout_of(line));
            if self.settings.wrap {
                let parts = layout.rows(cols);
                for (i, r) in parts.into_iter().enumerate().skip(sub) {
                    if out.len() == rows {
                        break;
                    }
                    out.push(Row {
                        line,
                        sub: i,
                        layout: layout.clone(),
                        cells: r,
                    });
                }
            } else {
                let n = layout.cells.len();
                out.push(Row {
                    line,
                    sub: 0,
                    layout,
                    cells: 0..n,
                });
            }
            line += 1;
            sub = 0;
        }
        out
    }
}

/// The text a key types in insert mode: printable, no Ctrl, Alt or logo.
fn typed(key: &Key, text: Option<&str>) -> Option<String> {
    if key.mods.ctrl || key.mods.alt || key.mods.logo {
        return None;
    }
    if !matches!(key.code, KeyCode::Char(_)) {
        return None;
    }
    let t = match text {
        Some(t) => t.to_string(),
        None => match key.code {
            KeyCode::Char(c) => c.to_string(),
            _ => return None,
        },
    };
    (!t.is_empty() && t.chars().all(|c| !c.is_control())).then_some(t)
}
