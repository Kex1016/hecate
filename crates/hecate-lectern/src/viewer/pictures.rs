//! The pages' pictures: what is drawn, what is being drawn, and what is let go.

use std::collections::{HashMap, HashSet};

use haiiro_iced::iced::advanced::image::Handle;
use haiiro_iced::iced::task::Handle as Running;
use haiiro_iced::iced::{Size, Task};

use super::{Kind, Message, Viewer, stoppable};
use crate::dark;
use crate::engine::{Area, Document, Error, Priority, RenderRequest, Rotation};

/// A page with more pixels than this is drawn in parts, only around what is on screen.
const WHOLE: u64 = 8_000_000;
/// The parts' corners lie on this grid, so that a small move needs no new part.
const GRID: u32 = 256;
/// How wide a thumbnail is, in logical pixels.
pub const THUMB: f32 = 120.;
/// Thumbnails kept: about 25 MB of them.
const THUMBS: usize = 240;
/// Thumbnails drawn at the same time.
const THUMBS_AT_ONCE: usize = 4;

/// What a picture shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shape {
    /// All of the page in pixels, turned.
    size: (u32, u32),
    area: Option<Area>,
    rotation: Rotation,
    dark: bool,
    /// What was filled in when it was drawn.
    changes: u32,
}

#[derive(Debug, Clone)]
pub struct Picture {
    pub handle: Handle,
    pub(super) shape: Shape,
}

impl Picture {
    /// The part of the page it shows, each side from 0 to 1: left, top, width, height.
    pub(crate) fn part(&self) -> [f32; 4] {
        let (w, h) = (self.shape.size.0 as f32, self.shape.size.1 as f32);
        match self.shape.area {
            None => [0., 0., 1., 1.],
            Some(a) => [
                a.x as f32 / w,
                a.y as f32 / h,
                a.width as f32 / w,
                a.height as f32 / h,
            ],
        }
    }

    pub(crate) fn rotation(&self) -> Rotation {
        self.shape.rotation
    }
}

#[derive(Default)]
pub(crate) struct Pictures {
    sharp: HashMap<u32, Picture>,
    /// What was on screen before the sharp one, drawn below it: a large picture takes a frame or
    /// two to reach the graphics card, and the page must not blink meanwhile.
    before: HashMap<u32, Picture>,
    thumbs: HashMap<u32, Option<Picture>>,
    /// Pages whose thumbnail was used, the last one at the end.
    used: Vec<u32>,
    pub(super) drawing: HashMap<u32, (Shape, Running)>,
    pub(super) thumbing: HashMap<u32, Running>,
    /// The thumbnails that a list shows.
    wanted: Vec<u32>,
}

impl Pictures {
    /// The pictures of a page to lay on each other, the coarsest first.
    pub(crate) fn of(&self, page: u32) -> impl Iterator<Item = &Picture> {
        let thumb = self.thumbs.get(&page).and_then(Option::as_ref);
        thumb
            .into_iter()
            .chain(self.before.get(&page))
            .chain(self.sharp.get(&page))
    }

    pub(super) fn put(&mut self, page: u32, picture: Picture) {
        if let Some(old) = self.sharp.insert(page, picture) {
            self.before.insert(page, old);
        }
    }

    pub(super) fn put_thumb(&mut self, page: u32, picture: Picture) {
        self.thumbs.insert(page, Some(picture));
        self.used.retain(|p| *p != page);
        self.used.push(page);
        while self.used.len() > THUMBS {
            let old = self.used.remove(0);
            self.thumbs.remove(&old);
        }
    }

    pub(super) fn forget_thumb(&mut self, page: u32) {
        self.thumbs.remove(&page);
        self.thumbing.remove(&page);
        self.used.retain(|p| *p != page);
    }

    pub(super) fn no_thumb(&mut self, page: u32) {
        self.thumbs.insert(page, None);
    }

    /// Another document: the pictures of the old one stay below the new ones until they come.
    pub(super) fn start_over(&mut self) {
        self.before = std::mem::take(&mut self.sharp);
        self.thumbs.clear();
        self.used.clear();
        self.drawing.clear();
        self.thumbing.clear();
    }

    fn let_go(&mut self, keep: &HashSet<u32>) {
        self.sharp.retain(|p, _| keep.contains(p));
        self.before.retain(|p, _| keep.contains(p));
    }
}

/// Draws a page. The recolouring is done where the answer is waited for, not on the thread that
/// draws the window.
async fn draw(
    document: Document,
    page: u32,
    points: (f32, f32),
    shape: Shape,
    cell: u32,
    priority: Priority,
) -> Result<Picture, Error> {
    let request = RenderRequest {
        page,
        size: shape.size,
        area: shape.area,
        rotation: shape.rotation,
    };
    let mut image = document.render(request, priority).await?;
    if shape.dark {
        let items = document.items(page, priority).await.unwrap_or_default();
        let pictures = dark::pictures(&items.images, points, shape.rotation, shape.size, shape.area);
        dark::darken(&mut image, &pictures, cell);
    }
    Ok(Picture {
        handle: Handle::from_rgba(image.width, image.height, image.pixels),
        shape,
    })
}

impl Viewer {
    pub(super) fn is_sharp(&self, page: u32) -> bool {
        let want = self.shape(page);
        self.pictures
            .sharp
            .get(&page)
            .is_some_and(|p| self.serves(&p.shape, &want, page))
    }

    fn pixels(&self, page: u32) -> (u32, u32) {
        let place = self.geometry.place(page);
        let side = |s: f32| ((s * self.density).round() as u32).clamp(1, crate::engine::MAX_PAGE_PIXELS);
        (side(place.width), side(place.height))
    }

    /// The part of a page on screen, in its pixels, with `more` of the stage around it.
    fn on_screen(&self, page: u32, more: f32) -> Area {
        let place = self.geometry.place(page);
        let (w, h) = self.pixels(page);
        let Size { width, height } = self.stage;
        let cut = |from: f64, to: f64, len: u32| {
            let pixel = |v: f64| (v * f64::from(self.density)).clamp(0., f64::from(len)) as u32;
            let from = pixel(from) / GRID * GRID;
            let to = pixel(to).div_ceil(GRID).saturating_mul(GRID).min(len);
            (from, to.max(from + 1).min(len).max(1))
        };
        let left = f64::from(self.x - width / 2. - place.x);
        let top = self.y - place.y;
        let (mx, my) = (f64::from(width * more), f64::from(height * more));
        let (x, right) = cut(left - mx, left + f64::from(width) + mx, w);
        let (y, bottom) = cut(top - my, top + f64::from(height) + my, h);
        Area {
            x: x.min(right - 1),
            y: y.min(bottom - 1),
            width: right - x.min(right - 1),
            height: bottom - y.min(bottom - 1),
        }
    }

    fn shape(&self, page: u32) -> Shape {
        let size = self.pixels(page);
        let large = u64::from(size.0) * u64::from(size.1) > WHOLE;
        Shape {
            size,
            area: large.then(|| self.on_screen(page, 0.25)),
            rotation: self.look.rotation,
            dark: self.look.dark,
            changes: self.fields.changes(page),
        }
    }

    /// Whether a picture is as good as the one that would be drawn now.
    fn serves(&self, have: &Shape, want: &Shape, page: u32) -> bool {
        let same = Shape { area: None, ..*have } == Shape { area: None, ..*want };
        same && match have.area {
            None => true,
            Some(have) => {
                let need = self.on_screen(page, 0.);
                have.x <= need.x
                    && have.y <= need.y
                    && have.x + have.width >= need.x + need.width
                    && have.y + have.height >= need.y + need.height
            }
        }
    }

    pub(super) fn draw_pages(&mut self, document: &Document, visible: &[u32], near: &[u32]) -> Task<Message> {
        let keep: HashSet<u32> = visible.iter().chain(near).copied().collect();
        self.pictures.let_go(&keep);
        let mut tasks = vec![];
        let mut drawing = std::mem::take(&mut self.pictures.drawing);
        let waits = self.fast || self.zooming;
        for (page, priority) in visible
            .iter()
            .map(|p| (*p, Priority::Now))
            .chain(near.iter().map(|p| (*p, Priority::Soon)))
        {
            if self.broken.contains_key(&page) {
                continue;
            }
            let want = self.shape(page);
            let have = self.pictures.sharp.get(&page);
            if have.is_some_and(|p| self.serves(&p.shape, &want, page)) {
                continue;
            }
            if let Some((shape, running)) = drawing.remove(&page)
                && self.serves(&shape, &want, page)
            {
                self.pictures.drawing.insert(page, (shape, running));
                continue;
            }
            if waits {
                if priority == Priority::Now && have.is_none() {
                    tasks.push(self.ask_thumb(document, page, Priority::Now));
                }
                continue;
            }
            let (task, handle) = self.start(document, page, want, priority, Kind::Drawn);
            self.pictures.drawing.insert(page, (want, handle));
            tasks.push(task);
        }
        // what is left in `drawing` isn't wanted any more: dropping it stops it
        Task::batch(tasks)
    }

    fn start(
        &self,
        document: &Document,
        page: u32,
        shape: Shape,
        priority: Priority,
        then: fn(u32, Result<Picture, Error>) -> Kind,
    ) -> (Task<Message>, Running) {
        let cell = (self.density * 2.).round().max(1.) as u32;
        let drawn = draw(
            document.clone(),
            page,
            self.geometry.unturned(page),
            shape,
            cell,
            priority,
        );
        stoppable(drawn, move |r| then(page, r), self.generation)
    }

    // ---- thumbnails ----

    /// A page's thumbnail, if it is drawn. `None` inside when it can't be.
    pub fn thumb(&self, page: u32) -> Option<Option<&Picture>> {
        self.pictures.thumbs.get(&page).map(Option::as_ref)
    }

    /// Draws these pages' thumbnails, a few at a time, and forgets about others asked for before.
    pub fn want_thumbs(&mut self, pages: impl IntoIterator<Item = u32>) -> Task<Message> {
        let count = self.page_count();
        self.pictures.wanted = pages
            .into_iter()
            .filter(|p| *p < count)
            .take(THUMBS / 2)
            .collect();
        let Pictures { thumbing, wanted, .. } = &mut self.pictures;
        thumbing.retain(|p, _| wanted.contains(p));
        self.want_thumbs_again()
    }

    pub(super) fn want_thumbs_again(&mut self) -> Task<Message> {
        let Some(document) = self.document().cloned() else {
            return Task::none();
        };
        let wanted: Vec<u32> = self
            .pictures
            .wanted
            .iter()
            .filter(|p| !self.pictures.thumbs.contains_key(p) && !self.pictures.thumbing.contains_key(p))
            .take(THUMBS_AT_ONCE.saturating_sub(self.pictures.thumbing.len()))
            .copied()
            .collect();
        Task::batch(
            wanted
                .into_iter()
                .map(|page| self.ask_thumb(&document, page, Priority::Idle))
                .collect::<Vec<_>>(),
        )
    }

    fn ask_thumb(&mut self, document: &Document, page: u32, priority: Priority) -> Task<Message> {
        if self.pictures.thumbs.contains_key(&page) || self.pictures.thumbing.contains_key(&page) {
            return Task::none();
        }
        let (w, h) = self.geometry.points(page);
        // a page like a ribbon gets no taller than a tall page
        let scale = (THUMB / w).min(3. * THUMB / h) * self.density;
        let side = |s: f32| ((s * scale).round() as u32).max(1);
        let shape = Shape {
            size: (side(w), side(h)),
            area: None,
            rotation: self.look.rotation,
            dark: self.look.dark,
            changes: self.fields.changes(page),
        };
        let (task, handle) = self.start(document, page, shape, priority, Kind::Thumb);
        self.pictures.thumbing.insert(page, handle);
        task
    }

    /// The thumbnails show the look too.
    pub(super) fn forget_thumbs(&mut self) {
        self.pictures.thumbs.clear();
        self.pictures.thumbing.clear();
        self.pictures.used.clear();
    }
}
