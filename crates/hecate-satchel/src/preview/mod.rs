//! The preview column: what the file under the cursor shows.
//!
//! - a folder, or an archive (as a folder): its listing, through the same folder cache as the
//!   columns;
//! - text: Scribe's widget, read-only (the document is read on a worker, the editor built on
//!   the UI thread because it isn't `Send`);
//! - images, video and audio: Scry's widget in preview mode (mpv only starts on `p`); a file
//!   inside an archive is spooled to `$XDG_RUNTIME_DIR` first;
//! - PDF files: a page at a time with Lectern's widget (`pages`);
//! - anything else: an info card (type, size, times; a hex dump for binary files).
//!
//! Every request carries a generation, so a result for a file the cursor has left is dropped.

pub mod pages;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use haiiro_iced::Role;
use haiiro_iced::iced::widget::text::{LineHeight, Wrapping};
use haiiro_iced::iced::widget::{Column, column, container, text};
use haiiro_iced::iced::{Background, Element, Length, Padding, Pixels};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{rich, seg};

use hecate_satchel::core::archive;
use hecate_satchel::core::vfs::{Kind, Loc, Vfs};
use hecate_scribe::widget::{Document, OpenError, OpenMode};
use hecate_scribe::{Editor, Keys};

use crate::ui::bus::{self, Take};
use crate::ui::fmt;
use crate::ui::model::Row;
use crate::ui::{Event, Message};

/// What the preview decided to show for a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Folder(Loc),
    Text,
    Media,
    Pdf,
    Info,
}

/// What the preview shows now.
pub enum Shown {
    Nothing,
    Folder(Loc),
    Loading,
    Text(Box<Editor>),
    /// Scry has it.
    Media,
    Pdf(Box<pages::Pages>),
    Info {
        row: Box<Row>,
        hex: Option<String>,
        why: Option<String>,
    },
}

pub struct Preview {
    pub shown: Shown,
    pub loc: Option<Loc>,
    pub generation: u64,
    /// When the last PDF was asked for.
    asked: Option<Instant>,
}

/// What a worker sends back.
#[derive(Clone, Debug)]
pub enum Note {
    Text {
        generation: u64,
        doc: Take<Result<Document, OpenError>>,
    },
    /// An archive entry written to a file for Scry or Lectern, or a PDF the cursor stayed on.
    Spooled {
        generation: u64,
        path: PathBuf,
    },
    Failed {
        generation: u64,
        why: String,
    },
}

const TEXT_TYPES: &[&str] = &[
    "application/json",
    "application/xml",
    "application/javascript",
    "application/x-shellscript",
    "application/toml",
    "application/x-yaml",
    "application/yaml",
    "application/x-desktop",
    "application/x-nix",
    "application/sql",
    "application/x-subrip",
    "application/x-zerosize",
    "inode/x-empty",
];

/// The largest file inside an archive that is spooled for a media preview.
const SPOOL_MAX: u64 = 256 << 20;

/// What the file under the cursor previews as. A file on a network or FUSE mount (iCloud
/// through rclone, a GVfs share) previews too: only that one file is read, on a worker, so a
/// slow server holds the preview and nothing else. What reads files the cursor isn't on
/// (Scry's neighbours, sniffing) stays behind `[preview] remote`.
pub fn plan(loc: &Loc, row: &Row) -> Plan {
    let e = &row.entry;
    if e.is_dir() {
        return Plan::Folder(loc.clone());
    }
    if e.is_broken_link() {
        return Plan::Info;
    }
    // whatever its name says, a pipe, a socket or a device is never opened
    if e.target_kind.unwrap_or(e.kind) != Kind::File {
        return Plan::Info;
    }
    let local_file = matches!(loc, Loc::Local(_));
    if local_file && (archive::is_archive_name(&e.name) || archive::is_archive_mime(&row.mime)) {
        return Plan::Folder(Loc::Archive {
            archive: Box::new(loc.clone()),
            inner: PathBuf::new(),
        });
    }
    let m = row.mime.as_str();
    if m.starts_with("image/")
        || m.starts_with("video/")
        || m.starts_with("audio/")
        || hecate_scry::font::is_font(Path::new(&e.name), m)
    {
        if matches!(loc, Loc::Trash(_)) {
            return Plan::Info;
        }
        return Plan::Media;
    }
    if m == pages::PDF {
        if matches!(loc, Loc::Trash(_)) {
            return Plan::Info;
        }
        return Plan::Pdf;
    }
    if m.starts_with("text/") || TEXT_TYPES.contains(&m) || m.ends_with("+xml") || m.ends_with("+json") {
        return Plan::Text;
    }
    // A file with no known type may well be text (a README, a config): try, and show the hex
    // dump if it isn't.
    if m == "application/octet-stream" && e.size <= 4 << 20 {
        return Plan::Text;
    }
    Plan::Info
}

impl Preview {
    pub fn new() -> Preview {
        Preview {
            shown: Shown::Nothing,
            loc: None,
            generation: 0,
            asked: None,
        }
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.loc = None;
        self.shown = Shown::Nothing;
    }

    /// Starts reading `loc` as text on a worker.
    pub fn load_text(&mut self, vfs: &Vfs, loc: Loc, max: u64) {
        self.generation += 1;
        let generation = self.generation;
        self.loc = Some(loc.clone());
        self.shown = Shown::Loading;
        let vfs = vfs.clone();
        let max = max.clamp(4096, hecate_scribe::widget::document::PREVIEW_BYTES);
        std::thread::Builder::new()
            .name("satchel-preview".into())
            .spawn(move || {
                let doc = match &loc {
                    Loc::Local(p) => Document::open(p, OpenMode::Preview { max_bytes: max }),
                    other => read_head(&vfs, other, max).and_then(|(b, t)| Document::from_bytes(b, t)),
                };
                bus::send(Event::Preview(Note::Text {
                    generation,
                    doc: Take::new(doc),
                }));
            })
            .expect("spawn preview");
    }

    /// Spools an archive entry to a file for Scry, on a worker.
    pub fn spool(&mut self, vfs: &Vfs, loc: Loc, size: u64) {
        self.generation += 1;
        let generation = self.generation;
        self.loc = Some(loc.clone());
        self.shown = Shown::Loading;
        let vfs = vfs.clone();
        std::thread::Builder::new()
            .name("satchel-spool".into())
            .spawn(move || {
                let note = if size > SPOOL_MAX {
                    Note::Failed {
                        generation,
                        why: format!("{} is too big to preview from inside an archive", fmt::size(size)),
                    }
                } else {
                    match spool(&vfs, &loc) {
                        Ok(path) => Note::Spooled { generation, path },
                        Err(why) => Note::Failed { generation, why },
                    }
                };
                bus::send(Event::Preview(note));
            })
            .expect("spawn spool");
    }

    /// Whether the cursor stays on a PDF long enough to open it now. When it runs over a folder of
    /// them, no process is started for each: `loc` is opened once the cursor rested.
    pub fn may_open(&mut self, loc: &Loc, path: &Path) -> bool {
        const RUNNING: Duration = Duration::from_millis(200);
        const REST: Duration = Duration::from_millis(120);
        self.generation += 1;
        self.loc = Some(loc.clone());
        let now = Instant::now();
        let before = self.asked.replace(now);
        if before.is_none_or(|b| now - b > RUNNING) {
            return true;
        }
        self.shown = Shown::Loading;
        let (generation, path) = (self.generation, path.to_owned());
        std::thread::Builder::new()
            .name("satchel-rest".into())
            .spawn(move || {
                std::thread::sleep(REST);
                bus::send(Event::Preview(Note::Spooled { generation, path }));
            })
            .expect("spawn rest");
        false
    }

    /// A worker's answer. Returns the path to open with Scry or Lectern.
    pub fn take(&mut self, note: Note, row: Option<&Row>) -> Option<PathBuf> {
        match note {
            Note::Text { generation, doc } if generation == self.generation => match doc.take()? {
                Ok(doc) => {
                    self.shown = Shown::Text(Box::new(Editor::new(doc, Keys::defaults())));
                }
                Err(OpenError::Binary { hex, .. }) => {
                    self.shown = info(row, Some(hex), None);
                }
                Err(e) => {
                    self.shown = info(row, None, Some(e.to_string()));
                }
            },
            Note::Spooled { generation, path } if generation == self.generation => {
                self.shown = Shown::Media;
                return Some(path);
            }
            Note::Failed { generation, why } if generation == self.generation => {
                self.shown = info(row, None, Some(why));
            }
            _ => {}
        }
        None
    }
}

fn info(row: Option<&Row>, hex: Option<String>, why: Option<String>) -> Shown {
    match row {
        Some(r) => Shown::Info {
            row: Box::new(r.clone()),
            hex,
            why,
        },
        None => Shown::Nothing,
    }
}

fn read_head(vfs: &Vfs, loc: &Loc, max: u64) -> Result<(Vec<u8>, bool), OpenError> {
    let io = |e: hecate_satchel::core::vfs::Error| OpenError::Io(std::io::Error::other(e.to_string()));
    let mut r = vfs.backend(loc).map_err(io)?.read(loc).map_err(io)?;
    let mut bytes = Vec::new();
    (&mut r).take(max + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() as u64 > max;
    bytes.truncate(max as usize);
    Ok((bytes, truncated))
}

/// Where spooled previews go: a private folder under the runtime dir, emptied as it fills.
/// A folder of this process's own under `$XDG_RUNTIME_DIR` (else the temp folder),
/// `satchel-<kind>-<pid>`, mode 0700. Made once with `mkdir`, never `mkdir -p`: one that is
/// already there was planted (the name is predictable), so it is refused rather than used.
pub fn private_dir(kind: &str) -> Result<PathBuf, String> {
    use std::collections::HashSet;
    use std::os::unix::fs::DirBuilderExt;
    use std::sync::Mutex;
    static MADE: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join(format!("satchel-{kind}-{}", std::process::id()));
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let made = made.get_or_insert_with(HashSet::new);
    if !made.contains(&dir) {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        made.insert(dir.clone());
    }
    Ok(dir)
}

/// A new file in a folder of [`private_dir`]: never follows or reuses what is there.
pub fn create_new(path: &Path) -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| e.to_string())
}

fn spool(vfs: &Vfs, loc: &Loc) -> Result<PathBuf, String> {
    let dir = private_dir("preview")?;
    // One spooled file at a time is enough for a preview.
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let name = loc.name().map(Path::new).and_then(Path::extension);
    let mut path = dir.join("preview");
    if let Some(ext) = name {
        path.set_extension(ext);
    }
    let mut r = vfs
        .backend(loc)
        .and_then(|b| b.read(loc))
        .map_err(|e| e.to_string())?;
    let mut f = create_new(&path)?;
    std::io::copy(&mut (&mut r).take(SPOOL_MAX), &mut f).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Removes this process's spool folders (on quit): the preview's, and the copies of archive
/// members it opened in apps.
pub fn clean_spool() {
    for kind in ["preview", "open"] {
        if let Ok(d) = private_dir(kind) {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

/// The info card.
pub fn info_view<'a>(row: &Row, hex: Option<&str>, why: Option<&str>) -> Element<'a, Message> {
    let e = &row.entry;
    let mut col: Column<'a, Message> = column![
        rich::<Message>([seg(fmt::fit(&row.shown, 60), Ink::Iris)]),
        rich::<Message>([seg(row.mime.clone(), Ink::Foam)]),
    ];
    if !e.is_dir() {
        col = col.push(rich::<Message>([
            seg("size     ", Ink::Muted),
            seg(fmt::size(e.size), Ink::Text),
        ]));
    }
    col = col.push(rich::<Message>([
        seg("modified ", Ink::Muted),
        seg(fmt::long_time(e.mtime), Ink::Text),
    ]));
    col = col.push(rich::<Message>([
        seg("rights   ", Ink::Muted),
        seg(fmt::perms(e.mode, e.is_symlink()), Ink::Text),
    ]));
    if let Some(t) = &e.link_target {
        col = col.push(rich::<Message>([
            seg("link to  ", Ink::Muted),
            seg(
                t.display().to_string(),
                if e.is_broken_link() { Ink::Love } else { Ink::Text },
            ),
        ]));
    }
    if let Some(w) = why {
        col = col.push(rich::<Message>([seg(w.to_string(), Ink::Muted)]));
    }
    if let Some(h) = hex {
        col = col.push(rich::<Message>([seg("binary file", Ink::Muted)]));
        // A dump line is wider than a narrow pane: clip it rather than wrap it into a mess.
        for l in h.lines().take(16) {
            col = col.push(
                text(l.to_string())
                    .font(haiiro_iced::fonts::MONO)
                    .size(Role::Body.size())
                    .line_height(LineHeight::Absolute(Pixels(Role::Body.line_box())))
                    .color(Ink::Subtle.color())
                    .wrapping(Wrapping::None),
            );
        }
    }
    container(col.spacing(2))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding::from([8., 12.]))
        .style(|_| container::Style {
            background: Some(Background::Color(Ink::Base.color())),
            ..container::Style::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_satchel::core::vfs::Entry;

    fn row(name: &str, mime: &str, kind: Kind) -> Row {
        let mut e = Entry::from_path(Path::new("/")).unwrap();
        e.name = name.into();
        e.kind = kind;
        e.link_target = None;
        e.target_kind = None;
        e.size = 10;
        let mimes = hecate_satchel::core::mime::Mimes::system();
        let mut r = Row::new(e, &mimes);
        r.mime = mime.into();
        r
    }

    #[test]
    fn what_each_kind_of_file_previews_as() {
        let at = Loc::local("/x/a");
        assert_eq!(
            plan(&at, &row("a", "inode/directory", Kind::Dir)),
            Plan::Folder(at.clone())
        );
        assert!(matches!(
            plan(&at, &row("a.tar.gz", "application/gzip", Kind::File)),
            Plan::Folder(Loc::Archive { .. })
        ));
        assert_eq!(plan(&at, &row("a.png", "image/png", Kind::File)), Plan::Media);
        // Scry shows fonts, by type or by name.
        assert_eq!(plan(&at, &row("a.ttf", "font/ttf", Kind::File)), Plan::Media);
        assert_eq!(
            plan(&at, &row("a.otf", "application/octet-stream", Kind::File)),
            Plan::Media
        );
        assert_eq!(plan(&at, &row("a.rs", "text/rust", Kind::File)), Plan::Text);
        assert_eq!(
            plan(&at, &row("a", "application/octet-stream", Kind::File)),
            Plan::Text
        );
        assert_eq!(plan(&at, &row("a.pdf", "application/pdf", Kind::File)), Plan::Pdf);
        // a pipe that calls itself something else is never opened
        for name in ["a.zip", "a.png", "a.txt"] {
            for kind in [Kind::Fifo, Kind::Socket, Kind::CharDevice, Kind::BlockDevice] {
                let mut r = row(name, "text/plain", kind);
                assert_eq!(plan(&at, &r), Plan::Info);
                r.entry.kind = Kind::Symlink;
                r.entry.target_kind = Some(kind);
                assert_eq!(plan(&at, &r), Plan::Info);
            }
        }
    }
}
