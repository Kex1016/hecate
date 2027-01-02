//! Draws a [`Popover`](super::Popover) over the terminal, as the boards have it, and says what was done to it
//! with the mouse or a finger.
//!
//! ```ignore
//! stack![
//!     widget::view(&term, Message::Input).zoom(zoom),
//!     suggest::view::view(model.popover(), Message::Suggest)
//!         .zoom(zoom)
//!         .cursor(cursor.col, cursor.row)
//!         .home(&home),
//! ]
//! ```
//!
//! - **It lies over the whole terminal**, in the same place and as large, and finds the word by the grid of
//!   [`widget`](crate::widget). What isn't on the list goes on to the terminal under it.
//! - **Leave it there while there is no list** (give it `None`): it has to hear whether a finger or the
//!   mouse was used last, because that decides how high the rows are.
//! - **A press belongs to the row it went down on.** If the list changes before it is let go, nothing is
//!   taken. The mouse lights a row and never chooses it.
//! - It has no keys: those go to the [model](super::model). It asks for no frame while nothing happens.

mod icons;
mod place;
mod say;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use haiiro_iced::access::px;
use haiiro_iced::draw::{self, Renderer};
use haiiro_iced::iced::advanced::renderer::{self, Renderer as _};
use haiiro_iced::iced::advanced::text::{self as iced_text, Renderer as _};
use haiiro_iced::iced::advanced::widget::{Tree, Widget, tree};
use haiiro_iced::iced::advanced::{Clipboard, Layout, Shell, layout};
use haiiro_iced::iced::mouse::{self, Interaction};
use haiiro_iced::iced::{
    Color, Element, Event, Length, Pixels, Point, Rectangle, Size, Theme, Vector, alignment, touch,
};
use haiiro_iced::pad::Actions;
use haiiro_iced::pointer;
use haiiro_iced::swipe::{Swipe, Swiped};
use haiiro_iced::text::cells;
use haiiro_iced::tokens::alpha;
use haiiro_iced::{Ink, fonts};

use super::{Act, Enter, Popover, Row, RowId};
use crate::widget::Zoom;
use place::{Look, Plan};
use say::Piece;

/// Rows a notch of the wheel is.
const NOTCH: f32 = 3.;
/// How dark the shadow is.
const SHADOW: f32 = 0.7;

/// The word at the left of the strip by gamepad while the list is open.
pub const MODE: &str = "LIST";

/// What the gamepad does while the list is open, for the strip.
pub fn actions(list: &Popover, enter: Enter) -> Actions {
    let takes = list.moved && enter == Enter::Chosen && !list.rows.is_empty();
    let out = Actions::new()
        .a(if takes { "take" } else { "enter" })
        .b("close")
        .x("type")
        .y("actions");
    if list.rows.is_empty() {
        out
    } else {
        out.moves("choose")
    }
}

/// The widget. Build it with [`view`].
pub struct View<'a, M> {
    list: Option<Arc<Popover>>,
    on_act: Box<dyn Fn(Act) -> M + 'a>,
    zoom: Zoom,
    cursor: (u16, u16),
    lift: f32,
    covered: f32,
    pad: bool,
    enter: Enter,
    home: &'a Path,
    now: Option<SystemTime>,
}

/// The popover `list` over a terminal; `on_act` wraps what is done to it into the host's message.
pub fn view<'a, M>(list: Option<Arc<Popover>>, on_act: impl Fn(Act) -> M + 'a) -> View<'a, M> {
    View {
        list,
        on_act: Box::new(on_act),
        zoom: Zoom::One,
        cursor: (0, 0),
        lift: 0.,
        covered: 0.,
        pad: false,
        enter: Enter::default(),
        home: Path::new("/"),
        now: None,
    }
}

impl<'a, M> View<'a, M> {
    /// The size of the terminal's text.
    pub fn zoom(mut self, zoom: Zoom) -> Self {
        self.zoom = zoom;
        self
    }

    /// The cell of the cursor, in view.
    pub fn cursor(mut self, col: u16, row: u16) -> Self {
        self.cursor = (col, row);
        self
    }

    /// How far the grid is moved up under what is over the bottom of the window.
    pub fn lift(mut self, lift: f32) -> Self {
        self.lift = lift;
        self
    }

    /// How much is covered at the bottom (a status line, the strip, the keyboard). The list stays above it.
    pub fn covered(mut self, covered: f32) -> Self {
        self.covered = covered;
        self
    }

    /// A gamepad is used: the strip names the keys ([`actions`]), so the list doesn't.
    pub fn pad(mut self, pad: bool) -> Self {
        self.pad = pad;
        self
    }

    /// What Enter does, for the foot.
    pub fn enter(mut self, enter: Enter) -> Self {
        self.enter = enter;
        self
    }

    /// The folder that is written `~`.
    pub fn home(mut self, home: &'a Path) -> Self {
        self.home = home;
        self
    }

    /// The time that "2 hours ago" is counted from, for pictures that are to be the same each time.
    pub fn now(mut self, now: SystemTime) -> Self {
        self.now = Some(now);
        self
    }
}

/// What a press went down on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum On {
    Row(RowId),
    /// A word of the list's own, in the list with this number.
    Word(Act, u64),
    /// Of the popover, but nothing to press.
    Box,
}

impl On {
    fn act(self) -> Option<Act> {
        match self {
            On::Row(id) => Some(Act::Take(id)),
            On::Word(act, _) => Some(act),
            On::Box => None,
        }
    }
}

#[derive(Default)]
struct State {
    plan: Option<Plan>,
    /// The last one to do something was a finger.
    touch: bool,
    /// The first row in sight, and the list and row that this is for.
    first: usize,
    seen: Option<(u64, usize)>,
    wheel: f32,
    mouse: Option<On>,
    finger: Option<On>,
    swipe: Swipe,
    lit: Option<On>,
}

impl State {
    /// What is under `at`, which is counted from the widget's corner.
    fn on(&self, list: &Popover, at: Point) -> Option<On> {
        let plan = self.plan.as_ref().filter(|plan| plan.frame.contains(at))?;
        if plan.rows.contains(at) {
            let row = self.first + ((at.y - plan.rows.y) / plan.row) as usize;
            return Some(if row < list.rows.len() {
                On::Row(list.id(row))
            } else {
                On::Box
            });
        }
        if plan.only.is_some_and(|only| only.contains(at)) && !list.asking {
            return Some(On::Word(Act::Ask, list.list));
        }
        let hints = plan.foot.iter().flat_map(|(_, hints)| hints);
        let hint = hints.into_iter().find(|hint| hint.at.contains(at));
        Some(match hint.and_then(|hint| hint.act) {
            Some(Act::Take(id)) => On::Row(id),
            Some(act) => On::Word(act, list.list),
            None => On::Box,
        })
    }

    /// Moves the rows by so many. True if they did.
    fn scroll(&mut self, by: i32) -> bool {
        let Some(plan) = &self.plan else {
            return false;
        };
        let to = self.first.saturating_add_signed(by as isize);
        let to = plan.scrolled(to, None);
        std::mem::replace(&mut self.first, to) != to
    }
}

impl<M> Widget<M, Theme, Renderer> for View<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let area = limits.max();
        state.plan = self.list.as_ref().map(|list| {
            let look = Look {
                zoom: self.zoom,
                cursor: self.cursor,
                lift: self.lift,
                covered: self.covered,
                no_foot: self.pad,
                touch: state.touch,
                enter: self.enter,
                home: self.home,
                now: self.now.unwrap_or_else(SystemTime::now),
            };
            Plan::new(list, &look, area)
        });
        match (&self.list, &state.plan) {
            (Some(list), Some(plan)) => {
                let now = (list.list, list.chosen);
                // the wheel may take the chosen row out of sight, until it is another
                let moved = state.seen != Some(now);
                if moved && !list.moved {
                    state.first = 0;
                }
                let chosen = moved.then_some(list.chosen);
                state.first = plan.scrolled(state.first, chosen);
                state.seen = Some(now);
            }
            _ => {
                (state.seen, state.first, state.wheel) = (None, 0, 0.);
                (state.mouse, state.lit) = (None, None);
            }
        }
        layout::Node::new(area)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let corner = layout.position();
        let touch = match event {
            Event::Touch(_) => true,
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::ButtonPressed(_)) => false,
            _ => state.touch,
        };
        // the rows don't grow under the finger that is on them
        let lifted = !matches!(
            event,
            Event::Touch(touch::Event::FingerPressed { .. } | touch::Event::FingerMoved { .. })
        );
        if touch != state.touch && lifted {
            state.touch = touch;
            shell.invalidate_layout();
            shell.request_redraw();
        }
        let Some(list) = &self.list else {
            return;
        };
        let inside = |p: Point| state.on(list, p - Vector::new(corner.x, corner.y));
        let under = cursor.position().and_then(inside);

        if let Event::Touch(event_) = event {
            if let touch::Event::FingerPressed { position, .. } = event_ {
                let on = inside(*position);
                if on.is_none() {
                    shell.publish((self.on_act)(Act::Close));
                }
                if state.finger.is_none() {
                    state.finger = on;
                }
            }
            let row = state.plan.as_ref().map_or(1., |plan| plan.row);
            let over = under.is_some();
            let Some(did) = state.swipe.on(event, over, Size::new(f32::MAX, row)) else {
                return;
            };
            shell.capture_event();
            match did {
                Swiped::Tap { at, .. } => {
                    let on = state.on(list, at - Vector::new(corner.x, corner.y));
                    let pressed = state.finger.filter(|pressed| Some(*pressed) == on);
                    if let Some(act) = pressed.and_then(On::act) {
                        shell.publish((self.on_act)(act));
                    }
                }
                Swiped::By { rows, .. } if state.scroll(rows) => shell.request_redraw(),
                _ => {}
            }
            if matches!(
                event_,
                touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }
            ) {
                state.finger = None;
            }
            return;
        }
        // tells the kit who moved last
        let _ = pointer::act(event);
        let Event::Mouse(event) = event else {
            return;
        };
        match event {
            mouse::Event::ButtonPressed(button) => {
                let left = *button == mouse::Button::Left;
                match under {
                    Some(on) => {
                        if left {
                            state.mouse = Some(on);
                        }
                        shell.capture_event();
                    }
                    None if cursor.is_over(layout.bounds()) => shell.publish((self.on_act)(Act::Close)),
                    None => {}
                }
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                if let Some(pressed) = state.mouse.take() {
                    if under == Some(pressed)
                        && let Some(act) = pressed.act()
                    {
                        shell.publish((self.on_act)(act));
                    }
                    shell.capture_event();
                }
            }
            mouse::Event::WheelScrolled { delta } if under.is_some() => {
                let row = state.plan.as_ref().map_or(1., |plan| plan.row);
                state.wheel -= match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * NOTCH,
                    mouse::ScrollDelta::Pixels { y, .. } => y / row,
                };
                let whole = state.wheel.trunc();
                state.wheel -= whole;
                if state.scroll(whole as i32) {
                    shell.request_redraw();
                }
                shell.capture_event();
            }
            _ => {}
        }
        let lit = cursor
            .position()
            .and_then(|p| state.on(list, p - Vector::new(corner.x, corner.y)));
        if lit != state.lit {
            state.lit = lit;
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> Interaction {
        let state = tree.state.downcast_ref::<State>();
        let at = cursor.position_from(layout.position());
        let on = self
            .list
            .as_ref()
            .zip(at)
            .and_then(|(list, at)| state.on(list, at));
        match on {
            // the pointer is the terminal's
            None => Interaction::None,
            Some(On::Box) => Interaction::Idle,
            Some(_) => Interaction::Pointer,
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let (Some(list), Some(plan)) = (&self.list, &state.plan) else {
            return;
        };
        let Some(clip) = layout.bounds().intersection(viewport) else {
            return;
        };
        let corner = layout.position();
        let at = cursor.position_from(corner);
        let lit = at.filter(|_| pointer::hovers(cursor, clip, false));
        let lit = lit.and_then(|at| state.on(list, at));
        renderer.with_layer(clip, |renderer| {
            let corner = Vector::new(corner.x, corner.y);
            let mut ink = Painter {
                renderer,
                corner,
                clip,
                u: plan.u,
            };
            ink.popover(list, plan, state.first, lit);
        });
    }
}

impl<'a, M: 'a> From<View<'a, M>> for Element<'a, M> {
    fn from(view: View<'a, M>) -> Self {
        Element::new(view)
    }
}

/// Draws in the widget's own places.
struct Painter<'r> {
    renderer: &'r mut Renderer,
    corner: Vector,
    clip: Rectangle,
    u: f32,
}

impl Painter<'_> {
    fn fill(&mut self, at: Rectangle, ink: impl Into<Color>) {
        draw::rect(self.renderer, at + self.corner, ink);
    }

    /// One line in a box as high as a cell, which the kit's own lines aren't.
    fn write(&mut self, text: &str, x: f32, y: f32, ink: Ink) -> f32 {
        let wide = cells(text) as f32 * self.u;
        if !text.trim().is_empty() {
            let high = 2. * self.u;
            self.renderer.fill_text(
                iced_text::Text {
                    content: text.to_owned(),
                    bounds: Size::new(f32::INFINITY, high),
                    size: Pixels(high),
                    line_height: iced_text::LineHeight::Absolute(Pixels(high)),
                    font: fonts::MONO,
                    align_x: iced_text::Alignment::Left,
                    align_y: alignment::Vertical::Top,
                    shaping: iced_text::Shaping::Advanced,
                    wrapping: iced_text::Wrapping::None,
                },
                Point::new(x, y) + self.corner,
                ink.color(),
                self.clip,
            );
        }
        x + wide
    }

    /// Where a cell stands in a part that is higher.
    fn middle(&self, at: Rectangle) -> f32 {
        at.y + (at.height - 2. * self.u) / 2.
    }

    fn popover(&mut self, list: &Popover, plan: &Plan, first: usize, lit: Option<On>) {
        let u = self.u;
        let hair = px(1.);
        if !plan.up {
            // it would lie over the line that is being typed
            self.fill(plan.frame + Vector::new(u, u), alpha(Ink::Base.color(), SHADOW));
        }
        draw::rect(self.renderer, plan.frame + self.corner, Ink::Overlay);
        if let Some((at, block)) = &plan.arguments {
            self.fill(*at, Ink::Surface);
            let corner = Point::new(at.x + place::WORDS * u, at.y + place::ARGS.0 * u);
            self.lines(block, corner);
            self.fill(line(*at, at.height - hair), Ink::InkHairline);
        }
        for place in 0..plan.shown {
            let at = plan.row_at(place);
            match list.rows.get(first + place) {
                Some(row) => {
                    let lit = lit == Some(On::Row(list.id(first + place)));
                    self.row(list, plan, first + place, row, at, lit);
                }
                None => {
                    let y = self.middle(at);
                    let x = at.x + place::WORDS * u;
                    let x = self.write(&place::more(list), x, y, Ink::Subtle);
                    let x = self.write("type on", x, y, Ink::Text);
                    self.write(" for the others", x, y, Ink::Subtle);
                }
            }
        }
        if let Some((all, part)) = plan.bar(first) {
            self.fill(all, Ink::InkTrack);
            self.fill(part, Ink::Subtle);
        }
        if let (Some(at), Some(only)) = (plan.only, &list.only) {
            if !list.rows.is_empty() {
                self.fill(line(at, 0.), Ink::InkHairline);
            }
            self.only(list, only, at);
        }
        if let Some((at, hints)) = &plan.foot {
            self.fill(line(*at, 0.), Ink::InkHairline);
            let y = at.y + hair + (at.height - hair - 2. * u) / 2.;
            for hint in hints {
                let x = self.write(hint.key, hint.at.x, y.floor(), Ink::Text);
                self.write(&hint.does, x + u, y.floor(), Ink::Subtle);
            }
        }
        if let Some((at, blocks)) = &plan.info {
            self.fill(*at, Ink::Surface);
            let beside = at.x > plan.rows.x;
            let (mut corner, edge) = match (beside, plan.up) {
                (true, _) => (hair, Rectangle { width: hair, ..*at }),
                (false, false) => (0., line(*at, 0.)),
                (false, true) => (0., line(*at, at.height - hair)),
            };
            self.fill(edge, Ink::InkHairline);
            corner += at.x + place::WORDS * u;
            let top = if beside || plan.up { 0. } else { hair };
            let mut y = at.y + top + u;
            for block in blocks {
                self.lines(block, Point::new(corner, y));
                y += (block.len() as f32 * place::LINE + 1.) * u;
            }
        }
        draw::outline(self.renderer, plan.frame + self.corner, 1., Ink::HighlightHigh);
    }

    fn row(&mut self, list: &Popover, plan: &Plan, n: usize, row: &Row, at: Rectangle, lit: bool) {
        let u = self.u;
        let y = self.middle(at);
        let first = n == list.chosen;
        let chosen = first && list.moved;
        // what Tab takes, unless it asks a program first
        let next = first && !chosen && (list.only.is_none() || list.asking);
        if chosen {
            self.fill(at, Ink::HighlightMed);
        } else if lit {
            self.fill(at, Ink::HighlightLow);
        }
        if chosen || next {
            let ink = if chosen { Ink::Rose } else { Ink::Muted };
            self.write("»", at.x + 0.75 * u, y, ink);
        }
        self.icon(icons::of(row.suggestion.kind), Point::new(at.x + 2.5 * u, y));

        let start = at.x + place::NAME * u;
        let end = at.x + at.width - place::SIDE * u;
        let mut room = end - start;
        if plan.kinds {
            let kind = say::kind(list, row);
            let wide = cells(kind) as f32 * u;
            let ink = if chosen { Ink::Text } else { Ink::Subtle };
            self.write(kind, end - wide, y, ink);
            room -= wide + 2. * u;
        }
        let behind = say::behind(list, row);
        let room = (room / u) as usize;
        let name = say::cut(&row.suggestion.label, room.saturating_sub(cells(&behind)));
        let mut x = start;
        for (part, hit) in parts(&name, &row.lit) {
            x = self.write(part, x, y, if hit { Ink::Gold } else { Ink::Text });
        }
        self.write(&behind, x, y, Ink::Text);
    }

    fn only(&mut self, list: &Popover, only: &str, at: Rectangle) {
        let y = self.middle(at);
        let mut x = at.x + place::WORDS * self.u;
        let words = if list.asking {
            [
                ("··· ", Ink::Gold),
                ("asking ", Ink::Subtle),
                (only, Ink::Text),
                ("", Ink::Text),
            ]
        } else {
            [
                ("only ", Ink::Subtle),
                (only, Ink::Text),
                (" knows what fits here", Ink::Subtle),
                ("", Ink::Text),
            ]
        };
        let end = at.x + at.width - self.u;
        for (word, ink) in words {
            let word = say::cut(word, ((end - x) / self.u).max(1.) as usize);
            x = self.write(&word, x, y, ink);
        }
    }

    fn lines(&mut self, block: &say::Block, corner: Point) {
        let u = self.u;
        for (n, pieces) in block.iter().enumerate() {
            let y = corner.y + n as f32 * place::LINE * u;
            for (col, Piece { text, ink, now }) in pieces {
                let x = corner.x + *col as f32 * u;
                let end = self.write(text, x, (y + 0.25 * u).floor(), *ink);
                if *now {
                    let under = Point::new(x, y + 2.125 * u);
                    self.fill(Rectangle::new(under, Size::new(end - x, 0.25 * u)), Ink::Gold);
                }
            }
        }
    }

    fn icon(&mut self, (rows, accent): icons::Icon, corner: Point) {
        let dot = self.u / 8.;
        for (y, row) in rows.iter().enumerate() {
            let row = row.as_bytes();
            let mut x = 0;
            while x < row.len() {
                let wide = row[x..].iter().take_while(|c| **c == row[x]).count();
                let ink = match row[x] {
                    b'#' => Some(Ink::Text),
                    b'a' => Some(accent),
                    _ => None,
                };
                if let Some(ink) = ink {
                    let at = corner + Vector::new(x as f32 * dot, y as f32 * dot);
                    self.fill(Rectangle::new(at, Size::new(wide as f32 * dot, dot)), ink);
                }
                x += wide;
            }
        }
    }
}

/// A hairline in `at`, so far from its top.
fn line(at: Rectangle, down: f32) -> Rectangle {
    Rectangle {
        y: at.y + down,
        height: px(1.),
        ..at
    }
}

/// `name` in pieces, and whether each is lit. The name can be cut, and `lit` is of the whole one.
fn parts<'n>(name: &'n str, lit: &[std::ops::Range<usize>]) -> Vec<(&'n str, bool)> {
    let whole = name.strip_suffix('…').map_or(name.len(), str::len);
    let mut out = vec![];
    let mut at = 0;
    for part in lit {
        let (from, to) = (part.start.max(at), part.end.min(whole));
        if from >= to || !name.is_char_boundary(from) || !name.is_char_boundary(to) {
            continue;
        }
        out.push((&name[at..from], false));
        out.push((&name[from..to], true));
        at = to;
    }
    out.push((&name[at..], false));
    out.retain(|(part, _)| !part.is_empty());
    out
}
