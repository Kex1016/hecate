//! The computer's own fonts, for letters that Seance's faces don't have: the icons of a Nerd Font, mostly.
//! fontconfig says which, in its order for `monospace`, so what is set up there counts here too.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock, OnceLock};

use haiiro_iced::iced::advanced::graphics::text::cosmic_text::fontdb;
use swash::{CacheKey, FontRef};

/// The fonts to look in, best first.
pub(super) struct Fallback(Vec<Font>);

struct Font {
    path: PathBuf,
    index: u32,
    /// Opened when a letter gets this far.
    opened: OnceLock<Option<Opened>>,
}

struct Opened {
    data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    offset: u32,
    key: CacheKey,
}

impl Fallback {
    /// Those of this computer. The first call asks fontconfig, which takes some milliseconds.
    pub fn system() -> &'static Fallback {
        static SYSTEM: LazyLock<Fallback> = LazyLock::new(|| Fallback::listed(&ask()));
        &SYSTEM
    }

    /// From lines with a file, a tab, and which of its faces is meant.
    pub fn listed(lines: &str) -> Fallback {
        let font = |line: &str| {
            let (path, index) = line.rsplit_once('\t')?;
            Some(Font {
                path: path.into(),
                // the upper half says which named style of a variable font
                index: index.trim().parse::<u32>().ok()? & 0xffff,
                opened: OnceLock::new(),
            })
        };
        Fallback(lines.lines().filter_map(font).collect())
    }

    /// Those that have this letter.
    pub fn having(&self, c: char) -> impl Iterator<Item = FontRef<'_>> {
        self.0
            .iter()
            .filter_map(Font::get)
            .filter(move |font| font.charmap().map(c) != 0)
    }
}

impl Font {
    fn get(&self) -> Option<FontRef<'_>> {
        let opened = self.opened.get_or_init(|| {
            let opened = self.open();
            if opened.is_none() {
                tracing::warn!("can't read the font {}", self.path.display());
            }
            opened
        });
        opened.as_ref().map(|font| FontRef {
            data: (*font.data).as_ref(),
            offset: font.offset,
            key: font.key,
        })
    }

    fn open(&self) -> Option<Opened> {
        let mut db = fontdb::Database::new();
        db.load_font_file(&self.path).ok()?;
        let id = db.faces().find(|face| face.index == self.index)?.id;
        // SAFETY: the file is mapped, as those the window's own text is drawn with are. An installed font is
        // replaced as a file and not written over.
        let (data, _) = unsafe { db.make_shared_face_data(id) }?;
        let font = FontRef::from_index((*data).as_ref(), self.index as usize)?;
        let (offset, key) = (font.offset, font.key);
        Some(Opened { data, offset, key })
    }
}

/// fontconfig's list. `-s` leaves out fonts that add no letter to those before them.
fn ask() -> String {
    let out = Command::new("fc-match")
        .args(["-s", "-f", "%{file}\t%{index}\n", "monospace"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        Ok(out) => {
            tracing::warn!("fc-match failed ({}): icons are drawn as boxes", out.status);
            String::new()
        }
        Err(error) => {
            tracing::warn!("no fc-match ({error}): icons are drawn as boxes");
            String::new()
        }
    }
}
