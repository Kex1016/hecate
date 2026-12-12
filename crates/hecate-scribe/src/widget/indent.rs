//! How a file indents: from `.editorconfig` when one applies, else guessed from the text, else
//! four spaces. The status line says which ("4 spaces from .editorconfig").

use std::path::Path;

use ec4rs::property::{IndentSize, IndentStyle, TabWidth};

use super::document::Document;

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

    /// Works out the indent for a document.
    pub fn for_document(doc: &Document) -> Indent {
        if let Some(path) = doc.path()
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
    let mut props = ec4rs::properties_of(&path).ok()?;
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
}
