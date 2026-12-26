//! What outlives a run: the open tabs (`[session] restore`), and yazi's two files for shells
//! and pickers: `--chooser-file` (the files opened) and `--cwd-file` (the last folder).

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use haiiro_iced::iced::Task;

use hecate_satchel::core::archive;
use hecate_satchel::core::state::write_atomic;
use hecate_satchel::core::vfs::Loc;

use super::{App, Message};

/// The folder a tab is in, as a path on disk (an archive or the trash counts as the folder
/// holding it, or home).
pub fn on_disk(loc: &Loc) -> Option<PathBuf> {
    match loc {
        Loc::Local(p) => Some(p.clone()),
        Loc::Archive { archive, .. } => on_disk(archive).and_then(|p| p.parent().map(Path::to_path_buf)),
        Loc::Trash(_) => None,
    }
}

/// The chooser file's content: one path per line, as yazi writes it.
pub fn chooser_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in paths {
        out.extend_from_slice(p.as_os_str().as_bytes());
        out.push(b'\n');
    }
    out
}

/// The inside of an archive that was opened by path, as when it is double-clicked in another
/// program. Any other file is only pointed at.
pub fn opened_archive(dir: &Path, name: &OsStr) -> Option<Loc> {
    archive::is_archive_name(name).then(|| Loc::Archive {
        archive: Box::new(Loc::Local(dir.join(name))),
        inner: PathBuf::new(),
    })
}

impl App {
    /// Paths another program asked to show (a second `hecate-satchel`, FileManager1): each in
    /// a new tab, then the window comes forward. An archive that is opened, not shown, is entered.
    pub fn show(&mut self, how: super::Show, paths: Vec<PathBuf>, token: Option<String>) -> Task<Message> {
        use super::Show;
        tracing::debug!("show {how:?} {paths:?} (activation token: {})", token.is_some());
        let mut spot = false;
        for p in paths {
            let p = hecate_satchel::core::ops::names::normalize(&p);
            let as_item = match how {
                Show::Folders => false,
                Show::Items | Show::Properties => true,
                Show::Open => !p.is_dir(),
            };
            let (dir, name) = match (as_item, p.parent(), p.file_name()) {
                (true, Some(d), Some(n)) => (d.to_path_buf(), Some(n.to_os_string())),
                _ => (p.clone(), None),
            };
            if !dir.is_dir() {
                self.say(format!("{} isn't there", super::fmt::tilde(&p)), true);
                continue;
            }
            let inside = match (&name, how) {
                (Some(n), Show::Open) if p.is_file() => opened_archive(&dir, n),
                _ => None,
            };
            let loc = Loc::Local(dir);
            // a tab already on that folder is reused when nothing in it is selected
            let reuse = self
                .tabs
                .iter()
                .position(|t| t.cwd == loc && t.selected.is_empty() && t.search.is_none());
            match reuse {
                Some(i) => self.active = i,
                None => self.new_tab(loc.clone()),
            }
            if let Some(n) = name {
                self.tab_mut().cursors.insert(loc.clone(), n.clone());
                if let Some(i) = self.current().and_then(|f| f.index_of(&n)) {
                    self.set_cursor(i);
                }
                spot |= how == Show::Properties;
            }
            if let Some(inside) = inside {
                self.cd(inside);
            }
        }
        self.pending_spot = spot;
        match self.window {
            Some(id) => haiiro_iced::iced::window::gain_focus(id),
            None => Task::none(),
        }
    }

    /// Records the open tabs, for the next start.
    pub fn save_session(&mut self) {
        if self.chooser_file.is_some() || self.chooser.is_some() || !self.keeps_session {
            return;
        }
        let tabs: Vec<PathBuf> = self.tabs.iter().filter_map(|t| on_disk(&t.cwd)).collect();
        let active = self
            .tabs
            .iter()
            .take(self.active)
            .filter(|t| on_disk(&t.cwd).is_some())
            .count();
        self.session.record(&tabs, active);
        if let Err(e) = self.session.save() {
            tracing::warn!("saving the session: {e}");
        }
    }

    /// `--cwd-file`: the folder of the active tab, unless `Q` quit.
    pub fn write_cwd_file(&self) {
        let (Some(f), false) = (&self.cwd_file, self.skip_cwd_file || self.chooser.is_some()) else {
            return;
        };
        let Some(dir) = on_disk(&self.tab().cwd) else {
            return;
        };
        if let Err(e) = std::fs::write(f, dir.as_os_str().as_bytes()) {
            tracing::warn!("writing the cwd file {}: {e}", f.display());
        }
    }

    /// `--chooser-file`: opening files picks them; the paths go to the file and Satchel quits.
    pub fn choose(&mut self, locs: &[Loc]) -> Task<Message> {
        let Some(f) = self.chooser_file.clone() else {
            return Task::none();
        };
        let paths: Option<Vec<PathBuf>> = locs.iter().map(|l| l.as_local().map(PathBuf::from)).collect();
        let Some(paths) = paths else {
            self.say("pick files on disk (extract them from the archive first)", true);
            return Task::none();
        };
        if let Err(e) = write_atomic(&f, &chooser_bytes(&paths)) {
            self.say(format!("writing {}: {e}", f.display()), true);
            return Task::none();
        }
        self.quit(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooser_lines_keep_bytes() {
        use std::os::unix::ffi::OsStringExt;
        let odd = PathBuf::from(std::ffi::OsString::from_vec(b"/a/b\xff".to_vec()));
        assert_eq!(chooser_bytes(&[odd, "/c d".into()]), b"/a/b\xff\n/c d\n");
    }

    #[test]
    fn an_archive_that_is_opened_is_entered_and_one_that_is_shown_is_not() {
        use super::super::Show;
        let mut rig = crate::ui::rig::Rig::new(|at| {
            std::fs::write(at.join("a.zip"), "").unwrap();
            std::fs::write(at.join("b.txt"), "").unwrap();
        });
        let (dir, zip, text) = (rig.at(""), rig.at("a.zip"), rig.at("b.txt"));
        let folder = Loc::Local(hecate_satchel::core::ops::names::normalize(&dir));
        let _ = rig.app.show(Show::Items, vec![zip.clone()], None);
        assert_eq!(rig.app.tab().cwd, folder);
        let _ = rig.app.show(Show::Open, vec![text], None);
        assert_eq!(rig.app.tab().cwd, folder);
        let _ = rig.app.show(Show::Open, vec![zip.clone()], None);
        assert_eq!(
            rig.app.tab().cwd,
            Loc::Archive {
                archive: Box::new(Loc::Local(zip)),
                inner: PathBuf::new(),
            }
        );
    }

    #[test]
    fn tabs_in_archives_come_back_as_their_folder() {
        let l = Loc::Archive {
            archive: Box::new(Loc::Local("/x/y.zip".into())),
            inner: "in".into(),
        };
        assert_eq!(on_disk(&l), Some(PathBuf::from("/x")));
        assert_eq!(on_disk(&Loc::trash_root()), None);
    }
}
