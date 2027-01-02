//! What the frontend's options become: the question Satchel reads on its stdin (the contract
//! is in [`super`]'s module docs).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zbus::zvariant::OwnedValue;

use super::uri;

/// A filter as the portal spells it: a name and rules, `0` a glob and `1` a MIME type.
pub type Filter = (String, Vec<(u32, String)>);

/// A choice as the portal spells it: id, label, options (id, label), the initial value.
pub type Choice = crate::access::Choice;

/// Which of the three calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Open,
    Save,
    SaveFiles,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// `glob` or `mime`.
    pub kind: String,
    pub pattern: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterSpec {
    pub name: String,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceSpec {
    pub id: String,
    pub label: String,
    /// Empty: a switch whose value is `"true"` or `"false"`.
    pub options: Vec<ChoiceOption>,
    pub value: String,
}

/// The question for `hecate-satchel --portal`, one JSON object on its stdin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub version: u32,
    pub kind: Kind,
    pub app_id: String,
    pub app_name: String,
    /// `wayland:<xdg-foreign handle>`, `x11:<xid>` or empty.
    pub parent_window: String,
    pub title: String,
    /// The accept button's words, mnemonic underscores taken out; empty for Satchel's own.
    pub accept_label: String,
    pub modal: bool,
    pub multiple: bool,
    pub directory: bool,
    pub filters: Vec<FilterSpec>,
    /// Index into `filters`.
    pub current_filter: Option<usize>,
    pub choices: Vec<ChoiceSpec>,
    /// Where to start, a `file://` URI; empty for Satchel's own choice (home).
    pub folder: String,
    /// Save: the name to offer.
    pub name: String,
    /// Save: the file being saved again, a `file://` URI, or empty.
    pub file: String,
    /// SaveFiles: the names that will be written into the chosen folder.
    pub files: Vec<String>,
}

pub const VERSION: u32 = 1;

fn get<T: TryFrom<OwnedValue>>(options: &HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    options.get(key).and_then(|v| T::try_from(v.clone()).ok())
}

/// `_Open` → `Open`, `Save __as` → `Save _as` (GTK's mnemonic marks; a doubled one is a real
/// underscore).
pub fn strip_mnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if chars.peek() == Some(&'_') {
                chars.next();
                out.push('_');
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Longest text of the asking app on screen, in characters.
const LONGEST: usize = 200;

/// The asking app's words for the screen: one line, nothing that turns the text around, cut
/// when it is longer than any real one.
fn words(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LONGEST)
        .collect();
    text.trim().to_owned()
}

pub fn filter_spec((name, rules): &Filter) -> FilterSpec {
    FilterSpec {
        name: words(name),
        rules: rules
            .iter()
            .filter(|(_, p)| !p.is_empty())
            .map(|(k, p)| Rule {
                kind: if *k == 1 { "mime" } else { "glob" }.into(),
                pattern: p.clone(),
            })
            .collect(),
    }
}

/// The filters and which one is on. A `current_filter` that isn't in the list is added to
/// it (GTK's backend does the same), so the app gets back exactly what it offered.
pub fn filters(options: &HashMap<String, OwnedValue>) -> (Vec<Filter>, Option<usize>) {
    let mut list: Vec<Filter> = get::<Vec<Filter>>(options, "filters")
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, rules)| !rules.is_empty())
        .collect();
    let current = get::<Filter>(options, "current_filter").filter(|(_, r)| !r.is_empty());
    let index = match current {
        Some(c) => match list.iter().position(|f| *f == c) {
            Some(i) => Some(i),
            None => {
                list.push(c);
                Some(list.len() - 1)
            }
        },
        None if list.is_empty() => None,
        None => Some(0),
    };
    (list, index)
}

pub fn choices(options: &HashMap<String, OwnedValue>) -> Vec<Choice> {
    get::<Vec<Choice>>(options, "choices").unwrap_or_default()
}

fn choice_spec((id, label, opts, initial): &Choice) -> ChoiceSpec {
    let value = if opts.is_empty() {
        if initial == "true" { "true" } else { "false" }.to_owned()
    } else if opts.iter().any(|(o, _)| o == initial) {
        initial.clone()
    } else {
        opts.first().map(|(o, _)| o.clone()).unwrap_or_default()
    };
    ChoiceSpec {
        id: id.clone(),
        label: words(label),
        options: opts
            .iter()
            .map(|(id, label)| ChoiceOption {
                id: id.clone(),
                label: words(label),
            })
            .collect(),
        value,
    }
}

/// Where to start: the file being saved again, the app's folder, the last folder this app
/// used, else Satchel's own (home).
pub fn start_folder(
    current_file: Option<&Path>,
    current_folder: Option<&Path>,
    last: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = current_file.and_then(Path::parent).filter(|d| d.is_dir()) {
        return Some(dir.to_path_buf());
    }
    if let Some(dir) = current_folder.filter(|d| d.is_dir()) {
        return Some(dir.to_path_buf());
    }
    last.filter(|d| d.is_dir())
}

/// Everything but the start folder, which the caller decides with [`start_folder`].
pub struct Parsed {
    pub ask: Ask,
    pub filters: Vec<Filter>,
    pub current_folder: Option<PathBuf>,
    pub current_file: Option<PathBuf>,
    /// SaveFiles: the names as bytes.
    pub files: Vec<Vec<u8>>,
}

pub fn parse(
    kind: Kind,
    app_id: &str,
    parent_window: &str,
    title: &str,
    options: &HashMap<String, OwnedValue>,
) -> Parsed {
    let (filters, current_filter) = match kind {
        Kind::SaveFiles => (Vec::new(), None),
        _ => self::filters(options),
    };
    let bytes = |k: &str| get::<Vec<u8>>(options, k).and_then(|b| uri::from_bytes(&b));
    let current_folder = bytes("current_folder");
    let current_file = match kind {
        Kind::Save => bytes("current_file"),
        _ => None,
    };
    let files: Vec<Vec<u8>> = match kind {
        Kind::SaveFiles => get::<Vec<Vec<u8>>>(options, "files")
            .unwrap_or_default()
            .into_iter()
            .map(|mut f| {
                while f.last() == Some(&0) {
                    f.pop();
                }
                f
            })
            .collect(),
        _ => Vec::new(),
    };
    let name = match kind {
        Kind::Save => get::<String>(options, "current_name")
            .filter(|n| !n.is_empty())
            .or_else(|| {
                current_file
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_default(),
        _ => String::new(),
    };
    let ask = Ask {
        version: VERSION,
        kind,
        app_id: app_id.to_owned(),
        app_name: crate::desktop::display_name(app_id),
        parent_window: parent_window.to_owned(),
        title: words(title),
        accept_label: words(&strip_mnemonic(
            &get::<String>(options, "accept_label").unwrap_or_default(),
        )),
        modal: get::<bool>(options, "modal").unwrap_or(true),
        multiple: kind == Kind::Open && get::<bool>(options, "multiple").unwrap_or(false),
        directory: kind == Kind::SaveFiles
            || (kind == Kind::Open && get::<bool>(options, "directory").unwrap_or(false)),
        filters: filters.iter().map(filter_spec).collect(),
        current_filter,
        choices: choices(options).iter().map(choice_spec).collect(),
        folder: String::new(),
        name,
        file: current_file
            .as_deref()
            .and_then(uri::from_path)
            .unwrap_or_default(),
        files: files
            .iter()
            .map(|f| String::from_utf8_lossy(f).into_owned())
            .collect(),
    };
    Parsed {
        ask,
        filters,
        current_folder,
        current_file,
        files,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    fn ov<'a>(v: impl Into<Value<'a>>) -> OwnedValue {
        OwnedValue::try_from(v.into()).unwrap()
    }

    #[test]
    fn the_words_of_the_asking_app_are_cleaned_and_cut() {
        let mut o = HashMap::new();
        o.insert("accept_label".to_string(), ov("\u{202e}_nepo\n"));
        let odd = || "x\u{2066}y".to_string();
        o.insert(
            "filters".to_string(),
            ov(vec![(odd(), vec![(0u32, "*".to_string())])]),
        );
        let choice: Choice = (odd(), odd(), vec![(odd(), odd())], odd());
        o.insert("choices".to_string(), ov(vec![choice]));
        let p = parse(Kind::Open, "", "", &"t\u{202e}".repeat(1000), &o);
        assert_eq!(p.ask.accept_label, "nepo");
        assert!(p.ask.title.starts_with("ttt") && p.ask.title.chars().count() <= 200);
        assert_eq!(p.ask.filters[0].name, "xy");
        let c = &p.ask.choices[0];
        assert_eq!((c.label.as_str(), c.options[0].label.as_str()), ("xy", "xy"));
        // what goes back to the app is what it sent
        assert_eq!((c.id.clone(), c.value.clone()), (odd(), odd()));
        assert_eq!(p.filters[0].0, odd());
    }

    #[test]
    fn mnemonics() {
        assert_eq!(strip_mnemonic("_Open"), "Open");
        assert_eq!(strip_mnemonic("Save __as"), "Save _as");
        assert_eq!(strip_mnemonic("plain"), "plain");
    }

    #[test]
    fn filters_and_current() {
        let images: Filter = (
            "Images".into(),
            vec![(0, "*.png".into()), (1, "image/jpeg".into())],
        );
        let all: Filter = ("All".into(), vec![(0, "*".into())]);
        let mut o = HashMap::new();
        o.insert("filters".to_string(), ov(vec![images.clone(), all.clone()]));
        assert_eq!(filters(&o), (vec![images.clone(), all.clone()], Some(0)));
        o.insert("current_filter".to_string(), ov(all.clone()));
        assert_eq!(filters(&o).1, Some(1));
        // Not in the list: added at the end, and on.
        let pdf: Filter = ("PDF".into(), vec![(1, "application/pdf".into())]);
        o.insert("current_filter".to_string(), ov(pdf.clone()));
        let (list, cur) = filters(&o);
        assert_eq!(list.last(), Some(&pdf));
        assert_eq!(cur, Some(2));
        // Only a current filter.
        let mut o = HashMap::new();
        o.insert("current_filter".to_string(), ov(pdf.clone()));
        assert_eq!(filters(&o), (vec![pdf], Some(0)));
        assert_eq!(filters(&HashMap::new()), (vec![], None));
        let spec = filter_spec(&images);
        assert_eq!(spec.rules[1].kind, "mime");
        assert_eq!(spec.rules[0].pattern, "*.png");
    }

    #[test]
    fn choices_take_a_valid_value() {
        let c: Vec<Choice> = vec![
            (
                "enc".into(),
                "Encoding".into(),
                vec![
                    ("utf8".into(), "UTF-8".into()),
                    ("latin1".into(), "Latin-1".into()),
                ],
                "latin1".into(),
            ),
            ("ro".into(), "Read only".into(), vec![], "true".into()),
            (
                "bad".into(),
                "Bad default".into(),
                vec![("a".into(), "A".into())],
                "zzz".into(),
            ),
            ("sw".into(), "Switch".into(), vec![], "".into()),
        ];
        let specs: Vec<ChoiceSpec> = c.iter().map(choice_spec).collect();
        assert_eq!(specs[0].value, "latin1");
        assert_eq!(specs[1].value, "true");
        assert_eq!(specs[2].value, "a");
        assert_eq!(specs[3].value, "false");
    }

    #[test]
    fn parse_each_kind() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plan.pdf");
        std::fs::write(&file, b"%PDF").unwrap();
        let mut path_bytes = file.as_os_str().as_encoded_bytes().to_vec();
        path_bytes.push(0);
        let mut o = HashMap::new();
        o.insert("current_file".to_string(), ov(path_bytes.clone()));
        o.insert("accept_label".to_string(), ov("_Save"));
        o.insert("multiple".to_string(), ov(true));
        let p = parse(Kind::Save, "app.zen", "wayland:abc", "Save As", &o);
        assert_eq!(p.ask.name, "plan.pdf");
        assert_eq!(p.ask.accept_label, "Save");
        assert!(!p.ask.multiple, "multiple is OpenFile's only");
        assert_eq!(p.current_file.as_deref(), Some(file.as_path()));
        assert_eq!(uri::to_path(&p.ask.file).unwrap(), file);
        assert_eq!(
            start_folder(p.current_file.as_deref(), None, None).as_deref(),
            Some(dir.path())
        );

        o.insert("current_name".to_string(), ov("other.pdf"));
        assert_eq!(parse(Kind::Save, "", "", "", &o).ask.name, "other.pdf");

        let mut o = HashMap::new();
        o.insert("directory".to_string(), ov(true));
        o.insert("multiple".to_string(), ov(true));
        let p = parse(Kind::Open, "", "", "Pick", &o);
        assert!(p.ask.directory && p.ask.multiple && p.ask.modal);

        let mut o = HashMap::new();
        o.insert(
            "files".to_string(),
            ov(vec![b"a.txt\0".to_vec(), b"b.txt\0".to_vec()]),
        );
        o.insert(
            "filters".to_string(),
            ov(vec![("x".to_string(), vec![(0u32, "*".to_string())])]),
        );
        let p = parse(Kind::SaveFiles, "", "", "", &o);
        assert!(p.ask.directory);
        assert!(p.ask.filters.is_empty());
        assert_eq!(p.files, vec![b"a.txt".to_vec(), b"b.txt".to_vec()]);
        assert_eq!(p.ask.files, ["a.txt", "b.txt"]);
    }

    #[test]
    fn start_folder_order() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        assert_eq!(start_folder(None, Some(&a), Some(b.clone())), Some(a.clone()));
        assert_eq!(start_folder(None, None, Some(b.clone())), Some(b.clone()));
        assert_eq!(
            start_folder(None, Some(&dir.path().join("gone")), Some(b.clone())),
            Some(b)
        );
        assert_eq!(start_folder(None, None, Some(dir.path().join("gone"))), None);
    }
}
