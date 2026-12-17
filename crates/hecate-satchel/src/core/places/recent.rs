//! `recently-used.xbel`, GTK's list of recent files (Dolphin's `kcookie`-less equivalent), and
//! the zoxide-style folder history Satchel derives from it.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::xml::{Doc, Element};
use crate::core::open::uri::{path_to_uri, uri_to_path};

const EMPTY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info"
>
</xbel>
"#;

/// GTK keeps at most this many entries.
pub const MAX_ENTRIES: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recent {
    pub uri: String,
    /// `None` for anything that isn't a local file.
    pub path: Option<PathBuf>,
    pub mime: Option<String>,
    /// ISO 8601, as the file has it; sorts as text.
    pub modified: String,
}

#[derive(Clone, Debug)]
pub struct RecentFiles {
    path: PathBuf,
    doc: Doc,
    dirty: bool,
}

/// `2026-12-12T14:56:51Z` from seconds since the epoch.
pub fn iso8601(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn mime_of(b: &Element) -> Option<String> {
    let info = b.child("info")?;
    let meta = info.child("metadata")?;
    meta.child("mime:mime-type")?.attr("type").map(str::to_string)
}

impl RecentFiles {
    pub fn load(path: &Path) -> RecentFiles {
        let doc = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| Doc::parse(&t).ok())
            .filter(|d| d.root.name == "xbel")
            .unwrap_or_else(|| Doc::parse(EMPTY).expect("the template parses"));
        RecentFiles {
            path: path.to_path_buf(),
            doc,
            dirty: false,
        }
    }

    /// Newest first.
    pub fn entries(&self) -> Vec<Recent> {
        let mut v: Vec<Recent> = self
            .doc
            .root
            .elements()
            .filter(|b| b.name == "bookmark")
            .filter_map(|b| {
                let uri = b.attr("href")?.to_string();
                Some(Recent {
                    path: uri_to_path(&uri),
                    mime: mime_of(b),
                    modified: b.attr("modified").unwrap_or_default().to_string(),
                    uri,
                })
            })
            .collect();
        // Stable: entries with the same second keep the file's order, newest (last) first.
        v.reverse();
        v.sort_by(|a, b| b.modified.cmp(&a.modified));
        v
    }

    /// The folders of the recent files, most recently used first, each once, only those that
    /// `exists` still.
    pub fn folders(&self, limit: usize, exists: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for r in self.entries() {
            let Some(dir) = r.path.as_deref().and_then(Path::parent) else {
                continue;
            };
            if !out.iter().any(|d| d == dir) && exists(dir) {
                out.push(dir.to_path_buf());
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }

    /// Records that `path` was opened with the application `app_name` (`exec` as the
    /// `Exec` line). An entry that exists is moved to the front and its count goes up.
    pub fn add(&mut self, path: &Path, mime: &str, app_name: &str, exec: &str, now: SystemTime) {
        let secs = now.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let stamp = iso8601(secs);
        let uri = path_to_uri(path);
        let mut count = 1;
        let existing = self
            .doc
            .root
            .elements()
            .position(|b| b.name == "bookmark" && b.attr("href") == Some(&uri));
        if let Some(i) = existing {
            if let Some(c) = self
                .doc
                .root
                .elements()
                .nth(i)
                .and_then(|b| b.child("info")?.child("metadata")?.child("bookmark:applications"))
                .and_then(|a| a.elements().find(|x| x.attr("name") == Some(app_name)))
                .and_then(|a| a.attr("count")?.parse::<u32>().ok())
            {
                count = c + 1;
            }
            self.doc.root.remove_element(i);
        }
        let mut app = Element::new("bookmark:application");
        app.set_attr("name", app_name);
        app.set_attr("exec", &format!("'{exec}'"));
        app.set_attr("modified", &stamp);
        app.set_attr("count", &count.to_string());
        let mut apps = Element::new("bookmark:applications");
        apps.push_indented(app, 6);
        let mut mt = Element::new("mime:mime-type");
        mt.set_attr("type", mime);
        let mut meta = Element::new("metadata");
        meta.set_attr("owner", "http://freedesktop.org");
        meta.push_indented(mt, 4);
        meta.push_indented(apps, 4);
        let mut info = Element::new("info");
        info.push_indented(meta, 3);
        let mut b = Element::new("bookmark");
        b.set_attr("href", &uri);
        b.set_attr("added", &stamp);
        b.set_attr("modified", &stamp);
        b.set_attr("visited", &stamp);
        b.push_indented(info, 2);
        self.doc.root.push_indented(b, 1);
        // Trim the oldest.
        while self.doc.root.elements().filter(|e| e.name == "bookmark").count() > MAX_ENTRIES {
            self.doc.root.remove_element(0);
        }
        self.dirty = true;
    }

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
    use std::time::Duration;

    #[test]
    fn dates() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso8601(1_765_551_411), "2025-12-12T14:56:51Z");
        assert_eq!(iso8601(4_102_444_799), "2099-12-31T23:59:59Z");
    }

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn add_then_read_newest_first() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("data/recently-used.xbel");
        let mut r = RecentFiles::load(&p);
        r.add(
            Path::new("/home/u/a b.txt"),
            "text/plain",
            "Scribe",
            "hecate-scribe %u",
            at(1000),
        );
        r.add(
            Path::new("/home/u/pics/x.png"),
            "image/png",
            "Scry",
            "hecate-scry %u",
            at(2000),
        );
        r.add(
            Path::new("/srv/y.pdf"),
            "application/pdf",
            "Okular",
            "okular %u",
            at(3000),
        );
        r.save().unwrap();

        let r = RecentFiles::load(&p);
        let e = r.entries();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].path.as_deref(), Some(Path::new("/srv/y.pdf")));
        assert_eq!(e[0].mime.as_deref(), Some("application/pdf"));
        assert_eq!(e[2].path.as_deref(), Some(Path::new("/home/u/a b.txt")));
        assert_eq!(e[2].modified, "1970-01-01T00:16:40Z");
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("href=\"file:///home/u/a%20b.txt\""), "{text}");
        assert!(
            text.contains("exec=\"&apos;hecate-scribe %u&apos;\"")
                || text.contains("exec=\"'hecate-scribe %u'\""),
            "{text}"
        );
        Doc::parse(&text).unwrap();
    }

    #[test]
    fn opening_again_moves_it_to_the_front_and_counts() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("r.xbel");
        let mut r = RecentFiles::load(&p);
        r.add(Path::new("/a"), "text/plain", "Scribe", "s %u", at(10));
        r.add(Path::new("/b"), "text/plain", "Scribe", "s %u", at(20));
        r.add(Path::new("/a"), "text/plain", "Scribe", "s %u", at(30));
        r.save().unwrap();
        let r = RecentFiles::load(&p);
        let e = r.entries();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].path.as_deref(), Some(Path::new("/a")));
        assert!(std::fs::read_to_string(&p).unwrap().contains("count=\"2\""));
    }

    #[test]
    fn folders_are_unique_newest_first_and_must_exist() {
        let t = tempfile::tempdir().unwrap();
        let mut r = RecentFiles::load(&t.path().join("r.xbel"));
        r.add(Path::new("/h/a/1.txt"), "text/plain", "S", "s", at(10));
        r.add(Path::new("/h/b/2.txt"), "text/plain", "S", "s", at(20));
        r.add(Path::new("/h/a/3.txt"), "text/plain", "S", "s", at(30));
        r.add(Path::new("/gone/4.txt"), "text/plain", "S", "s", at(40));
        let f = r.folders(10, |d| d != Path::new("/gone"));
        assert_eq!(f, [PathBuf::from("/h/a"), PathBuf::from("/h/b")]);
        assert_eq!(r.folders(1, |_| true), [PathBuf::from("/gone")]);
    }

    #[test]
    fn the_list_is_capped() {
        let t = tempfile::tempdir().unwrap();
        let mut r = RecentFiles::load(&t.path().join("r.xbel"));
        for i in 0..(MAX_ENTRIES as u64 + 5) {
            r.add(Path::new(&format!("/f/{i}")), "text/plain", "S", "s", at(i));
        }
        let e = r.entries();
        assert_eq!(e.len(), MAX_ENTRIES);
        assert_eq!(
            e[0].path.as_deref(),
            Some(Path::new(&format!("/f/{}", MAX_ENTRIES as u64 + 4)))
        );
        assert!(e.iter().all(|x| x.path.as_deref() != Some(Path::new("/f/0"))));
    }

    #[test]
    fn reads_what_gtk_writes() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("r.xbel");
        std::fs::write(
            &p,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info"
>
  <bookmark href="file:///home/u/doc.odt" added="2026-01-01T10:00:00.1Z" modified="2026-01-02T10:00:00.2Z" visited="2026-01-01T10:00:00.1Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="application/vnd.oasis.opendocument.text"/>
        <bookmark:applications>
          <bookmark:application name="LibreOffice" exec="&apos;soffice %u&apos;" modified="2026-01-02T10:00:00.2Z" count="3"/>
        </bookmark:applications>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="sftp://host/file" modified="2026-01-03T00:00:00Z"/>
</xbel>
"#,
        )
        .unwrap();
        let e = RecentFiles::load(&p).entries();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].path, None);
        assert_eq!(
            e[1].mime.as_deref(),
            Some("application/vnd.oasis.opendocument.text")
        );
    }
}
