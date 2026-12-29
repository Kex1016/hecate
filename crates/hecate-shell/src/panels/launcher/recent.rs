//! The apps opened from the launcher last, newest first, by desktop-file id: what lies on the
//! table when it opens with nothing typed. Kept in `launcher-recent.json` in the shell's state
//! directory; only ids, never what was typed.

use std::path::{Path, PathBuf};

use super::apps::App;

/// Ids kept, so that uninstalled ones don't use up the places.
const KEPT: usize = 20;
/// Cards on the table.
pub const SHOWN: usize = 5;

pub fn path() -> PathBuf {
    crate::panels::quick::support::state_dir().join("launcher-recent.json")
}

pub fn load(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(path: &Path, ids: &[String]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.new");
    std::fs::write(&tmp, serde_json::to_string(ids)?)?;
    std::fs::rename(&tmp, path)
}

/// `id` was opened just now.
pub fn opened(ids: &mut Vec<String>, id: &str) {
    ids.retain(|i| i != id);
    ids.insert(0, id.to_owned());
    ids.truncate(KEPT);
}

/// The apps to show, as indices: the last ones opened, and until there are enough of those one of
/// each everyday kind, then whatever is installed.
pub fn shown(ids: &[String], apps: &[App]) -> Vec<usize> {
    const KINDS: [&str; 5] = [
        "WebBrowser",
        "TerminalEmulator",
        "FileManager",
        "TextEditor",
        "Audio",
    ];
    let last = ids.iter().filter_map(|id| apps.iter().position(|a| a.id == *id));
    let kinds = KINDS
        .iter()
        .filter_map(|k| apps.iter().position(|a| a.categories.iter().any(|c| c == k)));
    let mut out: Vec<usize> = Vec::new();
    for i in last.chain(kinds).chain(0..apps.len()) {
        if out.len() == SHOWN {
            break;
        }
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, kind: &str) -> App {
        App {
            id: id.into(),
            categories: vec![kind.into()],
            ..App::default()
        }
    }

    #[test]
    fn the_last_opened_come_first_then_the_everyday_kinds() {
        let apps = [
            app("a", ""),
            app("b", ""),
            app("files", "FileManager"),
            app("term", "TerminalEmulator"),
            app("web", "WebBrowser"),
            app("z", ""),
        ];
        let ids = ["z", "gone", "web"].map(String::from);
        assert_eq!(shown(&ids, &apps), [5, 4, 3, 2, 0]);
        assert_eq!(shown(&[], &apps[..2]), [0, 1]);
        assert!(shown(&ids, &[]).is_empty());
    }

    #[test]
    fn opening_moves_to_the_front_and_the_list_ends() {
        let mut ids: Vec<String> = (0..KEPT).map(|i| i.to_string()).collect();
        opened(&mut ids, "3");
        assert_eq!((ids[0].as_str(), ids.len()), ("3", KEPT));
        opened(&mut ids, "new");
        assert_eq!((ids[0].as_str(), ids.len()), ("new", KEPT));
        assert_eq!(ids.iter().filter(|i| *i == "3").count(), 1);
    }

    #[test]
    fn is_kept_in_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user/launcher-recent.json");
        assert_eq!(load(&path), Vec::<String>::new());
        save(&path, &["b".into(), "a".into()]).unwrap();
        assert_eq!(load(&path), ["b", "a"]);
        std::fs::write(&path, "{broken").unwrap();
        assert_eq!(load(&path), Vec::<String>::new());
    }
}
