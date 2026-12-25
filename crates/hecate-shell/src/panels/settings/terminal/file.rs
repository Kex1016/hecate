//! Seance's two settings files as this page keeps them: every value as the word that stands for it
//! (`16`, `true`, `block`), and one key changed at a time without touching the rest of what you
//! wrote, comments included.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

type Words = BTreeMap<String, String>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Files {
    /// `~/.config/hecate-seance`. Empty until it was read.
    pub dir: PathBuf,
    /// `config.toml`: yours, and what this page writes.
    pub own: Words,
    /// `defaults.toml`: what the Nix config sets.
    pub nix: Words,
    /// `config.toml` itself comes from the Nix store, so nothing can be written.
    pub managed: bool,
}

impl Files {
    pub fn read(dir: PathBuf, store: &Path) -> Files {
        let own = dir.join("config.toml");
        Files {
            managed: own.canonicalize().is_ok_and(|p| p.starts_with(store)),
            own: words(&own),
            nix: words(&dir.join("defaults.toml")),
            dir,
        }
    }

    /// Writes `word` for `key`, or takes the key out. The file is read again first: Seance's own
    /// keys or an editor may have changed it since.
    pub fn set(&mut self, key: &str, word: Option<&str>) -> Result<(), String> {
        if self.managed || self.dir.as_os_str().is_empty() {
            return Err("your Nix config writes the file".into());
        }
        let path = self.dir.join("config.toml");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.to_string()),
        };
        let new = edited(&text, key, word)?;
        if new != text {
            write(&path, &new).map_err(|e| e.to_string())?;
        }
        self.own = of(&new);
        Ok(())
    }
}

fn words(path: &Path) -> Words {
    std::fs::read_to_string(path)
        .map(|text| of(&text))
        .unwrap_or_default()
}

fn of(text: &str) -> Words {
    let table = text.parse::<Table>().unwrap_or_default();
    let word = |v: Value| match v {
        Value::String(s) => Some(s),
        Value::Integer(n) => Some(n.to_string()),
        Value::Boolean(b) => Some(b.to_string()),
        _ => None,
    };
    table
        .into_iter()
        .filter_map(|(key, value)| Some((key, word(value)?)))
        .collect()
}

/// The value a word is written as.
fn value(word: &str) -> Value {
    if let Ok(n) = word.parse::<i64>() {
        Value::Integer(n)
    } else if let Ok(b) = word.parse::<bool>() {
        Value::Boolean(b)
    } else {
        Value::String(word.to_owned())
    }
}

/// `text` with `key` set to `word`, or without it: only the key's own line changes.
fn edited(text: &str, key: &str, word: Option<&str>) -> Result<String, String> {
    let mut wanted: Table = text
        .parse()
        .map_err(|_| "config.toml has a mistake in it, fix that first".to_owned())?;
    match word {
        Some(word) => wanted.insert(key.to_owned(), value(word)),
        None => wanted.remove(key),
    };

    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let top = lines
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    let at = lines[..top]
        .iter()
        .position(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == key));
    match (at, word) {
        (Some(at), Some(word)) => {
            let comment = lines[at].find('#').map(|c| lines[at].split_off(c));
            lines[at] = format!("{key} = {}", value(word));
            if let Some(comment) = comment {
                lines[at].push_str("  ");
                lines[at].push_str(&comment);
            }
        }
        (Some(at), None) => {
            lines.remove(at);
        }
        (None, Some(word)) => lines.insert(top, format!("{key} = {}", value(word))),
        (None, None) => {}
    }
    let mut new = lines.join("\n");
    if !new.is_empty() {
        new.push('\n');
    }
    // a key written in some other way (quoted, a value over several lines) is beyond a line's edit
    match new.parse::<Table>() {
        Ok(table) if table == wanted => Ok(new),
        _ => Ok(wanted.to_string()),
    }
}

/// Writes the file whole, through a link to it: Seance never sees half of one.
fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let new = path.with_extension(format!("toml.{}", std::process::id()));
    std::fs::write(&new, text)?;
    if let Ok(old) = std::fs::metadata(&path) {
        std::fs::set_permissions(&new, old.permissions())?;
    }
    std::fs::rename(&new, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HAND: &str = "# mine\ntext_size = 32  # for the big screen\n\ncursor = \"bar\"\n";

    #[test]
    fn a_change_leaves_the_rest_of_the_file_as_it_was() {
        assert_eq!(
            edited(HAND, "text_size", Some("48")).unwrap(),
            "# mine\ntext_size = 48  # for the big screen\n\ncursor = \"bar\"\n"
        );
        assert_eq!(
            edited(HAND, "pictures", Some("false")).unwrap(),
            format!("{HAND}pictures = false\n")
        );
        assert_eq!(
            edited(HAND, "cursor", None).unwrap(),
            "# mine\ntext_size = 32  # for the big screen\n\n"
        );
        assert_eq!(edited(HAND, "bell", None).unwrap(), HAND);
        assert_eq!(
            edited("", "bell", Some("nothing")).unwrap(),
            "bell = \"nothing\"\n"
        );
    }

    #[test]
    fn a_key_goes_before_a_table_and_odd_spellings_still_change() {
        assert_eq!(
            edited("[later]\nbell = 1\n", "bell", Some("mark")).unwrap(),
            "bell = \"mark\"\n[later]\nbell = 1\n"
        );
        for odd in ["\"bell\" = \"mark\"\n", "bell = \"\"\"\nmark\"\"\"\n"] {
            let new = edited(odd, "bell", Some("nothing")).unwrap();
            assert_eq!(of(&new)["bell"], "nothing", "{odd}");
        }
        assert!(edited("cursor = [", "bell", Some("mark")).is_err());
    }

    #[test]
    fn what_was_written_meanwhile_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Files::read(dir.path().join("hecate-seance"), Path::new("/nix/store"));
        files.set("bell", Some("nothing")).unwrap();
        let path = files.dir.join("config.toml");
        std::fs::write(&path, "cursor = \"bar\"\n").unwrap();
        files.set("text_size", Some("32")).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "cursor = \"bar\"\ntext_size = 32\n"
        );
        assert_eq!(files.own["cursor"], "bar");
        assert_eq!(std::fs::read_dir(&files.dir).unwrap().count(), 1);
    }

    #[test]
    fn a_file_from_the_store_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let store = root.join("store");
        let own = root.join("seance");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(store.join("c.toml"), "bell = \"sound\"\n").unwrap();
        std::os::unix::fs::symlink(store.join("c.toml"), own.join("config.toml")).unwrap();
        let mut files = Files::read(own, &store);
        assert!(files.managed);
        assert!(files.set("bell", Some("mark")).is_err());
        assert_eq!(files.own["bell"], "sound");
    }
}
