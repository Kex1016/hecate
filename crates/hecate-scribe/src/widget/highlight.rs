//! Syntax highlighting with `hecate-preview`'s syntect grammars and haiiro theme, done
//! incrementally so typing never waits on it.
//!
//! The parser's state is kept at the start of every [`CHUNK`]th line (a checkpoint). Drawing
//! asks for the visible lines ([`Highlighter::prepare`]): they are highlighted from the nearest
//! checkpoint before them, which is at most `CHUNK` lines of work after an edit. When the
//! visible lines are further than [`SYNC_LINES`] past the last checkpoint (a jump to the end of
//! a big file), they are drawn plain while a worker thread walks the file and hands the
//! checkpoints back. An edit drops the checkpoints and lines after it and cancels the worker.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, OnceLock};

use hecate_preview::syntax::{self, syntect};
use ropey::Rope;
use syntect::highlighting::{
    FontStyle, HighlightState, Highlighter as Theme, RangedHighlightIterator, StyleModifier,
    Theme as Colours, ThemeItem,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference};

/// Lines between checkpoints.
pub const CHUNK: usize = 32;
/// The most lines highlighted on the UI thread to reach a visible line.
pub const SYNC_LINES: usize = 3000;
/// Lines longer than this (minified files) are drawn plain and don't move the parser.
pub const LONG_LINE: usize = 4096;
/// Highlighted lines kept around the view.
const CACHE: usize = 4096;
/// Checkpoints a worker sends at once.
const BATCH: usize = 128;

/// A styled byte range of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    /// 0xRRGGBB.
    pub color: u32,
    pub underline: bool,
    pub bold: bool,
    pub italic: bool,
}

pub type LineSpans = Arc<Vec<Span>>;

type State = (ParseState, HighlightState);

fn theme() -> &'static Theme<'static> {
    static THEME: OnceLock<Theme<'static>> = OnceLock::new();
    static COLOURS: OnceLock<Colours> = OnceLock::new();
    THEME.get_or_init(|| {
        Theme::new(COLOURS.get_or_init(|| {
            let mut colours = syntax::haiiro().clone();
            // The style of an inner scope takes the place of the outer one's, so text that is both says so.
            colours.scopes.push(ThemeItem {
                scope: "markup.bold markup.italic, markup.italic markup.bold"
                    .parse()
                    .expect("valid scope selector"),
                style: StyleModifier {
                    foreground: None,
                    background: None,
                    font_style: Some(FontStyle::BOLD | FontStyle::ITALIC),
                },
            });
            colours
        }))
    })
}

/// The grammar for a file by its name and first line, as Satchel's preview picks it.
pub fn detect(path: Option<&Path>, first_line: &str) -> &'static SyntaxReference {
    match path {
        Some(p) => syntax::find(p, first_line),
        None => syntax::syntaxes()
            .find_syntax_by_first_line(first_line)
            .unwrap_or_else(|| syntax::syntaxes().find_syntax_plain_text()),
    }
}

/// A grammar by its name (`Nix`), a file extension or a token (`toml`), for a manual choice.
pub fn by_name(name: &str) -> Option<&'static SyntaxReference> {
    let set = syntax::syntaxes();
    set.syntaxes()
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .or_else(|| set.find_syntax_by_token(name))
}

fn start_state(syntax: &SyntaxReference) -> State {
    (
        ParseState::new(syntax),
        HighlightState::new(theme(), ScopeStack::new()),
    )
}

/// Highlights one line (with its `\n`) and moves the state past it. `None` for a line that is
/// too long or that the grammar fails on: it is drawn plain.
fn line(state: &mut State, text: &str) -> Option<Vec<Span>> {
    if text.len() > LONG_LINE {
        return None;
    }
    let ops = state.0.parse_line(text, syntax::syntaxes()).ok()?;
    let mut spans: Vec<Span> = Vec::new();
    for (style, _, range) in RangedHighlightIterator::new(&mut state.1, &ops, text, theme()) {
        let f = style.foreground;
        let span = Span {
            start: range.start,
            end: range.end,
            color: (f.r as u32) << 16 | (f.g as u32) << 8 | f.b as u32,
            underline: style.font_style.contains(FontStyle::UNDERLINE),
            bold: style.font_style.contains(FontStyle::BOLD),
            italic: style.font_style.contains(FontStyle::ITALIC),
        };
        match spans.last_mut() {
            // the same but for where it is
            Some(last)
                if last.end == span.start
                    && *last
                        == (Span {
                            start: last.start,
                            end: last.end,
                            ..span
                        }) =>
            {
                last.end = span.end;
            }
            _ => spans.push(span),
        }
    }
    Some(spans)
}

fn line_text(rope: &Rope, l: usize) -> String {
    rope.line(l).to_string()
}

enum Msg {
    Checkpoints {
        generation: u64,
        first: usize,
        states: Vec<State>,
    },
    Done,
}

pub struct Highlighter {
    syntax: &'static SyntaxReference,
    enabled: bool,
    checkpoints: Vec<State>,
    cache: HashMap<usize, Option<LineSpans>>,
    generation: Arc<AtomicU64>,
    worker: Option<Receiver<Msg>>,
}

impl std::fmt::Debug for Highlighter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Highlighter")
            .field("syntax", &self.syntax.name)
            .field("checkpoints", &self.checkpoints.len())
            .field("busy", &self.worker.is_some())
            .finish()
    }
}

impl Highlighter {
    pub fn new(syntax: &'static SyntaxReference) -> Self {
        Highlighter {
            syntax,
            enabled: syntax.name != "Plain Text",
            checkpoints: vec![start_state(syntax)],
            cache: HashMap::new(),
            generation: Arc::new(AtomicU64::new(0)),
            worker: None,
        }
    }

    pub fn syntax(&self) -> &'static SyntaxReference {
        self.syntax
    }

    /// The grammar's short name for the status line (`toml`, `nix`, `text`).
    pub fn short_name(&self) -> String {
        if !self.enabled {
            return "text".into();
        }
        self.syntax
            .file_extensions
            .first()
            .cloned()
            .unwrap_or_else(|| self.syntax.name.to_lowercase())
    }

    /// Switches grammar (a manual choice) and starts over.
    pub fn set_syntax(&mut self, syntax: &'static SyntaxReference) {
        *self = Highlighter::new(syntax);
    }

    /// Whether a worker is still walking the file.
    pub fn busy(&self) -> bool {
        self.worker.is_some()
    }

    /// The text changed from `first_line` on.
    pub fn edited(&mut self, first_line: usize) {
        self.checkpoints.truncate(first_line / CHUNK + 1);
        self.cache.retain(|&l, _| l < first_line);
        self.cancel();
    }

    fn cancel(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.worker = None;
    }

    /// Takes what the worker has sent. Returns whether it is still working.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.worker else {
            return false;
        };
        let current = self.generation.load(Ordering::SeqCst);
        loop {
            match rx.try_recv() {
                Ok(Msg::Checkpoints {
                    generation,
                    first,
                    states,
                }) => {
                    if generation == current && first == self.checkpoints.len() {
                        self.checkpoints.extend(states);
                    }
                }
                Ok(Msg::Done) | Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    return false;
                }
                Err(TryRecvError::Empty) => return true,
            }
        }
    }

    /// The spans of a line [`Highlighter::prepare`] highlighted; `None` draws it plain.
    pub fn get(&self, line: usize) -> Option<LineSpans> {
        self.cache.get(&line).cloned().flatten()
    }

    /// Highlights `lines` (the visible ones) if it can without making the UI wait.
    pub fn prepare(&mut self, rope: &Rope, lines: Range<usize>) {
        if !self.enabled || lines.is_empty() {
            return;
        }
        self.poll();
        if lines.clone().all(|l| self.cache.contains_key(&l)) {
            return;
        }
        let total = rope.len_lines();
        let last = lines.end.min(total);
        let k = (lines.start / CHUNK).min(self.checkpoints.len() - 1);
        let from = k * CHUNK;
        if lines.start - from > SYNC_LINES {
            self.spawn(rope);
            return;
        }
        let mut state = self.checkpoints[k].clone();
        for l in from..last {
            if l.is_multiple_of(CHUNK) && l / CHUNK == self.checkpoints.len() {
                self.checkpoints.push(state.clone());
            }
            let text = line_text(rope, l);
            let spans = line(&mut state, &text);
            if l >= lines.start {
                self.cache.insert(l, spans.map(Arc::new));
            }
        }
        if last.is_multiple_of(CHUNK) && last / CHUNK == self.checkpoints.len() && last < total {
            self.checkpoints.push(state);
        }
        if self.cache.len() > CACHE {
            let (lo, hi) = (lines.start.saturating_sub(CACHE / 2), lines.end + CACHE / 2);
            self.cache.retain(|&l, _| l >= lo && l < hi);
        }
    }

    /// Starts a worker from the last checkpoint, unless one is running.
    fn spawn(&mut self, rope: &Rope) {
        if self.worker.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let rope = rope.clone();
        let generation = self.generation.load(Ordering::SeqCst);
        let current = self.generation.clone();
        let first = self.checkpoints.len();
        let mut state = self.checkpoints[first - 1].clone();
        let start = (first - 1) * CHUNK;
        let spawned = std::thread::Builder::new()
            .name("scribe-highlight".into())
            .spawn(move || {
                let total = rope.len_lines();
                let mut batch = Vec::with_capacity(BATCH);
                let mut next = first;
                for l in start..total {
                    if l > start && l.is_multiple_of(CHUNK) {
                        batch.push(state.clone());
                        if batch.len() == BATCH {
                            if current.load(Ordering::SeqCst) != generation {
                                return;
                            }
                            let states = std::mem::replace(&mut batch, Vec::with_capacity(BATCH));
                            let n = states.len();
                            if tx
                                .send(Msg::Checkpoints {
                                    generation,
                                    first: next,
                                    states,
                                })
                                .is_err()
                            {
                                return;
                            }
                            next += n;
                        }
                    }
                    let _ = line(&mut state, &line_text(&rope, l));
                }
                if !batch.is_empty() {
                    let _ = tx.send(Msg::Checkpoints {
                        generation,
                        first: next,
                        states: batch,
                    });
                }
                let _ = tx.send(Msg::Done);
            });
        if spawned.is_ok() {
            self.worker = Some(rx);
        }
    }

    /// Checkpoints known (for tests and the busy indicator).
    pub fn checkpoints(&self) -> usize {
        self.checkpoints.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn nix() -> &'static SyntaxReference {
        detect(Some(Path::new("a.nix")), "")
    }

    fn colour_at(h: &Highlighter, rope: &Rope, l: usize, needle: &str) -> u32 {
        let text = line_text(rope, l);
        let at = text.find(needle).unwrap();
        let spans = h.get(l).expect("highlighted");
        spans.iter().find(|s| s.start <= at && at < s.end).unwrap().color
    }

    #[test]
    fn visible_lines_get_haiiro_colours() {
        let rope = Rope::from_str("# a comment\n{ x = \"str\"; }\n");
        let mut h = Highlighter::new(nix());
        h.prepare(&rope, 0..2);
        assert_eq!(colour_at(&h, &rope, 0, "comment"), syntax::palette::MUTED);
        assert_eq!(colour_at(&h, &rope, 1, "str"), syntax::palette::GOLD);
    }

    #[test]
    fn bold_and_italic_come_from_the_grammar() {
        let text = "plain **strong** *soft* ***both***\n# Title\n";
        let rope = Rope::from_str(text);
        let mut h = Highlighter::new(by_name("md").unwrap());
        h.prepare(&rope, 0..2);
        let cut_at = |l: usize, needle: &str| {
            let at = line_text(&rope, l).find(needle).unwrap();
            let spans = h.get(l).expect("highlighted");
            let span = spans.iter().find(|s| s.start <= at && at < s.end).unwrap();
            (span.bold, span.italic)
        };
        assert_eq!(cut_at(0, "plain"), (false, false));
        assert_eq!(cut_at(0, "strong"), (true, false));
        assert_eq!(cut_at(0, "soft"), (false, true));
        assert_eq!(cut_at(0, "both"), (true, true));
        assert_eq!(cut_at(1, "Title"), (true, false));
    }

    #[test]
    fn an_edit_rehighlights_from_its_line() {
        let mut text = String::new();
        for i in 0..200 {
            text.push_str(&format!("x{i} = \"v\";\n"));
        }
        let mut rope = Rope::from_str(&text);
        let mut h = Highlighter::new(nix());
        h.prepare(&rope, 150..180);
        assert!(h.checkpoints() >= 150 / CHUNK);
        assert_eq!(colour_at(&h, &rope, 160, "\"v\""), syntax::palette::GOLD);
        // Opening a comment on line 100 turns everything after it into the comment.
        let at = rope.line_to_char(100);
        rope.insert(at, "/*");
        h.edited(100);
        assert!(h.get(160).is_none());
        h.prepare(&rope, 150..180);
        let c = colour_at(&h, &rope, 160, "x160");
        assert_eq!(c, syntax::palette::MUTED, "x160 is inside the comment now");
    }

    #[test]
    fn far_lines_draw_plain_until_the_worker_catches_up() {
        let mut text = String::new();
        for i in 0..(SYNC_LINES * 4) {
            text.push_str(&format!("x{i} = \"v\"; # c\n"));
        }
        let rope = Rope::from_str(&text);
        let mut h = Highlighter::new(nix());
        let far = SYNC_LINES * 3..SYNC_LINES * 3 + 40;
        h.prepare(&rope, far.clone());
        assert!(h.get(far.start).is_none(), "not on the UI thread");
        assert!(h.busy());
        let until = Instant::now() + Duration::from_secs(60);
        while h.poll() {
            assert!(Instant::now() < until, "worker took too long");
            std::thread::sleep(Duration::from_millis(5));
        }
        h.prepare(&rope, far.clone());
        assert_eq!(colour_at(&h, &rope, far.start, "# c"), syntax::palette::MUTED);
    }

    #[test]
    fn an_edit_cancels_the_worker() {
        let text = "a = 1;\n".repeat(SYNC_LINES * 4);
        let rope = Rope::from_str(&text);
        let mut h = Highlighter::new(nix());
        h.prepare(&rope, SYNC_LINES * 3..SYNC_LINES * 3 + 10);
        assert!(h.busy());
        h.edited(5);
        assert!(!h.busy());
        assert!(h.checkpoints() <= 1);
    }

    #[test]
    fn long_lines_stay_plain() {
        let long = format!("x = \"{}\";\n", "a".repeat(LONG_LINE + 10));
        let rope = Rope::from_str(&format!("{long}y = 1;\n"));
        let mut h = Highlighter::new(nix());
        h.prepare(&rope, 0..2);
        assert!(h.get(0).is_none());
        assert!(h.get(1).is_some());
    }

    #[test]
    fn plain_text_is_not_highlighted() {
        let rope = Rope::from_str("hello\n");
        let mut h = Highlighter::new(detect(Some(Path::new("notes")), "hello"));
        h.prepare(&rope, 0..1);
        assert!(h.get(0).is_none());
        assert_eq!(h.short_name(), "text");
    }
}
