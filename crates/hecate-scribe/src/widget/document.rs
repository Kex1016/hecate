//! The text being shown or edited: a rope, where it came from, how its bytes were decoded, and
//! the undo history.
//!
//! **Nothing in this module writes a file.** Opening reads at most a byte limit from a regular
//! file and never blocks on a FIFO or opens a device; the app (Scribe's `app`/`helper`) does any
//! saving with [`Document::to_bytes`]. Every change to the text goes through
//! [`Document::apply`], which refuses on a read-only document, so a preview can't be edited by
//! any key, paste or replace.

use std::fmt;
use std::io::Read;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use ropey::Rope;
use thiserror::Error;

/// Files above this size open read-only (plan part 10a).
pub const LARGE_FILE: u64 = 20 * 1024 * 1024;
/// Files above this size are not opened at all: they would cost more memory than an editor may.
pub const HARD_LIMIT: u64 = 256 * 1024 * 1024;
/// How much a preview reads by default: enough for any config file, cheap for a log.
pub const PREVIEW_BYTES: u64 = 2 * 1024 * 1024;
/// How far into a file the binary check looks.
const SNIFF: usize = 8 * 1024;

/// How a file is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenMode {
    /// Read-only, at most `max_bytes` (the head of a longer file is shown, marked truncated).
    Preview { max_bytes: u64 },
    /// Editable unless the file is larger than [`LARGE_FILE`] or isn't valid UTF-8.
    Edit,
}

impl OpenMode {
    pub const fn preview() -> Self {
        OpenMode::Preview {
            max_bytes: PREVIEW_BYTES,
        }
    }
}

/// Why a document can't be edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadOnly {
    /// Opened as a preview (Satchel's pane, the file chooser).
    Preview,
    /// Larger than [`LARGE_FILE`].
    Large { size: u64 },
    /// Only the head of the file was read.
    Truncated { size: u64 },
    /// Not valid UTF-8: shown with replacement characters, which must never be saved.
    InvalidUtf8,
    /// The host's reason (a Nix store link, a file it can't write).
    Host(String),
}

impl fmt::Display for ReadOnly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadOnly::Preview => f.write_str("a preview is read-only"),
            ReadOnly::Large { size } => write!(f, "larger than 20 MiB ({}), opened read-only", human(*size)),
            ReadOnly::Truncated { size } => {
                write!(f, "only the start of this {} file is shown", human(*size))
            }
            ReadOnly::InvalidUtf8 => f.write_str("not valid UTF-8, shown read-only"),
            ReadOnly::Host(why) => f.write_str(why),
        }
    }
}

#[derive(Debug, Error)]
pub enum OpenError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// A directory, FIFO, socket or device: never opened.
    #[error("not a regular file ({0})")]
    NotAFile(&'static str),
    /// NUL bytes in the first 8 KiB. `hex` is the first 256 bytes as a hex dump, for the hint.
    #[error("a binary file")]
    Binary { size: u64, hex: String },
    #[error("too large to open ({})", human(*size))]
    TooLarge { size: u64 },
}

/// The line breaks the file had. The rope always holds `\n` only, except for `Mixed`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineEnding {
    #[default]
    Lf,
    /// Every break was `\r\n`; they are `\n` in the rope and turned back on save.
    CrLf,
    /// Both kinds: kept as they are (a `\r` shows as a mark).
    Mixed,
}

impl LineEnding {
    pub fn name(self) -> &'static str {
        match self {
            LineEnding::Lf => "lf",
            LineEnding::CrLf => "crlf",
            LineEnding::Mixed => "mixed",
        }
    }
}

/// How the bytes were decoded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    #[default]
    Utf8,
    /// UTF-8 with a byte-order mark, kept on save.
    Utf8Bom,
    /// Invalid sequences were replaced with U+FFFD.
    Lossy,
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "utf-8",
            Encoding::Utf8Bom => "utf-8 bom",
            Encoding::Lossy => "not utf-8",
        }
    }
}

/// One replacement: the chars `start..end` (char indexes) become `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Change {
    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Change {
            start: at,
            end: at,
            text: text.into(),
        }
    }

    pub fn delete(start: usize, end: usize) -> Self {
        Change {
            start,
            end,
            text: String::new(),
        }
    }
}

/// A change as it was applied, with what it removed, so it can be undone.
#[derive(Clone, Debug)]
struct Applied {
    start: usize,
    removed: String,
    inserted: String,
}

/// One undo step: every change made by one command (or one stay in insert mode).
#[derive(Clone, Debug)]
struct Step {
    id: u64,
    changes: Vec<Applied>,
    cursor_before: usize,
    cursor_after: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Off,
    /// The next change starts a step that later ones join.
    Pending,
    Joined,
}

/// What an edit touched, for the highlighter and the search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edited {
    /// The first line whose text may differ.
    pub first_line: usize,
}

#[derive(Debug)]
pub struct Document {
    rope: Rope,
    path: Option<PathBuf>,
    line_ending: LineEnding,
    encoding: Encoding,
    read_only: Option<ReadOnly>,
    /// Size on disk when opened.
    size: u64,
    /// The file this text was read from, looked at through the handle before the first byte:
    /// a write that came in while it was read, or right after, doesn't match it any more.
    meta: Option<std::fs::Metadata>,
    /// Bumped by every change, undo and redo: caches key on it.
    rev: u64,
    // History: steps[..undone_from] are applied, the rest can be redone.
    steps: Vec<Step>,
    applied: usize,
    group: Group,
    next_id: u64,
    saved_id: u64,
}

impl Document {
    /// A document from text in memory (a scratch buffer, the bulk-rename list, tests).
    pub fn from_text(text: &str) -> Self {
        let (text, line_ending) = normalise_breaks(text);
        Document {
            size: text.len() as u64,
            meta: None,
            rope: Rope::from_str(&text),
            path: None,
            line_ending,
            encoding: Encoding::Utf8,
            read_only: None,
            rev: 0,
            steps: Vec::new(),
            applied: 0,
            group: Group::Off,
            next_id: 1,
            saved_id: 0,
        }
    }

    /// Opens a file. Only a regular file is opened (checked before and, on the open handle,
    /// after, so a path swapped for a FIFO or device in between is still refused); the open never
    /// blocks and never makes the file a controlling terminal.
    pub fn open(path: &Path, mode: OpenMode) -> Result<Self, OpenError> {
        let meta = std::fs::metadata(path)?;
        refuse_special(&meta.file_type())?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC)
            .open(path)?;
        let meta = file.metadata()?;
        refuse_special(&meta.file_type())?;
        let size = meta.len();
        if size > HARD_LIMIT && matches!(mode, OpenMode::Edit) {
            return Err(OpenError::TooLarge { size });
        }
        let limit = match mode {
            OpenMode::Preview { max_bytes } => max_bytes.min(HARD_LIMIT),
            OpenMode::Edit => HARD_LIMIT,
        };
        let mut bytes = Vec::with_capacity(size.min(limit) as usize);
        file.take(limit).read_to_end(&mut bytes)?;
        let truncated = (bytes.len() as u64) < size;
        let mut doc = Self::from_bytes(bytes, truncated)?;
        doc.size = size;
        doc.meta = Some(meta);
        doc.path = Some(path.to_path_buf());
        doc.read_only = match mode {
            OpenMode::Preview { .. } => Some(ReadOnly::Preview),
            OpenMode::Edit if truncated => Some(ReadOnly::Truncated { size }),
            OpenMode::Edit if size > LARGE_FILE => Some(ReadOnly::Large { size }),
            OpenMode::Edit => doc.read_only.take(),
        };
        if doc.read_only.is_none() && doc.encoding == Encoding::Lossy {
            doc.read_only = Some(ReadOnly::InvalidUtf8);
        }
        Ok(doc)
    }

    /// Decodes file bytes. `truncated` says the bytes are a head, so an incomplete UTF-8
    /// sequence at the very end is cut rather than called invalid.
    pub fn from_bytes(mut bytes: Vec<u8>, truncated: bool) -> Result<Self, OpenError> {
        let size = bytes.len() as u64;
        if bytes[..bytes.len().min(SNIFF)].contains(&0) {
            return Err(OpenError::Binary {
                size,
                hex: hex_dump(&bytes[..bytes.len().min(256)]),
            });
        }
        let mut encoding = Encoding::Utf8;
        if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
            bytes.drain(..3);
            encoding = Encoding::Utf8Bom;
        }
        if truncated
            && let Err(e) = std::str::from_utf8(&bytes)
            && e.error_len().is_none()
        {
            bytes.truncate(e.valid_up_to());
        }
        let text = match String::from_utf8(bytes) {
            Ok(t) => t,
            Err(e) => {
                encoding = Encoding::Lossy;
                String::from_utf8_lossy(e.as_bytes()).into_owned()
            }
        };
        let mut doc = Document::from_text(&text);
        doc.encoding = encoding;
        doc.size = size;
        if encoding == Encoding::Lossy {
            doc.read_only = Some(ReadOnly::InvalidUtf8);
        }
        Ok(doc)
    }

    /// What the file was when it was opened; `None` for text that came from no file.
    pub fn file_meta(&self) -> Option<&std::fs::Metadata> {
        self.meta.as_ref()
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// Size on disk when it was opened (the text's size for one made in memory).
    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn read_only(&self) -> Option<&ReadOnly> {
        self.read_only.as_ref()
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only.is_some()
    }

    /// Makes the document read-only for the host's reason. Clearing is allowed only for
    /// [`ReadOnly::Host`]: a preview, a truncated or a lossy document stays read-only.
    pub fn set_host_read_only(&mut self, why: Option<String>) {
        match (&self.read_only, why) {
            (None | Some(ReadOnly::Host(_)), Some(w)) => self.read_only = Some(ReadOnly::Host(w)),
            (Some(ReadOnly::Host(_)), None) => self.read_only = None,
            _ => {}
        }
    }

    /// The number of lines shown: a final line break doesn't start another line.
    pub fn lines(&self) -> usize {
        let n = self.rope.len_lines();
        if n > 1 && self.rope.len_chars() > 0 && self.rope.char(self.rope.len_chars() - 1) == '\n' {
            n - 1
        } else {
            n
        }
    }

    /// Chars in a line, not counting its line break.
    pub fn line_len(&self, line: usize) -> usize {
        if line >= self.rope.len_lines() {
            return 0;
        }
        let l = self.rope.line(line);
        let n = l.len_chars();
        if n > 0 && l.char(n - 1) == '\n' { n - 1 } else { n }
    }

    /// The char index where a line starts (the end of the text past the last line).
    pub fn line_start(&self, line: usize) -> usize {
        if line >= self.rope.len_lines() {
            self.rope.len_chars()
        } else {
            self.rope.line_to_char(line)
        }
    }

    /// The char index just before a line's break.
    pub fn line_end(&self, line: usize) -> usize {
        self.line_start(line) + self.line_len(line)
    }

    pub fn line_of(&self, char_idx: usize) -> usize {
        self.rope.char_to_line(char_idx.min(self.rope.len_chars()))
    }

    /// A line's text without its break.
    pub fn line_text(&self, line: usize) -> String {
        let s = self.line_start(line);
        self.rope.slice(s..s + self.line_len(line)).to_string()
    }

    pub fn slice(&self, start: usize, end: usize) -> String {
        let n = self.rope.len_chars();
        self.rope.slice(start.min(n)..end.min(n)).to_string()
    }

    /// Whether the text differs from the last [`Document::mark_saved`] (or the opened file).
    pub fn is_modified(&self) -> bool {
        self.current_id() != self.saved_id
    }

    /// Undo steps between now and the last save ("2 changes since the last save"); `None` when
    /// the saved state is not on the current undo line any more.
    pub fn changes_since_save(&self) -> Option<usize> {
        let at = |id: u64| {
            if id == 0 {
                Some(0)
            } else {
                self.steps.iter().position(|s| s.id == id).map(|i| i + 1)
            }
        };
        let saved = at(self.saved_id)?;
        Some(saved.abs_diff(self.applied))
    }

    /// Records the current text as saved. The app calls it after writing [`Document::to_bytes`].
    pub fn mark_saved(&mut self) {
        self.close_step();
        self.saved_id = self.current_id();
    }

    fn current_id(&self) -> u64 {
        if self.applied == 0 {
            0
        } else {
            self.steps[self.applied - 1].id
        }
    }

    /// The bytes to save, with the file's line breaks and byte-order mark. Refused when they
    /// would not be the file's text: a lossy decode or a truncated head.
    pub fn to_bytes(&self) -> Result<Vec<u8>, ReadOnly> {
        match &self.read_only {
            Some(r @ (ReadOnly::InvalidUtf8 | ReadOnly::Truncated { .. })) => return Err(r.clone()),
            _ if self.encoding == Encoding::Lossy => return Err(ReadOnly::InvalidUtf8),
            _ => {}
        }
        let mut out = Vec::with_capacity(self.rope.len_bytes() + 3);
        if self.encoding == Encoding::Utf8Bom {
            out.extend_from_slice(&[0xef, 0xbb, 0xbf]);
        }
        for chunk in self.rope.chunks() {
            if self.line_ending == LineEnding::CrLf {
                for (i, part) in chunk.split('\n').enumerate() {
                    if i > 0 {
                        out.extend_from_slice(b"\r\n");
                    }
                    out.extend_from_slice(part.as_bytes());
                }
            } else {
                out.extend_from_slice(chunk.as_bytes());
            }
        }
        Ok(out)
    }

    /// Applies changes as part of the open undo step (or a new one). Changes are applied in
    /// order, each against the text the previous one left. The single place the text changes.
    pub fn apply(
        &mut self,
        changes: &[Change],
        cursor_before: usize,
        cursor_after: usize,
    ) -> Result<Edited, ReadOnly> {
        if let Some(r) = &self.read_only {
            return Err(r.clone());
        }
        let mut first_line = usize::MAX;
        let mut applied = Vec::with_capacity(changes.len());
        for c in changes {
            let n = self.rope.len_chars();
            let (start, end) = (c.start.min(n), c.end.min(n).max(c.start.min(n)));
            if start == end && c.text.is_empty() {
                continue;
            }
            first_line = first_line.min(self.rope.char_to_line(start));
            let removed = self.rope.slice(start..end).to_string();
            self.rope.remove(start..end);
            self.rope.insert(start, &c.text);
            applied.push(Applied {
                start,
                removed,
                inserted: c.text.clone(),
            });
        }
        if applied.is_empty() {
            return Ok(Edited {
                first_line: self.line_of(cursor_after),
            });
        }
        self.rev += 1;
        self.steps.truncate(self.applied);
        let join = self.group == Group::Joined && self.applied > 0;
        if self.group == Group::Pending {
            self.group = Group::Joined;
        }
        if join {
            let step = &mut self.steps[self.applied - 1];
            step.changes.extend(applied);
            step.cursor_after = cursor_after;
        } else {
            let id = self.next_id;
            self.next_id += 1;
            self.steps.push(Step {
                id,
                changes: applied,
                cursor_before,
                cursor_after,
            });
            self.applied += 1;
        }
        Ok(Edited { first_line })
    }

    /// Starts gathering changes into one undo step (insert mode, a replace-all).
    pub fn open_step(&mut self) {
        // The next apply starts a step; later ones join it.
        self.group = Group::Pending;
    }

    /// Ends the step [`Document::open_step`] started.
    pub fn close_step(&mut self) {
        self.group = Group::Off;
    }

    /// Undoes one step; returns where the cursor goes and the first changed line.
    pub fn undo(&mut self) -> Result<Option<(usize, Edited)>, ReadOnly> {
        if let Some(r) = &self.read_only {
            return Err(r.clone());
        }
        self.close_step();
        if self.applied == 0 {
            return Ok(None);
        }
        self.applied -= 1;
        let step = self.steps[self.applied].clone();
        let mut first_line = usize::MAX;
        for a in step.changes.iter().rev() {
            let end = a.start + a.inserted.chars().count();
            first_line = first_line.min(self.rope.char_to_line(a.start.min(self.rope.len_chars())));
            self.rope.remove(a.start..end);
            self.rope.insert(a.start, &a.removed);
        }
        self.rev += 1;
        Ok(Some((step.cursor_before, Edited { first_line })))
    }

    pub fn redo(&mut self) -> Result<Option<(usize, Edited)>, ReadOnly> {
        if let Some(r) = &self.read_only {
            return Err(r.clone());
        }
        self.close_step();
        if self.applied == self.steps.len() {
            return Ok(None);
        }
        let step = self.steps[self.applied].clone();
        self.applied += 1;
        let mut first_line = usize::MAX;
        for a in &step.changes {
            let end = a.start + a.removed.chars().count();
            first_line = first_line.min(self.rope.char_to_line(a.start.min(self.rope.len_chars())));
            self.rope.remove(a.start..end);
            self.rope.insert(a.start, &a.inserted);
        }
        self.rev += 1;
        Ok(Some((step.cursor_after, Edited { first_line })))
    }
}

fn refuse_special(t: &std::fs::FileType) -> Result<(), OpenError> {
    let kind = if t.is_file() {
        return Ok(());
    } else if t.is_dir() {
        "a folder"
    } else if t.is_fifo() {
        "a pipe"
    } else if t.is_socket() {
        "a socket"
    } else if t.is_block_device() || t.is_char_device() {
        "a device"
    } else {
        "special"
    };
    Err(OpenError::NotAFile(kind))
}

/// `\r\n` everywhere becomes `\n` (and [`LineEnding::CrLf`]); a mix is kept as it is.
fn normalise_breaks(text: &str) -> (String, LineEnding) {
    let crlf = text.matches("\r\n").count();
    if crlf == 0 {
        return (text.to_string(), LineEnding::Lf);
    }
    let lf = text.matches('\n').count();
    if lf == crlf {
        (text.replace("\r\n", "\n"), LineEnding::CrLf)
    } else {
        (text.to_string(), LineEnding::Mixed)
    }
}

/// `00000000  7f 45 4c 46 02 01 01 00  00 00 00 00 00 00 00 00  |.ELF............|`
pub fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, row) in bytes.chunks(16).enumerate() {
        out.push_str(&format!("{:08x} ", i * 16));
        for j in 0..16 {
            if j == 8 {
                out.push(' ');
            }
            match row.get(j) {
                Some(b) => out.push_str(&format!(" {b:02x}")),
                None => out.push_str("   "),
            }
        }
        out.push_str("  |");
        out.extend(row.iter().map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '.'
            }
        }));
        out.push_str("|\n");
    }
    out
}

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024. && u + 1 < UNITS.len() {
        v /= 1024.;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}
