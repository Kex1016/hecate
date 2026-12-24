//! The gallery (plan part 10d, the ScryGallery and ScrySingle boards): a folder's pictures,
//! video and audio in the order Satchel sorts it, a cursor, a filter, marks, and the
//! thumbnails, read from (and written to) the freedesktop thumbnail cache Satchel and GTK use.
//!
//! - [`Gallery`] is the model: what is listed, what is shown (the kind and name filters), the
//!   cursor and the selection. Pure, no I/O.
//! - [`list`] reads a folder (on a worker) and sorts it.
//! - [`Thumbs`] makes thumbnails on two worker threads, the ones on screen first.
//! - [`view`] draws the grid and the single view's strip.

pub mod view;

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

use haiiro_iced::iced::widget::image::Handle;
use hecate_preview::gallery;
use hecate_preview::mime::MimeDb;
use hecate_preview::thumbs;
use hecate_scry::font;

use crate::app::config::{Sort, SortBy};

/// What a file of the gallery is: hecate-preview's media, or a font, which is Scry's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Video,
    Audio,
    Font,
}

impl From<gallery::Kind> for Kind {
    fn from(k: gallery::Kind) -> Kind {
        match k {
            gallery::Kind::Image => Kind::Image,
            gallery::Kind::Video => Kind::Video,
            gallery::Kind::Audio => Kind::Audio,
        }
    }
}

/// One file of the folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub kind: Kind,
    pub mime: String,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
}

impl Item {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// The kinds the gallery can show (the "show" choice).
pub const SHOW: [&str; 4] = ["everything", "pictures", "video", "audio"];
/// Thumbnail sizes (the "size" choice), as the tile's width in logical pixels.
pub const SIZES: [(&str, f32); 3] = [("small", 168.), ("medium", 236.), ("large", 340.)];

fn shows(show: usize, k: Kind) -> bool {
    match show {
        1 => k == Kind::Image,
        2 => k == Kind::Video,
        3 => k == Kind::Audio,
        _ => true,
    }
}

/// The gallery's state.
#[derive(Debug, Clone, Default)]
pub struct Gallery {
    /// The folder, when the gallery is one (not a list of files given on the command line).
    pub dir: Option<PathBuf>,
    items: Vec<Item>,
    /// Indices into `items` that pass the filters, in order.
    shown: Vec<usize>,
    /// Index into `shown`.
    cursor: usize,
    pub marks: HashSet<PathBuf>,
    /// Index into [`SHOW`].
    pub show: usize,
    /// Narrows by name (smart case: case matters once it has an upper-case letter).
    pub filter: Option<String>,
    /// Index into [`SIZES`].
    pub size: usize,
    /// The grid's first visible row.
    pub top_row: usize,
}

impl Gallery {
    pub fn new(dir: Option<PathBuf>, items: Vec<Item>) -> Gallery {
        let mut g = Gallery {
            dir,
            items,
            size: 1,
            ..Default::default()
        };
        g.refilter(None);
        g
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Whether this is a gallery of fonts.
    pub fn fonts_only(&self) -> bool {
        !self.items.is_empty() && self.items.iter().all(|i| i.kind == Kind::Font)
    }

    /// How many files are shown.
    pub fn len(&self) -> usize {
        self.shown.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn get(&self, i: usize) -> Option<&Item> {
        self.shown.get(i).map(|&j| &self.items[j])
    }

    pub fn current(&self) -> Option<&Item> {
        self.get(self.cursor)
    }

    /// The shown files' paths, in order (for decode-ahead).
    pub fn paths(&self) -> Vec<PathBuf> {
        self.shown.iter().map(|&j| self.items[j].path.clone()).collect()
    }

    pub fn position_of(&self, path: &Path) -> Option<usize> {
        self.shown.iter().position(|&j| self.items[j].path == path)
    }

    /// Put the cursor on `i` (clamped).
    pub fn set_cursor(&mut self, i: usize) {
        self.cursor = i.min(self.shown.len().saturating_sub(1));
    }

    /// Move by `by` files, stopping at the ends. Returns whether it moved.
    pub fn step(&mut self, by: i64) -> bool {
        if self.shown.is_empty() {
            return false;
        }
        let last = self.shown.len() as i64 - 1;
        let to = (self.cursor as i64 + by).clamp(0, last) as usize;
        let moved = to != self.cursor;
        self.cursor = to;
        moved
    }

    /// Move by `by` files, going round at the ends (the slideshow).
    pub fn step_round(&mut self, by: i64) {
        if self.shown.is_empty() {
            return;
        }
        let n = self.shown.len() as i64;
        self.cursor = (self.cursor as i64 + by).rem_euclid(n) as usize;
    }

    fn matches(&self, it: &Item) -> bool {
        if !shows(self.show, it.kind) {
            return false;
        }
        match self.filter.as_deref().filter(|f| !f.is_empty()) {
            None => true,
            Some(f) => {
                let name = it.name();
                if f.chars().any(char::is_uppercase) {
                    name.contains(f)
                } else {
                    name.to_lowercase().contains(&f.to_lowercase())
                }
            }
        }
    }

    /// Re-apply the filters, keeping the cursor on `keep` (or the current file) when it is
    /// still shown, else on the nearest one before it.
    pub fn refilter(&mut self, keep: Option<&Path>) {
        let keep = keep
            .map(Path::to_path_buf)
            .or_else(|| self.current().map(|i| i.path.clone()));
        let old_index = keep
            .as_ref()
            .and_then(|p| self.items.iter().position(|i| &i.path == p));
        self.shown = (0..self.items.len())
            .filter(|&j| self.matches(&self.items[j]))
            .collect();
        self.cursor = match old_index {
            Some(j) => self
                .shown
                .iter()
                .position(|&s| s >= j)
                .map(|p| {
                    if self.shown[p] == j {
                        p
                    } else {
                        p.saturating_sub(1)
                    }
                })
                .unwrap_or(self.shown.len().saturating_sub(1)),
            None => 0,
        };
        self.top_row = 0;
    }

    pub fn set_show(&mut self, show: usize) {
        self.show = show % SHOW.len();
        self.refilter(None);
    }

    pub fn set_filter(&mut self, filter: Option<String>) {
        self.filter = filter.filter(|f| !f.is_empty());
        self.refilter(None);
    }

    pub fn toggle_mark(&mut self) {
        if let Some(p) = self.current().map(|i| i.path.clone())
            && !self.marks.remove(&p)
        {
            self.marks.insert(p);
        }
    }

    /// Mark (`Some(true)`), unmark (`Some(false)`) or invert (`None`) every shown file.
    pub fn mark_all(&mut self, on: Option<bool>) {
        for &j in &self.shown {
            let p = &self.items[j].path;
            let now = self.marks.contains(p);
            if on.unwrap_or(!now) {
                self.marks.insert(p.clone());
            } else {
                self.marks.remove(p);
            }
        }
    }

    /// What `d`, `y` act on: the marked files that still exist here, else the current one.
    pub fn targets(&self) -> Vec<PathBuf> {
        let marked: Vec<PathBuf> = self
            .items
            .iter()
            .filter(|i| self.marks.contains(&i.path))
            .map(|i| i.path.clone())
            .collect();
        if !marked.is_empty() {
            return marked;
        }
        self.current().map(|i| vec![i.path.clone()]).unwrap_or_default()
    }

    /// Forget files (trashed, gone).
    pub fn remove(&mut self, gone: &[PathBuf]) {
        let current = self.cursor;
        let keep = self.current().map(|i| i.path.clone());
        let keep_gone = keep.as_ref().is_some_and(|k| gone.contains(k));
        self.items.retain(|i| !gone.contains(&i.path));
        for p in gone {
            self.marks.remove(p);
        }
        if keep_gone {
            self.shown = (0..self.items.len())
                .filter(|&j| self.matches(&self.items[j]))
                .collect();
            self.cursor = current.min(self.shown.len().saturating_sub(1));
        } else {
            self.refilter(keep.as_deref());
        }
    }

    /// A file was renamed: same place in the list until the next listing.
    pub fn renamed(&mut self, from: &Path, to: &Path) {
        for i in &mut self.items {
            if i.path == from {
                i.path = to.to_path_buf();
            }
        }
        if self.marks.remove(from) {
            self.marks.insert(to.to_path_buf());
        }
    }

    pub fn tile_width(&self) -> f32 {
        SIZES[self.size.min(SIZES.len() - 1)].1
    }

    /// Keep the cursor's row inside `rows` visible rows of `columns`.
    pub fn scroll_to_cursor(&mut self, columns: usize, rows: usize) {
        let columns = columns.max(1);
        let rows = rows.max(1);
        let row = self.cursor / columns;
        if row < self.top_row {
            self.top_row = row;
        } else if row >= self.top_row + rows {
            self.top_row = row + 1 - rows;
        }
        let total = self.shown.len().div_ceil(columns);
        self.top_row = self.top_row.min(total.saturating_sub(rows));
    }

    /// Scroll the grid by `by` rows (the wheel), keeping the cursor inside.
    pub fn scroll(&mut self, by: i64, columns: usize, rows: usize) {
        let columns = columns.max(1);
        let total = self.shown.len().div_ceil(columns);
        let max_top = total.saturating_sub(rows.max(1));
        self.top_row = (self.top_row as i64 + by).clamp(0, max_top as i64) as usize;
        let row = self.cursor / columns;
        let col = self.cursor % columns;
        let row = row.clamp(self.top_row, self.top_row + rows.max(1) - 1);
        self.set_cursor(row * columns + col);
    }
}

/// Natural, alphabetical, by size, time, extension or mime, as Satchel sorts.
pub fn sort(items: &mut [Item], s: Sort) {
    let name_cmp = |a: &Item, b: &Item| {
        gallery::natural_cmp(
            a.path.file_name().unwrap_or_default(),
            b.path.file_name().unwrap_or_default(),
        )
    };
    items.sort_by(|a, b| {
        let primary = match s.by {
            SortBy::Natural => Ordering::Equal,
            SortBy::Alphabetical => a.name().to_lowercase().cmp(&b.name().to_lowercase()),
            SortBy::Size => a.bytes.cmp(&b.bytes),
            SortBy::Mtime => a.modified.cmp(&b.modified),
            SortBy::Btime => a.created.cmp(&b.created),
            SortBy::Extension => {
                let ext = |i: &Item| {
                    i.path
                        .extension()
                        .map(|e| e.to_string_lossy().to_lowercase())
                        .unwrap_or_default()
                };
                ext(a).cmp(&ext(b))
            }
            SortBy::Mime => a.mime.cmp(&b.mime),
        };
        primary.then_with(|| name_cmp(a, b))
    });
    if s.reverse {
        items.reverse();
    }
}

/// The viewable files of `dir`, sorted as `sort` says. Blocks.
pub fn list(dir: &Path, db: &MimeDb, s: Sort) -> std::io::Result<Vec<Item>> {
    let opts = gallery::Options {
        hidden: s.hidden,
        ..Default::default()
    };
    let mut items: Vec<Item> = gallery::list(dir, db, &opts)?
        .into_iter()
        .map(|e| item_of(e.path, e.kind.into(), e.mime.as_str().to_owned()))
        .collect();
    sort(&mut items, s);
    Ok(items)
}

fn item_of(path: PathBuf, kind: Kind, mime: String) -> Item {
    let md = std::fs::metadata(&path).ok();
    Item {
        bytes: md.as_ref().map_or(0, |m| m.len()),
        modified: md.as_ref().and_then(|m| m.modified().ok()),
        created: md.as_ref().and_then(|m| m.created().ok()),
        path,
        kind,
        mime,
    }
}

/// The font files of `dir`, sorted as `sort` says: what a font's folder strip shows. Blocks.
pub fn list_fonts(dir: &Path, db: &MimeDb, s: Sort) -> std::io::Result<Vec<Item>> {
    let mut items: Vec<Item> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter(|e| s.hidden || !e.file_name().as_encoded_bytes().starts_with(b"."))
        .map(|e| e.path())
        .filter(|p| font::is_font(p, "") && p.is_file())
        .map(|p| {
            let mime = font_mime(&p, db);
            item_of(p, Kind::Font, mime)
        })
        .collect();
    sort(&mut items, s);
    Ok(items)
}

fn font_mime(path: &Path, db: &MimeDb) -> String {
    path.file_name().and_then(|n| db.by_name(n)).map_or_else(
        || "font/ttf".to_owned(),
        |g| db.unalias(&g.mime).as_str().to_owned(),
    )
}

/// Files named on the command line, in that order (the ones Scry can't show are left out).
pub fn of_files(files: &[PathBuf], db: &MimeDb) -> Vec<Item> {
    files
        .iter()
        .filter_map(|p| {
            let mime = db.by_name(p.file_name()?).map(|g| db.unalias(&g.mime));
            if font::is_font(p, mime.as_ref().map_or("", |m| m.as_str())) {
                return Some(item_of(p.clone(), Kind::Font, font_mime(p, db)));
            }
            let mime = mime?;
            let kind = gallery::Kind::of(&mime, db)?.into();
            Some(item_of(p.clone(), kind, mime.as_str().to_owned()))
        })
        .collect()
}

/// A thumbnail, ready to draw.
#[derive(Debug, Clone)]
pub struct Thumb {
    pub handle: Handle,
    pub width: u32,
    pub height: u32,
    /// Seconds, for audio (from the tags).
    pub duration: Option<f64>,
}

/// What the gallery knows about a file's thumbnail.
#[derive(Debug, Clone)]
pub enum ThumbState {
    Pending,
    Ready(Arc<Thumb>),
    /// There is none to be had (no thumbnailer, a broken file): draw the file-type card.
    None,
}

struct Queue {
    wanted: Vec<(PathBuf, Kind)>,
    generation: u64,
}

/// Makes thumbnails off the UI thread: [`Thumbs::want`] replaces the queue with what is on
/// screen now (in order), and each result goes to `done`.
pub struct Thumbs {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    pub cache: HashMap<PathBuf, ThumbState>,
}

impl Thumbs {
    /// `workers` threads reading or making thumbnails at `size` in the cache at `root`. Video
    /// posters come from `poster` (ffmpegthumbnailer when installed).
    pub fn new(
        workers: usize,
        root: PathBuf,
        poster: Option<hecate_scry::PosterFn>,
        done: impl Fn(PathBuf, Option<Arc<Thumb>>) + Send + Sync + 'static,
    ) -> Thumbs {
        let queue = Arc::new((
            Mutex::new(Queue {
                wanted: Vec::new(),
                generation: 0,
            }),
            Condvar::new(),
        ));
        let done = Arc::new(done);
        for n in 0..workers {
            let queue = queue.clone();
            let root = root.clone();
            let poster = poster.clone();
            let done = done.clone();
            let _ = std::thread::Builder::new()
                .name(format!("scry-thumbs-{n}"))
                .spawn(move || {
                    loop {
                        let (path, kind) = {
                            let (lock, cv) = &*queue;
                            let mut q = lock.lock().unwrap();
                            while q.wanted.is_empty() {
                                q = cv.wait(q).unwrap();
                            }
                            q.wanted.remove(0)
                        };
                        let t = make(&root, &path, kind, poster.as_ref());
                        done(path, t.map(Arc::new));
                    }
                });
        }
        Thumbs {
            queue,
            cache: HashMap::new(),
        }
    }

    /// Ask for these (on screen first, then the ones around). Ones already known are skipped.
    pub fn want(&mut self, files: impl IntoIterator<Item = (PathBuf, Kind)>) {
        let mut wanted = Vec::new();
        for (p, k) in files {
            match self.cache.get(&p) {
                Some(ThumbState::Ready(_)) | Some(ThumbState::None) => {}
                Some(ThumbState::Pending) => wanted.push((p, k)),
                None => {
                    self.cache.insert(p.clone(), ThumbState::Pending);
                    wanted.push((p, k));
                }
            }
        }
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock().unwrap();
        // What was asked before and isn't wanted now goes back to unknown, so it is asked
        // again when it comes into view.
        for (p, _) in q.wanted.drain(..) {
            if !wanted.iter().any(|(w, _)| *w == p) && matches!(self.cache.get(&p), Some(ThumbState::Pending))
            {
                self.cache.remove(&p);
            }
        }
        q.wanted = wanted;
        q.generation += 1;
        cv.notify_all();
    }

    pub fn done(&mut self, path: PathBuf, t: Option<Arc<Thumb>>) {
        self.cache.insert(
            path,
            match t {
                Some(t) => ThumbState::Ready(t),
                None => ThumbState::None,
            },
        );
        // Keep memory bounded: a few hundred thumbnails at 256 px are ~100 MiB at most.
        if self.cache.len() > 900 {
            let drop: Vec<PathBuf> = self
                .cache
                .iter()
                .filter(|(_, s)| !matches!(s, ThumbState::Pending))
                .map(|(p, _)| p.clone())
                .take(300)
                .collect();
            for p in drop {
                self.cache.remove(&p);
            }
        }
    }

    pub fn get(&self, p: &Path) -> Option<&Arc<Thumb>> {
        match self.cache.get(p) {
            Some(ThumbState::Ready(t)) => Some(t),
            _ => None,
        }
    }

    pub fn is_none(&self, p: &Path) -> bool {
        matches!(self.cache.get(p), Some(ThumbState::None))
    }

    /// Forget a file's thumbnail (renamed, changed).
    pub fn forget(&mut self, p: &Path) {
        self.cache.remove(p);
    }
}

fn handle_of(rgba: Vec<u8>, w: u32, h: u32, duration: Option<f64>) -> Thumb {
    Thumb {
        handle: Handle::from_rgba(w, h, rgba),
        width: w,
        height: h,
        duration,
    }
}

/// One thumbnail: from the cache, else made (stills natively, video by `poster`, audio from
/// its cover). Blocks.
pub fn make(root: &Path, path: &Path, kind: Kind, poster: Option<&hecate_scry::PosterFn>) -> Option<Thumb> {
    let size = thumbs::Size::Large;
    match kind {
        Kind::Image => {
            let cached =
                thumbs::lookup(root, size, path).or_else(|| match thumbs::make_thumbnail(root, size, path) {
                    thumbs::Outcome::Made | thumbs::Outcome::Fresh => thumbs::lookup(root, size, path),
                    _ => None,
                });
            // Formats the cache can't hold (the native decoder can't read them) have no file:
            // mpv draws them in the viewer; here they get the card.
            let file = cached?;
            let s = hecate_scry::media::still_from_bytes(&std::fs::read(file).ok()?, path, size.pixels())?;
            Some(handle_of(s.rgba, s.width, s.height, None))
        }
        Kind::Video => {
            let s = hecate_scry::media::poster(root, size, path, poster)?;
            Some(handle_of(s.rgba, s.width, s.height, None))
        }
        Kind::Font => {
            let (w, h) = (size.pixels(), size.pixels() * 9 / 16);
            let b = font::thumbnail(path, w, h)?;
            Some(handle_of(b.rgba, b.width, b.height, None))
        }
        Kind::Audio => {
            let meta = hecate_scry::media::audio_meta(path);
            let duration = meta.as_ref().and_then(|m| m.duration).map(|d| d.as_secs_f64());
            match hecate_scry::media::cover_still(path, meta.as_ref(), size.pixels()) {
                Some(s) => Some(handle_of(s.rgba, s.width, s.height, duration)),
                None => Some(Thumb {
                    handle: Handle::from_rgba(1, 1, vec![0, 0, 0, 0]),
                    width: 0,
                    height: 0,
                    duration,
                }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, kind: Kind, bytes: u64) -> Item {
        Item {
            path: PathBuf::from("/p").join(name),
            kind,
            mime: String::new(),
            bytes,
            modified: None,
            created: None,
        }
    }

    fn g() -> Gallery {
        Gallery::new(
            Some("/p".into()),
            vec![
                item("a1.png", Kind::Image, 3),
                item("a2.mkv", Kind::Video, 1),
                item("a10.flac", Kind::Audio, 2),
                item("B.png", Kind::Image, 4),
            ],
        )
    }

    #[test]
    fn filters_keep_the_cursor_where_it_can() {
        let mut g = g();
        assert_eq!(g.len(), 4);
        g.set_cursor(3);
        g.set_show(1);
        assert_eq!(g.len(), 2);
        assert_eq!(g.current().unwrap().name(), "B.png");
        g.set_show(2);
        assert_eq!(g.current().unwrap().name(), "a2.mkv");
        g.set_show(0);
        assert_eq!(g.current().unwrap().name(), "a2.mkv");
        // Smart case.
        g.set_filter(Some("b".into()));
        assert_eq!(g.len(), 1);
        g.set_filter(Some("B".into()));
        assert_eq!(g.len(), 1);
        g.set_filter(Some("A".into()));
        assert_eq!(g.len(), 0);
        assert!(g.current().is_none());
        g.set_filter(None);
        assert_eq!(g.len(), 4);
    }

    #[test]
    fn steps_stop_at_the_ends_and_the_slideshow_goes_round() {
        let mut g = g();
        assert!(!g.step(-1));
        assert!(g.step(10));
        assert_eq!(g.cursor(), 3);
        g.step_round(1);
        assert_eq!(g.cursor(), 0);
        g.step_round(-1);
        assert_eq!(g.cursor(), 3);
    }

    #[test]
    fn marks_are_what_d_and_y_act_on() {
        let mut g = g();
        assert_eq!(g.targets(), vec![PathBuf::from("/p/a1.png")]);
        g.toggle_mark();
        g.set_cursor(3);
        g.toggle_mark();
        assert_eq!(g.targets().len(), 2);
        g.mark_all(None);
        assert_eq!(g.targets().len(), 2);
        assert!(!g.marks.contains(Path::new("/p/a1.png")));
        g.remove(&g.targets());
        assert_eq!(g.len(), 2);
        assert!(g.marks.is_empty());
        // The cursor was on B.png, which stays.
        assert_eq!(g.current().unwrap().name(), "B.png");
    }

    #[test]
    fn removing_the_current_file_keeps_the_place() {
        let mut g = g();
        g.set_cursor(1);
        g.remove(&[PathBuf::from("/p/a2.mkv")]);
        assert_eq!(g.current().unwrap().name(), "a10.flac");
        g.set_cursor(2);
        g.remove(&[PathBuf::from("/p/B.png")]);
        assert_eq!(g.current().unwrap().name(), "a10.flac");
    }

    #[test]
    fn sorts_as_satchel_does() {
        let mut items = g().items().to_vec();
        sort(&mut items, Sort::default());
        let names: Vec<String> = items.iter().map(Item::name).collect();
        assert_eq!(names, ["a1.png", "a2.mkv", "a10.flac", "B.png"]);
        sort(
            &mut items,
            Sort {
                by: SortBy::Size,
                reverse: true,
                hidden: false,
            },
        );
        let names: Vec<String> = items.iter().map(Item::name).collect();
        assert_eq!(names, ["B.png", "a1.png", "a10.flac", "a2.mkv"]);
    }

    #[test]
    fn a_finger_picks_a_tile_and_scrolls_the_grid() {
        let items: Vec<Item> = (0..40)
            .map(|i| item(&format!("{i}.png"), Kind::Image, 0))
            .collect();
        let mut g = Gallery::new(None, items);
        g.size = 0;
        let d = tempfile::tempdir().unwrap();
        let thumbs = Thumbs::new(0, d.path().into(), None, |_, _| {});
        let (lengths, layout) = (Default::default(), Default::default());
        let mut ui = haiiro_iced::testing::Ui::new(view::grid(&g, &thumbs, &lengths, &layout));
        let mut said = |steps: &[(char, f32, f32)]| format!("{:?}", ui.touches(0, steps));
        assert_eq!(said(&[('d', 40., 60.)]), "[]");
        assert_eq!(said(&[('u', 40., 60.)]), "[Pick(0)]");
        assert_eq!(
            said(&[('d', 50., 60.), ('u', 50., 60.)]),
            "[Pick(0), GridOpen(0)]"
        );
        // a row is 168 * 9 / 16 + 24 + 16 = 135px: it moves once the finger is past half of one
        let swipe = [
            ('d', 40., 190.),
            ('m', 40., 130.),
            ('m', 40., 110.),
            ('m', 40., 10.),
            ('u', 40., 10.),
        ];
        assert_eq!(said(&swipe), "[GridWheel(1.0)]");
    }

    #[test]
    fn the_grid_scrolls_to_the_cursor() {
        let items: Vec<Item> = (0..40)
            .map(|i| item(&format!("{i}.png"), Kind::Image, 0))
            .collect();
        let mut g = Gallery::new(None, items);
        g.set_cursor(35);
        g.scroll_to_cursor(6, 3);
        assert_eq!(g.top_row, 3);
        g.set_cursor(0);
        g.scroll_to_cursor(6, 3);
        assert_eq!(g.top_row, 0);
        g.scroll(10, 6, 3);
        assert_eq!(g.top_row, 4);
        assert_eq!(g.cursor() / 6, 4);
    }

    #[test]
    fn thumbnails_come_from_the_cache_and_are_made_on_a_miss() {
        let d = tempfile::tempdir().unwrap();
        let pic = d.path().join("p.png");
        image::RgbaImage::from_pixel(600, 300, image::Rgba([10, 20, 30, 255]))
            .save(&pic)
            .unwrap();
        let root = d.path().join("cache");
        let t = make(&root, &pic, Kind::Image, None).unwrap();
        assert_eq!((t.width, t.height), (256, 128));
        assert!(thumbs::lookup(&root, thumbs::Size::Large, &pic).is_some());
        // Without a poster maker a video has none.
        assert!(make(&root, &d.path().join("v.mkv"), Kind::Video, None).is_none());
    }

    #[test]
    fn a_folders_fonts_are_their_own_gallery() {
        let d = tempfile::tempdir().unwrap();
        for name in ["b10.ttf", "b2.otf", ".hidden.ttf", "pic.png", "notes.txt"] {
            std::fs::write(d.path().join(name), b"x").unwrap();
        }
        std::fs::create_dir(d.path().join("folder.ttf")).unwrap();
        let db = MimeDb::from_dirs::<PathBuf>(&[]);
        let items = list_fonts(d.path(), &db, Sort::default()).unwrap();
        let names: Vec<String> = items.iter().map(Item::name).collect();
        assert_eq!(names, ["b2.otf", "b10.ttf"]);
        assert!(items.iter().all(|i| i.kind == Kind::Font));
        // A font named on the command line is in the list too.
        let one = of_files(&[d.path().join("b2.otf")], &db);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].kind, Kind::Font);
    }

    #[test]
    #[ignore = "the font helper of the other tests"]
    fn serve_fonts() {
        hecate_scry::widget::font_helper::serve_as_a_test();
    }

    #[test]
    fn a_fonts_thumbnail_is_two_letters_it_draws_itself() {
        hecate_scry::widget::font_helper::use_test_helper(&["gallery::tests::serve_fonts"]);
        let font = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../resources/fonts/haiiro/Jacquard24-Regular.ttf"
        ));
        let d = tempfile::tempdir().unwrap();
        let t = make(d.path(), font, Kind::Font, None).unwrap();
        assert_eq!((t.width, t.height), (256, 144));
        std::fs::write(d.path().join("broken.ttf"), b"no").unwrap();
        assert!(make(d.path(), &d.path().join("broken.ttf"), Kind::Font, None).is_none());
    }
}
