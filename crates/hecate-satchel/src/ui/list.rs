//! A column of rows, drawn straight onto the renderer: only the rows on screen are drawn, so a
//! folder of 100 000 files costs what a folder of 40 does (F0: a plain iced column of 100k
//! rows took 770 MB and 380 ms per key).
//!
//! What a row shows follows the SatchelBrowse and SatchelLinemodes boards: the cursor's band
//! on overlay with the rose `»`, a 3px edge for selected (gold), yanked (foam) and cut (love)
//! files, the visual range on highlight-med with an iris edge, the icon with its link badge,
//! the name (folders foam, programs iris, broken links and cut files muted), the link target
//! after `→`, the git badge and the linemode on the right. With the pointer over the current
//! column, each row gets a select marker, so the mouse selects without modifiers.

use haiiro_iced::draw::{self, Renderer};
use haiiro_iced::fonts;
use haiiro_iced::iced::advanced::Renderer as _;
use haiiro_iced::iced::advanced::layout;
use haiiro_iced::iced::advanced::mouse::{Click, click};
use haiiro_iced::iced::advanced::renderer;
use haiiro_iced::iced::advanced::widget::{Tree, Widget, tree};
use haiiro_iced::iced::advanced::{Clipboard, Layout, Shell};
use haiiro_iced::iced::{Color, Element, Event, Length, Point, Rectangle, Size, keyboard, mouse};
use haiiro_iced::swipe::{Swipe, Swiped};
use haiiro_iced::tokens::{Ink, alpha};

use hecate_satchel::core::config::Linemode;
use hecate_satchel::core::vfs::Loc;

use super::fmt;
use super::icons;
use super::model::{Folder, Listing, Row};

/// The text size: the VGA face at its native 16px.
pub const SIZE: f32 = 16.;
/// One cell of the face.
pub const CELL: f32 = 8.;
/// The default row height (the boards' 24px).
pub const ROW: f32 = 24.;
/// Row heights `Ctrl`+wheel steps through.
pub const ROW_SIZES: [f32; 4] = [20., 24., 28., 32.];
/// How far the pointer moves with the button down before a press becomes a drag.
const DRAG_THRESHOLD: f32 = 6.;

/// Which column a list is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Col {
    Parent,
    Current,
    Preview,
    /// The search view's results.
    Search,
}

/// What a list tells the app.
#[derive(Clone, Debug)]
pub enum ListMsg {
    /// A left press on a row (or under the rows: `None`). `count` is 1, 2 or 3; `marker`
    /// means the press was on the select marker.
    Press {
        index: Option<usize>,
        count: u8,
        mods: keyboard::Modifiers,
        marker: bool,
    },
    Release,
    /// The press on `index` became a drag out of the window.
    DragOut {
        index: usize,
    },
    /// A rubber band from a press under the rows or beside the names covers these rows.
    Band {
        from: usize,
        to: usize,
        mods: keyboard::Modifiers,
    },
    BandEnd,
    /// A right press: the context menu, at `at` in window coordinates.
    Context {
        index: Option<usize>,
        at: Point,
    },
    /// A middle press: open the folder in a new tab.
    Middle {
        index: usize,
    },
    /// The wheel, in rows.
    Wheel {
        rows: i32,
    },
    /// A finger moved the list by whole rows.
    Swipe {
        rows: i32,
    },
    /// `Ctrl`+wheel: bigger or smaller rows.
    RowSize {
        bigger: bool,
    },
}

/// How a row stands, beyond the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Marks {
    pub selected: bool,
    pub yanked: bool,
    pub cut: bool,
    pub visual: bool,
    /// Greyed out: a file in the file chooser's folder mode.
    pub dimmed: bool,
}

/// The list widget. Build it with [`list`].
pub struct List<'a, M> {
    folder: Option<&'a Folder>,
    col: Col,
    cursor: Option<usize>,
    offset: usize,
    row_h: f32,
    linemode: Linemode,
    active: bool,
    markers: bool,
    marks: Box<dyn Fn(&Loc) -> Marks + 'a>,
    drop_target: Option<usize>,
    find: Option<String>,
    empty_text: Option<String>,
    on_msg: Box<dyn Fn(ListMsg) -> M + 'a>,
    selected_any: bool,
}

/// A list over `folder` (`None`: nothing to show, such as a parent column at `/`).
pub fn list<'a, M>(folder: Option<&'a Folder>, col: Col, on_msg: impl Fn(ListMsg) -> M + 'a) -> List<'a, M> {
    List {
        folder,
        col,
        cursor: None,
        offset: 0,
        row_h: ROW,
        linemode: Linemode::Size,
        active: false,
        markers: false,
        marks: Box::new(|_| Marks::default()),
        drop_target: None,
        find: None,
        empty_text: None,
        on_msg: Box::new(on_msg),
        selected_any: false,
    }
}

impl<'a, M> List<'a, M> {
    pub fn cursor(mut self, c: Option<usize>, offset: usize) -> Self {
        self.cursor = c;
        self.offset = offset;
        self
    }
    pub fn row_height(mut self, h: f32) -> Self {
        self.row_h = h;
        self
    }
    pub fn linemode(mut self, l: Linemode) -> Self {
        self.linemode = l;
        self
    }
    /// The column the keys act on: its cursor gets the `»` and the overlay band.
    pub fn active(mut self, a: bool) -> Self {
        self.active = a;
        self
    }
    /// Select markers under the pointer (the current column).
    pub fn markers(mut self, m: bool) -> Self {
        self.markers = m;
        self
    }
    pub fn marks(mut self, f: impl Fn(&Loc) -> Marks + 'a, any_selected: bool) -> Self {
        self.marks = Box::new(f);
        self.selected_any = any_selected;
        self
    }
    pub fn drop_target(mut self, i: Option<usize>) -> Self {
        self.drop_target = i;
        self
    }
    /// Lights the first match of `find` in each name (find and filter).
    pub fn find(mut self, f: Option<String>) -> Self {
        self.find = f.filter(|f| !f.is_empty());
        self
    }
    /// What to say when there are no rows (instead of the listing's state).
    pub fn empty_text(mut self, t: Option<String>) -> Self {
        self.empty_text = t;
        self
    }

    fn len(&self) -> usize {
        self.folder.map_or(0, Folder::len)
    }

    /// The row under a point, if any.
    fn hit(&self, b: Rectangle, p: Point) -> Option<usize> {
        if !b.contains(p) {
            return None;
        }
        let i = self.offset + ((p.y - b.y) / self.row_h).floor().max(0.) as usize;
        (i < self.len()).then_some(i)
    }

    fn marker_x(&self) -> f32 {
        24.
    }

    fn shows_markers(&self, state: &State) -> bool {
        self.markers && state.inside
    }
}

#[derive(Default)]
struct State {
    modifiers: keyboard::Modifiers,
    last_click: Option<Click>,
    /// A left press on a row: where, and whether it became a drag.
    press: Option<(Point, usize, bool)>,
    /// A rubber band: where it started.
    band: Option<Point>,
    hover: Option<usize>,
    inside: bool,
    swipe: Swipe,
}

impl<'a, M> Widget<M, haiiro_iced::iced::Theme, Renderer> for List<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(Length::Fill, Length::Fill, Size::new(200., 200.)))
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
        let b = layout.bounds();
        let row = Size::new(b.width, self.row_h);
        if let Some(finger) = state.swipe.on(event, cursor.is_over(b), row) {
            match finger {
                Swiped::Tap { at, count } => shell.publish((self.on_msg)(ListMsg::Press {
                    index: self.hit(b, at),
                    count,
                    mods: state.modifiers,
                    marker: false,
                })),
                Swiped::By { rows, .. } if rows != 0 => {
                    shell.publish((self.on_msg)(ListMsg::Swipe { rows }));
                }
                _ => {}
            }
            shell.capture_event();
            return;
        }
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => state.modifiers = *m,
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                let Some(p) = cursor.position_over(b) else {
                    return;
                };
                let index = self.hit(b, p);
                match button {
                    mouse::Button::Left => {
                        let click = Click::new(p, mouse::Button::Left, state.last_click);
                        state.last_click = Some(click);
                        let count = match click.kind() {
                            click::Kind::Single => 1,
                            click::Kind::Double => 2,
                            click::Kind::Triple => 3,
                        };
                        let marker = self.shows_markers(state)
                            && index.is_some()
                            && (p.x - b.x) >= self.marker_x()
                            && (p.x - b.x) < self.marker_x() + 20.;
                        match index {
                            Some(i) => state.press = Some((p, i, false)),
                            None if self.col == Col::Current || self.col == Col::Search => {
                                state.band = Some(p);
                            }
                            None => {}
                        }
                        shell.publish((self.on_msg)(ListMsg::Press {
                            index,
                            count,
                            mods: state.modifiers,
                            marker,
                        }));
                        shell.capture_event();
                    }
                    mouse::Button::Right => {
                        shell.publish((self.on_msg)(ListMsg::Context { index, at: p }));
                        shell.capture_event();
                    }
                    mouse::Button::Middle => {
                        if let Some(i) = index {
                            shell.publish((self.on_msg)(ListMsg::Middle { index: i }));
                            shell.capture_event();
                        }
                    }
                    _ => {}
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let inside = b.contains(*position);
                let hover = if inside { self.hit(b, *position) } else { None };
                if inside != state.inside || hover != state.hover {
                    state.inside = inside;
                    state.hover = hover;
                    shell.request_redraw();
                }
                if let Some((at, i, dragging)) = state.press.as_mut()
                    && !*dragging
                    && position.distance(*at) > DRAG_THRESHOLD
                {
                    *dragging = true;
                    shell.publish((self.on_msg)(ListMsg::DragOut { index: *i }));
                }
                if let Some(start) = state.band {
                    let top = start.y.min(position.y);
                    let bottom = start.y.max(position.y);
                    let first = self.offset + ((top - b.y) / self.row_h).floor().max(0.) as usize;
                    let last = self.offset + ((bottom - b.y) / self.row_h).floor().max(0.) as usize;
                    let len = self.len();
                    if len > 0 && first < len {
                        shell.publish((self.on_msg)(ListMsg::Band {
                            from: first,
                            to: last.min(len - 1),
                            mods: state.modifiers,
                        }));
                    }
                    state.press = None;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                if state.inside {
                    state.inside = false;
                    state.hover = None;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let had = state.press.take().is_some();
                if state.band.take().is_some() {
                    shell.publish((self.on_msg)(ListMsg::BandEnd));
                    shell.request_redraw();
                } else if had {
                    shell.publish((self.on_msg)(ListMsg::Release));
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(b) => {
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / self.row_h,
                };
                if dy == 0. {
                    return;
                }
                if state.modifiers.control() {
                    shell.publish((self.on_msg)(ListMsg::RowSize { bigger: dy > 0. }));
                } else {
                    let rows = (-dy * 3.).round() as i32;
                    if rows != 0 {
                        shell.publish((self.on_msg)(ListMsg::Wheel { rows }));
                    }
                }
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        if state.band.is_some() {
            return mouse::Interaction::Crosshair;
        }
        match cursor.position_over(layout.bounds()) {
            Some(p) if self.hit(layout.bounds(), p).is_some() => mouse::Interaction::Pointer,
            _ => mouse::Interaction::default(),
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &haiiro_iced::iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let b = layout.bounds();
        renderer.with_layer(b, |r| self.paint(r, b, state, cursor));
    }
}

impl<'a, M> List<'a, M> {
    fn paint(&self, r: &mut Renderer, b: Rectangle, state: &State, cursor: mouse::Cursor) {
        let Some(folder) = self.folder else {
            return;
        };
        if folder.is_empty() {
            let (text, ink) = match (&self.empty_text, &folder.listing) {
                (Some(t), _) => (t.clone(), Ink::Muted),
                (None, Listing::Loading) => ("listing...".to_string(), Ink::Muted),
                (None, Listing::Slow) => ("waiting for the disk...".to_string(), Ink::Gold),
                (None, Listing::Failed(e)) => (e.clone(), Ink::Love),
                (None, Listing::Done) if folder.hidden_count() > 0 => (
                    format!("{} hidden, . shows them", folder.hidden_count()),
                    Ink::Muted,
                ),
                (None, Listing::Done) => ("nothing here".to_string(), Ink::Muted),
            };
            let max = ((b.width - 24.) / CELL).max(4.) as usize;
            text_at(
                r,
                &fmt::fit(&text, max),
                Point::new(b.x + 24., b.y + 4.),
                ink.color(),
                b,
            );
            return;
        }
        let rows = (b.height / self.row_h).ceil() as usize;
        let markers = self.shows_markers(state) || (self.markers && self.selected_any);
        let pointer = cursor.position_over(b);
        for vi in 0..rows {
            let i = self.offset + vi;
            let Some(row) = folder.row(i) else { break };
            let y = b.y + vi as f32 * self.row_h;
            let rb = Rectangle::new(Point::new(b.x, y), Size::new(b.width, self.row_h));
            let loc = folder.loc.join(&row.entry.name);
            let marks = (self.marks)(&loc);
            let is_cursor = self.cursor == Some(i);
            self.paint_row(r, rb, row, marks, is_cursor, markers, state.hover == Some(i), b);
            if self.drop_target == Some(i) {
                draw::outline(r, rb, 1., Ink::Rose.color());
            }
        }
        if let (Some(start), Some(p)) = (state.band, pointer.or(cursor.position())) {
            let band = Rectangle::new(
                Point::new(start.x.min(p.x), start.y.min(p.y)),
                Size::new((start.x - p.x).abs(), (start.y - p.y).abs()),
            );
            draw::rect(r, band, alpha(Ink::Iris.color(), 0.08));
            draw::dashed(r, band, 1., 3., Ink::Subtle.color());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_row(
        &self,
        r: &mut Renderer,
        rb: Rectangle,
        row: &Row,
        marks: Marks,
        is_cursor: bool,
        markers: bool,
        hovered: bool,
        clip: Rectangle,
    ) {
        // the band
        if marks.visual {
            draw::rect(r, rb, Ink::HighlightMed.color());
        } else if is_cursor && self.active {
            draw::rect(r, rb, Ink::Overlay.color());
        } else if is_cursor {
            draw::rect(r, rb, Ink::HighlightLow.color());
        }
        // the edge
        let edge = if marks.visual {
            Some(Ink::Iris)
        } else if marks.cut {
            Some(Ink::Love)
        } else if marks.yanked {
            Some(Ink::Foam)
        } else if marks.selected {
            Some(Ink::Gold)
        } else {
            None
        };
        if let Some(e) = edge {
            draw::rect(
                r,
                Rectangle::new(rb.position(), Size::new(3., rb.height)),
                e.color(),
            );
        }
        let ty = rb.y + ((rb.height - 18.) / 2.).floor();
        if is_cursor && self.active {
            text_at(r, "»", Point::new(rb.x + 8., ty), Ink::Rose.color(), clip);
        }
        let mut x = rb.x + 24.;
        if markers {
            let mb = Rectangle::new(
                Point::new(x, rb.y + ((rb.height - 14.) / 2.).floor()),
                Size::new(14., 14.),
            );
            if marks.selected {
                draw::rect(r, mb, Ink::Gold.color());
                text_at(r, "✓", Point::new(mb.x + 3., ty), Ink::Surface.color(), clip);
            } else if hovered {
                draw::outline(r, mb, 1., Ink::Subtle.color());
            } else {
                draw::outline(r, mb, 1., Ink::HighlightMed.color());
            }
            x += 22.;
        }
        let dim = marks.cut || marks.dimmed;
        icons::paint(
            r,
            row.icon,
            row.badge,
            Point::new(x, rb.y + ((rb.height - 16.) / 2.).floor()),
            1.,
            dim,
        );
        x += 24.;
        // the right side first, so the name knows how much room it has
        let right_text = row.linemode(self.linemode);
        let right_ink = match self.linemode {
            Linemode::Owner if row.entry.uid == 0 => Ink::Love,
            _ => Ink::Subtle,
        };
        let right_w = fmt::cells(&right_text) as f32 * CELL;
        let right_x = rb.x + rb.width - 12. - right_w;
        if !right_text.is_empty() && right_x > x + 6. * CELL {
            if self.linemode == Linemode::Permissions {
                paint_perms(r, &right_text, Point::new(right_x, ty), clip);
            } else {
                text_at(r, &right_text, Point::new(right_x, ty), right_ink.color(), clip);
            }
        }
        let mut name_end = if right_text.is_empty() {
            rb.x + rb.width - 12.
        } else {
            right_x - 2. * CELL
        };
        if let Some(g) = row.git {
            let gx = name_end - CELL;
            let ink = match g {
                'M' | 'R' => Ink::Gold,
                '?' | 'A' => Ink::Foam,
                'D' | 'U' => Ink::Love,
                _ => Ink::Muted,
            };
            text_at(r, &g.to_string(), Point::new(gx, ty), ink.color(), clip);
            name_end = gx - CELL;
        }
        let name_ink = if dim || row.badge == icons::Badge::Broken {
            Ink::Muted
        } else if row.is_dir() {
            Ink::Foam
        } else if row.icon == icons::Icon::Executable {
            Ink::Iris
        } else if row.entry.is_hidden() {
            Ink::Subtle
        } else {
            Ink::Text
        };
        let room = ((name_end - x) / CELL).max(0.) as usize;
        let name = fmt::fit(&row.shown, room);
        if let Some(f) = &self.find
            && let Some((start, len)) = find_in(&row.shown, f)
            && start + len <= fmt::cells(&name)
        {
            let pre = fmt::cells(&row.shown[..byte_at(&row.shown, start)]);
            let hl = Rectangle::new(
                Point::new(x + pre as f32 * CELL, rb.y + 3.),
                Size::new(len as f32 * CELL, rb.height - 6.),
            );
            draw::rect(r, hl, Ink::Gold.color());
        }
        text_at(r, &name, Point::new(x, ty), name_ink.color(), clip);
        if let Some(f) = &self.find
            && let Some((start, len)) = find_in(&row.shown, f)
            && start + len <= fmt::cells(&name)
        {
            let a = byte_at(&row.shown, start);
            let z = byte_at(&row.shown, start + len);
            let pre = fmt::cells(&row.shown[..a]);
            text_at(
                r,
                &row.shown[a..z],
                Point::new(x + pre as f32 * CELL, ty),
                Ink::Surface.color(),
                clip,
            );
        }
        // a link's target after the name
        let used = fmt::cells(&name);
        if let Some(target) = &row.entry.link_target
            && used < room
        {
            let rest = room - used;
            if rest > 6 {
                let t = format!(" → {}", fmt::name(target.as_os_str()));
                text_at(
                    r,
                    &fmt::fit(&t, rest),
                    Point::new(x + used as f32 * CELL, ty),
                    Ink::Muted.color(),
                    clip,
                );
            }
        }
    }
}

/// The char index and length (in chars) of the first case-insensitive match.
fn find_in(name: &str, needle: &str) -> Option<(usize, usize)> {
    let hay: Vec<char> = name.chars().collect();
    let pat: Vec<char> = needle.chars().collect();
    let smart = needle.chars().any(char::is_uppercase);
    if pat.is_empty() || pat.len() > hay.len() {
        return None;
    }
    let eq = |a: char, b: char| {
        if smart {
            a == b
        } else {
            a.to_lowercase().eq(b.to_lowercase())
        }
    };
    (0..=hay.len() - pat.len())
        .find(|&s| pat.iter().enumerate().all(|(k, &c)| eq(hay[s + k], c)))
        .map(|s| (s, pat.len()))
}

fn byte_at(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |(b, _)| b)
}

/// One line in the VGA face.
pub fn text_at(r: &mut Renderer, s: &str, at: Point, color: Color, clip: Rectangle) {
    draw::line(r, s, at, fonts::MONO, SIZE, color, clip);
}

/// `drwxr-xr-x` in the linemode board's colours: read gold, write love, execute foam, the
/// kind foam, dashes muted.
fn paint_perms(r: &mut Renderer, s: &str, at: Point, clip: Rectangle) {
    for (i, c) in s.chars().enumerate() {
        let ink = match c {
            'r' => Ink::Gold,
            'w' => Ink::Love,
            'x' | 's' | 't' => Ink::Foam,
            'd' | 'l' => Ink::Foam,
            _ => Ink::Muted,
        };
        text_at(
            r,
            &c.to_string(),
            Point::new(at.x + i as f32 * CELL, at.y),
            ink.color(),
            clip,
        );
    }
}

impl<'a, M: 'a> From<List<'a, M>> for Element<'a, M> {
    fn from(l: List<'a, M>) -> Self {
        Element::new(l)
    }
}

/// Where the first visible row must be for `cursor` to stay `scrolloff` rows from either edge.
pub fn follow(offset: usize, cursor: usize, len: usize, rows: usize, scrolloff: usize) -> usize {
    if rows == 0 || len <= rows {
        return 0;
    }
    let so = scrolloff.min(rows.saturating_sub(1) / 2);
    let max = len - rows;
    let mut off = offset.min(max);
    if cursor < off + so {
        off = cursor.saturating_sub(so);
    } else if cursor + so >= off + rows {
        off = (cursor + so + 1).saturating_sub(rows);
    }
    off.min(max)
}

/// The rows of a set of locations, for the marks closure.
/// Where a finger that moved the list by `by` rows leaves the offset and the cursor: the cursor
/// stays on its row until the edge takes it along, where [`follow`] would.
pub fn scrolled(
    offset: usize,
    cursor: usize,
    len: usize,
    rows: usize,
    scrolloff: usize,
    by: i32,
) -> (usize, usize) {
    if rows == 0 || len <= rows {
        return (offset, cursor);
    }
    let so = scrolloff.min(rows.saturating_sub(1) / 2);
    let max = len - rows;
    let off = offset.min(max).saturating_add_signed(by as isize).min(max);
    let first = if off == 0 { 0 } else { off + so };
    let last = if off == max { len - 1 } else { off + rows - 1 - so };
    (off, cursor.clamp(first, last))
}

#[cfg(test)]
mod tests {
    use haiiro_iced::testing::Ui;

    use super::*;
    use crate::ui::model::tests::files;

    /// Presses as (row, count), scrolling as rows.
    fn said(all: Vec<ListMsg>) -> Vec<(char, i32, u8)> {
        all.into_iter()
            .map(|m| match m {
                ListMsg::Press {
                    index,
                    count,
                    marker: false,
                    ..
                } => ('p', index.map_or(-1, |i| i as i32), count),
                ListMsg::Swipe { rows } => ('s', rows, 0),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_tap_is_a_click_on_the_row() {
        let folder = files(3);
        let mut ui = Ui::new(list(Some(&folder), Col::Current, |m| m).markers(true));
        assert!(ui.touches(0, &[('d', 30., 30.)]).is_empty(), "not yet");
        assert_eq!(said(ui.touches(0, &[('u', 32., 30.)])), [('p', 1, 1)]);
        assert_eq!(
            said(ui.touches(0, &[('d', 45., 40.), ('u', 45., 40.)])),
            [('p', 1, 2)],
            "again: it opens"
        );
        assert_eq!(
            said(ui.touches(0, &[('d', 45., 150.), ('u', 45., 150.)])),
            [('p', -1, 1)],
            "under the rows"
        );
        assert!(
            ui.touches(0, &[('d', 30., 30.), ('l', 30., 30.), ('u', 30., 30.)])
                .is_empty()
        );
        assert!(
            ui.touches(0, &[('u', 30., 30.)]).is_empty(),
            "never put down here"
        );
    }

    #[test]
    fn a_swipe_scrolls_by_what_the_finger_moved() {
        let folder = files(30);
        let mut ui = Ui::new(list(Some(&folder), Col::Current, |m| m));
        let steps = [
            ('d', 30., 180.),
            ('m', 30., 174.),
            ('m', 30., 130.),
            ('m', 30., 60.),
            ('u', 30., 60.),
        ];
        // 50px are two rows, 120px are five
        assert_eq!(said(ui.touches(0, &steps)), [('s', 2, 0), ('s', 3, 0)]);
        let back = [('d', 30., 60.), ('m', 30., 109.), ('u', 30., 109.)];
        assert_eq!(said(ui.touches(0, &back)), [('s', -2, 0)]);
        // sideways is neither
        assert!(
            ui.touches(0, &[('d', 30., 60.), ('m', 90., 66.), ('u', 90., 66.)])
                .is_empty()
        );
        // the lift went missing, the next finger has the same number
        assert!(ui.touches(0, &[('d', 30., 60.)]).is_empty());
        assert_eq!(
            said(ui.touches(0, &[('d', 30., 100.), ('u', 30., 100.)])),
            [('p', 4, 1)]
        );
    }

    #[test]
    fn a_swipe_takes_the_cursor_along_only_at_the_edge() {
        // (offset, cursor), 100 rows, 20 on screen, 5 around the cursor
        let by = |offset, cursor, n| scrolled(offset, cursor, 100, 20, 5, n);
        assert_eq!(by(10, 20, 3), (13, 20));
        assert_eq!(by(10, 16, 3), (13, 18));
        assert_eq!(by(10, 20, -8), (2, 16));
        assert_eq!(by(3, 4, -9), (0, 4), "the first rows need nothing above them");
        assert_eq!(by(78, 90, 9), (80, 90));
        assert_eq!(scrolled(0, 3, 10, 20, 5, 4), (0, 3), "all of it shows");
        assert_eq!(scrolled(0, 0, 0, 20, 5, 4), (0, 0));
        for n in -30..30 {
            let (o, c) = by(40, 50, n);
            assert_eq!(follow(o, c, 100, 20, 5), o, "it stays there");
        }
    }

    #[test]
    fn the_offset_follows_the_cursor_with_scrolloff() {
        assert_eq!(follow(0, 0, 100, 20, 5), 0);
        assert_eq!(follow(0, 14, 100, 20, 5), 0);
        assert_eq!(follow(0, 15, 100, 20, 5), 1);
        assert_eq!(follow(50, 52, 100, 20, 5), 47);
        assert_eq!(follow(0, 99, 100, 20, 5), 80);
        assert_eq!(follow(30, 3, 10, 20, 5), 0);
    }

    #[test]
    fn finds_are_case_smart() {
        assert_eq!(find_in("tarn.png", "rn"), Some((2, 2)));
        assert_eq!(find_in("Tarn.png", "tarn"), Some((0, 4)));
        assert_eq!(find_in("tarn.png", "Tarn"), None);
    }
}
