//! The to-do list (`Todo.qml`): `user/todo.json` in the QML shell's state directory, a JSON
//! array of `{ content, done }`. Both shells read and write the same file.

use std::path::PathBuf;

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
    std::fs::read_to_string(path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(list: &[Item]) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_string(list) {
        Ok(text) => {
            if let Err(e) = std::fs::write(&p, text) {
                tracing::warn!("todo: {}: {e}", p.display());
            }
        }
        Err(e) => tracing::warn!("todo: {e}"),
    }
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
}
