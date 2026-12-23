//! The prompt line: what replaces the status line when Satchel needs words or an answer
//! (SatchelPrompt board). Typing (`cd`, rename, create, find, filter, search, shell, password,
//! the spot's fields), a yes or no, the conflict block of a paste, and short pick lists (open
//! with, run or open).

use std::path::PathBuf;
use std::sync::Arc;

use haiiro_iced::iced::widget::{column, container, row, text};
use haiiro_iced::iced::{Background, Border, Color, Element, Length, Padding};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{fonts, rich, seg};

use hecate_satchel::core::keys::{KillKind, RenameCursor, SearchVia};
use hecate_satchel::core::ops::Conflict;
use hecate_satchel::core::tasks::Reply;
use hecate_satchel::core::vfs::Loc;

use super::Message;
use super::bus::Take;
use super::fmt;

/// A line of text being typed, with a cursor (a byte offset on a char boundary) and an undo
/// list.
#[derive(Clone, Debug, Default)]
pub struct Line {
    pub text: String,
    pub cursor: usize,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
}

impl Line {
    pub fn new(text: impl Into<String>) -> Line {
        let text = text.into();
        Line {
            cursor: text.len(),
            text,
            ..Line::default()
        }
    }

    fn save(&mut self) {
        self.undo.push((self.text.clone(), self.cursor));
        self.redo.clear();
    }

    pub fn insert(&mut self, s: &str) {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        if s.is_empty() {
            return;
        }
        self.save();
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

    pub fn move_by(&mut self, n: i32) {
        for _ in 0..n.unsigned_abs() {
            self.cursor = if n < 0 {
                self.prev(self.cursor)
            } else {
                self.next(self.cursor)
            };
        }
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.text.len();
    }

    fn word_back(&self, mut at: usize) -> usize {
        while at > 0 && !self.text[..at].ends_with(|c: char| c.is_alphanumeric()) {
            at = self.prev(at);
        }
        while at > 0 && self.text[..at].ends_with(|c: char| c.is_alphanumeric()) {
            at = self.prev(at);
        }
        at
    }

    fn word_forward(&self, mut at: usize) -> usize {
        let starts = |l: &Line, a: usize| l.text[a..].starts_with(|c: char| c.is_alphanumeric());
        while at < self.text.len() && !starts(self, at) {
            at = self.next(at);
        }
        while at < self.text.len() && starts(self, at) {
            at = self.next(at);
        }
        at
    }

    pub fn word(&mut self, n: i32) {
        for _ in 0..n.unsigned_abs() {
            self.cursor = if n < 0 {
                self.word_back(self.cursor)
            } else {
                self.word_forward(self.cursor)
            };
        }
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.save();
            let p = self.prev(self.cursor);
            self.text.replace_range(p..self.cursor, "");
            self.cursor = p;
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.save();
            let n = self.next(self.cursor);
            self.text.replace_range(self.cursor..n, "");
        }
    }

    pub fn kill(&mut self, k: KillKind) {
        let (a, b) = match k {
            KillKind::LineStart => (0, self.cursor),
            KillKind::LineEnd => (self.cursor, self.text.len()),
            KillKind::WordBackward => (self.word_back(self.cursor), self.cursor),
            KillKind::WordForward => (self.cursor, self.word_forward(self.cursor)),
        };
        if a < b {
            self.save();
            self.text.replace_range(a..b, "");
            self.cursor = a;
        }
    }

    pub fn undo(&mut self) {
        if let Some((t, c)) = self.undo.pop() {
            self.redo
                .push((std::mem::replace(&mut self.text, t), self.cursor));
            self.cursor = c;
        }
    }

    pub fn redo(&mut self) {
        if let Some((t, c)) = self.redo.pop() {
            self.undo
                .push((std::mem::replace(&mut self.text, t), self.cursor));
            self.cursor = c;
        }
    }

    /// Typing into a path: `/` or `~` right after a `/` at the end starts the path over, so a
    /// prompt that opens on the current folder takes a new absolute path as typed (`u` undoes).
    pub fn insert_path(&mut self, s: &str) {
        if (s.starts_with('/') || s.starts_with('~'))
            && self.text.ends_with('/')
            && self.cursor == self.text.len()
        {
            self.set(s.to_string());
        } else {
            self.insert(s);
        }
    }

    /// Replaces the whole text (a completion), as one undo step.
    pub fn set(&mut self, t: String) {
        self.save();
        self.text = t;
        self.cursor = self.text.len();
    }

    /// Places the cursor for a rename: before the extension, at the start or at the end.
    pub fn place(&mut self, at: RenameCursor) {
        self.cursor = match at {
            RenameCursor::Start => 0,
            RenameCursor::End => self.text.len(),
            RenameCursor::BeforeExt => match self.text.rfind('.') {
                Some(i) if i > 0 => i,
                _ => self.text.len(),
            },
        };
    }
}

/// What the typed words are for.
#[derive(Clone, Debug)]
pub enum InputFor {
    Cd,
    /// `a`: a trailing `/` makes a folder. `template`: Tab picked a file of `~/Templates`, and
    /// the new file starts as a copy of it.
    Create {
        force: bool,
        template: Option<PathBuf>,
    },
    Rename {
        from: Loc,
        force: bool,
    },
    Find {
        previous: bool,
        smart: bool,
        insensitive: bool,
    },
    Filter {
        smart: bool,
        insensitive: bool,
    },
    Search(SearchVia),
    Shell {
        block: bool,
    },
    /// An encrypted archive: the password, then the folder is listed again.
    Password {
        archive: Loc,
    },
    Chmod(Vec<PathBuf>),
    Chown(Vec<PathBuf>),
    Tag(PathBuf),
    Note(PathBuf),
    Zoxide,
    /// Compress the selection into a new archive with this name.
    Compress(Vec<PathBuf>),
    /// Extract an archive into a folder with this path.
    ExtractTo(Loc),
    /// The clipboard's text or image as a new file: its name.
    PasteAs {
        dir: PathBuf,
        bytes: Arc<Vec<u8>>,
    },
    /// The bulk rename editor's `:` line.
    BulkCommand,
    /// Connect to a server: the address. `remember` keeps it in the bookmarks (Alt+R).
    Connect {
        remember: bool,
    },
    /// The server asked for a password.
    ConnectPassword {
        uri: String,
        remember: bool,
    },
    /// A locked drive's passphrase.
    Unlock(crate::dbus::udisks::Drive),
}

impl InputFor {
    /// The word in front of the field. A secret's says what it opens.
    pub fn title(&self) -> String {
        let of = |what: &str, whose: String| format!("{what} for {}", fmt::fit(&whose, 40));
        match self {
            InputFor::Password { archive } => {
                return of(
                    "password",
                    archive
                        .name()
                        .map(fmt::name)
                        .unwrap_or_else(|| "the archive".into()),
                );
            }
            InputFor::ConnectPassword { uri, .. } => return of("password", uri.clone()),
            InputFor::Unlock(d) => return of("passphrase", d.label.clone()),
            InputFor::Cd => "go to",
            InputFor::Create { .. } => "create",
            InputFor::Rename { .. } => "rename",
            InputFor::Find { previous: false, .. } => "find",
            InputFor::Find { previous: true, .. } => "find back",
            InputFor::Filter { .. } => "filter",
            InputFor::Search(SearchVia::Name) => "search names",
            InputFor::Search(SearchVia::Content) => "search contents",
            InputFor::Shell { block: false } => "shell",
            InputFor::Shell { block: true } => "shell (wait)",
            InputFor::Chmod(_) => "permissions",
            InputFor::Chown(_) => "owner",
            InputFor::Tag(_) => "tags",
            InputFor::Note(_) => "note",
            InputFor::Zoxide => "jump",
            InputFor::Compress(_) => "compress to",
            InputFor::ExtractTo(_) => "extract to",
            InputFor::PasteAs { .. } => "paste as",
            InputFor::BulkCommand => ":",
            InputFor::Connect { remember: true } => "connect ✓ remember",
            InputFor::Connect { remember: false } => "connect",
        }
        .into()
    }

    /// Hidden text (dots instead of the password).
    pub fn secret(&self) -> bool {
        matches!(
            self,
            InputFor::Password { .. } | InputFor::ConnectPassword { .. } | InputFor::Unlock(_)
        )
    }
}

/// What a yes answers.
#[derive(Clone, Debug)]
pub enum ConfirmFor {
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    /// Entries inside an archive: deleted for good, the archive is rewritten.
    ArchiveDelete {
        archive: Loc,
        paths: Vec<PathBuf>,
    },
    /// Quit while tasks run (they are cancelled).
    Quit,
    /// Run an executable `.desktop` file that is not an installed app.
    DesktopFile(PathBuf),
    /// Items in the trash, for good.
    DeleteFromTrash(Vec<hecate_satchel::core::trash::Trashed>),
    EmptyTrash,
    /// A job the user can't do: through the admin helper, after a password.
    AsRoot(Box<crate::dbus::admin::AdminOp>),
    /// The file chooser saves over this file.
    Replace(PathBuf),
}

/// What a pick list picks for.
#[derive(Clone, Debug)]
pub enum PickFor {
    /// `O`: the app to open these files with (`items` are desktop ids).
    OpenWith { files: Vec<PathBuf> },
    /// An executable: run, run in a terminal, or open it as a file.
    Run { path: PathBuf, mime: String },
    /// `'`: a mark to jump to (items are the letters).
    Mark,
    /// The spot's checksum: which kind.
    Sum,
}

#[derive(Clone, Debug)]
pub struct PickItem {
    pub label: String,
    pub hint: String,
    /// What the item stands for (an app id, a letter, an action word).
    pub value: String,
}

/// A transfer's conflict, waiting for an answer.
#[derive(Clone, Debug)]
pub struct Ask {
    pub task: u64,
    pub conflict: Arc<Conflict>,
    pub reply: Take<Reply>,
}

#[derive(Clone, Debug)]
pub enum Prompt {
    Input {
        purpose: InputFor,
        line: Line,
        /// Completions on offer (`Tab`) and which one is shown.
        completions: Vec<String>,
        comp: Option<usize>,
        /// A note under the field (a validation error, what Enter will do).
        note: Option<String>,
    },
    Confirm {
        purpose: ConfirmFor,
        title: String,
        detail: Vec<String>,
        /// Red: the answer can't be undone.
        danger: bool,
    },
    Conflict {
        ask: Ask,
        apply_to_rest: bool,
    },
    Pick {
        purpose: PickFor,
        title: String,
        items: Vec<PickItem>,
        cursor: usize,
    },
    /// `M`: the next letter names a mark.
    MarkSet,
}

impl Prompt {
    pub fn input(purpose: InputFor, text: impl Into<String>) -> Prompt {
        Prompt::Input {
            purpose,
            line: Line::new(text),
            completions: Vec::new(),
            comp: None,
            note: None,
        }
    }

    /// Names an answering prompt (one whose answer runs, deletes or overwrites something), so a
    /// new one can be told from the one before; `None` for the others.
    pub fn answer_tag(&self) -> Option<String> {
        match self {
            Prompt::Confirm { title, .. } => Some(format!("confirm {title}")),
            Prompt::Pick { title, .. } => Some(format!("pick {title}")),
            Prompt::Conflict { ask, .. } => {
                Some(format!("conflict {} {:p}", ask.task, Arc::as_ptr(&ask.conflict)))
            }
            Prompt::Input { .. } | Prompt::MarkSet => None,
        }
    }

    /// The keymap section the keys go to while it is open.
    pub fn section(&self) -> &'static str {
        match self {
            Prompt::Input { .. } => "input",
            Prompt::Confirm { .. } => "confirm",
            Prompt::Conflict { .. } | Prompt::MarkSet => "",
            Prompt::Pick { .. } => "pick",
        }
    }

    /// How many lines it takes at the bottom of the window.
    pub fn lines(&self) -> usize {
        match self {
            Prompt::Input { note, .. } => 1 + usize::from(note.is_some()),
            Prompt::Confirm { detail, .. } => 2 + detail.len().min(6),
            Prompt::Conflict { .. } => 5,
            Prompt::Pick { items, .. } => 1 + items.len().min(10),
            Prompt::MarkSet => 1,
        }
    }
}

/// The text size and line height of the prompt.
const LINE: f32 = 24.;

fn band<'a>(content: impl Into<Element<'a, Message>>, ink: Ink) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .height(LINE)
        .padding(Padding::from([4., 8.]))
        .style(move |_| container::Style {
            background: Some(Background::Color(ink.color())),
            ..container::Style::default()
        })
        .into()
}

fn block_char<'a>(c: String, ink: Ink) -> Element<'a, Message> {
    container(text(c).font(fonts::MONO).size(16.).color(Ink::Base.color()))
        .style(move |_| container::Style {
            background: Some(Background::Color(ink.color())),
            ..container::Style::default()
        })
        .into()
}

/// The field: words before the cursor, the cursor's block, the rest.
fn field<'a>(line: &Line, secret: bool) -> Element<'a, Message> {
    let shown = |s: &str| {
        if secret {
            "•".repeat(s.chars().count())
        } else {
            s.to_string()
        }
    };
    let before = shown(&line.text[..line.cursor]);
    let mut rest = line.text[line.cursor..].chars();
    let at = rest.next().map(|c| shown(&c.to_string())).unwrap_or(" ".into());
    let after = shown(rest.as_str());
    row![
        rich::<Message>([seg(before, Ink::Text)]),
        block_char(at, Ink::Gold),
        rich::<Message>([seg(after, Ink::Text)]),
    ]
    .into()
}

fn key_hint(k: &str, what: &str) -> Vec<haiiro_iced::text::Seg> {
    vec![
        seg(format!("[{k}] "), Ink::Gold),
        seg(format!("{what}  "), Ink::Subtle),
    ]
}

pub fn view<'a>(p: &'a Prompt) -> Element<'a, Message> {
    match p {
        Prompt::Input {
            purpose,
            line,
            completions,
            comp,
            note,
        } => {
            let head = row![
                rich::<Message>([
                    seg("» ", Ink::Rose),
                    seg(format!("{} ", purpose.title()), Ink::Gold)
                ]),
                field(line, purpose.secret()),
            ];
            let mut col = column![band(head, Ink::Overlay)];
            if let Some(n) = note {
                col = col.push(band(rich::<Message>([seg(n.clone(), Ink::Subtle)]), Ink::Surface));
            } else if let (Some(i), false) = (comp, completions.is_empty()) {
                let s = format!("{} of {}", i + 1, completions.len());
                col = col.push(band(rich::<Message>([seg(s, Ink::Muted)]), Ink::Surface));
            }
            col.into()
        }
        Prompt::Confirm {
            title,
            detail,
            danger,
            ..
        } => {
            let ink = if *danger { Ink::Love } else { Ink::Gold };
            let mut col = column![band(
                rich::<Message>([seg("» ", Ink::Rose), seg(title.clone(), ink)]),
                Ink::Overlay
            )];
            for d in detail.iter().take(6) {
                col = col.push(band(
                    rich::<Message>([seg(format!("  {d}"), Ink::Subtle)]),
                    Ink::Surface,
                ));
            }
            let mut keys = key_hint("y", "yes");
            keys.extend(key_hint("n", "no"));
            col = col.push(band(rich::<Message>(keys), Ink::Surface));
            col.into()
        }
        Prompt::Conflict { ask, apply_to_rest } => {
            let c = &ask.conflict;
            let name = c.dst.file_name().map(fmt::name).unwrap_or_default();
            let parent = c.dst.parent().map(fmt::tilde).unwrap_or_default();
            let what = if c.is_folders() { "folder" } else { "file" };
            let side = |label: &str, e: &hecate_satchel::core::vfs::Entry| {
                band(
                    rich::<Message>([
                        seg(format!("  {label:<4}"), Ink::Muted),
                        seg(format!("{:>10}  ", fmt::size(e.size)), Ink::Foam),
                        seg(fmt::short_time(e.mtime), Ink::Subtle),
                    ]),
                    Ink::Surface,
                )
            };
            let mut keys = key_hint("o", if c.is_folders() { "merge" } else { "overwrite" });
            keys.extend(key_hint("s", "skip"));
            keys.extend(key_hint("b", "keep both"));
            keys.extend(key_hint("c", "cancel"));
            keys.extend(key_hint(
                "a",
                if *apply_to_rest {
                    "for all: on"
                } else {
                    "for all: off"
                },
            ));
            column![
                band(
                    rich::<Message>([
                        seg("» ", Ink::Rose),
                        seg(format!("{name} "), Ink::Iris),
                        seg(format!("already exists in {parent} ({what})"), Ink::Gold),
                    ]),
                    Ink::Overlay
                ),
                side("new", &c.src_entry),
                side("old", &c.dst_entry),
                band(
                    rich::<Message>([seg(
                        if c.is_folders() {
                            "  merging puts the new files into the old folder"
                        } else {
                            "  overwriting can't be undone"
                        },
                        Ink::Muted,
                    )]),
                    Ink::Surface
                ),
                band(rich::<Message>(keys), Ink::Surface),
            ]
            .into()
        }
        Prompt::Pick {
            title, items, cursor, ..
        } => {
            let mut col = column![band(
                rich::<Message>([seg("» ", Ink::Rose), seg(title.clone(), Ink::Gold)]),
                Ink::Overlay
            )];
            let start = cursor.saturating_sub(9);
            for (i, it) in items.iter().enumerate().skip(start).take(10) {
                let on = i == *cursor;
                let line = rich::<Message>([
                    seg(if on { "» " } else { "  " }, Ink::Rose),
                    seg(
                        format!("{:<32}", it.label),
                        if on { Ink::Text } else { Ink::Subtle },
                    ),
                    seg(it.hint.clone(), Ink::Muted),
                ]);
                col = col.push(band(line, if on { Ink::HighlightLow } else { Ink::Surface }));
            }
            col.into()
        }
        Prompt::MarkSet => band(
            rich::<Message>([
                seg("» ", Ink::Rose),
                seg("mark ", Ink::Gold),
                seg("press a letter to name this folder", Ink::Subtle),
            ]),
            Ink::Overlay,
        ),
    }
}

/// A thin rule above the prompt, in the frame's ink.
pub fn rule<'a>() -> Element<'a, Message> {
    container(text(""))
        .width(Length::Fill)
        .height(1.)
        .style(|_| container::Style {
            background: Some(Background::Color(Ink::Pine.color())),
            border: Border::default(),
            text_color: Some(Color::TRANSPARENT),
            ..container::Style::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_root_restarts_a_typed_path() {
        let mut l = Line::new("~/project/");
        l.insert_path("~");
        assert_eq!(l.text, "~");
        l.insert_path("/proj");
        assert_eq!(l.text, "~/proj");
        let mut l = Line::new("~/project/");
        l.insert_path("/");
        assert_eq!(l.text, "/");
        l.undo();
        assert_eq!(l.text, "~/project/");
        let mut l = Line::new("~/project/");
        l.insert_path("src");
        assert_eq!(l.text, "~/project/src");
    }

    #[test]
    fn typing_moves_the_cursor_by_characters() {
        let mut l = Line::new("");
        l.insert("héllo");
        assert_eq!(l.cursor, l.text.len());
        l.move_by(-4);
        assert_eq!(&l.text[l.cursor..], "éllo");
        l.backspace();
        assert_eq!(l.text, "éllo");
        l.delete();
        assert_eq!(l.text, "llo");
        l.undo();
        l.undo();
        assert_eq!(l.text, "héllo");
        l.redo();
        assert_eq!(l.text, "éllo");
    }

    #[test]
    fn words_and_kills() {
        let mut l = Line::new("one two-three");
        l.word(-1);
        assert_eq!(&l.text[l.cursor..], "three");
        l.kill(KillKind::WordBackward);
        assert_eq!(l.text, "one three");
        l.kill(KillKind::LineStart);
        assert_eq!(l.text, "three");
        l.home();
        l.word(1);
        assert_eq!(l.cursor, 5);
    }

    #[test]
    fn rename_puts_the_cursor_before_the_extension() {
        let mut l = Line::new("report.final.pdf");
        l.place(RenameCursor::BeforeExt);
        assert_eq!(&l.text[l.cursor..], ".pdf");
        let mut l = Line::new(".bashrc");
        l.place(RenameCursor::BeforeExt);
        assert_eq!(l.cursor, l.text.len());
    }

    #[test]
    fn control_characters_are_not_typed() {
        let mut l = Line::new("a");
        l.insert("\u{7f}\n");
        assert_eq!(l.text, "a");
    }
}
