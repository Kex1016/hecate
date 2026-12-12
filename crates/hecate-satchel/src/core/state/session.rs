use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::json::{JsonFile, Versioned};
use crate::core::config::Dirs;
use crate::core::open::uri::{encode_bytes, percent_decode};

pub const MAX_TABS: usize = 32;

/// One tab of the last run. The path is percent-encoded: folders are bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tab {
    pub cwd: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SessionFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    tabs: Vec<Tab>,
    #[serde(default)]
    active: usize,
}

impl Versioned for SessionFile {
    const VERSION: u32 = 1;
    fn version(&self) -> u32 {
        self.version
    }
}

/// The open tabs, kept so the next start can bring them back (`[session] restore`).
pub struct Session {
    file: JsonFile<SessionFile>,
}

impl Session {
    pub fn load(dirs: &Dirs) -> (Session, Option<String>) {
        let (file, warn) = JsonFile::load(&dirs.satchel_state().join("session.json"));
        (Session { file }, warn)
    }

    /// The folders to reopen, in order, and which tab was active. A folder that `exists` no
    /// longer is skipped; if none is left the caller opens its own start folder.
    pub fn restore(&self, exists: impl Fn(&std::path::Path) -> bool) -> (Vec<PathBuf>, usize) {
        use std::os::unix::ffi::OsStringExt;
        let v = &self.file.value;
        let mut out = Vec::new();
        let mut active = 0;
        for (i, t) in v.tabs.iter().take(MAX_TABS).enumerate() {
            let p = PathBuf::from(std::ffi::OsString::from_vec(percent_decode(&t.cwd)));
            if p.is_absolute() && exists(&p) {
                if i == v.active {
                    active = out.len();
                }
                out.push(p);
            }
        }
        (out, active)
    }

    /// Records the tabs now open.
    pub fn record(&mut self, tabs: &[PathBuf], active: usize) {
        use std::os::unix::ffi::OsStrExt;
        let v = &mut self.file.value;
        v.version = SessionFile::VERSION;
        v.tabs = tabs
            .iter()
            .take(MAX_TABS)
            .map(|p| Tab {
                cwd: encode_bytes(p.as_os_str().as_bytes()),
            })
            .collect();
        v.active = active.min(v.tabs.len().saturating_sub(1));
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.file.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn tabs_round_trip_and_missing_folders_are_skipped() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        let (mut s, w) = Session::load(&d);
        assert!(w.is_none());
        assert_eq!(s.restore(|_| true), (vec![], 0));
        s.record(&["/a".into(), "/gone".into(), "/b c".into()], 2);
        s.save().unwrap();
        let (s, _) = Session::load(&d);
        let (tabs, active) = s.restore(|p| p != Path::new("/gone"));
        assert_eq!(tabs, [PathBuf::from("/a"), PathBuf::from("/b c")]);
        // The active tab was the third; it is now the second.
        assert_eq!(active, 1);
    }

    #[test]
    fn the_active_tab_is_clamped_and_tabs_are_capped() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        let (mut s, _) = Session::load(&d);
        let many: Vec<PathBuf> = (0..100).map(|i| PathBuf::from(format!("/t/{i}"))).collect();
        s.record(&many, 99);
        let (tabs, active) = s.restore(|_| true);
        assert_eq!(tabs.len(), MAX_TABS);
        assert_eq!(active, MAX_TABS - 1);
        s.record(&[], 5);
        assert_eq!(s.restore(|_| true), (vec![], 0));
    }

    #[test]
    fn relative_paths_in_the_file_are_ignored() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        let p = d.satchel_state().join("session.json");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            r#"{"version":1,"tabs":[{"cwd":"rel"},{"cwd":"/ok"}],"active":1}"#,
        )
        .unwrap();
        let (s, _) = Session::load(&d);
        assert_eq!(s.restore(|_| true), (vec![PathBuf::from("/ok")], 0));
    }
}
