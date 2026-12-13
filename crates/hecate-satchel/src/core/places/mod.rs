//! Places and goto: where `g` can take you, and the bookmarks that stay in step with KDE's and
//! GTK's dialogs.
//!
//! Bookmarks live in three files: `user-places.xbel` (KDE, Dolphin, the file dialogs), GTK's
//! `bookmarks`, and nothing of Satchel's own. They are read together and written together, so a
//! place added here shows up in Dolphin and in a GTK "Open" dialog and back.

pub mod gtk;
pub mod recent;
pub mod userdirs;
pub mod xbel;
pub mod xml;
pub mod zoxide;

use std::path::{Path, PathBuf};

use crate::core::config::Dirs;
use crate::core::open::uri::{path_to_uri, uri_to_path};

pub use gtk::GtkBookmarks;
pub use recent::RecentFiles;
pub use userdirs::UserDirs;
pub use xbel::UserPlaces;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Path(PathBuf),
    /// `trash:///`, `recent:///`, `sftp://host/path`...
    Uri(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceKind {
    Home,
    /// Downloads, Documents...
    UserDir,
    Root,
    Bookmark,
    /// A disk or removable drive (from the udisks service, S1).
    Drive,
    /// A mounted or saved remote (GVfs).
    Remote,
    Trash,
    Recent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub label: String,
    pub target: Target,
    pub kind: PlaceKind,
    pub icon: Option<String>,
}

/// What goto shows besides the files on disk: the drives and remotes other services know.
#[derive(Clone, Debug, Default)]
pub struct Extras {
    pub drives: Vec<Place>,
    pub remotes: Vec<Place>,
}

/// Schemes Satchel can go to besides plain folders.
const SCHEMES: &[&str] = &[
    "sftp", "smb", "davs", "dav", "ftp", "ftps", "nfs", "afp", "mtp", "afc", "trash", "recent",
];

pub fn target_of(uri: &str) -> Option<Target> {
    if let Some(p) = uri_to_path(uri) {
        return Some(Target::Path(p));
    }
    let (scheme, _) = uri.split_once(':')?;
    SCHEMES.contains(&scheme).then(|| Target::Uri(uri.to_string()))
}

fn label_of(uri: &str, title: Option<&str>) -> String {
    if let Some(t) = title.filter(|t| !t.is_empty()) {
        return t.to_string();
    }
    let trimmed = uri.trim_end_matches('/');
    let last = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let bytes = crate::core::open::uri::percent_decode(last);
    let s = String::from_utf8_lossy(&bytes).into_owned();
    if s.is_empty() { uri.to_string() } else { s }
}

pub struct Places {
    dirs: Dirs,
    xbel: UserPlaces,
    gtk: GtkBookmarks,
    user: UserDirs,
    /// What went wrong reading, for the status line.
    pub warnings: Vec<String>,
}

impl Places {
    pub fn load(dirs: &Dirs) -> Places {
        let (xbel, warn) = UserPlaces::load(&dirs.data.join("user-places.xbel"));
        Places {
            gtk: GtkBookmarks::load(&dirs.config.join("gtk-3.0/bookmarks")),
            user: UserDirs::load(dirs),
            warnings: warn.into_iter().collect(),
            xbel,
            dirs: dirs.clone(),
        }
    }

    pub fn user_dirs(&self) -> &UserDirs {
        &self.user
    }

    /// The bookmarks of both files, KDE's first. KDE's built-in entries, hidden ones and ones
    /// meant for another application are left out; so is a duplicate.
    pub fn bookmarks(&self) -> Vec<Place> {
        let mut out: Vec<Place> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut push = |uri: &str, label: String, icon: Option<String>| {
            if seen.iter().any(|s| s == uri) {
                return;
            }
            if let Some(target) = target_of(uri) {
                seen.push(uri.to_string());
                out.push(Place {
                    label,
                    target,
                    kind: PlaceKind::Bookmark,
                    icon,
                });
            }
        };
        for b in self.xbel.entries() {
            if b.system || b.hidden || b.only_in_app {
                continue;
            }
            push(&b.uri, label_of(&b.uri, Some(&b.title)), b.icon.clone());
        }
        for g in self.gtk.entries() {
            push(&g.uri, label_of(&g.uri, g.title.as_deref()), None);
        }
        out
    }

    /// Adds a folder to both files.
    pub fn add_bookmark(&mut self, path: &Path, title: Option<&str>, now_secs: u64) {
        let uri = path_to_uri(path);
        let label = label_of(&uri, title);
        self.xbel.add(&uri, &label, "folder", now_secs);
        self.gtk.add(&uri, title);
    }

    /// Adds a remote address (`sftp://host/path`) to both files, as "remember" on the connect
    /// prompt does: Dolphin and GTK dialogs list it too.
    pub fn add_remote(&mut self, uri: &str, title: Option<&str>, now_secs: u64) {
        let label = label_of(uri, title);
        self.xbel.add(uri, &label, "folder-network", now_secs);
        self.gtk.add(uri, title);
    }

    pub fn remove_bookmark(&mut self, uri: &str) {
        self.xbel.remove(uri);
        self.gtk.remove(uri);
    }

    pub fn rename_bookmark(&mut self, uri: &str, title: &str) {
        self.xbel.rename(uri, title);
        self.gtk.rename(uri, title);
    }

    /// Writes whichever files changed. Both are tried; the first error is returned.
    pub fn save(&mut self) -> std::io::Result<()> {
        let a = self.xbel.save();
        let b = self.gtk.save();
        a.and(b)
    }

    pub fn recent(&self) -> RecentFiles {
        RecentFiles::load(&self.dirs.data.join("recently-used.xbel"))
    }

    /// The goto menu, in order: home, the user's folders, `/`, bookmarks, drives, remotes,
    /// recent, trash. A folder that doesn't exist is left out (`exists` decides, so tests and
    /// remote mounts don't touch the disk here).
    pub fn goto(&self, extras: &Extras, exists: impl Fn(&Path) -> bool) -> Vec<Place> {
        let mut out = Vec::new();
        let mut paths: Vec<PathBuf> = Vec::new();
        let mut local = |label: &str, p: &Path, kind: PlaceKind, icon: &str, out: &mut Vec<Place>| {
            if exists(p) && !paths.iter().any(|x| x == p) {
                paths.push(p.to_path_buf());
                out.push(Place {
                    label: label.to_string(),
                    target: Target::Path(p.to_path_buf()),
                    kind,
                    icon: Some(icon.to_string()),
                });
            }
        };
        local("Home", &self.dirs.home, PlaceKind::Home, "user-home", &mut out);
        let u = &self.user;
        for (label, dir, icon) in [
            ("Desktop", &u.desktop, "user-desktop"),
            ("Downloads", &u.download, "folder-download"),
            ("Documents", &u.documents, "folder-documents"),
            ("Pictures", &u.pictures, "folder-pictures"),
            ("Music", &u.music, "folder-music"),
            ("Videos", &u.videos, "folder-videos"),
        ] {
            if let Some(d) = dir {
                local(label, d, PlaceKind::UserDir, icon, &mut out);
            }
        }
        local(
            "Root",
            Path::new("/"),
            PlaceKind::Root,
            "drive-harddisk",
            &mut out,
        );
        let mut marks = Vec::new();
        for b in self.bookmarks() {
            // A bookmark of a folder already listed above is not shown twice.
            if let Target::Path(p) = &b.target {
                if paths.iter().any(|x| x == p) || !exists(p) {
                    continue;
                }
                paths.push(p.clone());
            }
            marks.push(b);
        }
        out.extend(marks);
        out.extend(extras.drives.iter().cloned());
        out.extend(extras.remotes.iter().cloned());
        out.push(Place {
            label: "Recent".into(),
            target: Target::Uri("recent:///".into()),
            kind: PlaceKind::Recent,
            icon: Some("document-open-recent".into()),
        });
        out.push(Place {
            label: "Trash".into(),
            target: Target::Uri("trash:///".into()),
            kind: PlaceKind::Trash,
            icon: Some("user-trash".into()),
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Dirs) {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        std::fs::create_dir_all(&d.config).unwrap();
        std::fs::create_dir_all(&d.data).unwrap();
        (t, d)
    }

    #[test]
    fn targets() {
        assert_eq!(target_of("file:///a%20b"), Some(Target::Path("/a b".into())));
        assert_eq!(
            target_of("sftp://host/x"),
            Some(Target::Uri("sftp://host/x".into()))
        );
        assert_eq!(target_of("trash:///"), Some(Target::Uri("trash:///".into())));
        assert_eq!(target_of("remote:/"), None);
        assert_eq!(target_of("nonsense"), None);
    }

    #[test]
    fn labels() {
        assert_eq!(label_of("file:///a/b%20c", None), "b c");
        assert_eq!(label_of("file:///a/b/", None), "b");
        assert_eq!(label_of("file:///a/b", Some("Mine")), "Mine");
        assert_eq!(label_of("file:///a/b", Some("")), "b");
        assert_eq!(label_of("sftp://host/", None), "host");
    }

    #[test]
    fn bookmarks_of_both_files_merge_without_duplicates() {
        let (_t, d) = setup();
        std::fs::write(
            d.data.join("user-places.xbel"),
            r#"<?xml version="1.0"?>
<xbel>
 <bookmark href="file:///srv/a"><title>Alpha</title></bookmark>
 <bookmark href="file:///home"><title>Home</title><info><metadata owner="http://www.kde.org"><isSystemItem>true</isSystemItem></metadata></info></bookmark>
 <bookmark href="file:///srv/hidden"><title>H</title><info><metadata owner="http://www.kde.org"><IsHidden>true</IsHidden></metadata></info></bookmark>
 <bookmark href="remote:/"><title>Network</title></bookmark>
</xbel>
"#,
        )
        .unwrap();
        std::fs::create_dir_all(d.config.join("gtk-3.0")).unwrap();
        std::fs::write(
            d.config.join("gtk-3.0/bookmarks"),
            "file:///srv/a Alpha again\nfile:///srv/b\nsftp://nas/share NAS\n",
        )
        .unwrap();
        let p = Places::load(&d);
        let b = p.bookmarks();
        let labels: Vec<_> = b.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels, ["Alpha", "b", "NAS"]);
        assert_eq!(b[2].target, Target::Uri("sftp://nas/share".into()));
    }

    #[test]
    fn add_remove_rename_write_both_files() {
        let (_t, d) = setup();
        let mut p = Places::load(&d);
        p.add_bookmark(Path::new("/srv/data"), Some("Data"), 1_700_000_000);
        p.add_bookmark(Path::new("/srv/other"), None, 1_700_000_001);
        p.save().unwrap();
        let xbel = std::fs::read_to_string(d.data.join("user-places.xbel")).unwrap();
        assert!(xbel.contains("href=\"file:///srv/data\""));
        assert!(xbel.contains("<title>Data</title>"));
        let gtk = std::fs::read_to_string(d.config.join("gtk-3.0/bookmarks")).unwrap();
        assert_eq!(gtk, "file:///srv/data Data\nfile:///srv/other\n");

        let mut p = Places::load(&d);
        assert_eq!(p.bookmarks().len(), 2);
        p.rename_bookmark("file:///srv/other", "Other");
        p.remove_bookmark("file:///srv/data");
        p.save().unwrap();
        let p = Places::load(&d);
        let b = p.bookmarks();
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].label, "Other");
        assert_eq!(
            std::fs::read_to_string(d.config.join("gtk-3.0/bookmarks")).unwrap(),
            "file:///srv/other Other\n"
        );
    }

    #[test]
    fn goto_order_and_existence() {
        let (_t, d) = setup();
        let mut p = Places::load(&d);
        p.add_bookmark(&d.home.join("Downloads"), Some("Dl again"), 1);
        p.add_bookmark(Path::new("/srv/data"), Some("Data"), 2);
        p.add_bookmark(Path::new("/srv/gone"), Some("Gone"), 3);
        let extras = Extras {
            drives: vec![Place {
                label: "USB".into(),
                target: Target::Path("/run/media/u/USB".into()),
                kind: PlaceKind::Drive,
                icon: None,
            }],
            remotes: vec![],
        };
        let home = d.home.clone();
        let g = p.goto(&extras, |q| {
            q != Path::new("/srv/gone") && q != home.join("Videos") && q != home.join("Desktop")
        });
        let labels: Vec<_> = g.iter().map(|p| p.label.as_str()).collect();
        // Downloads is listed once (as the user folder), Videos and Desktop don't exist.
        assert_eq!(
            labels,
            [
                "Home",
                "Downloads",
                "Documents",
                "Pictures",
                "Music",
                "Root",
                "Data",
                "USB",
                "Recent",
                "Trash"
            ]
        );
        assert_eq!(g[0].kind, PlaceKind::Home);
        assert_eq!(g.last().unwrap().target, Target::Uri("trash:///".into()));
    }

    #[test]
    fn a_broken_xbel_warns_and_still_works() {
        let (_t, d) = setup();
        std::fs::write(d.data.join("user-places.xbel"), "<xbel><oops").unwrap();
        let p = Places::load(&d);
        assert_eq!(p.warnings.len(), 1);
        assert!(p.bookmarks().is_empty());
    }
}
