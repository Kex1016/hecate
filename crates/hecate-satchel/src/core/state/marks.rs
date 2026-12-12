use std::collections::BTreeMap;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::json::{JsonFile, Versioned};
use crate::core::config::Dirs;
use crate::core::open::uri::{encode_bytes, percent_decode};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct MarksFile {
    #[serde(default)]
    version: u32,
    /// Letter or digit to path.
    #[serde(default)]
    marks: BTreeMap<String, String>,
}

impl Versioned for MarksFile {
    const VERSION: u32 = 1;
    fn version(&self) -> u32 {
        self.version
    }
}

/// `M` then a letter sets a mark on the current folder, `'` then the letter jumps to it (built
/// in, the way yazi's bookmark plugins work).
pub struct Marks {
    file: JsonFile<MarksFile>,
    dirty: bool,
}

pub fn is_mark_name(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

impl Marks {
    pub fn load(dirs: &Dirs) -> (Marks, Option<String>) {
        let (file, warn) = JsonFile::load(&dirs.satchel_state().join("marks.json"));
        (Marks { file, dirty: false }, warn)
    }

    /// Returns false for a name that isn't a letter or digit.
    pub fn set(&mut self, name: char, path: &Path) -> bool {
        if !is_mark_name(name) {
            return false;
        }
        let enc = encode_bytes(path.as_os_str().as_bytes());
        self.file.value.version = MarksFile::VERSION;
        if self.file.value.marks.insert(name.to_string(), enc.clone()) != Some(enc) {
            self.dirty = true;
        }
        true
    }

    pub fn get(&self, name: char) -> Option<PathBuf> {
        let enc = self.file.value.marks.get(&name.to_string())?;
        let p = PathBuf::from(std::ffi::OsString::from_vec(percent_decode(enc)));
        p.is_absolute().then_some(p)
    }

    pub fn remove(&mut self, name: char) -> bool {
        let gone = self.file.value.marks.remove(&name.to_string()).is_some();
        self.dirty |= gone;
        gone
    }

    /// Every mark, by name, for the hint after `'`.
    pub fn list(&self) -> Vec<(char, PathBuf)> {
        self.file
            .value
            .marks
            .keys()
            .filter_map(|k| {
                let c = k.chars().next()?;
                Some((c, self.get(c)?))
            })
            .collect()
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        self.file.save()?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_list_remove_and_persist() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        let (mut m, w) = Marks::load(&d);
        assert!(w.is_none() && m.list().is_empty());
        assert!(m.set('a', Path::new("/srv/a b")));
        assert!(m.set('Z', Path::new("/srv/z")));
        assert!(m.set('1', Path::new("/srv/1")));
        assert!(!m.set('!', Path::new("/srv/x")));
        assert!(!m.set('é', Path::new("/srv/x")));
        m.save().unwrap();

        let (mut m, _) = Marks::load(&d);
        assert_eq!(m.get('a'), Some(PathBuf::from("/srv/a b")));
        assert_eq!(m.get('b'), None);
        assert_eq!(m.list().len(), 3);
        assert_eq!(m.list()[0].0, '1');
        assert!(m.remove('a'));
        assert!(!m.remove('a'));
        m.save().unwrap();
        assert_eq!(Marks::load(&d).0.list().len(), 2);
    }

    #[test]
    fn setting_the_same_mark_again_is_not_a_change() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        let (mut m, _) = Marks::load(&d);
        m.set('a', Path::new("/a"));
        m.save().unwrap();
        m.set('a', Path::new("/a"));
        assert!(!m.dirty);
    }
}
