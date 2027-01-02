//! The to-do list (`Todo.qml`): `user/todo.json` in the QML shell's state directory, a JSON
//! array of `{ content, done }`. Both shells read and write the same file.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub content: String,
    #[serde(default)]
    pub done: bool,
}

pub fn path() -> PathBuf {
    super::support::state_dir().join("todo.json")
}

pub fn load() -> Vec<Item> {
    read(&path()).unwrap_or_default()
}

/// What the file holds, without the entries that are no tasks. `None`: it is there, but can't be
/// read as a list.
fn read(path: &Path) -> Option<Vec<Item>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let list: Vec<serde_json::Value> = serde_json::from_str(&text).ok()?;
    Some(
        list.into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect(),
    )
}

pub fn save(list: &[Item]) {
    let p = path();
    if let Err(e) = write(&p, list) {
        tracing::warn!("todo: {}: {e}", p.display());
    }
}

/// A file that couldn't be read is moved aside first: what the panel holds is not what was in it.
fn write(path: &Path, list: &[Item]) -> std::io::Result<()> {
    if read(path).is_none() {
        let aside = (0..)
            .map(|n| path.with_extension(format!("json.unreadable{n}")))
            .find(|p| !p.exists())
            .unwrap_or_else(|| path.with_extension("json.unreadable"));
        std::fs::rename(path, &aside)?;
        tracing::warn!("todo: the list could not be read and is now {}", aside.display());
    }
    crate::panels::widgets::sources::write_file(path, &serde_json::to_string(list)?)
}

/// The tasks as the tab lists them: open ones first, each with its index in the file.
pub fn ordered(list: &[Item]) -> Vec<(usize, &Item)> {
    let mut v: Vec<(usize, &Item)> = list.iter().enumerate().collect();
    v.sort_by_key(|(_, t)| t.done);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(content: &str, done: bool) -> Item {
        Item {
            content: content.into(),
            done,
        }
    }

    #[test]
    fn open_tasks_come_first_and_keep_their_index() {
        let list = vec![
            item("a", true),
            item("b", false),
            item("c", true),
            item("d", false),
        ];
        let order: Vec<usize> = ordered(&list).iter().map(|(i, _)| *i).collect();
        assert_eq!(order, vec![1, 3, 0, 2]);
    }

    #[test]
    fn reads_what_the_qml_shell_wrote() {
        let list: Vec<Item> =
            serde_json::from_str(r#"[{"content":"x","done":false},{"content":"y","done":true}]"#).unwrap();
        assert_eq!(list, vec![item("x", false), item("y", true)]);
    }

    #[test]
    fn one_bad_entry_does_not_lose_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("todo.json");
        std::fs::write(
            &file,
            r#"[{"content":"a"},{"done":true},7,{"content":"b","done":true}]"#,
        )
        .unwrap();
        assert_eq!(read(&file), Some(vec![item("a", false), item("b", true)]));
    }

    #[test]
    fn a_list_that_cannot_be_read_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("todo.json");
        let cut = r#"[{"content":"a"},{"cont"#;
        for n in 0..2 {
            std::fs::write(&file, cut).unwrap();
            write(&file, &[item("new", false)]).unwrap();
            assert_eq!(read(&file), Some(vec![item("new", false)]));
            let aside = dir.path().join(format!("todo.json.unreadable{n}"));
            assert_eq!(std::fs::read_to_string(aside).unwrap(), cut);
        }
    }
}
