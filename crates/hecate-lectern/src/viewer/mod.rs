//! [`Viewer`]: one open PDF, as an app embeds it. It knows where the reader is, asks the engine for
//! what is on screen and takes back what isn't, and its [`view`](Viewer::view) draws the pages.
//!
//! The app hands every [`Message`] to [`Viewer::update`], runs the task it gives, and looks at
//! [`Viewer::events`] afterwards. Nothing here waits for the engine: a page shows its last picture,
//! or a coarse one, until the sharp one is there.

mod find;
mod form;
mod pictures;
mod select;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::iced::task::Handle as Running;
use haiiro_iced::iced::{Point, Size, Task};
use zeroize::Zeroizing;

use crate::engine::{
    Document, Error, Field, Info, Limits, OutlineItem, PageInfo, PageItems, PageText, Priority, Rect, Reply,
    Rotation, SearchOptions, Source, Target,
};
use crate::geometry::{ACTUAL, GAP, Geometry, SIDE};
use crate::stage::Gesture;

pub use find::{Find, Hit};
pub use pictures::{Picture, THUMB};
pub use select::{Caret, Move, Part, Selection};

/// How long after the last movement a page is drawn sharp.
const SETTLE: Duration = Duration::from_millis(60);
/// The zoom's ends, 1 being the paper's own size.
pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 16.;
/// How many places `H` goes back.
const MAX_JUMPS: usize = 100;
/// The most text that is copied, in characters.
const MAX_COPY: usize = 4_000_000;

/// How large the pages are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fit {
    /// As wide as the stage.
    Width,
    /// All of a page at once.
    Page,
    /// This many times the paper's own size.
    Zoom(f32),
}

/// How the pages are shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// One column to scroll through, or one page (or pair) at a time.
    pub continuous: bool,
    pub pairs: bool,
    pub fit: Fit,
    pub rotation: Rotation,
    pub dark: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            continuous: true,
            pairs: false,
            fit: Fit::Width,
            rotation: Rotation::None,
            dark: false,
        }
    }
}

/// A place to come back to: a page, and how far down it the stage begins, in parts of its height.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Spot {
    pub page: u32,
    pub down: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Kept by the open document alone, never logged.
    pub password: Option<Zeroizing<String>>,
    pub at: Option<Spot>,
    pub look: Look,
    /// Only pages to look at: no text, links or contents, and one reader.
    pub preview: bool,
    /// The stage and its pixels, when they are known already.
    pub stage: Option<Size>,
    pub density: Option<f32>,
}

/// A highlight, drawn over its page.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub id: u64,
    pub page: u32,
    pub rects: Vec<Rect>,
    pub colour: Colour,
    /// It carries a note, which a small square shows.
    pub note: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Colour {
    #[default]
    Gold,
    Foam,
    Rose,
}

/// What the app has to act on.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The pages are there.
    Opened,
    /// It asks for a password; `wrong` when the one it got isn't it.
    Locked {
        wrong: bool,
    },
    Failed(Error),
    /// A link was followed that leaves the file, or may not be followed.
    Link(Target),
    /// The text that was asked for.
    Copied(String),
    /// A mark was clicked.
    Mark(u64),
    /// A field of the form was clicked: its page and number, for [`Viewer::go_to_field`].
    Field(u32, u32),
    /// More pages were searched: the match that is shown may have another place among all.
    Found,
    /// Something was filled in, or it couldn't be.
    Filled,
    NotFilled(Error),
}

#[derive(Debug, Clone)]
pub struct Message {
    generation: u64,
    kind: Kind,
}

#[derive(Debug, Clone)]
enum Kind {
    Opened(Result<(Document, Vec<PageInfo>), Error>),
    Sizes(u32, Vec<PageInfo>),
    Outline(Vec<OutlineItem>),
    Drawn(u32, Result<Picture, Error>),
    Thumb(u32, Result<Picture, Error>),
    Text(u32, Result<Arc<PageText>, Error>),
    Items(u32, Result<Arc<PageItems>, Error>),
    Located(Result<crate::engine::Place, Error>),
    Found(find::Batch),
    Copied(Result<String, Error>),
    Fields(u32, Vec<Field>),
    Filled(u32, u32, Result<Vec<Field>, Error>),
    Settled,
    Stage(Gesture),
}

pub(crate) enum State {
    Opening,
    Locked { wrong: bool },
    Failed(Error),
    Open(Document),
}

/// A link with the letters that follow it.
#[derive(Debug, Clone, PartialEq)]
pub struct Hint {
    pub label: String,
    pub page: u32,
    pub rect: Rect,
    pub target: Target,
}

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy)]
enum What {
    Text,
    Items,
}

pub struct Viewer {
    /// Messages of a document that was open here before are dropped.
    generation: u64,
    path: PathBuf,
    pub(crate) state: State,
    preview: bool,
    events: Vec<Event>,
    look: Look,
    pub(crate) geometry: Geometry,
    labels: Vec<Option<String>>,
    outline: Option<Arc<Vec<OutlineItem>>>,

    pub(crate) stage: Size,
    /// Whether `stage` is the real one.
    sized: bool,
    /// Pixels in a logical pixel.
    density: f32,
    /// What is in the stage's middle, and at its top.
    pub(crate) x: f32,
    pub(crate) y: f64,
    page: u32,
    start: Option<Spot>,
    back: Vec<Spot>,
    forward: Vec<Spot>,

    /// Pages go by too fast to draw them all.
    fast: bool,
    /// The scale changes: the sharp pictures wait for it to stop.
    zooming: bool,
    speed: f32,
    moved: Instant,
    settle: Option<Running>,

    pub(crate) pictures: pictures::Pictures,
    broken: BTreeMap<u32, Error>,
    pub(crate) texts: HashMap<u32, Arc<PageText>>,
    pub(crate) items: HashMap<u32, Arc<PageItems>>,
    asked: HashMap<(What, u32), Running>,
    opening: Option<Running>,

    find: Option<Find>,
    finding: Option<Running>,
    find_count: u64,
    /// A match to bring into view once its page's text is there.
    show: Option<(u32, usize)>,

    selection: Option<Selection>,
    /// Where the pointer went down, and what that began.
    press: Option<Press>,
    hints: Vec<Hint>,
    marks: Arc<Vec<Mark>>,
    fields: form::Fields,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Press {
    /// On a link: follows it when let go in place.
    Link(Point),
    Select,
    /// Where there is nothing to select, the page moves along.
    Drag(Point),
    Mark(u64, Point),
    /// On a field of a form: its page and number.
    Field((u32, u32), Point),
}

/// Makes a task that stops when its handle is dropped.
fn stoppable<T: Send + 'static>(
    future: impl Future<Output = T> + Send + 'static,
    then: impl FnOnce(T) -> Kind + Send + 'static,
    generation: u64,
) -> (Task<Message>, Running) {
    let (task, handle) = Task::perform(future, move |out| Message {
        generation,
        kind: then(out),
    })
    .abortable();
    (task, handle.abort_on_drop())
}

fn next_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Viewer {
    pub fn open(path: impl Into<PathBuf>, options: Options) -> (Viewer, Task<Message>) {
        let path = path.into();
        let mut limits = Limits::default();
        if options.preview {
            limits.processes = 1;
        }
        let reply = Document::open(
            Source::Path(path.clone()),
            crate::engine::Options {
                password: options.password,
                limits,
            },
        );
        let mut viewer = Viewer {
            generation: 0,
            path,
            state: State::Opening,
            preview: options.preview,
            events: vec![],
            look: options.look,
            geometry: Geometry::default(),
            labels: vec![],
            outline: None,
            stage: options.stage.unwrap_or(Size::new(960., 720.)),
            sized: options.stage.is_some(),
            density: options.density.unwrap_or(1.),
            x: 0.,
            y: 0.,
            page: 0,
            start: options.at,
            back: vec![],
            forward: vec![],
            fast: false,
            zooming: false,
            speed: 0.,
            moved: Instant::now(),
            settle: None,
            pictures: pictures::Pictures::default(),
            broken: BTreeMap::new(),
            texts: HashMap::new(),
            items: HashMap::new(),
            asked: HashMap::new(),
            opening: None,
            find: None,
            finding: None,
            find_count: 0,
            show: None,
            selection: None,
            press: None,
            hints: vec![],
            marks: Arc::default(),
            fields: form::Fields::default(),
        };
        let task = viewer.await_document(reply);
        (viewer, task)
    }

    fn await_document(&mut self, reply: Reply<Document>) -> Task<Message> {
        self.generation = next_generation();
        let open = async move {
            let document = reply.await?;
            // the first pages' sizes come along, so that the first look is the right one
            let sizes = document.sizes(0..1024).await.unwrap_or_default();
            Ok((document, sizes))
        };
        let (task, handle) = stoppable(open, Kind::Opened, self.generation);
        self.opening = Some(handle);
        task
    }

    /// Reads the file again, because it changed on disk: the same place, the same look, and the
    /// password it was opened with. What is on screen stays until the new pages are there.
    pub fn reload(&mut self) -> Task<Message> {
        let Some(document) = self.document() else {
            return Task::none();
        };
        let reply = document.open_again(Source::Path(self.path.clone()));
        self.start = Some(self.spot());
        self.await_document(reply)
    }

    // ---- what it is ----

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn document(&self) -> Option<&Document> {
        match &self.state {
            State::Open(document) => Some(document),
            _ => None,
        }
    }

    pub fn info(&self) -> Option<&Info> {
        self.document().map(Document::info)
    }

    pub fn error(&self) -> Option<&Error> {
        match &self.state {
            State::Failed(e) => Some(e),
            _ => None,
        }
    }

    /// `Some(true)` after a wrong password.
    pub fn locked(&self) -> Option<bool> {
        match self.state {
            State::Locked { wrong } => Some(wrong),
            _ => None,
        }
    }

    /// Where it begins once it is open.
    pub fn starts_at(&self) -> Option<Spot> {
        self.start
    }

    pub fn is_opening(&self) -> bool {
        matches!(self.state, State::Opening)
    }

    pub fn page_count(&self) -> u32 {
        self.geometry.page_count()
    }

    /// The contents: `None` until they are read, empty when the file has none.
    pub fn outline(&self) -> Option<&Arc<Vec<OutlineItem>>> {
        self.outline.as_ref()
    }

    /// The number the file prints on a page, when it isn't simply its place in the file.
    pub fn label(&self, page: u32) -> Option<&str> {
        self.labels
            .get(page as usize)?
            .as_deref()
            .filter(|l| l.parse() != Ok(page + 1))
    }

    /// The page with this number on it, or in this place.
    pub fn page_named(&self, name: &str) -> Option<u32> {
        let labelled = self.labels.iter().position(|l| l.as_deref() == Some(name));
        labelled.map(|p| p as u32).or_else(|| {
            let n: u32 = name.parse().ok()?;
            (1..=self.page_count()).contains(&n).then(|| n - 1)
        })
    }

    /// The page being read.
    pub fn page(&self) -> u32 {
        self.page
    }

    /// The page being read, and the one beside it.
    pub fn shown_pages(&self) -> std::ops::Range<u32> {
        self.geometry.pages_of(self.geometry.row_of(self.page))
    }

    /// A page's size in millimetres.
    pub fn millimetres(&self, page: u32) -> (f32, f32) {
        let (w, h) = self.geometry.unturned(page);
        (w * 25.4 / 72., h * 25.4 / 72.)
    }

    pub fn look(&self) -> Look {
        self.look
    }

    pub fn zoom(&self) -> f32 {
        self.geometry.scale() / ACTUAL
    }

    /// What happened since the last time, oldest first.
    pub fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    pub fn set_marks(&mut self, marks: Vec<Mark>) {
        self.marks = Arc::new(marks);
    }

    /// Why a page can't be drawn.
    pub fn broken(&self, page: u32) -> Option<&Error> {
        self.broken.get(&page)
    }

    pub fn broken_pages(&self) -> usize {
        self.broken.len()
    }

    /// Gives a page that stopped the reader another try.
    pub fn try_again(&mut self, page: u32) -> Task<Message> {
        self.broken.remove(&page);
        if let Some(document) = self.document() {
            document.try_again(page);
        }
        self.refresh()
    }

    /// The first page on screen that isn't sharp yet.
    pub fn drawing(&self) -> Option<u32> {
        self.document()?;
        self.visible()
            .into_iter()
            .find(|p| !self.broken.contains_key(p) && !self.is_sharp(*p))
    }

    pub fn text(&self, page: u32) -> Option<&Arc<PageText>> {
        self.texts.get(&page)
    }

    pub fn page_items(&self, page: u32) -> Option<&Arc<PageItems>> {
        self.items.get(&page)
    }

    /// Whether a page on screen is only a picture of a page, as a scanner makes. `None` until
    /// that is known.
    pub fn is_scan(&self) -> Option<bool> {
        let page = self.page;
        let (text, items) = (self.texts.get(&page)?, self.items.get(&page)?);
        let (w, h) = self.geometry.unturned(page);
        let large = |r: &Rect| r.width() * r.height() >= 0.7 * w * h;
        Some(text.is_empty() && items.images.iter().any(large))
    }

    /// How far down the document the stage is, 0 to 1.
    pub fn progress(&self) -> f32 {
        let pages = self.page_count();
        if pages < 2 {
            return 0.;
        }
        let place = self.geometry.place(self.page);
        let down = ((self.y - place.y) / f64::from(place.height.max(1.))).clamp(0., 1.) as f32;
        ((self.page as f32 + down) / pages as f32).clamp(0., 1.)
    }

    // ---- moving ----

    pub fn spot(&self) -> Spot {
        let place = self.geometry.place(self.page);
        Spot {
            page: self.page,
            down: ((self.y - place.y) / f64::from(place.height.max(1.))) as f32,
        }
    }

    pub fn go_to_spot(&mut self, spot: Spot) -> Task<Message> {
        self.settle_at(spot);
        self.refresh()
    }

    fn settle_at(&mut self, spot: Spot) {
        self.page = spot.page.min(self.page_count().saturating_sub(1));
        let place = self.geometry.place(self.page);
        self.y = place.y + f64::from(spot.down.clamp(-1., 1.) * place.height);
        self.clamp();
    }

    /// Goes to the top of a page. Not a jump to come back from.
    pub fn go_to_page(&mut self, page: u32) -> Task<Message> {
        self.set_page(page);
        self.refresh()
    }

    fn set_page(&mut self, page: u32) {
        self.page = page.min(self.page_count().saturating_sub(1));
        self.y = self.geometry.place(self.page).y - f64::from(GAP);
        self.clamp();
    }

    /// Goes to a page and remembers where the reader was, for [`Viewer::go_back`].
    pub fn jump_to_page(&mut self, page: u32) -> Task<Message> {
        self.remember();
        self.go_to_page(page)
    }

    pub fn jump_to_spot(&mut self, spot: Spot) -> Task<Message> {
        self.remember();
        self.go_to_spot(spot)
    }

    pub fn remember(&mut self) {
        let spot = self.spot();
        if self.back.last() != Some(&spot) {
            self.back.push(spot);
        }
        if self.back.len() > MAX_JUMPS {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    /// False when there is nowhere to go back to.
    pub fn go_back(&mut self) -> (bool, Task<Message>) {
        let Some(spot) = self.back.pop() else {
            return (false, Task::none());
        };
        self.forward.push(self.spot());
        (true, self.go_to_spot(spot))
    }

    pub fn go_forward(&mut self) -> (bool, Task<Message>) {
        let Some(spot) = self.forward.pop() else {
            return (false, Task::none());
        };
        self.back.push(self.spot());
        (true, self.go_to_spot(spot))
    }

    /// The next or the previous page, or pair.
    pub fn turn(&mut self, by: i32) -> Task<Message> {
        let rows = self.geometry.row_count();
        let row = self.geometry.row_of(self.page).saturating_add_signed(by as isize);
        let page = self.geometry.pages_of(row.min(rows.saturating_sub(1))).start;
        self.go_to_page(page)
    }

    /// Goes to a page, or a part of one, without moving when it is on screen already.
    pub fn bring_in(&mut self, page: u32, rect: Option<Rect>) -> Task<Message> {
        let place = self.geometry.place(page);
        let on = rect.map(|r| self.geometry.on_page(page, r)).unwrap_or(Rect {
            left: 0.,
            top: 0.,
            right: place.width,
            bottom: place.height.min(self.stage.height / 2.),
        });
        let (top, bottom) = (place.y + f64::from(on.top), place.y + f64::from(on.bottom));
        let height = f64::from(self.stage.height);
        let margin = f64::from((self.stage.height / 8.).min(60.));
        if !self.look.continuous && self.geometry.row_of(page) != self.geometry.row_of(self.page) {
            self.page = page;
        }
        if top < self.y + margin || bottom > self.y + height - margin {
            self.y = top - height / 3.;
        }
        let half = self.stage.width / 2.;
        let (left, right) = (place.x + on.left, place.x + on.right);
        if left < self.x - half || right > self.x + half {
            self.x = (left + right) / 2.;
        }
        self.page = page;
        self.clamp();
        self.refresh()
    }

    /// Moves the pages under the stage. At the end of a page that is shown alone, the next.
    pub fn scroll_by(&mut self, dx: f32, dy: f32) -> Task<Message> {
        let now = Instant::now();
        let since = now.duration_since(self.moved).as_secs_f32().max(0.004);
        self.moved = now;
        let stages = dy.abs() / self.stage.height.max(1.);
        self.speed = if since > 0.25 {
            0.
        } else {
            0.6 * self.speed + 0.4 * stages / since
        };
        self.fast = self.speed > 4.;

        let before = self.y;
        self.x += dx;
        self.y += f64::from(dy);
        self.clamp();
        if self.look.continuous {
            self.find_page();
        } else if dy != 0. && (self.y - before).abs() < 0.5 {
            let row = self.geometry.row_of(self.page);
            if dy > 0. && row + 1 < self.geometry.row_count() {
                self.set_page(self.geometry.pages_of(row + 1).start);
            } else if dy < 0. && row > 0 {
                self.set_page(self.geometry.pages_of(row - 1).start);
                self.y = f64::MAX;
                self.clamp();
            }
        }
        let settle = if self.fast {
            self.settle_later()
        } else {
            Task::none()
        };
        Task::batch([settle, self.refresh()])
    }

    /// Moves a page that is wider than the stage sideways, and turns one that isn't.
    pub fn pan_or_turn(&mut self, dx: f32) -> Task<Message> {
        let before = self.x;
        self.x += dx;
        self.clamp();
        if self.x != before || before != 0. {
            return self.refresh();
        }
        self.turn(if dx > 0. { 1 } else { -1 })
    }

    /// Scrolls by parts of the stage: 1 is a screenful, with a line left to go on from.
    pub fn scroll_screens(&mut self, by: f32) -> Task<Message> {
        self.scroll_by(0., by * (self.stage.height - 48.).max(48.))
    }

    fn settle_later(&mut self) -> Task<Message> {
        let later = async { tokio::time::sleep(SETTLE).await };
        let (task, handle) = stoppable(later, |()| Kind::Settled, self.generation);
        self.settle = Some(handle);
        task
    }

    fn find_page(&mut self) {
        let row = self.geometry.row_at(self.y + f64::from(self.stage.height * 0.4));
        if row != self.geometry.row_of(self.page) {
            self.page = self.geometry.pages_of(row).start;
        }
    }

    /// Keeps the stage on the pages.
    fn clamp(&mut self) {
        let row = self.geometry.row_of(self.page);
        let (from, to) = if self.look.continuous {
            (0., self.geometry.height())
        } else {
            self.geometry.span(row)
        };
        let height = f64::from(self.stage.height);
        self.y = if to - from <= height {
            (from + to - height) / 2.
        } else {
            self.y.clamp(from, to - height)
        };
        let widest = self
            .rows_shown()
            .map(|r| self.geometry.row_width(r))
            .fold(0., f32::max);
        let slack = ((widest + 2. * SIDE - self.stage.width) / 2.).max(0.);
        // a hair of slack from rounding is not worth a sideways scroll
        self.x = if slack < 1. {
            0.
        } else {
            self.x.clamp(-slack, slack)
        };
    }

    fn rows_shown(&self) -> std::ops::Range<usize> {
        if self.look.continuous {
            self.geometry
                .rows_between(self.y, self.y + f64::from(self.stage.height))
        } else {
            let row = self.geometry.row_of(self.page);
            row..(row + 1).min(self.geometry.row_count())
        }
    }

    /// The pages on screen.
    pub fn visible(&self) -> Vec<u32> {
        let (top, bottom) = (self.y, self.y + f64::from(self.stage.height));
        self.rows_shown()
            .flat_map(|r| self.geometry.pages_of(r))
            .filter(|p| {
                let place = self.geometry.place(*p);
                place.y < bottom && place.bottom() > top
            })
            .collect()
    }

    // ---- the look ----

    pub fn set_look(&mut self, look: Look) -> Task<Message> {
        let was = self.look;
        self.look = look;
        let spot = self.spot();
        if look.pairs != was.pairs {
            self.geometry.set_pairs(look.pairs);
        }
        if look.rotation != was.rotation {
            self.geometry.set_rotation(look.rotation);
        }
        if (look.rotation, look.dark) != (was.rotation, was.dark) {
            self.forget_thumbs();
        }
        self.fit();
        self.settle_at(spot);
        Task::batch([self.refresh(), self.want_thumbs_again()])
    }

    /// Zooms in or out about a point of the stage, or its middle.
    pub fn zoom_by(&mut self, factor: f32, about: Option<Point>) -> Task<Message> {
        self.zoom_to(self.zoom() * factor, about)
    }

    pub fn zoom_to(&mut self, zoom: f32, about: Option<Point>) -> Task<Message> {
        if self.page_count() == 0 || !zoom.is_finite() {
            return Task::none();
        }
        let about = about.unwrap_or(Point::new(self.stage.width / 2., self.stage.height / 2.));
        let (x, y) = self.to_column(about);
        let held = self.geometry.page_at(x, y, true);
        self.look.fit = Fit::Zoom(zoom.clamp(MIN_ZOOM, MAX_ZOOM));
        let before = self.geometry.scale();
        self.fit();
        let grown = self.geometry.scale() / before.max(f32::EPSILON);
        if let Some((page, px, py)) = held {
            let place = self.geometry.place(page);
            self.x = place.x + px * grown - (about.x - self.stage.width / 2.);
            self.y = place.y + f64::from(py * grown) - f64::from(about.y);
        }
        self.clamp();
        self.zooming = true;
        Task::batch([self.settle_later(), self.refresh()])
    }

    fn fit(&mut self) {
        if self.page_count() == 0 {
            return;
        }
        let fitted = |whole| {
            self.geometry
                .fitting(self.page, self.stage.width, self.stage.height, whole)
        };
        let scale = match self.look.fit {
            Fit::Width => fitted(false),
            Fit::Page => fitted(true),
            Fit::Zoom(zoom) => zoom * ACTUAL,
        };
        // the engine draws no page larger than this
        let (w, h) = self.geometry.points(self.page);
        let most = crate::engine::MAX_PAGE_PIXELS as f32 / (w.max(h).max(1.) * self.density.max(1.));
        let scale = scale.clamp(0.01, (MAX_ZOOM * ACTUAL).min(most));
        if (scale - self.geometry.scale()).abs() > f32::EPSILON {
            self.geometry.set_scale(scale);
        }
    }

    pub fn density(&self) -> f32 {
        self.density
    }

    pub(crate) fn is_sized(&self, stage: Size) -> bool {
        self.sized && self.stage == stage
    }

    /// Pixels in a logical pixel, as the window says.
    pub fn set_density(&mut self, density: f32) -> Task<Message> {
        if density.is_finite() && density > 0. && density != self.density {
            self.density = density;
            self.fit();
            return self.refresh();
        }
        Task::none()
    }

    fn resize(&mut self, stage: Size) -> Task<Message> {
        if stage == self.stage && self.sized {
            return Task::none();
        }
        let spot = self.spot();
        let first = !self.sized;
        self.stage = stage;
        self.sized = true;
        self.fit();
        self.settle_at(spot);
        if first {
            return self.refresh();
        }
        self.zooming = true;
        Task::batch([self.settle_later(), self.refresh()])
    }

    /// From a point of the stage to one of the column of pages.
    fn to_column(&self, at: Point) -> (f32, f64) {
        (at.x - self.stage.width / 2. + self.x, self.y + f64::from(at.y))
    }

    /// The page under a point of the stage, and the point of the page in its own points.
    pub fn page_under(&self, at: Point, near: bool) -> Option<(u32, f32, f32)> {
        let (x, y) = self.to_column(at);
        let (page, px, py) = self.geometry.page_at(x, y, near)?;
        let (px, py) = self.geometry.off_page(page, px, py);
        Some((page, px, py))
    }

    // ---- what the engine and the stage say ----

    pub fn update(&mut self, message: Message) -> Task<Message> {
        if message.generation != self.generation {
            return Task::none();
        }
        match message.kind {
            Kind::Opened(result) => self.opened(result),
            Kind::Sizes(from, sizes) => self.learn(from, &sizes),
            Kind::Outline(items) => {
                self.outline = Some(Arc::new(items));
                Task::none()
            }
            Kind::Drawn(page, result) => {
                self.pictures.drawing.remove(&page);
                match result {
                    Ok(picture) => self.pictures.put(page, picture),
                    Err(e) => self.failed(page, e),
                }
                self.refresh()
            }
            Kind::Thumb(page, result) => {
                self.pictures.thumbing.remove(&page);
                match result {
                    Ok(picture) => self.pictures.put_thumb(page, picture),
                    Err(Error::Cancelled | Error::Closed) => {}
                    Err(_) => self.pictures.no_thumb(page),
                }
                self.want_thumbs_again()
            }
            Kind::Text(page, result) => {
                self.asked.remove(&(What::Text, page));
                // a page whose text can't be read is a page without text, for the reader
                let text = result.unwrap_or_default();
                self.texts.insert(page, text);
                self.show_match()
            }
            Kind::Items(page, result) => {
                self.asked.remove(&(What::Items, page));
                self.items.insert(page, result.unwrap_or_default());
                Task::none()
            }
            Kind::Located(Ok(place)) => {
                self.remember();
                self.set_page(place.page);
                if let Some(y) = place.y {
                    let x = place.x.unwrap_or(0.);
                    let r = self.geometry.on_page(place.page, Rect::new(x, y, x, y));
                    self.y = self.geometry.place(place.page).y + f64::from(r.top - GAP);
                    self.clamp();
                }
                self.refresh()
            }
            Kind::Located(Err(_)) => Task::none(),
            Kind::Found(batch) => self.found(batch),
            Kind::Copied(result) => {
                match result {
                    Ok(text) => self.events.push(Event::Copied(text)),
                    Err(e) => tracing::warn!("copying: {e}"),
                }
                Task::none()
            }
            Kind::Fields(page, fields) => self.fields_read(page, fields),
            Kind::Filled(page, id, result) => self.filled_in(page, id, result),
            Kind::Settled => {
                self.settle = None;
                self.fast = false;
                self.zooming = false;
                self.refresh()
            }
            Kind::Stage(gesture) => self.gesture(gesture),
        }
    }

    pub(crate) fn message(&self, gesture: Gesture) -> Message {
        Message {
            generation: self.generation,
            kind: Kind::Stage(gesture),
        }
    }

    fn failed(&mut self, page: u32, error: Error) {
        if !matches!(error, Error::Cancelled | Error::Closed) {
            self.broken.insert(page, error);
        }
    }

    fn opened(&mut self, result: Result<(Document, Vec<PageInfo>), Error>) -> Task<Message> {
        self.opening = None;
        let (document, sizes) = match result {
            Ok(opened) => opened,
            Err(e) => {
                // a file that is being written again reads as broken for a moment
                if self.document().is_some() {
                    tracing::info!("{}: not read again: {e}", self.path.display());
                    return Task::none();
                }
                self.state = match e {
                    Error::Password { wrong } => State::Locked { wrong },
                    e => State::Failed(e),
                };
                self.events.push(match &self.state {
                    State::Locked { wrong } => Event::Locked { wrong: *wrong },
                    State::Failed(e) => Event::Failed(e.clone()),
                    _ => return Task::none(),
                });
                return Task::none();
            }
        };
        let pages = document.page_count();
        let first = sizes.first().map_or((612., 792.), |p| (p.width, p.height));
        let mut all = vec![first; pages as usize];
        for (have, page) in all.iter_mut().zip(&sizes) {
            *have = (page.width, page.height);
        }
        self.labels = sizes.iter().map(|s| s.label.clone()).collect();
        self.geometry = Geometry::new(all, self.look.rotation, self.look.pairs, 1.);
        self.asked.clear();
        self.texts.clear();
        self.items.clear();
        self.broken.clear();
        self.pictures.start_over();
        self.selection = None;
        self.hints.clear();
        let spot = self.start.take().unwrap_or(Spot { page: 0, down: -1. });
        self.page = spot.page.min(pages.saturating_sub(1));
        self.fit();
        self.settle_at(spot);
        self.state = State::Open(document.clone());
        self.events.push(Event::Opened);
        let mut tasks = vec![self.refresh()];
        if !self.preview {
            let generation = self.generation;
            tasks.push(Task::perform(document.outline(), move |r| Message {
                generation,
                kind: Kind::Outline(r.unwrap_or_default()),
            }));
        }
        tasks.push(self.find_fields());
        tasks.push(self.ask_sizes(sizes.len() as u32));
        if let Some(find) = &self.find {
            let (text, options) = (find.text.clone(), find.options);
            tasks.push(self.search(&text, options));
        }
        Task::batch(tasks)
    }

    /// The sizes of the pages after the first thousand.
    fn ask_sizes(&self, from: u32) -> Task<Message> {
        let Some(document) = self.document().filter(|d| from < d.page_count()) else {
            return Task::none();
        };
        let generation = self.generation;
        Task::perform(document.sizes(from..from + 1024), move |r| Message {
            generation,
            kind: Kind::Sizes(from, r.unwrap_or_default()),
        })
    }

    fn learn(&mut self, from: u32, sizes: &[PageInfo]) -> Task<Message> {
        self.labels.resize(from as usize, None);
        self.labels.extend(sizes.iter().map(|s| s.label.clone()));
        let spot = self.spot();
        if self.geometry.learn(from, sizes) {
            self.fit();
            self.settle_at(spot);
        }
        let next = from + (sizes.len() as u32).max(1024);
        Task::batch([self.refresh(), self.ask_sizes(next)])
    }

    /// Asks for what is on screen and beside it, and takes back the rest.
    pub(crate) fn refresh(&mut self) -> Task<Message> {
        let Some(document) = self.document().cloned() else {
            return Task::none();
        };
        if !self.sized {
            // the stage says how large it is with its first frame
            return Task::none();
        }
        let visible = self.visible();
        let near: Vec<u32> = match (visible.first(), visible.last()) {
            (Some(first), Some(last)) => {
                let rows = self.geometry.row_of(*first).saturating_sub(1)..self.geometry.row_of(*last) + 2;
                rows.flat_map(|r| self.geometry.pages_of(r))
                    .filter(|p| !visible.contains(p))
                    .collect()
            }
            _ => vec![],
        };
        let mut tasks = vec![self.draw_pages(&document, &visible, &near)];
        if !self.preview && !self.fast {
            for page in &visible {
                tasks.push(self.ask(&document, What::Text, *page, Priority::Soon));
                tasks.push(self.ask(&document, What::Items, *page, Priority::Soon));
            }
        }
        let keep: HashSet<u32> = visible.iter().chain(&near).copied().collect();
        let shown = self.show.map(|(page, _)| page);
        self.asked
            .retain(|(_, page), _| keep.contains(page) || Some(*page) == shown);
        let busy = self.selection.map(|s| s.head.page);
        let wanted = |page: &u32| keep.contains(page) || Some(*page) == shown || Some(*page) == busy;
        self.texts.retain(|page, _| wanted(page));
        self.items.retain(|page, _| wanted(page));
        self.lay_hits();
        Task::batch(tasks)
    }

    fn ask(&mut self, document: &Document, what: What, page: u32, priority: Priority) -> Task<Message> {
        let have = match what {
            What::Text => self.texts.contains_key(&page),
            What::Items => self.items.contains_key(&page),
        };
        if have || self.asked.contains_key(&(what, page)) {
            return Task::none();
        }
        let (task, handle) = match what {
            What::Text => stoppable(
                document.text(page, priority),
                move |r| Kind::Text(page, r),
                self.generation,
            ),
            What::Items => stoppable(
                document.items(page, priority),
                move |r| Kind::Items(page, r.map(Arc::new)),
                self.generation,
            ),
        };
        self.asked.insert((what, page), handle);
        task
    }

    // ---- pointer ----

    fn gesture(&mut self, gesture: Gesture) -> Task<Message> {
        match gesture {
            Gesture::Resized(size) => self.resize(size),
            Gesture::Scrolled { dx, dy } => self.scroll_by(dx, dy),
            Gesture::Zoomed { factor, about } => self.zoom_by(factor, Some(about)),
            Gesture::Pressed { at, count, extend } => self.pressed(at, count, extend),
            Gesture::Dragged(at) => self.dragged(at),
            Gesture::Released(at) => self.released(at),
            Gesture::Tapped { at, count } => {
                if count == 2 {
                    let mut look = self.look;
                    look.fit = if look.fit == Fit::Width {
                        Fit::Page
                    } else {
                        Fit::Width
                    };
                    return self.set_look(look);
                }
                if let Some(target) = self.link_under(at) {
                    return self.follow(target);
                }
                if let Some((page, id)) = self.field_under(at) {
                    self.events.push(Event::Field(page, id));
                } else if let Some(mark) = self.mark_under(at) {
                    self.events.push(Event::Mark(mark));
                } else {
                    self.selection = None;
                }
                Task::none()
            }
        }
    }

    fn pressed(&mut self, at: Point, count: u8, extend: bool) -> Task<Message> {
        if self.document().is_none() {
            return Task::none();
        }
        self.press = Some(if count == 1 && !extend && self.link_under(at).is_some() {
            Press::Link(at)
        } else if let Some(field) = self.field_under(at).filter(|_| !extend) {
            Press::Field(field, at)
        } else if let Some(mark) = self.mark_under(at).filter(|_| count == 1 && !extend) {
            self.start_selecting(at, count, extend);
            Press::Mark(mark, at)
        } else if self.start_selecting(at, count, extend) {
            Press::Select
        } else {
            self.selection = None;
            Press::Drag(at)
        });
        Task::none()
    }

    fn dragged(&mut self, at: Point) -> Task<Message> {
        match self.press {
            Some(Press::Link(from) | Press::Mark(_, from) | Press::Field(_, from))
                if from.distance(at) < 5. =>
            {
                Task::none()
            }
            Some(Press::Link(from) | Press::Field(_, from)) => {
                self.press = Some(if self.start_selecting(from, 1, false) {
                    Press::Select
                } else {
                    Press::Drag(from)
                });
                self.dragged(at)
            }
            Some(Press::Mark(..)) => {
                self.press = Some(Press::Select);
                self.dragged(at)
            }
            Some(Press::Select) => {
                self.select_to(at);
                // past the edge the pages come along
                let over = if at.y < 0. {
                    at.y
                } else {
                    (at.y - self.stage.height).max(0.)
                };
                if over != 0. {
                    return self.scroll_by(0., over.clamp(-60., 60.));
                }
                Task::none()
            }
            Some(Press::Drag(from)) => {
                self.press = Some(Press::Drag(at));
                self.scroll_by(from.x - at.x, from.y - at.y)
            }
            None => Task::none(),
        }
    }

    fn released(&mut self, at: Point) -> Task<Message> {
        match self.press.take() {
            Some(Press::Link(from)) if from.distance(at) < 5. => {
                self.selection = None;
                match self.link_under(at) {
                    Some(target) => self.follow(target),
                    None => Task::none(),
                }
            }
            Some(Press::Mark(id, _)) => {
                self.selection = None;
                self.events.push(Event::Mark(id));
                Task::none()
            }
            Some(Press::Field((page, id), _)) => {
                self.selection = None;
                self.events.push(Event::Field(page, id));
                Task::none()
            }
            Some(Press::Select) => {
                // a click that marked nothing takes the old marking away
                self.selection = self.selection.filter(|s| !s.is_empty());
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn mark_under(&self, at: Point) -> Option<u64> {
        let (page, x, y) = self.page_under(at, false)?;
        self.marks
            .iter()
            .filter(|m| m.page == page)
            .find(|m| m.rects.iter().any(|r| r.contains(x, y)))
            .map(|m| m.id)
    }

    // ---- links ----

    pub fn link_under(&self, at: Point) -> Option<Target> {
        let (page, x, y) = self.page_under(at, false)?;
        // the last one lies on top
        self.items
            .get(&page)?
            .links
            .iter()
            .rev()
            .find(|l| l.rects.iter().any(|r| r.contains(x, y)))
            .map(|l| l.target.clone())
    }

    /// Goes where a link leads, or tells the app when that is outside the file.
    pub fn follow(&mut self, target: Target) -> Task<Message> {
        match target {
            Target::Page(dest) => {
                let Some(document) = self.document() else {
                    return Task::none();
                };
                let generation = self.generation;
                Task::perform(document.locate(dest), move |r| Message {
                    generation,
                    kind: Kind::Located(r),
                })
            }
            Target::Nowhere => Task::none(),
            target => {
                self.events.push(Event::Link(target));
                Task::none()
            }
        }
    }

    /// Puts letters on the links on screen. False when there are none.
    pub fn show_hints(&mut self) -> bool {
        let mut found: Vec<(u32, Rect, Target)> = vec![];
        for page in self.visible() {
            let Some(items) = self.items.get(&page) else {
                continue;
            };
            let place = self.geometry.place(page);
            for link in &items.links {
                let Some(first) = link.rects.first() else { continue };
                let on = self.geometry.on_page(page, *first);
                let (top, bottom) = (place.y + f64::from(on.top), place.y + f64::from(on.bottom));
                let seen = bottom > self.y && top < self.y + f64::from(self.stage.height);
                if seen && link.target != Target::Nowhere {
                    found.push((page, *first, link.target.clone()));
                }
            }
        }
        found.truncate(HINT_KEYS.len() * HINT_KEYS.len());
        let labels = hint_labels(found.len());
        self.hints = found
            .into_iter()
            .zip(labels)
            .map(|((page, rect, target), label)| Hint {
                label,
                page,
                rect,
                target,
            })
            .collect();
        !self.hints.is_empty()
    }

    pub fn hints(&self) -> &[Hint] {
        &self.hints
    }

    pub fn hide_hints(&mut self) {
        self.hints.clear();
    }

    // ---- find ----

    pub fn find(&self) -> Option<&Find> {
        self.find.as_ref()
    }

    /// Looks for a text from the page being read on. An empty one ends the search.
    pub fn search(&mut self, text: &str, options: SearchOptions) -> Task<Message> {
        self.finding = None;
        self.show = None;
        let Some(document) = self.document().cloned() else {
            return Task::none();
        };
        if text.trim().is_empty() {
            self.find = None;
            return Task::none();
        }
        self.find_count += 1;
        let from = self.page;
        self.find = Some(Find::new(
            text,
            options,
            from,
            document.page_count(),
            self.find_count,
        ));
        let (id, generation) = (self.find_count, self.generation);
        let batches = find::run(document, text.to_owned(), options, from, id);
        let (task, handle) = Task::run(batches, move |batch| Message {
            generation,
            kind: Kind::Found(batch),
        })
        .abortable();
        self.finding = Some(handle.abort_on_drop());
        task
    }

    pub fn end_search(&mut self) {
        self.find = None;
        self.finding = None;
        self.show = None;
    }

    fn found(&mut self, batch: find::Batch) -> Task<Message> {
        let Some(find) = &mut self.find else {
            return Task::none();
        };
        if !find.take(batch) {
            return Task::none();
        }
        if find.is_done() {
            self.finding = None;
        }
        self.events.push(Event::Found);
        // the first one is shown as soon as it is there
        let first = find.at().is_none().then(|| find.first()).flatten();
        self.lay_hits();
        match first {
            Some(hit) => self.go_to_hit(hit),
            None => Task::none(),
        }
    }

    /// The next match, or the one before; around the ends of the file.
    pub fn next_hit(&mut self, forward: bool) -> Task<Message> {
        match self.find.as_ref().and_then(|f| f.step(forward)) {
            Some(hit) => self.go_to_hit(hit),
            None => Task::none(),
        }
    }

    pub fn go_to_hit(&mut self, hit: Hit) -> Task<Message> {
        if let Some(find) = &mut self.find {
            find.set_at(hit);
        }
        self.show = Some((hit.page, hit.index));
        if self.texts.contains_key(&hit.page) {
            return self.show_match();
        }
        let Some(document) = self.document().cloned() else {
            return Task::none();
        };
        let ask = self.ask(&document, What::Text, hit.page, Priority::Now);
        let go = if self.visible().contains(&hit.page) {
            Task::none()
        } else {
            self.go_to_page(hit.page)
        };
        Task::batch([ask, go])
    }

    fn show_match(&mut self) -> Task<Message> {
        self.lay_hits();
        let Some((page, index)) = self.show else {
            return Task::none();
        };
        let Some(text) = self.texts.get(&page) else {
            return Task::none();
        };
        self.show = None;
        let range = self.find.as_ref().and_then(|f| f.range(Hit { page, index }));
        let rect = range.and_then(|r| text.rects(r).first().copied());
        self.bring_in(page, rect)
    }

    fn lay_hits(&mut self) {
        if let Some(find) = &mut self.find {
            find.lay(&self.texts);
        }
    }
}

/// The keys under the fingers first.
const HINT_KEYS: [char; 25] = [
    'a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l', 'e', 'r', 'u', 'i', 'o', 'w', 'n', 'm', 'v', 'c', 't', 'y',
    'b', 'p', 'x', 'z',
];

/// One letter each, or two when there are more links than letters.
fn hint_labels(count: usize) -> Vec<String> {
    if count <= HINT_KEYS.len() {
        return HINT_KEYS[..count].iter().map(char::to_string).collect();
    }
    HINT_KEYS
        .iter()
        .flat_map(|a| HINT_KEYS.iter().map(move |b| format!("{a}{b}")))
        .take(count)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_are_short_and_never_begin_another() {
        assert_eq!(hint_labels(3), ["a", "s", "d"]);
        let many = hint_labels(100);
        assert_eq!(many.len(), 100);
        assert!(many.iter().all(|l| l.len() == 2));
        let unique: HashSet<_> = many.iter().collect();
        assert_eq!(unique.len(), 100);
    }
}
