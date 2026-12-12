//! GTK's bookmarks (`~/.config/gtk-3.0/bookmarks`, also read by GTK 4): one `URI [title]` per
//! line.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GtkBookmark {
    pub uri: String,
    /// `None`: GTK shows the folder's name.
    pub title: Option<String>,
}

#[derive(Clone, Debug)]
pub struct GtkBookmarks {
    path: PathBuf,
    lines: Vec<String>,
    dirty: bool,
}

fn split(line: &str) -> Option<GtkBookmark> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    Some(match line.split_once(char::is_whitespace) {
        Some((uri, title)) => GtkBookmark {
            uri: uri.to_string(),
            title: Some(title.trim().to_string()).filter(|t| !t.is_empty()),
        },
        None => GtkBookmark {
            uri: line.to_string(),
            title: None,
        },
    })
}

impl GtkBookmarks {
    pub fn load(path: &Path) -> GtkBookmarks {
        let lines = std::fs::read_to_string(path)
            .map(|t| t.lines().map(str::to_string).collect())
            .unwrap_or_default();
        GtkBookmarks {
            path: path.to_path_buf(),
            lines,
            dirty: false,
        }
    }

    pub fn entries(&self) -> Vec<GtkBookmark> {
        self.lines.iter().filter_map(|l| split(l)).collect()
    }

    fn position(&self, uri: &str) -> Option<usize> {
        self.lines
            .iter()
            .position(|l| split(l).is_some_and(|b| b.uri == uri))
    }

    pub fn add(&mut self, uri: &str, title: Option<&str>) -> bool {
        if self.position(uri).is_some() {
            return false;
        }
        self.lines.push(match title {
            Some(t) => format!("{uri} {t}"),
            None => uri.to_string(),
        });
        self.dirty = true;
        true
    }

    pub fn remove(&mut self, uri: &str) -> bool {
        match self.position(uri) {
            Some(i) => {
                self.lines.remove(i);
                self.dirty = true;
                true
            }
            None => false,
        }
    }

    pub fn rename(&mut self, uri: &str, title: &str) -> bool {
        match self.position(uri) {
            Some(i) => {
                self.lines[i] = format!("{uri} {title}");
                self.dirty = true;
                true
            }
            None => false,
        }
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let mut text = self.lines.join("\n");
        if !text.is_empty() {
            text.push('\n');
        }
        crate::core::state::write_atomic(&self.path, text.as_bytes())?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_add_rename_remove() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("gtk-3.0/bookmarks");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            "file:///home/u/Docs\nfile:///srv/a%20b My Server  \n# note\n\n",
        )
        .unwrap();
        let mut g = GtkBookmarks::load(&p);
        let e = g.entries();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].title, None);
        assert_eq!(e[1].uri, "file:///srv/a%20b");
        assert_eq!(e[1].title.as_deref(), Some("My Server"));

        assert!(g.add("file:///x", Some("X")));
        assert!(!g.add("file:///x", Some("again")));
        assert!(g.rename("file:///home/u/Docs", "Documents"));
        assert!(g.remove("file:///srv/a%20b"));
        g.save().unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        // The comment survives, the blank line does too.
        assert_eq!(text, "file:///home/u/Docs Documents\n# note\n\nfile:///x X\n");
    }

    #[test]
    fn a_missing_file_is_empty_and_created_on_save() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("new/bookmarks");
        let mut g = GtkBookmarks::load(&p);
        assert!(g.entries().is_empty());
        g.save().unwrap();
        assert!(!p.exists(), "nothing to write");
        g.add("file:///a", None);
        g.save().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "file:///a\n");
    }
}
