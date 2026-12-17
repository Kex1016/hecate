//! How a file indents: from `.editorconfig` when one applies, else guessed from the text, else
//! four spaces. The status line says which ("4 spaces from .editorconfig").
//!
//! `.editorconfig` files are read here, not by ec4rs's own walk: that one `File::open`s each
//! candidate, follows symlinks and reads without a limit, so a FIFO named `.editorconfig` hangs
//! the caller and a link to `/dev/zero` aborts it. Here a candidate must be a regular file (not
//! a symlink) of at most [`MAX_EDITORCONFIG`] bytes, opened without blocking, and previews don't
//! look for one at all.

use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use ec4rs::property::{IndentSize, IndentStyle, TabWidth};
use ec4rs::{ConfigParser, Properties, PropertiesSource};

use super::document::{Document, ReadOnly};

/// The largest `.editorconfig` read; a bigger one is skipped.
pub const MAX_EDITORCONFIG: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    EditorConfig,
    Detected,
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indent {
    pub tabs: bool,
    /// Columns one indent level takes.
    pub width: usize,
    /// Columns a tab character covers.
    pub tab_width: usize,
    pub source: Source,
}

impl Default for Indent {
    fn default() -> Self {
        Indent {
            tabs: false,
            width: 4,
            tab_width: 4,
            source: Source::Default,
        }
    }
}

impl Indent {
    /// The text one indent level inserts.
    pub fn unit(&self) -> String {
        if self.tabs {
            "\t".into()
        } else {
            " ".repeat(self.width)
        }
    }

    /// "4 spaces from .editorconfig", "tabs", "2 spaces (guessed)".
    pub fn describe(&self) -> String {
        let what = if self.tabs {
            "tabs".to_string()
        } else {
            format!("{} spaces", self.width)
        };
        match self.source {
            Source::EditorConfig => format!("{what} from .editorconfig"),
            Source::Detected => format!("{what} (guessed)"),
            Source::Default => what,
        }
    }

    /// Works out the indent for a document. A preview never reads `.editorconfig`: indent
    /// means nothing when nothing can be typed.
    pub fn for_document(doc: &Document) -> Indent {
        let preview = matches!(
            doc.read_only(),
            Some(ReadOnly::Preview | ReadOnly::Truncated { .. })
        );
        if !preview
            && let Some(path) = doc.path()
            && let Some(i) = from_editorconfig(path)
        {
            return i;
        }
        detect(doc).unwrap_or_default()
    }
}

/// The `.editorconfig` files above `path` (reading them only).
pub fn from_editorconfig(path: &Path) -> Option<Indent> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut props = editorconfig_properties(&path);
    props.use_fallbacks();
    let style = props.get::<IndentStyle>().ok();
    let size = props.get::<IndentSize>().ok();
    let tab = props.get::<TabWidth>().ok();
    if style.is_none() && size.is_none() && tab.is_none() {
        return None;
    }
    let tab_width = match tab {
        Some(TabWidth::Value(n)) if n > 0 => n,
        _ => match size {
            Some(IndentSize::Value(n)) if n > 0 => n,
            _ => 4,
        },
    };
    let width = match size {
        Some(IndentSize::Value(n)) if n > 0 => n,
        _ => tab_width,
    };
    Some(Indent {
        tabs: style == Some(IndentStyle::Tabs),
        width,
        tab_width,
        source: Source::EditorConfig,
    })
}

/// What the `.editorconfig` files above `path` (absolute) say about it, nearest last, stopping
/// at `root = true`. A candidate that can't be read safely or doesn't parse is skipped.
fn editorconfig_properties(path: &Path) -> Properties {
    let mut found: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let mut at = path;
    while let Some(dir) = at.parent() {
        let file = dir.join(".editorconfig");
        if let Some(bytes) = read_editorconfig(&file)
            && let Ok(parser) = ConfigParser::new_buffered(bytes.as_slice())
        {
            let root = parser.is_root;
            found.push((dir.to_path_buf(), bytes));
            if root {
                break;
            }
        }
        at = dir;
    }
    let mut props = Properties::new();
    for (dir, bytes) in found.iter().rev() {
        let Ok(mut parser) = ConfigParser::new_buffered(bytes.as_slice()) else {
            continue;
        };
        let rel = path.strip_prefix(dir).unwrap_or(path);
        let mut these = props.clone();
        if (&mut parser).apply_to(&mut these, rel).is_ok() {
            props = these;
        }
    }
    props
}

/// Reads one `.editorconfig` candidate if it is a regular file, not a symlink, of at most
/// [`MAX_EDITORCONFIG`] bytes. Opening never blocks (FIFOs, devices) and nothing is followed.
pub fn read_editorconfig(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_EDITORCONFIG {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_EDITORCONFIG + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_EDITORCONFIG).then_some(bytes)
}

/// Guesses from the first lines that are indented: tabs if most are, else the smallest common
/// step of the space indents (2, 4 or 8).
pub fn detect(doc: &Document) -> Option<Indent> {
    let (mut tabs, mut spaces) = (0usize, 0usize);
    let mut widths = [0usize; 9];
    let mut prev = 0usize;
    for l in 0..doc.lines().min(2000) {
        let text = doc.line_text(l);
        if text.trim().is_empty() {
            continue;
        }
        if text.starts_with('\t') {
            tabs += 1;
            continue;
        }
        let n = text.chars().take_while(|c| *c == ' ').count();
        if n > 0 {
            spaces += 1;
        }
        let step = n.abs_diff(prev);
        if (1..=8).contains(&step) {
            widths[step] += 1;
        }
        prev = n;
    }
    if tabs == 0 && spaces == 0 {
        return None;
    }
    if tabs > spaces {
        return Some(Indent {
            tabs: true,
            source: Source::Detected,
            ..Indent::default()
        });
    }
    let width = [2, 4, 8, 3]
        .into_iter()
        .max_by_key(|&w| (widths[w], w == 4))
        .filter(|&w| widths[w] > 0)
        .unwrap_or(4);
    Some(Indent {
        tabs: false,
        width,
        tab_width: 4,
        source: Source::Detected,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_from_the_text() {
        let two = Document::from_text("a:\n  b:\n    c: 1\n  d: 2\n");
        assert_eq!(detect(&two).unwrap().width, 2);
        let tabs = Document::from_text("fn x() {\n\tlet a;\n\tif a {\n\t\tb\n\t}\n}\n");
        assert!(detect(&tabs).unwrap().tabs);
        assert!(detect(&Document::from_text("flat\ntext\n")).is_none());
    }

    #[test]
    fn editorconfig_wins() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".editorconfig"),
            "root = true\n[*]\nindent_style = space\nindent_size = 4\n[*.nix]\nindent_size = 2\n",
        )
        .unwrap();
        let toml = from_editorconfig(&dir.path().join("a.toml")).unwrap();
        assert_eq!((toml.tabs, toml.width), (false, 4));
        assert_eq!(toml.describe(), "4 spaces from .editorconfig");
        assert_eq!(from_editorconfig(&dir.path().join("a.nix")).unwrap().width, 2);
    }

    /// Runs `f` on a thread and fails the test if it doesn't return within 5 s (a FIFO
    /// `.editorconfig` used to block forever).
    fn within_5s<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("reading .editorconfig blocked")
    }

    fn mkfifo(path: &Path) {
        let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }

    #[test]
    fn hostile_editorconfigs_are_skipped() {
        let top = tempfile::tempdir().unwrap();
        std::fs::write(
            top.path().join(".editorconfig"),
            "root = true\n[*]\nindent_style = space\nindent_size = 3\n",
        )
        .unwrap();
        // Each hostile candidate sits between the file and a good root file, which still applies.
        let fifo = top.path().join("fifo");
        std::fs::create_dir(&fifo).unwrap();
        mkfifo(&fifo.join(".editorconfig"));
        let zero = top.path().join("zero");
        std::fs::create_dir(&zero).unwrap();
        std::os::unix::fs::symlink("/dev/zero", zero.join(".editorconfig")).unwrap();
        let null = top.path().join("null");
        std::fs::create_dir(&null).unwrap();
        std::os::unix::fs::symlink("/dev/null", null.join(".editorconfig")).unwrap();
        let big = top.path().join("big");
        std::fs::create_dir(&big).unwrap();
        let mut huge = b"[*]\nindent_size = 8\n".to_vec();
        huge.resize(MAX_EDITORCONFIG as usize + 1, b'\n');
        std::fs::write(big.join(".editorconfig"), huge).unwrap();
        let folder = top.path().join("folder");
        std::fs::create_dir_all(folder.join(".editorconfig")).unwrap();
        let linked = top.path().join("linked");
        std::fs::create_dir(&linked).unwrap();
        std::fs::write(top.path().join("real"), "[*]\nindent_size = 8\n").unwrap();
        std::os::unix::fs::symlink(top.path().join("real"), linked.join(".editorconfig")).unwrap();

        for dir in [&fifo, &zero, &null, &big, &folder, &linked] {
            assert_eq!(read_editorconfig(&dir.join(".editorconfig")), None, "{dir:?}");
            let file = dir.join("a.txt");
            let i = within_5s(move || from_editorconfig(&file)).unwrap();
            assert_eq!((i.width, i.source), (3, Source::EditorConfig), "{dir:?}");
        }
    }

    #[test]
    fn previews_never_read_editorconfig() {
        let dir = tempfile::tempdir().unwrap();
        mkfifo(&dir.path().join(".editorconfig"));
        let file = dir.path().join("a.rs");
        std::fs::write(&file, "fn a() {\n  b();\n}\n").unwrap();
        let (preview, edit) = within_5s(move || {
            let keys = crate::widget::Keys::defaults();
            let p = crate::widget::Editor::preview(&file).unwrap();
            let e = crate::widget::Editor::open(&file, keys).unwrap();
            (p.status().indent, e.status().indent)
        });
        assert_eq!(preview, "2 spaces (guessed)");
        assert_eq!(edit, "2 spaces (guessed)");
    }

    #[test]
    fn nearer_editorconfigs_win_until_root() {
        let top = tempfile::tempdir().unwrap();
        let sub = top.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(
            top.path().join(".editorconfig"),
            "root = true\n[*]\nindent_style = tab\nindent_size = 8\n[sub/*.md]\nindent_size = 5\n",
        )
        .unwrap();
        std::fs::write(sub.join(".editorconfig"), "[*.md]\nindent_style = space\n").unwrap();
        let i = from_editorconfig(&sub.join("a.md")).unwrap();
        assert_eq!((i.tabs, i.width), (false, 5));
        let i = from_editorconfig(&sub.join("a.txt")).unwrap();
        assert_eq!((i.tabs, i.width), (true, 8));
    }
}
