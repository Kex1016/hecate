//! What type an entry is.
//!
//! The database itself (shared-mime-info's globs, magic, subclasses and aliases, in process) is
//! `hecate_preview::mime`, shared with Scry (V1); [`MimeLookup`] is the part of it Satchel uses,
//! so tests can stand in a small one. This module is Satchel's policy on top of it:
//!
//! - kinds first: folders, symlinks, devices, FIFOs and sockets get their `inode/*` type
//!   without a lookup, and a symlink is typed by what it points at;
//! - the name next, which never touches the disk, so a 10k folder gets its icons at once;
//! - the content only when the name is unsure or unknown, only on request (the hovered file,
//!   a preview), read off the UI thread, and never on a remote mount unless asked.

use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use crate::core::vfs::{Entry, Kind};

/// How many bytes of a file are read to sniff it (shared-mime-info's magic rarely looks
/// further than this).
pub const SNIFF_BYTES: usize = 4096;

/// What the name alone says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NameGuess {
    pub mime: Option<String>,
    /// More than one type fits the name equally well: the content should decide.
    pub ambiguous: bool,
}

/// The shared mime database, as Satchel uses it.
pub trait MimeLookup: Send + Sync {
    fn by_name(&self, name: &OsStr) -> NameGuess;
    /// The type the magic rules give these first bytes, if any rule matches.
    fn by_content(&self, head: &[u8]) -> Option<String>;
    /// `mime` is `of` or a subclass of it (`text/x-rust` of `text/plain`).
    fn is_subclass(&self, mime: &str, of: &str) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// From the kind of the entry (folder, device, ...).
    Kind,
    Name,
    Content,
    /// Nothing matched: text or binary by a look at the bytes, or the default.
    Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guess {
    pub mime: String,
    pub source: Source,
    /// A sniff could change the answer ([`Mimes::sniff`] is worth calling).
    pub unsure: bool,
}

impl Guess {
    fn sure(mime: &str, source: Source) -> Self {
        Self {
            mime: mime.to_owned(),
            source,
            unsure: false,
        }
    }
}

/// The real database: shared-mime-info from `XDG_DATA_DIRS`, loaded in process.
impl MimeLookup for hecate_preview::mime::MimeDb {
    fn by_name(&self, name: &OsStr) -> NameGuess {
        match hecate_preview::mime::MimeDb::by_name(self, name) {
            Some(g) => NameGuess {
                mime: Some(g.mime.as_str().to_owned()),
                ambiguous: g.ambiguous,
            },
            None => NameGuess::default(),
        }
    }

    fn by_content(&self, head: &[u8]) -> Option<String> {
        hecate_preview::mime::MimeDb::by_content(self, head).map(|m| m.as_str().to_owned())
    }

    fn is_subclass(&self, mime: &str, of: &str) -> bool {
        use hecate_preview::mime::Mime;
        hecate_preview::mime::MimeDb::is_subclass(self, &Mime::new(mime), &Mime::new(of))
    }
}

pub const DIRECTORY: &str = "inode/directory";
pub const SYMLINK: &str = "inode/symlink";
pub const EMPTY: &str = "application/x-zerosize";
pub const OCTET: &str = "application/octet-stream";
pub const TEXT: &str = "text/plain";

#[derive(Clone)]
pub struct Mimes {
    db: Arc<dyn MimeLookup>,
}

impl Mimes {
    pub fn new(db: Arc<dyn MimeLookup>) -> Self {
        Self { db }
    }

    /// The system's database (shared-mime-info, loaded once; a few ms).
    pub fn system() -> Self {
        Self::new(Arc::new(hecate_preview::mime::MimeDb::load()))
    }

    pub fn db(&self) -> &dyn MimeLookup {
        &*self.db
    }

    /// The type from what's already known about the entry. Never touches the disk.
    pub fn quick(&self, entry: &Entry) -> Guess {
        let kind = if entry.kind == Kind::Symlink {
            match entry.target_kind {
                Some(k) => k,
                None => return Guess::sure(SYMLINK, Source::Kind),
            }
        } else {
            entry.kind
        };
        match kind {
            Kind::Dir => Guess::sure(DIRECTORY, Source::Kind),
            Kind::Fifo => Guess::sure("inode/fifo", Source::Kind),
            Kind::Socket => Guess::sure("inode/socket", Source::Kind),
            Kind::CharDevice => Guess::sure("inode/chardevice", Source::Kind),
            Kind::BlockDevice => Guess::sure("inode/blockdevice", Source::Kind),
            Kind::Symlink | Kind::Unknown => Guess::sure(OCTET, Source::Fallback),
            Kind::File => {
                let by_name = self.db.by_name(&entry.name);
                match by_name.mime {
                    Some(mime) => Guess {
                        mime,
                        source: Source::Name,
                        unsure: by_name.ambiguous,
                    },
                    None if entry.size == 0 => Guess::sure(EMPTY, Source::Fallback),
                    None => Guess {
                        mime: OCTET.to_owned(),
                        source: Source::Fallback,
                        unsure: true,
                    },
                }
            }
        }
    }

    /// The type with the content's say, reading up to [`SNIFF_BYTES`] of `path`. Blocks on
    /// the disk: call it off the UI thread. A quick guess that is sure is returned as is.
    pub fn sniff(&self, path: &Path, entry: &Entry) -> Guess {
        let quick = self.quick(entry);
        if !quick.unsure {
            return quick;
        }
        let mut head = Vec::with_capacity(SNIFF_BYTES);
        if File::open(path)
            .and_then(|f| f.take(SNIFF_BYTES as u64).read_to_end(&mut head))
            .is_err()
        {
            return Guess {
                unsure: false,
                ..quick
            };
        }
        self.decide(quick, &head)
    }

    /// The decision [`Mimes::sniff`] makes once it has the first bytes.
    pub fn decide(&self, quick: Guess, head: &[u8]) -> Guess {
        if let Some(found) = self.db.by_content(head) {
            // The name's answer is finer when the content only found its parent type
            // (`text/x-rust` named, `text/plain` sniffed): keep the name's.
            if quick.source == Source::Name && self.db.is_subclass(&quick.mime, &found) {
                return Guess {
                    unsure: false,
                    ..quick
                };
            }
            return Guess::sure(&found, Source::Content);
        }
        if quick.source == Source::Name {
            return Guess {
                unsure: false,
                ..quick
            };
        }
        if head.is_empty() {
            return Guess::sure(EMPTY, Source::Fallback);
        }
        Guess::sure(if looks_like_text(head) { TEXT } else { OCTET }, Source::Fallback)
    }
}

/// No NULs and mostly valid UTF-8 (a cut multi-byte character at the end is fine).
pub fn looks_like_text(head: &[u8]) -> bool {
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && e.valid_up_to() + 4 > head.len(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A tiny database for tests: extension → types, magic prefix → type, subclass pairs.
    #[derive(Default)]
    pub(crate) struct FakeDb {
        pub ext: HashMap<&'static str, Vec<&'static str>>,
        pub magic: Vec<(&'static [u8], &'static str)>,
        pub sub: Vec<(&'static str, &'static str)>,
    }

    impl MimeLookup for FakeDb {
        fn by_name(&self, name: &OsStr) -> NameGuess {
            let ext = crate::core::vfs::extension(name)
                .and_then(OsStr::to_str)
                .unwrap_or("");
            match self.ext.get(ext) {
                Some(types) => NameGuess {
                    mime: Some(types[0].to_owned()),
                    ambiguous: types.len() > 1,
                },
                None => NameGuess::default(),
            }
        }
        fn by_content(&self, head: &[u8]) -> Option<String> {
            self.magic
                .iter()
                .find(|(m, _)| head.starts_with(m))
                .map(|(_, t)| (*t).to_owned())
        }
        fn is_subclass(&self, mime: &str, of: &str) -> bool {
            mime == of || self.sub.iter().any(|(a, b)| *a == mime && *b == of)
        }
    }

    pub(crate) fn fake() -> Mimes {
        let mut db = FakeDb::default();
        db.ext.insert("rs", vec!["text/x-rust"]);
        db.ext.insert("png", vec!["image/png"]);
        db.ext
            .insert("json", vec!["application/json", "application/schema+json"]);
        db.magic.push((b"\x89PNG", "image/png"));
        db.magic.push((b"\x7fELF", "application/x-executable"));
        db.magic.push((b"fn ", "text/plain"));
        db.sub.push(("text/x-rust", "text/plain"));
        Mimes::new(Arc::new(db))
    }

    fn entry(dir: &Path, name: &str, bytes: &[u8]) -> (std::path::PathBuf, Entry) {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        (p.clone(), Entry::from_path(&p).unwrap())
    }

    #[test]
    fn kinds_names_and_content() {
        let m = fake();
        let dir = tempfile::tempdir().unwrap();
        let d = Entry::from_path(dir.path()).unwrap();
        assert_eq!(m.quick(&d).mime, DIRECTORY);

        let (p, e) = entry(dir.path(), "main.rs", b"fn main() {}");
        assert_eq!(
            m.quick(&e),
            Guess {
                mime: "text/x-rust".into(),
                source: Source::Name,
                unsure: false
            }
        );
        // the name's finer answer survives a sniff that only finds the parent
        assert_eq!(
            m.decide(
                Guess {
                    unsure: true,
                    ..m.quick(&e)
                },
                b"fn main"
            )
            .mime,
            "text/x-rust"
        );
        assert_eq!(m.sniff(&p, &e).mime, "text/x-rust");

        // a misnamed PNG is a PNG once sniffed
        let (p, e) = entry(dir.path(), "photo", b"\x89PNG\r\n");
        assert!(m.quick(&e).unsure);
        assert_eq!(m.sniff(&p, &e).mime, "image/png");

        // ambiguous names keep their first type when the content says nothing (F0's .json bug
        // was the opposite: text/plain)
        let (p, e) = entry(dir.path(), "a.json", b"{}");
        assert!(m.quick(&e).unsure);
        assert_eq!(m.sniff(&p, &e).mime, "application/json");

        let (p, e) = entry(dir.path(), "README", b"hello\n");
        assert_eq!(m.sniff(&p, &e).mime, TEXT);
        let (p, e) = entry(dir.path(), "blob", b"\x00\x01\x02");
        assert_eq!(m.sniff(&p, &e).mime, OCTET);
        let (_, e) = entry(dir.path(), "empty", b"");
        assert_eq!(m.quick(&e).mime, EMPTY);

        std::os::unix::fs::symlink("nowhere", dir.path().join("broken")).unwrap();
        let b = Entry::from_path(&dir.path().join("broken")).unwrap();
        assert_eq!(m.quick(&b).mime, SYMLINK);
        std::os::unix::fs::symlink("main.rs", dir.path().join("link.txt")).unwrap();
        let l = Entry::from_path(&dir.path().join("link.txt")).unwrap();
        assert_eq!(m.quick(&l).source, Source::Fallback);
    }

    #[test]
    fn text_detection() {
        assert!(looks_like_text("héllo".as_bytes()));
        assert!(looks_like_text(&"héllo".as_bytes()[..2])); // cut é
        assert!(!looks_like_text(b"a\x00b"));
        assert!(!looks_like_text(b"\xff\xfe\xfd\xfc\xfb abc"));
    }
}
