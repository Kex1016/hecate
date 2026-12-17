//! `hecate-satchel --portal`: Satchel as the portal's file chooser (F3, plan part 8). Crossroads
//! starts it for each `OpenFile`, `SaveFile` and `SaveFiles` call, writes the question ([`Ask`])
//! on its stdin, and reads one answer line from its stdout. The contract is written out in
//! `crates/hecate-crossroads/src/file_chooser/mod.rs`; the types here mirror it.
//!
//! It is the same browser with a row at the bottom (ChooserOpen, ChooserSave, ChooserFolder
//! boards): the app's filters as a segmented choice, its own choices as switches and selects,
//! a name field when saving, and the accept button. The left column lists places instead of
//! the parent folder. Every Satchel key works; the chooser adds:
//!
//! | Key | What it does |
//! | --- | --- |
//! | Enter | choose: the selection, else the file under the cursor (a folder under it opens); save; in folder mode the folder under the cursor, else the one you are in |
//! | Ctrl+Enter | folder mode: the folder you are in |
//! | Esc | cancel, once nothing else is left to escape (visual, selection, find, filter, search) |
//! | Tab | saving: between the name field and the list |
//! | Alt+f / Alt+Shift+f | next / previous filter |
//! | Alt+1 to Alt+9 | the app's choices: flip a switch, step a select |
//!
//! A save over a file asks in the prompt line first. The window is parented to the app's
//! (xdg-foreign, [`parent`]) and Crossroads tints its border gold.

pub mod arm;
pub mod filter;
pub mod parent;
pub mod places;
pub mod update;
pub mod view;

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use hecate_satchel::core::open::uri::{path_to_uri, uri_to_path};

use crate::ui::prompt::Line;

pub use filter::Filters;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Open,
    Save,
    SaveFiles,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// `glob` or `mime`.
    pub kind: String,
    pub pattern: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterSpec {
    pub name: String,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChoiceOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChoiceSpec {
    pub id: String,
    pub label: String,
    /// Empty: a switch, `"true"` or `"false"`.
    pub options: Vec<ChoiceOption>,
    pub value: String,
}

impl ChoiceSpec {
    pub fn is_switch(&self) -> bool {
        self.options.is_empty()
    }
}

/// The question, as Crossroads writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ask {
    pub version: u32,
    pub kind: Kind,
    pub app_id: String,
    pub app_name: String,
    pub parent_window: String,
    pub title: String,
    pub accept_label: String,
    pub modal: bool,
    pub multiple: bool,
    pub directory: bool,
    pub filters: Vec<FilterSpec>,
    pub current_filter: Option<usize>,
    pub choices: Vec<ChoiceSpec>,
    pub folder: String,
    pub name: String,
    pub file: String,
    pub files: Vec<String>,
}

impl Ask {
    /// Read from stdin (one JSON object).
    pub fn read(input: impl std::io::Read) -> Result<Ask, String> {
        use std::io::Read;
        let mut text = String::new();
        input
            .take(4 << 20)
            .read_to_string(&mut text)
            .map_err(|e| format!("reading the question: {e}"))?;
        serde_json::from_str(text.trim()).map_err(|e| format!("the question: {e}"))
    }

    /// Picks folders, not files (folder mode, and SaveFiles).
    pub fn folders(&self) -> bool {
        self.directory || self.kind == Kind::SaveFiles
    }

    /// The xdg-foreign v2 handle of the app's window, when it is a Wayland one.
    pub fn wayland_parent(&self) -> Option<&str> {
        self.parent_window
            .strip_prefix("wayland:")
            .filter(|h| !h.is_empty())
    }

    /// Who asked, for the title and the row: the app's name, else "an app".
    pub fn who(&self) -> String {
        if self.app_name.is_empty() {
            "an app".into()
        } else {
            self.app_name.to_lowercase()
        }
    }

    pub fn verb(&self) -> &'static str {
        match (self.kind, self.directory) {
            (Kind::Open, false) => "open",
            (Kind::Open, true) => "a folder",
            (Kind::Save, _) => "save",
            (Kind::SaveFiles, _) => "save files",
        }
    }

    /// The window's title (the board's "satchel: open for discord").
    pub fn window_title(&self) -> String {
        match (self.kind, self.directory) {
            (Kind::Open, true) => format!("satchel: a folder for {}", self.who()),
            (Kind::Save, _) => format!("satchel: save from {}", self.who()),
            _ => format!("satchel: {} for {}", self.verb(), self.who()),
        }
    }

    /// Where to start, when Crossroads said.
    pub fn start_folder(&self) -> Option<PathBuf> {
        uri_to_path(&self.folder).filter(|p| p.is_dir())
    }
}

/// The answer line.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub response: u32,
    pub uris: Vec<String>,
    pub choices: Vec<(String, String)>,
    pub current_filter: Option<usize>,
    pub folder: String,
}

/// Which part of the window takes typing while saving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Name,
    List,
}

/// The chooser's own state, beside the browser's.
pub struct Chooser {
    pub ask: Ask,
    pub filters: std::sync::Arc<Filters>,
    /// Index into the filters, or `None` for none.
    pub filter: Option<usize>,
    /// The choices' values, in `ask.choices` order.
    pub values: Vec<String>,
    /// Saving: the name.
    pub name: Line,
    /// The stem is still the offered one, shown selected: the first letter typed replaces it.
    pub name_fresh: bool,
    pub focus: Focus,
    pub places: Vec<places::Place>,
    /// The app's window as our parent; dropped before the window closes.
    pub parent: Option<parent::Parent>,
    /// Answered already (the window is on its way out).
    pub done: bool,
    /// No answer until the person can have seen the chooser.
    pub arm: arm::Arm,
    /// While a key is handled: whether that key may answer (`None`: a click).
    pub key_may_answer: Option<bool>,
}

impl Chooser {
    pub fn new(ask: Ask, places: Vec<places::Place>) -> Chooser {
        let filters = std::sync::Arc::new(Filters::compile(&ask.filters));
        let filter = match ask.current_filter {
            Some(i) if i < ask.filters.len() => Some(i),
            _ if ask.filters.is_empty() => None,
            _ => Some(0),
        };
        let values = ask.choices.iter().map(|c| c.value.clone()).collect();
        let name = ask.name.replace('/', "_");
        let mut line = Line::new(name);
        line.place(hecate_satchel::core::keys::RenameCursor::BeforeExt);
        let focus = if ask.kind == Kind::Save {
            Focus::Name
        } else {
            Focus::List
        };
        Chooser {
            name_fresh: !line.text.is_empty(),
            name: line,
            ask,
            filters,
            filter,
            values,
            focus,
            places,
            parent: None,
            done: false,
            arm: arm::Arm::default(),
            key_may_answer: None,
        }
    }

    /// The choices as the answer gives them.
    pub fn choice_pairs(&self) -> Vec<(String, String)> {
        self.ask
            .choices
            .iter()
            .zip(&self.values)
            .map(|(c, v)| (c.id.clone(), v.clone()))
            .collect()
    }

    /// Flip a switch or step a select (`back`: the other way).
    pub fn step_choice(&mut self, i: usize, back: bool) {
        let (Some(c), Some(v)) = (self.ask.choices.get(i), self.values.get_mut(i)) else {
            return;
        };
        if c.is_switch() {
            *v = if v == "true" { "false" } else { "true" }.into();
            return;
        }
        let n = c.options.len();
        let at = c.options.iter().position(|o| o.id == *v).unwrap_or(0);
        let next = if back { (at + n - 1) % n } else { (at + 1) % n };
        *v = c.options[next].id.clone();
    }

    pub fn set_choice(&mut self, i: usize, value: String) {
        if let Some(v) = self.values.get_mut(i) {
            *v = value;
        }
    }

    /// Change the filter; saving, the name's extension follows it (`plan.pdf` → `plan.svg`
    /// when the new filter is `*.svg`).
    pub fn set_filter(&mut self, i: usize) {
        if i >= self.ask.filters.len() || self.filter == Some(i) {
            return;
        }
        self.filter = Some(i);
        if self.ask.kind == Kind::Save
            && let Some(ext) = self.filters.extension(i)
        {
            let renamed = with_extension(&self.name.text, &ext);
            if renamed != self.name.text {
                let fresh = self.name_fresh;
                self.name.set(renamed);
                self.name
                    .place(hecate_satchel::core::keys::RenameCursor::BeforeExt);
                self.name_fresh = fresh;
            }
        }
    }

    pub fn step_filter(&mut self, back: bool) {
        let n = self.ask.filters.len();
        if n == 0 {
            return;
        }
        let at = self.filter.unwrap_or(0);
        self.set_filter(if back { (at + n - 1) % n } else { (at + 1) % n });
    }

    /// The answer for a choice made: `uris` are the files or folders, `folder` where the
    /// person was.
    pub fn answer(&self, uris: Vec<String>, folder: &Path) -> Answer {
        Answer {
            response: 0,
            uris,
            choices: self.choice_pairs(),
            current_filter: self.filter,
            folder: path_to_uri(folder),
        }
    }
}

/// `name` with its last extension replaced by `ext` (no dot), or `ext` added when it has
/// none. A dot file's leading dot isn't an extension.
pub fn with_extension(name: &str, ext: &str) -> String {
    if name.is_empty() {
        return name.to_owned();
    }
    let stem = match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    };
    format!("{stem}.{ext}")
}

/// Print the answer line on stdout (Crossroads reads it), once.
pub fn send(answer: &Answer) {
    let mut out = std::io::stdout().lock();
    let line = serde_json::to_string(answer).unwrap_or_else(|_| r#"{"response":2}"#.into());
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// The answer for a cancel (1) or a failure (2).
pub fn refusal(response: u32) -> Answer {
    Answer {
        response,
        ..Answer::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(json: &str) -> Ask {
        Ask::read(json.as_bytes()).unwrap()
    }

    #[test]
    fn reads_crossroads_question() {
        let a = ask(
            r#"{"version":1,"kind":"save","app_id":"app.zen","app_name":"Zen","parent_window":"wayland:abc",
            "title":"Save","accept_label":"","modal":true,"multiple":false,"directory":false,
            "filters":[{"name":"PDF","rules":[{"kind":"glob","pattern":"*.pdf"}]},{"name":"All","rules":[{"kind":"glob","pattern":"*"}]}],
            "current_filter":0,"choices":[{"id":"ro","label":"Read only","options":[],"value":"false"},
            {"id":"enc","label":"Encoding","options":[{"id":"a","label":"A"},{"id":"b","label":"B"}],"value":"b"}],
            "folder":"file:///tmp","name":"plan.pdf","file":"","files":[]}"#,
        );
        assert_eq!(a.kind, Kind::Save);
        assert_eq!(a.wayland_parent(), Some("abc"));
        assert_eq!(a.window_title(), "satchel: save from zen");
        let mut c = Chooser::new(a, Vec::new());
        assert_eq!(c.focus, Focus::Name);
        assert_eq!(c.name.text, "plan.pdf");
        assert_eq!(c.name.cursor, 4, "the cursor before the extension");
        assert!(c.name_fresh);
        c.step_choice(0, false);
        c.step_choice(1, false);
        assert_eq!(
            c.choice_pairs(),
            [
                ("ro".to_string(), "true".to_string()),
                ("enc".to_string(), "a".to_string())
            ]
        );
        c.step_choice(1, true);
        assert_eq!(c.values[1], "b");
        // The "All" filter has no extension of its own: the name stays.
        c.set_filter(1);
        assert_eq!(c.name.text, "plan.pdf");
        assert_eq!(c.filter, Some(1));
        c.step_filter(false);
        assert_eq!(c.filter, Some(0));
        // Unknown fields and missing ones are fine.
        let a = ask(r#"{"kind":"open","directory":true,"something_new":1}"#);
        assert!(a.folders());
        assert_eq!(a.window_title(), "satchel: a folder for an app");
        assert!(Ask::read(&b"not json"[..]).is_err());
    }

    #[test]
    fn extensions_follow_the_filter() {
        assert_eq!(with_extension("plan.pdf", "svg"), "plan.svg");
        assert_eq!(with_extension("plan", "svg"), "plan.svg");
        assert_eq!(with_extension(".bashrc", "txt"), ".bashrc.txt");
        assert_eq!(with_extension("a.tar.gz", "zip"), "a.tar.zip");
        assert_eq!(with_extension("", "zip"), "");
    }

    #[test]
    fn answers() {
        let c = Chooser::new(ask(r#"{"kind":"open"}"#), Vec::new());
        let a = c.answer(vec!["file:///a".into()], Path::new("/tmp/x y"));
        assert_eq!(a.folder, "file:///tmp/x%20y");
        assert_eq!(a.current_filter, None);
        let line = serde_json::to_string(&a).unwrap();
        assert!(line.contains(r#""response":0"#), "{line}");
        assert_eq!(refusal(1).response, 1);
    }
}
