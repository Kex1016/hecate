//! Directional focus: which part is nearest in a direction, and the iced operations that find
//! the panel's [`super::Item`]s, run their messages and scroll the focus into view.

use std::any::Any;

use iced::advanced::widget::operation::{Outcome, Scrollable};
use iced::advanced::widget::{self, Operation};
use iced::widget::scrollable::AbsoluteOffset;
use iced::{Rectangle, Task, Vector};

use super::input::{Cmd, Dir, Event, Id, Pad};

/// Room kept between a part scrolled into view and the scrollable's edge (the focus frame and
/// the tile's `»` sit just outside a tile).
const SCROLL_MARGIN: f32 = 40.;

/// Picks the part to move to from `from`, going `dir`, among `rects` (screen positions).
///
/// Left and right take the nearest part in the same row; past the row's end, right goes to the
/// first part of the next row and left to the last part of the row above. Up and down take the
/// nearest part that way, the one most in line first. `None`: stay.
pub fn pick(rects: &[Rectangle], from: usize, dir: Dir) -> Option<usize> {
    let cur = *rects.get(from)?;
    let others = || rects.iter().enumerate().filter(move |(i, _)| *i != from);
    match dir {
        Dir::Left | Dir::Right => {
            let right = dir == Dir::Right;
            let same_row = others()
                .filter(|(_, r)| overlap(cur.y, cur.height, r.y, r.height) > 0.)
                .filter(|(_, r)| beyond(cur, **r, dir))
                .min_by(|a, b| gap(cur, *a.1, dir).total_cmp(&gap(cur, *b.1, dir)))
                .map(|(i, _)| i);
            if same_row.is_some() {
                return same_row;
            }
            // the next row down (right) or up (left), whole rows only
            let row_dir = if right { Dir::Down } else { Dir::Up };
            let next = others()
                .filter(|(_, r)| overlap(cur.y, cur.height, r.y, r.height) <= 0.)
                .filter(|(_, r)| beyond(cur, **r, row_dir))
                .min_by(|a, b| gap(cur, *a.1, row_dir).total_cmp(&gap(cur, *b.1, row_dir)))?;
            let row = *next.1;
            others()
                .filter(|(_, r)| overlap(row.y, row.height, r.y, r.height) > 0.)
                .filter(|(_, r)| beyond(cur, **r, row_dir))
                .min_by(|a, b| {
                    let (ax, bx) = (a.1.x, b.1.x);
                    if right {
                        ax.total_cmp(&bx)
                    } else {
                        bx.total_cmp(&ax)
                    }
                })
                .map(|(i, _)| i)
        }
        Dir::Up | Dir::Down => others()
            .filter(|(_, r)| beyond(cur, **r, dir))
            .min_by(|a, b| score(cur, *a.1, dir).total_cmp(&score(cur, *b.1, dir)))
            .map(|(i, _)| i),
    }
}

/// How far the intervals `a..a+al` and `b..b+bl` overlap (negative: the gap between them).
fn overlap(a: f32, al: f32, b: f32, bl: f32) -> f32 {
    (a + al).min(b + bl) - a.max(b)
}

/// Whether `r` lies past `cur` going `dir` (its centre is further, and it doesn't start before
/// `cur`'s middle).
fn beyond(cur: Rectangle, r: Rectangle, dir: Dir) -> bool {
    let (c, rc) = (cur.center(), r.center());
    match dir {
        Dir::Right => rc.x > c.x + 0.5 && r.x >= c.x,
        Dir::Left => rc.x < c.x - 0.5 && r.x + r.width <= c.x,
        Dir::Down => rc.y > c.y + 0.5 && r.y >= c.y,
        Dir::Up => rc.y < c.y - 0.5 && r.y + r.height <= c.y,
    }
}

/// The empty space between `cur` and `r` going `dir` (0 when they touch or overlap).
fn gap(cur: Rectangle, r: Rectangle, dir: Dir) -> f32 {
    match dir {
        Dir::Right => r.x - (cur.x + cur.width),
        Dir::Left => cur.x - (r.x + r.width),
        Dir::Down => r.y - (cur.y + cur.height),
        Dir::Up => cur.y - (r.y + r.height),
    }
    .max(0.)
}

/// Up and down: the gap that way, plus twice how far off line the part is, plus a little for
/// the distance between the centres (so of two parts in line, the one under the middle wins).
fn score(cur: Rectangle, r: Rectangle, dir: Dir) -> f32 {
    let off = -overlap(cur.x, cur.width, r.x, r.width).min(0.);
    let centre = (cur.center().x - r.center().x).abs();
    gap(cur, r, dir) + 2. * off + 0.1 * centre
}

/// The new scroll offset (one axis) that shows `item` (content coordinates, `start..start+len`)
/// in a viewport of `view` at offset `offset` over content `content` long. `None`: it shows.
fn reveal(start: f32, len: f32, offset: f32, view: f32, content: f32) -> Option<f32> {
    let max = (content - view).max(0.);
    let want = if start - SCROLL_MARGIN < offset {
        start - SCROLL_MARGIN
    } else if start + len + SCROLL_MARGIN > offset + view {
        // too long to show whole: show its start
        if len + 2. * SCROLL_MARGIN > view {
            start - SCROLL_MARGIN
        } else {
            start + len + SCROLL_MARGIN - view
        }
    } else {
        return None;
    };
    let want = want.clamp(0., max);
    ((want - offset).abs() >= 0.5).then_some(want)
}

/// What a [`super::Item`] tells the operations about itself.
pub(super) struct Info<M> {
    pub id: Id,
    pub on_a: Option<M>,
    pub on_x: Option<M>,
    pub step: Option<(M, M)>,
    pub hold: bool,
}

struct Found<M> {
    id: Id,
    /// Where it is on the screen.
    screen: Rectangle,
    /// Where it is in its scrollable's content.
    local: Rectangle,
    /// The innermost scrollable around it.
    scroll: Option<usize>,
    on_a: Option<M>,
    on_x: Option<M>,
    step: Option<(M, M)>,
    hold: bool,
}

#[derive(Clone, Copy)]
struct Scroll {
    bounds: Rectangle,
    content: Rectangle,
    translation: Vector,
}

#[derive(Clone)]
enum Job {
    Move(Dir),
    A,
    X,
    Step(i8),
    Scroll(f32),
    Run(Id),
    First,
    Ensure,
}

type Wrap<M> = Box<dyn Fn(Event) -> M + Send>;

/// Pass one: collect every item and scrollable, then decide.
struct Collect<M> {
    job: Job,
    focus: Option<Id>,
    wrap: Option<Wrap<M>>,
    items: Vec<Found<M>>,
    scrolls: Vec<Scroll>,
    /// Scrollables we are inside of, innermost last, with their summed translation.
    stack: Vec<(Option<usize>, Vector)>,
    pending: Option<usize>,
}

impl<M: Clone + Send + 'static> Operation<M> for Collect<M> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<M>)) {
        let entered = self.pending.take();
        if let Some(i) = entered {
            let outer = self.stack.last().map(|(_, t)| *t).unwrap_or(Vector::ZERO);
            self.stack.push((Some(i), outer + self.scrolls[i].translation));
        }
        operate(self);
        if entered.is_some() {
            self.stack.pop();
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&widget::Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        self.scrolls.push(Scroll {
            bounds,
            content,
            translation,
        });
        self.pending = Some(self.scrolls.len() - 1);
    }

    fn custom(&mut self, _id: Option<&widget::Id>, bounds: Rectangle, state: &mut dyn Any) {
        let Some(info) = state.downcast_mut::<Info<M>>() else {
            return;
        };
        let (scroll, shift) = self.stack.last().copied().unwrap_or((None, Vector::ZERO));
        self.items.push(Found {
            id: info.id.clone(),
            screen: bounds - shift,
            local: bounds,
            scroll,
            on_a: info.on_a.clone(),
            on_x: info.on_x.clone(),
            step: info.step.clone(),
            hold: info.hold,
        });
    }

    fn finish(&self) -> Outcome<M> {
        let wrap = |e| self.wrap.as_ref().map(|w| w(e));
        let current = self
            .focus
            .as_ref()
            .and_then(|f| self.items.iter().position(|i| &i.id == f));
        let focus_to = |i: usize| -> Outcome<M> {
            let item = &self.items[i];
            let message = wrap(Event::Focus(Some(item.id.clone())));
            self.scroll_into_view(i, message)
        };
        let first = || -> Outcome<M> {
            if self.items.is_empty() {
                return wrap(Event::Focus(None)).map_or(Outcome::None, Outcome::Some);
            }
            focus_to(0)
        };
        match &self.job {
            Job::First => first(),
            Job::Ensure => match current {
                Some(_) => Outcome::None,
                None => first(),
            },
            Job::Move(dir) => match current {
                None => first(),
                Some(c) => {
                    let rects: Vec<Rectangle> = self.items.iter().map(|i| i.screen).collect();
                    match pick(&rects, c, *dir) {
                        Some(t) => focus_to(t),
                        // nowhere to go: keep it in view anyway
                        None => self.scroll_into_view(c, None),
                    }
                }
            },
            Job::A => match current {
                None => first(),
                Some(c) => {
                    let item = &self.items[c];
                    if item.hold {
                        wrap(Event::Hold(item.id.clone())).map_or(Outcome::None, Outcome::Some)
                    } else {
                        item.on_a.clone().map_or(Outcome::None, Outcome::Some)
                    }
                }
            },
            Job::X => current
                .and_then(|c| self.items[c].on_x.clone())
                .map_or(Outcome::None, Outcome::Some),
            Job::Step(s) => current
                .and_then(|c| self.items[c].step.clone())
                .map(|(dec, inc)| if *s < 0 { dec } else { inc })
                .map_or(Outcome::None, Outcome::Some),
            Job::Run(id) => self
                .items
                .iter()
                .find(|i| &i.id == id)
                .and_then(|i| i.on_a.clone())
                .map_or(Outcome::None, Outcome::Some),
            Job::Scroll(dy) => {
                // the scrollable around the focus, else the first one that can scroll
                let target = current.and_then(|c| self.items[c].scroll).or_else(|| {
                    self.scrolls
                        .iter()
                        .position(|s| s.content.height > s.bounds.height + 0.5)
                });
                match target {
                    Some(index) => Outcome::Chain(Box::new(ScrollOp {
                        index,
                        to: None,
                        by: Some(Vector::new(0., *dy)),
                        then: None,
                        seen: 0,
                    })),
                    None => Outcome::None,
                }
            }
        }
    }
}

impl<M: Clone + Send + 'static> Collect<M> {
    /// Chains a scroll that shows item `i` when it is out of view, then reports `then`.
    fn scroll_into_view(&self, i: usize, then: Option<M>) -> Outcome<M> {
        let item = &self.items[i];
        let to = item.scroll.and_then(|s| {
            let sc = &self.scrolls[s];
            let x = reveal(
                item.local.x - sc.content.x,
                item.local.width,
                sc.translation.x,
                sc.bounds.width,
                sc.content.width,
            );
            let y = reveal(
                item.local.y - sc.content.y,
                item.local.height,
                sc.translation.y,
                sc.bounds.height,
                sc.content.height,
            );
            (x.is_some() || y.is_some()).then_some((s, AbsoluteOffset { x, y }))
        });
        match (to, then) {
            (Some((index, to)), then) => Outcome::Chain(Box::new(ScrollOp {
                index,
                to: Some(to),
                by: None,
                then,
                seen: 0,
            })),
            (None, Some(m)) => Outcome::Some(m),
            (None, None) => Outcome::None,
        }
    }
}

/// Pass two: scroll the `index`-th scrollable, then report `then`.
struct ScrollOp<M> {
    index: usize,
    to: Option<AbsoluteOffset<Option<f32>>>,
    by: Option<Vector>,
    then: Option<M>,
    seen: usize,
}

impl<M: Clone + Send + 'static> Operation<M> for ScrollOp<M> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<M>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _id: Option<&widget::Id>,
        bounds: Rectangle,
        content: Rectangle,
        _translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        if self.seen == self.index {
            if let Some(to) = self.to {
                state.scroll_to(to);
            }
            if let Some(by) = self.by {
                state.scroll_by(AbsoluteOffset { x: by.x, y: by.y }, bounds, content);
            }
        }
        self.seen += 1;
    }

    fn finish(&self) -> Outcome<M> {
        self.then.clone().map_or(Outcome::None, Outcome::Some)
    }
}

fn run<M: Clone + Send + 'static>(pad: &Pad, job: Job, wrap: Option<Wrap<M>>) -> Task<M> {
    widget::operate(Collect {
        job,
        focus: pad.focused().cloned(),
        wrap,
        items: Vec::new(),
        scrolls: Vec::new(),
        stack: Vec::new(),
        pending: None,
    })
}

/// Does what `cmd` asks through the panel's [`super::Item`]s:
///
/// - `Move`: focus the nearest item that way (see [`pick`]) and scroll it into view;
/// - `A`: the focused item's `on_a`, or [`Event::Hold`] when it needs A held (nothing focused:
///   focus the first item);
/// - `X`: its `on_x`; `Step`: its `on_step`; `Scroll`: scroll the scrollable around it;
/// - `HoldDone`: that item's `on_a`.
///
/// `B`, `Y`, `Menu` and `Tab` are the panel's own: this returns no task for them. Focus changes
/// come back as `wrap(Event)`, for [`Pad::apply`].
pub fn perform<M: Clone + Send + 'static>(
    pad: &Pad,
    cmd: Cmd,
    wrap: impl Fn(Event) -> M + Send + 'static,
) -> Task<M> {
    let job = match cmd {
        Cmd::Move(d) => Job::Move(d),
        Cmd::A => Job::A,
        Cmd::X => Job::X,
        Cmd::Step(s) => Job::Step(s),
        Cmd::Scroll(dy) => Job::Scroll(dy),
        Cmd::HoldDone(id) => Job::Run(id),
        Cmd::B | Cmd::Y | Cmd::Menu | Cmd::Tab(_) => return Task::none(),
    };
    run(pad, job, Some(Box::new(wrap)))
}

/// Focuses the panel's first item (in layout order), for a panel that just opened in pad mode.
pub fn focus_first<M: Clone + Send + 'static>(wrap: impl Fn(Event) -> M + Send + 'static) -> Task<M> {
    run(&Pad::default(), Job::First, Some(Box::new(wrap)))
}

/// Focuses the first item only when the focused one is gone (or nothing is focused): call it
/// after the panel's content changed, so pad mode always shows a focus.
pub fn ensure_focus<M: Clone + Send + 'static>(
    pad: &Pad,
    wrap: impl Fn(Event) -> M + Send + 'static,
) -> Task<M> {
    run(pad, Job::Ensure, Some(Box::new(wrap)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{Point, Size};

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), Size::new(w, h))
    }

    /// Two rows of three 100x100 tiles, 20 apart, then one wide row.
    fn grid() -> Vec<Rectangle> {
        let mut v = Vec::new();
        for row in 0..2 {
            for col in 0..3 {
                v.push(r(col as f32 * 120., row as f32 * 120., 100., 100.));
            }
        }
        v.push(r(0., 240., 340., 64.));
        v
    }

    #[test]
    fn moves_in_a_grid() {
        let g = grid();
        assert_eq!(pick(&g, 0, Dir::Right), Some(1));
        assert_eq!(pick(&g, 1, Dir::Down), Some(4));
        assert_eq!(pick(&g, 4, Dir::Up), Some(1));
        assert_eq!(pick(&g, 5, Dir::Left), Some(4));
        assert_eq!(pick(&g, 0, Dir::Up), None);
        assert_eq!(pick(&g, 0, Dir::Left), None);
    }

    #[test]
    fn row_ends_wrap_to_the_next_row() {
        let g = grid();
        assert_eq!(
            pick(&g, 2, Dir::Right),
            Some(3),
            "end of row one -> start of row two"
        );
        assert_eq!(
            pick(&g, 3, Dir::Left),
            Some(2),
            "start of row two -> end of row one"
        );
        assert_eq!(pick(&g, 5, Dir::Right), Some(6));
        assert_eq!(pick(&g, 6, Dir::Right), None);
    }

    #[test]
    fn down_into_a_wide_row_and_back() {
        let g = grid();
        assert_eq!(pick(&g, 5, Dir::Down), Some(6));
        // back up lands on the tile most in line with the wide row's middle
        assert_eq!(pick(&g, 6, Dir::Up), Some(4));
    }

    #[test]
    fn up_and_down_prefer_parts_in_line() {
        // a narrow part far right in the next row against a wide one in line but further down
        let g = vec![
            r(0., 0., 100., 50.),
            r(400., 60., 50., 50.),
            r(0., 200., 100., 50.),
        ];
        assert_eq!(pick(&g, 0, Dir::Down), Some(2));
    }

    #[test]
    fn reveal_scrolls_only_when_needed() {
        // viewport 300 over 1000 at 0
        assert_eq!(reveal(100., 50., 0., 300., 1000.), None);
        assert_eq!(reveal(280., 50., 0., 300., 1000.), Some(370. - 300.));
        assert_eq!(reveal(10., 50., 200., 300., 1000.), Some(0.));
        assert_eq!(reveal(950., 50., 0., 300., 1000.), Some(700.));
    }
}
