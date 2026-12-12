use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::json::{JsonFile, Versioned};
use crate::core::config::{Dirs, Linemode, MgrConfig, SortBy};
use crate::core::open::uri::{encode_bytes, percent_decode};

/// Folders remembered; the least recently used go first.
pub const MAX_FOLDERS: usize = 2000;

/// What the user changed in one folder (Dolphin remembers these per folder, yazi doesn't; here
/// it is a setting, default on) and where the cursor was.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_by: Option<SortBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_reverse: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_dir_first: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linemode: Option<Linemode>,
    /// The hovered file's name, percent-encoded (names are bytes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Counts up on every use, for pruning.
    #[serde(default)]
    pub used: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct FoldersFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    tick: u64,
    #[serde(default)]
    folders: BTreeMap<String, FolderState>,
}

impl Versioned for FoldersFile {
    const VERSION: u32 = 1;
    fn version(&self) -> u32 {
        self.version
    }
}

/// How a folder is shown: the config's defaults with the folder's own changes on top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewSettings {
    pub sort_by: SortBy,
    pub sort_reverse: bool,
    pub sort_dir_first: bool,
    pub show_hidden: bool,
    pub linemode: Linemode,
}

pub struct Folders {
    file: JsonFile<FoldersFile>,
    dirty: bool,
}

fn key(path: &Path) -> String {
    encode_bytes(path.as_os_str().as_bytes())
}

impl Folders {
    pub fn load(dirs: &Dirs) -> (Folders, Option<String>) {
        let (file, warn) = JsonFile::load(&dirs.satchel_state().join("folders.json"));
        (Folders { file, dirty: false }, warn)
    }

    pub fn len(&self) -> usize {
        self.file.value.folders.len()
    }

    pub fn is_empty(&self) -> bool {
        self.file.value.folders.is_empty()
    }

    pub fn get(&self, path: &Path) -> Option<&FolderState> {
        self.file.value.folders.get(&key(path))
    }

    /// Changes one folder's state. The folder counts as just used.
    pub fn update(&mut self, path: &Path, f: impl FnOnce(&mut FolderState)) {
        let v = &mut self.file.value;
        v.tick += 1;
        let tick = v.tick;
        let e = v.folders.entry(key(path)).or_default();
        f(e);
        e.used = tick;
        self.dirty = true;
        if v.folders.len() > MAX_FOLDERS {
            self.prune();
        }
    }

    fn prune(&mut self) {
        let v = &mut self.file.value;
        let mut by_use: Vec<(u64, String)> = v.folders.iter().map(|(k, s)| (s.used, k.clone())).collect();
        by_use.sort();
        let drop = v.folders.len() - MAX_FOLDERS * 9 / 10;
        for (_, k) in by_use.into_iter().take(drop) {
            v.folders.remove(&k);
        }
    }

    pub fn set_cursor(&mut self, folder: &Path, name: &std::ffi::OsStr) {
        let enc = encode_bytes(name.as_bytes());
        if self.get(folder).and_then(|s| s.cursor.as_deref()) == Some(enc.as_str()) {
            return;
        }
        self.update(folder, |s| s.cursor = Some(enc));
    }

    /// The name the cursor was on last time.
    pub fn cursor(&self, folder: &Path) -> Option<OsString> {
        let enc = self.get(folder)?.cursor.as_deref()?;
        Some(OsString::from_vec(percent_decode(enc)))
    }

    pub fn forget(&mut self, path: &Path) {
        if self.file.value.folders.remove(&key(path)).is_some() {
            self.dirty = true;
        }
    }

    /// The settings to show `path` with. With `per_folder` off, only the config's apply.
    pub fn view(&self, path: &Path, cfg: &MgrConfig) -> ViewSettings {
        let own = if cfg.per_folder_state {
            self.get(path)
        } else {
            None
        };
        ViewSettings {
            sort_by: own.and_then(|s| s.sort_by).unwrap_or(cfg.sort_by),
            sort_reverse: own.and_then(|s| s.sort_reverse).unwrap_or(cfg.sort_reverse),
            sort_dir_first: own.and_then(|s| s.sort_dir_first).unwrap_or(cfg.sort_dir_first),
            show_hidden: own.and_then(|s| s.show_hidden).unwrap_or(cfg.show_hidden),
            linemode: own.and_then(|s| s.linemode).unwrap_or(cfg.linemode),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        self.file.value.version = FoldersFile::VERSION;
        self.file.save()?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    fn dirs() -> (tempfile::TempDir, Dirs) {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        (t, d)
    }

    #[test]
    fn defaults_unless_the_folder_changed_something() {
        let (_t, d) = dirs();
        let (mut f, w) = Folders::load(&d);
        assert!(w.is_none() && f.is_empty());
        let cfg = MgrConfig::default();
        assert_eq!(f.view(Path::new("/a"), &cfg).sort_by, SortBy::Natural);
        f.update(Path::new("/a"), |s| {
            s.sort_by = Some(SortBy::Mtime);
            s.show_hidden = Some(true);
        });
        let v = f.view(Path::new("/a"), &cfg);
        assert_eq!(v.sort_by, SortBy::Mtime);
        assert!(v.show_hidden);
        assert!(v.sort_dir_first, "unchanged settings keep the default");
        // Another folder is untouched.
        assert_eq!(f.view(Path::new("/b"), &cfg).sort_by, SortBy::Natural);
        // With the setting off nothing is remembered.
        let off = MgrConfig {
            per_folder_state: false,
            ..cfg
        };
        assert_eq!(f.view(Path::new("/a"), &off).sort_by, SortBy::Natural);
    }

    #[test]
    fn survives_a_restart_and_non_utf8_names() {
        use std::os::unix::ffi::OsStringExt;
        let (_t, d) = dirs();
        let weird = std::path::PathBuf::from(OsString::from_vec(b"/data/\xff dir".to_vec()));
        let cursor = OsString::from_vec(b"na\xfeme.txt".to_vec());
        let (mut f, _) = Folders::load(&d);
        f.update(&weird, |s| s.linemode = Some(Linemode::Permissions));
        f.set_cursor(&weird, &cursor);
        f.save().unwrap();
        assert!(!f.is_dirty());
        let (f, w) = Folders::load(&d);
        assert!(w.is_none());
        assert_eq!(f.get(&weird).unwrap().linemode, Some(Linemode::Permissions));
        assert_eq!(f.cursor(&weird).unwrap().as_bytes(), cursor.as_bytes());
        assert_eq!(f.cursor(Path::new("/other")), None);
    }

    #[test]
    fn setting_the_same_cursor_is_not_a_change() {
        let (_t, d) = dirs();
        let (mut f, _) = Folders::load(&d);
        f.set_cursor(Path::new("/a"), "x".as_ref());
        f.save().unwrap();
        f.set_cursor(Path::new("/a"), "x".as_ref());
        assert!(!f.is_dirty());
        f.set_cursor(Path::new("/a"), "y".as_ref());
        assert!(f.is_dirty());
    }

    #[test]
    fn the_least_recently_used_are_pruned() {
        let (_t, d) = dirs();
        let (mut f, _) = Folders::load(&d);
        for i in 0..=MAX_FOLDERS {
            f.update(Path::new(&format!("/f/{i}")), |s| s.show_hidden = Some(true));
            if i == MAX_FOLDERS - 1 {
                // Keep one old folder alive by using it again.
                f.update(Path::new("/f/0"), |s| s.show_hidden = Some(false));
            }
        }
        assert!(f.len() <= MAX_FOLDERS * 9 / 10 + 1, "{}", f.len());
        assert!(f.get(Path::new("/f/0")).is_some(), "recently used survives");
        assert!(f.get(Path::new("/f/1")).is_none(), "oldest goes");
        assert!(f.get(Path::new(&format!("/f/{MAX_FOLDERS}"))).is_some());
    }

    #[test]
    fn forget() {
        let (_t, d) = dirs();
        let (mut f, _) = Folders::load(&d);
        f.update(Path::new("/a"), |_| {});
        f.forget(Path::new("/a"));
        f.forget(Path::new("/zzz"));
        assert!(f.get(Path::new("/a")).is_none());
    }

    #[test]
    fn a_corrupt_file_is_kept_as_bad_and_the_state_starts_empty() {
        let (_t, d) = dirs();
        let p = d.satchel_state().join("folders.json");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{ not json").unwrap();
        let (mut f, w) = Folders::load(&d);
        assert!(w.unwrap().contains(".bad"));
        assert!(f.is_empty());
        assert_eq!(
            std::fs::read_to_string(p.with_extension("json.bad")).unwrap(),
            "{ not json"
        );
        f.update(Path::new("/a"), |_| {});
        f.save().unwrap();
        assert!(Folders::load(&d).1.is_none());
    }

    #[test]
    fn a_file_from_a_newer_satchel_is_left_alone() {
        let (_t, d) = dirs();
        let p = d.satchel_state().join("folders.json");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let newer = r#"{"version": 99, "folders": {}}"#;
        std::fs::write(&p, newer).unwrap();
        let (mut f, w) = Folders::load(&d);
        assert!(w.unwrap().contains("newer"));
        f.update(Path::new("/a"), |_| {});
        f.save().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), newer);
    }

    #[test]
    fn unknown_fields_are_tolerated() {
        let (_t, d) = dirs();
        let p = d.satchel_state().join("folders.json");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            r#"{"version":1,"tick":3,"folders":{"/a":{"sort_by":"size","future_field":1,"used":2}}}"#,
        )
        .unwrap();
        let (f, w) = Folders::load(&d);
        assert!(w.is_none(), "{w:?}");
        assert_eq!(f.get(Path::new("/a")).unwrap().sort_by, Some(SortBy::Size));
    }
}
