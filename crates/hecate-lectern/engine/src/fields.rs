//! What a reader adds to a document: the fields of a form, filled in, and highlights. The file
//! itself is never written to. What was filled in lives in the reading processes, and
//! [`Document::save`](crate::Document::save) writes a copy.

use serde::{Deserialize, Serialize};

use crate::model::{MAX_SIDE, Rect, one_line};
use crate::proto::{MAX_OPTIONS, at_most};

/// The longest text a field takes, in characters.
pub const MAX_FIELD_TEXT: usize = 32_768;
/// The most highlights in a copy, the parts of one, and the longest note.
pub const MAX_MARKS: usize = 10_000;
pub const MAX_MARK_RECTS: usize = 2000;
pub const MAX_NOTE: usize = 32_768;
/// All highlights of a copy together, in bytes: a few thick novels of notes.
pub const MAX_ALL_MARKS: usize = 16 << 20;

/// A field of a form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// Its number on the page, for [`Document::fill`](crate::Document::fill).
    pub id: u32,
    pub rect: Rect,
    pub name: String,
    /// What the file calls it for people.
    pub label: Option<String>,
    pub kind: FieldKind,
    pub read_only: bool,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FieldKind {
    Text {
        value: String,
        lines: bool,
        /// Shown as dots.
        secret: bool,
        /// In characters.
        longest: Option<u32>,
    },
    Check {
        on: bool,
    },
    /// One of several with the same name, of which one is on.
    Radio {
        on: bool,
        /// What this one stands for.
        value: String,
    },
    /// A list that drops down. When `writable`, it takes other texts too.
    Choice {
        value: String,
        options: Choices,
        writable: bool,
    },
    List {
        options: Choices,
        #[serde(deserialize_with = "at_most::<_, _, MAX_OPTIONS>")]
        chosen: Vec<u32>,
        /// Takes more than one.
        many: bool,
    },
    /// Does what the file's scripts say, so nothing.
    Button,
    /// Signing isn't something Lectern does.
    Signature,
}

/// What a list has to choose from. One text and not a list of texts, because thousands of fields
/// with thousands of empty entries each would take a hundred times the memory they are sent in.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Choices(String);

impl Choices {
    /// Keeps the first [`MAX_OPTIONS`].
    pub fn new<S: AsRef<str>>(all: impl IntoIterator<Item = S>) -> Choices {
        let mut out = String::new();
        for one in all.into_iter().take(MAX_OPTIONS) {
            out += &one_line(one.as_ref(), 300);
            out.push('\n');
        }
        Choices(out)
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.lines().take(MAX_OPTIONS)
    }

    pub fn len(&self) -> usize {
        self.iter().count()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, index: u32) -> Option<&str> {
        self.iter().nth(index as usize)
    }
}

/// What to put into a field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fill {
    /// For [`FieldKind::Text`], and a [`FieldKind::Choice`] that is writable.
    Text(String),
    /// For [`FieldKind::Check`] and [`FieldKind::Radio`].
    On(bool),
    /// For [`FieldKind::Choice`] (exactly one) and [`FieldKind::List`].
    Chosen(Vec<u32>),
}

impl Field {
    /// What to call it: what the file does for people, or else its own name without the names of
    /// what it is in (`form[0].page1[0].town[0]`).
    pub fn title(&self) -> &str {
        if let Some(label) = self.label.as_deref().filter(|l| !l.trim().is_empty()) {
            return label;
        }
        let name = self.name.rsplit('.').next().unwrap_or_default();
        let name = name.strip_suffix("[0]").unwrap_or(name);
        if name.is_empty() { &self.name } else { name }
    }

    /// About how many bytes it takes.
    pub fn weight(&self) -> usize {
        let kind = match &self.kind {
            FieldKind::Text { value, .. } | FieldKind::Radio { value, .. } => value.len(),
            FieldKind::Choice { value, options, .. } => value.len() + options.0.len(),
            FieldKind::List { options, chosen, .. } => options.0.len() + 4 * chosen.len(),
            FieldKind::Check { .. } | FieldKind::Button | FieldKind::Signature => 0,
        };
        size_of::<Field>() + self.name.len() + self.label.as_ref().map_or(0, String::len) + kind
    }

    /// Whether it is something to fill in here.
    pub fn is_open(&self) -> bool {
        !self.read_only && !matches!(self.kind, FieldKind::Button | FieldKind::Signature)
    }

    /// Whether there is something in it.
    pub fn is_filled(&self) -> bool {
        match &self.kind {
            FieldKind::Text { value, .. } | FieldKind::Choice { value, .. } => !value.trim().is_empty(),
            FieldKind::Check { on } | FieldKind::Radio { on, .. } => *on,
            FieldKind::List { chosen, .. } => !chosen.is_empty(),
            FieldKind::Button | FieldKind::Signature => false,
        }
    }

    /// The names are shown in lists and the values in one line prompts; both come from the file.
    pub(crate) fn sane(self) -> Field {
        let kind = match self.kind {
            FieldKind::Text {
                value,
                lines,
                secret,
                longest,
            } => FieldKind::Text {
                value: field_text(&value, lines),
                lines,
                secret,
                longest: longest.filter(|l| *l > 0),
            },
            FieldKind::Radio { on, value } => FieldKind::Radio {
                on,
                value: one_line(&value, 300),
            },
            FieldKind::Choice {
                value,
                options: all,
                writable,
            } => FieldKind::Choice {
                value: field_text(&value, false),
                options: Choices::new(all.iter()),
                writable,
            },
            FieldKind::List {
                options: all,
                chosen,
                many,
            } => FieldKind::List {
                chosen: {
                    let count = all.len() as u32;
                    chosen.into_iter().filter(|c| *c < count).collect()
                },
                options: Choices::new(all.iter()),
                many,
            },
            kind => kind,
        };
        Field {
            rect: self.rect.sane(),
            name: one_line(&self.name, 300),
            label: self.label.map(|l| one_line(&l, 300)).filter(|l| !l.is_empty()),
            kind,
            ..self
        }
    }
}

/// The text as a field takes it: no control characters, and new lines only where there are lines.
fn field_text(text: &str, lines: bool) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter_map(|c| match c {
            '\n' if lines => Some('\n'),
            '\n' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .take(MAX_FIELD_TEXT)
        .collect()
}

impl Fill {
    pub(crate) fn sane(self) -> Fill {
        match self {
            Fill::Text(text) => Fill::Text(field_text(&text, true)),
            Fill::Chosen(mut chosen) => {
                chosen.truncate(MAX_OPTIONS);
                Fill::Chosen(chosen)
            }
            on => on,
        }
    }
}

/// A highlight to write into a copy, as an annotation that other viewers show too.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Highlight {
    pub page: u32,
    /// One for each line.
    pub rects: Vec<Rect>,
    pub colour: [u8; 3],
    pub note: String,
}

impl Highlight {
    /// About what it takes in a message, and in a copy.
    pub(crate) fn weight(&self) -> usize {
        64 + self.note.len() + self.rects.len() * size_of::<Rect>()
    }

    pub(crate) fn sane(mut self) -> Option<Highlight> {
        self.rects.truncate(MAX_MARK_RECTS);
        let inside = |r: &Rect| !r.is_empty() && r.left.abs() <= MAX_SIDE && r.top.abs() <= MAX_SIDE;
        self.rects = self.rects.into_iter().map(Rect::sane).filter(inside).collect();
        self.note = field_text(&self.note, true).chars().take(MAX_NOTE).collect();
        (!self.rects.is_empty()).then_some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_is_called_what_people_can_read() {
        let mut field = Field {
            id: 0,
            rect: Rect::new(0., 0., 1., 1.),
            name: "form[0].page1[0].town[0]".into(),
            label: None,
            kind: FieldKind::Button,
            read_only: false,
            required: false,
        };
        assert_eq!(field.title(), "town");
        field.name = "town.".into();
        assert_eq!(field.title(), "town.");
        field.label = Some("Where you live".into());
        assert_eq!(field.title(), "Where you live");
    }

    #[test]
    fn texts_from_the_file_keep_only_what_can_be_shown() {
        let field = Field {
            id: 1,
            rect: Rect::new(9.0, 9.0, 1.0, 1.0),
            name: "a\nb\u{202e}".into(),
            label: Some(" \u{0} ".into()),
            kind: FieldKind::List {
                options: Choices::new(["one\ttwo"]),
                chosen: vec![0, 7],
                many: true,
            },
            read_only: false,
            required: false,
        }
        .sane();
        assert_eq!(field.rect, Rect::new(1.0, 1.0, 9.0, 9.0));
        assert_eq!((field.name.as_str(), field.label), ("a b", None));
        let FieldKind::List { chosen, options, .. } = field.kind else {
            panic!()
        };
        assert_eq!(
            (chosen, options.get(0), options.get(1)),
            (vec![0], Some("one two"), None)
        );
        assert_eq!(field_text("a\r\nb\u{7}\tc", true), "a\nb c");
        assert_eq!(field_text("a\r\nb", false), "a b");
    }

    #[test]
    fn a_highlight_of_nothing_is_left_out() {
        let of = |rects| Highlight {
            page: 0,
            rects,
            colour: [0; 3],
            note: String::new(),
        };
        assert!(of(vec![]).sane().is_none());
        assert!(of(vec![Rect::new(f32::NAN, 0.0, 1.0, 1.0)]).sane().is_none());
        assert!(of(vec![Rect::new(1.0, 1.0, 2.0, 2.0)]).sane().is_some());
    }
}
