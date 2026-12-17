//! `user-places.xbel`, the places KDE's dialogs and Dolphin share (and where the shell's iCloud
//! entry already goes). Read and edited in place: KDE's own metadata, hidden items and
//! comments stay as they were.

use std::path::{Path, PathBuf};

use super::xml::{Doc, Element, Node};

const EMPTY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE xbel>
<xbel xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks" xmlns:kdepriv="http://www.kde.org/kdepriv" xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
</xbel>
"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub uri: String,
    pub title: String,
    pub icon: Option<String>,
    /// `<IsHidden>`: the user hid it in Dolphin.
    pub hidden: bool,
    /// One of KDE's built-in entries (Home, Network, Trash...).
    pub system: bool,
    /// Meant for one application only (`<OnlyInApp>`).
    pub only_in_app: bool,
}

#[derive(Clone, Debug)]
pub struct UserPlaces {
    path: PathBuf,
    doc: Doc,
    dirty: bool,
}

const FDO: &str = "http://freedesktop.org";
const KDE: &str = "http://www.kde.org";

fn metadata<'a>(b: &'a Element, owner: &str) -> Option<&'a Element> {
    b.child("info")?
        .elements()
        .find(|e| e.name == "metadata" && e.attr("owner") == Some(owner))
}

fn kde_flag(b: &Element, name: &str) -> bool {
    metadata(b, KDE)
        .and_then(|m| m.child(name))
        .is_some_and(|e| e.text().trim() == "true")
}

fn parse_bookmark(b: &Element) -> Option<Bookmark> {
    if b.name != "bookmark" {
        return None;
    }
    Some(Bookmark {
        uri: b.attr("href")?.to_string(),
        title: b.child("title").map(|t| t.text()).unwrap_or_default(),
        icon: metadata(b, FDO)
            .and_then(|m| m.child("bookmark:icon"))
            .and_then(|i| i.attr("name"))
            .map(str::to_string),
        hidden: kde_flag(b, "IsHidden"),
        system: kde_flag(b, "isSystemItem"),
        only_in_app: metadata(b, KDE).is_some_and(|m| m.child("OnlyInApp").is_some()),
    })
}

impl UserPlaces {
    /// Reads the file. One that is missing is empty; one that can't be parsed is replaced by an
    /// empty list in memory (the second value says why), and left alone on disk until the first
    /// save.
    pub fn load(path: &Path) -> (UserPlaces, Option<String>) {
        let empty = || Doc::parse(EMPTY).expect("the template parses");
        let (doc, warn) = match std::fs::read_to_string(path) {
            Ok(text) => match Doc::parse(&text) {
                Ok(d) if d.root.name == "xbel" => (d, None),
                Ok(_) => (empty(), Some(format!("{}: not an xbel file", path.display()))),
                Err(e) => (empty(), Some(format!("{}: {e}", path.display()))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (empty(), None),
            Err(e) => (empty(), Some(format!("{}: {e}", path.display()))),
        };
        (
            UserPlaces {
                path: path.to_path_buf(),
                doc,
                dirty: false,
            },
            warn,
        )
    }

    pub fn entries(&self) -> Vec<Bookmark> {
        self.doc.root.elements().filter_map(parse_bookmark).collect()
    }

    fn index_of(&self, uri: &str) -> Option<usize> {
        self.doc
            .root
            .elements()
            .position(|b| b.name == "bookmark" && b.attr("href") == Some(uri))
    }

    /// Adds a bookmark at the end. A uri that is already there is left as it is.
    pub fn add(&mut self, uri: &str, title: &str, icon: &str, id_seed: u64) -> bool {
        if self.index_of(uri).is_some() {
            return false;
        }
        let mut b = Element::new("bookmark");
        b.set_attr("href", uri);
        let mut t = Element::new("title");
        t.set_text(title);
        let mut ic = Element::new("bookmark:icon");
        ic.set_attr("name", icon);
        let mut fdo = Element::new("metadata");
        fdo.set_attr("owner", FDO);
        fdo.push_indented(ic, 4);
        let mut id = Element::new("ID");
        id.set_text(&format!("{id_seed}/0"));
        let mut sys = Element::new("isSystemItem");
        sys.set_text("false");
        let mut kde = Element::new("metadata");
        kde.set_attr("owner", KDE);
        kde.push_indented(id, 4);
        kde.push_indented(sys, 4);
        let mut info = Element::new("info");
        info.push_indented(fdo, 3);
        info.push_indented(kde, 3);
        b.push_indented(t, 2);
        b.push_indented(info, 2);
        // Dolphin's own files nest by one space per level.
        self.doc.root.push_indented(b, 1);
        self.dirty = true;
        true
    }

    pub fn remove(&mut self, uri: &str) -> bool {
        match self.index_of(uri) {
            Some(i) => {
                self.doc.root.remove_element(i);
                self.dirty = true;
                true
            }
            None => false,
        }
    }

    pub fn rename(&mut self, uri: &str, title: &str) -> bool {
        let Some(i) = self.index_of(uri) else { return false };
        let mut seen = 0;
        for n in &mut self.doc.root.children {
            if let Node::Element(b) = n {
                if seen == i {
                    match b.child_mut("title") {
                        Some(t) => t.set_text(title),
                        None => {
                            let mut t = Element::new("title");
                            t.set_text(title);
                            b.push_indented(t, 2);
                        }
                    }
                    self.dirty = true;
                    return true;
                }
                seen += 1;
            }
        }
        false
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Writes the file if anything changed.
    pub fn save(&mut self) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        crate::core::state::write_atomic(&self.path, self.doc.write().as_bytes())?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KDE_FILE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE xbel>
<xbel xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks" xmlns:kdepriv="http://www.kde.org/kdepriv" xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
 <info>
  <metadata owner="http://www.kde.org">
   <kde_places_version>4</kde_places_version>
  </metadata>
 </info>
 <bookmark href="file:///home/u">
  <title>Home</title>
  <info>
   <metadata owner="http://freedesktop.org">
    <bookmark:icon name="user-home"/>
   </metadata>
   <metadata owner="http://www.kde.org">
    <ID>1700000000/0</ID>
    <isSystemItem>true</isSystemItem>
   </metadata>
  </info>
 </bookmark>
 <bookmark href="trash:/">
  <title>Trash</title>
  <info>
   <metadata owner="http://www.kde.org">
    <ID>1700000000/1</ID>
    <isSystemItem>true</isSystemItem>
    <IsHidden>true</IsHidden>
   </metadata>
  </info>
 </bookmark>
 <bookmark href="file:///data/Photos%20%26%20Video">
  <title>Photos &amp; Video</title>
  <info>
   <metadata owner="http://freedesktop.org">
    <bookmark:icon name="folder-pictures"/>
   </metadata>
   <metadata owner="http://www.kde.org">
    <ID>1700000000/2</ID>
    <isSystemItem>false</isSystemItem>
    <OnlyInApp>other</OnlyInApp>
   </metadata>
  </info>
 </bookmark>
</xbel>
"#;

    fn file(text: &str) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("share/user-places.xbel");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        (t, p)
    }

    #[test]
    fn reads_kde_s_entries() {
        let (_t, p) = file(KDE_FILE);
        let (up, warn) = UserPlaces::load(&p);
        assert_eq!(warn, None);
        let e = up.entries();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].title, "Home");
        assert_eq!(e[0].icon.as_deref(), Some("user-home"));
        assert!(e[0].system && !e[0].hidden);
        assert!(e[1].hidden && e[1].system && e[1].icon.is_none());
        assert_eq!(e[2].title, "Photos & Video");
        assert!(e[2].only_in_app && !e[2].system);
    }

    #[test]
    fn an_unchanged_file_is_not_rewritten() {
        let (_t, p) = file(KDE_FILE);
        let (mut up, _) = UserPlaces::load(&p);
        up.save().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), KDE_FILE);
        assert!(!up.is_dirty());
    }

    #[test]
    fn adding_keeps_the_rest_byte_for_byte() {
        let (_t, p) = file(KDE_FILE);
        let (mut up, _) = UserPlaces::load(&p);
        assert!(up.add("file:///srv/stuff", "Stuff", "folder", 1700000123));
        assert!(!up.add("file:///srv/stuff", "Again", "folder", 1));
        up.save().unwrap();
        let w = std::fs::read_to_string(&p).unwrap();
        let tail = w
            .strip_prefix(&KDE_FILE[..KDE_FILE.len() - "</xbel>\n".len() - 1])
            .unwrap();
        assert!(
            tail.starts_with("\n <bookmark href=\"file:///srv/stuff\">"),
            "{tail}"
        );
        assert!(w.contains("<ID>1700000123/0</ID>"));
        // Re-reading finds it, and the layout matches KDE's one-space nesting.
        let (up2, _) = UserPlaces::load(&p);
        let e = up2.entries();
        assert_eq!(e.len(), 4);
        assert_eq!(e[3].title, "Stuff");
        assert_eq!(e[3].icon.as_deref(), Some("folder"));
        assert!(!e[3].system);
        assert!(w.contains("\n  <title>Stuff</title>\n  <info>\n   <metadata owner=\"http://freedesktop.org\">\n    <bookmark:icon name=\"folder\"/>"), "{w}");
    }

    #[test]
    fn remove_and_rename() {
        let (_t, p) = file(KDE_FILE);
        let (mut up, _) = UserPlaces::load(&p);
        assert!(up.rename("file:///data/Photos%20%26%20Video", "Pics <&>"));
        assert!(!up.rename("file:///nope", "x"));
        assert!(up.remove("trash:/"));
        assert!(!up.remove("trash:/"));
        up.save().unwrap();
        let (up2, _) = UserPlaces::load(&p);
        let e = up2.entries();
        assert_eq!(
            e.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(),
            ["Home", "Pics <&>"]
        );
        let w = std::fs::read_to_string(&p).unwrap();
        assert!(w.contains("<kde_places_version>4</kde_places_version>"));
    }

    #[test]
    fn missing_and_broken_files() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("user-places.xbel");
        let (mut up, warn) = UserPlaces::load(&p);
        assert!(warn.is_none() && up.entries().is_empty());
        assert!(up.add("file:///a", "A", "folder", 1));
        up.save().unwrap();
        assert_eq!(UserPlaces::load(&p).0.entries().len(), 1);

        std::fs::write(&p, "<xbel><bookmark").unwrap();
        let (up, warn) = UserPlaces::load(&p);
        assert!(warn.unwrap().contains("XML error"));
        assert!(up.entries().is_empty());
        // Not saved until something changes, so a broken file isn't clobbered by a read.
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "<xbel><bookmark");

        std::fs::write(&p, "<html/>").unwrap();
        assert!(UserPlaces::load(&p).1.unwrap().contains("not an xbel"));
    }
}
