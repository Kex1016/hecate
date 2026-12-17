//! A folder's viewable files for the viewer's gallery: images, video and audio by mime (names
//! only, so a folder of thousands lists in milliseconds), in natural order (`img2` before
//! `img10`), hidden files left out unless asked.

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::mime::{Mime, MimeDb};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Image,
    Video,
    Audio,
}

impl Kind {
    /// By mime type: `image/*`, `video/*`, `audio/*` (and a few `application/*` containers).
    pub fn of(mime: &Mime, db: &MimeDb) -> Option<Kind> {
        match mime.media() {
            "image" => Some(Kind::Image),
            "video" => Some(Kind::Video),
            "audio" => Some(Kind::Audio),
            _ if db.is_subclass(mime, &Mime::new("video/*")) => Some(Kind::Video),
            _ if db.is_subclass(mime, &Mime::new("audio/*")) => Some(Kind::Audio),
            _ if matches!(mime.as_str(), "application/ogg" | "application/vnd.rn-realmedia") => {
                Some(Kind::Video)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub mime: Mime,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub images: bool,
    pub video: bool,
    pub audio: bool,
    pub hidden: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            images: true,
            video: true,
            audio: true,
            hidden: false,
        }
    }
}

impl Options {
    fn wants(&self, k: Kind) -> bool {
        match k {
            Kind::Image => self.images,
            Kind::Video => self.video,
            Kind::Audio => self.audio,
        }
    }
}

/// The viewable files of `dir`, naturally sorted. Unreadable entries are skipped.
pub fn list(dir: &Path, db: &MimeDb, opts: &Options) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        if !opts.hidden && name.as_bytes().first() == Some(&b'.') {
            continue;
        }
        // Follows symlinks: a link to a photo is a photo.
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(guess) = db.by_name(&name) else { continue };
        let mime = db.unalias(&guess.mime);
        let Some(kind) = Kind::of(&mime, db) else { continue };
        if opts.wants(kind) {
            out.push(Entry { path, mime, kind });
        }
    }
    out.sort_by(|a, b| {
        natural_cmp(
            a.path.file_name().unwrap_or_default(),
            b.path.file_name().unwrap_or_default(),
        )
    });
    Ok(out)
}

/// Where `file` sits in `entries`, or where the nearest name would be.
pub fn position(entries: &[Entry], file: &Path) -> usize {
    let name = file.file_name().unwrap_or_default();
    entries
        .binary_search_by(|e| natural_cmp(e.path.file_name().unwrap_or_default(), name))
        .unwrap_or_else(|i| i.min(entries.len().saturating_sub(1)))
}

/// Natural order on raw names: runs of digits compare by value, the rest case-insensitively
/// (ASCII), then bytewise so the order is total.
pub fn natural_cmp(a: &OsStr, b: &OsStr) -> Ordering {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let (na, nb) = (trim_zeros(&a[si..i]), trim_zeros(&b[sj..j]));
            let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ord = a[i].to_ascii_lowercase().cmp(&b[j].to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| a.cmp(b))
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let n = d.iter().take_while(|&&c| c == b'0').count();
    &d[n.min(d.len().saturating_sub(1))..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural() {
        let mut v = vec![
            "img10.png",
            "img2.png",
            "IMG1.png",
            "img02.png",
            "a",
            "b1c",
            "b01b",
        ];
        v.sort_by(|a, b| natural_cmp(OsStr::new(a), OsStr::new(b)));
        assert_eq!(
            v,
            [
                "a",
                "b01b",
                "b1c",
                "IMG1.png",
                "img02.png",
                "img2.png",
                "img10.png"
            ]
        );
        assert_eq!(natural_cmp(OsStr::new("x"), OsStr::new("x")), Ordering::Equal);
    }

    #[test]
    fn lists_media_only() {
        let d = tempfile::tempdir().unwrap();
        let mime = d.path().join("mime");
        std::fs::create_dir_all(&mime).unwrap();
        std::fs::write(
            mime.join("globs2"),
            "50:image/png:*.png\n50:video/mp4:*.mp4\n50:audio/flac:*.flac\n50:text/plain:*.txt\n",
        )
        .unwrap();
        let db = MimeDb::from_dirs(&[mime]);
        let dir = d.path().join("pics");
        std::fs::create_dir_all(dir.join("sub.png")).unwrap();
        for n in [
            "b10.png",
            "b9.png",
            "clip.mp4",
            "song.flac",
            "notes.txt",
            ".hidden.png",
        ] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        let names = |opts: &Options| {
            list(&dir, &db, opts)
                .unwrap()
                .iter()
                .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&Options::default()),
            ["b9.png", "b10.png", "clip.mp4", "song.flac"]
        );
        assert_eq!(
            names(&Options {
                video: false,
                audio: false,
                hidden: true,
                ..Default::default()
            }),
            [".hidden.png", "b9.png", "b10.png"]
        );
        let all = list(&dir, &db, &Options::default()).unwrap();
        assert_eq!(position(&all, &dir.join("clip.mp4")), 2);
        assert_eq!(all[2].kind, Kind::Video);
    }
}
