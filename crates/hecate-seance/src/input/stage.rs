//! The grid with Seance's own things over it: the foot, the line that is the scrollback, and a menu.
//!
//! The grid keeps its size whatever lies over it, or the program in it would have to draw again. Where
//! the foot would hide the row that counts right now, the whole grid is moved up by just enough.

use std::ops::Range;

use haiiro_iced::Ink;
use haiiro_iced::draw::{self, Renderer};
use haiiro_iced::iced::advanced::renderer::{self, Renderer as _};
use haiiro_iced::iced::advanced::widget::{Tree, Widget, tree};
use haiiro_iced::iced::advanced::{Clipboard, Layout, Shell, layout};
use haiiro_iced::iced::mouse::{self, Button, Cursor, Interaction};
use haiiro_iced::iced::{
    Element, Event, Length, Point, Rectangle, Size as Area, Theme, Vector, touch, window,
};
use haiiro_iced::tokens::{alpha, hex, palette};

use crate::widget::{Grid, Zoom};

/// The width of the scrollback line, and how far from the edge it is.
const LINE: (f32, f32) = (6., 2.);
/// It can be taken hold of this far from the edge.
const REACH: f32 = 14.;
/// Between the foot and what stands above it.
const ABOVE: f32 = 14.;
/// The smallest handle.
const HANDLE: f32 = 8.;

/// The scrollback as a line at the right. All places are parts of everything that is kept, from 0 to 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bar {
    /// What is in view.
    pub view: Range<f32>,
    /// Where commands began, and if one failed.
    pub cuts: Vec<(f32, bool)>,
    /// Where something was found.
    pub marks: Vec<f32>,
}

/// What is shown: the number of the question, and which part of it or which link.
pub type Shown = (u64, (usize, usize));

pub struct Stage<'a, M> {
    /// The grid, then what lies over it: the foot, the words above its right end, the menu.
    parts: Vec<Element<'a, M>>,
    foot: Option<usize>,
    words: Option<usize>,
    menu: Option<(usize, (u16, u16))>,
    zoom: Zoom,
    free: f32,
    must: Option<u16>,
    block: Option<Range<u16>>,
    bar: Option<Bar>,
    on_track: Option<Box<dyn Fn(f32) -> M + 'a>>,
    shown: Option<(Shown, M)>,
}

impl<'a, M> Stage<'a, M> {
    pub fn new(grid: impl Into<Element<'a, M>>, zoom: Zoom) -> Self {
        Stage {
            parts: vec![grid.into()],
            foot: None,
            words: None,
            menu: None,
            zoom,
            free: 0.,
            must: None,
            block: None,
            bar: None,
            on_track: None,
            shown: None,
        }
    }

    fn part(&mut self, part: Element<'a, M>) -> usize {
        self.parts.push(part);
        self.parts.len() - 1
    }

    /// Lies over the last rows.
    pub fn foot(mut self, foot: Option<Element<'a, M>>) -> Self {
        self.foot = foot.map(|foot| self.part(foot));
        self
    }

    /// Stands above the foot, at the right.
    pub fn words(mut self, words: Option<Element<'a, M>>) -> Self {
        self.words = words.map(|words| self.part(words));
        self
    }

    /// Opens at a cell, its column and row.
    pub fn menu(mut self, menu: Option<((u16, u16), Element<'a, M>)>) -> Self {
        self.menu = menu.map(|(at, menu)| (self.part(menu), at));
        self
    }

    /// The grid ends this far above the bottom. The foot covers that first.
    pub fn free(mut self, free: f32) -> Self {
        self.free = free.max(0.);
        self
    }

    /// The row in view that nothing may hide.
    pub fn must(mut self, row: Option<u16>) -> Self {
        self.must = row;
        self
    }

    /// The rows in view of the command one is on: a thin line beside them.
    pub fn block(mut self, rows: Option<Range<u16>>) -> Self {
        self.block = rows;
        self
    }

    pub fn bar(mut self, bar: Option<Bar>, on_track: impl Fn(f32) -> M + 'a) -> Self {
        self.bar = bar;
        self.on_track = Some(Box::new(on_track));
        self
    }

    /// Says `message` once this was on the screen, once for each thing that is shown.
    pub fn shown(mut self, shown: Option<(Shown, M)>) -> Self {
        self.shown = shown;
        self
    }

    /// How far the grid goes up for a foot of this height.
    fn up(&self, height: f32, foot: f32) -> f32 {
        let Some(row) = self.must else { return 0. };
        let cells = Grid::at(Point::ORIGIN, self.zoom).cells(row, 0..1);
        // never so far that the row itself is cut off
        (cells.y + cells.height + foot - height).clamp(0., cells.y.max(0.))
    }

    fn track(&self, layout: Layout<'_>) -> Option<Rectangle> {
        self.bar.as_ref()?;
        let bounds = layout.bounds();
        let foot = self.foot.map_or(0., |at| layout.child(at).bounds().height);
        let top = bounds.y + 8.;
        Some(Rectangle {
            x: bounds.x + bounds.width - LINE.1 - LINE.0,
            y: top,
            width: LINE.0,
            height: (bounds.height - 8. - foot - ABOVE).max(1.),
        })
    }

    /// The handle's place on the track. A part of a long scrollback is still something to take hold of.
    fn handle(&self, track: Rectangle) -> Option<Rectangle> {
        let bar = self.bar.as_ref()?;
        let height = ((bar.view.end - bar.view.start) * track.height).max(HANDLE.min(track.height));
        let y = (bar.view.start * track.height).min(track.height - height);
        Some(Rectangle {
            x: track.x - 2.,
            y: (track.y + y).round(),
            width: track.width + 4.,
            height: height.round(),
        })
    }

    fn draw_bar(&self, r: &mut Renderer, track: Rectangle) {
        let Some(bar) = &self.bar else { return };
        draw::rect(r, track, Ink::InkTrack);
        let line = |r: &mut Renderer, at: f32, thick: f32, out: f32, ink: Ink| {
            let y = track.y + (at.clamp(0., 1.) * track.height).min(track.height - thick);
            let line = Rectangle {
                x: track.x - out,
                y: y.round(),
                width: track.width + 2. * out,
                height: thick,
            };
            draw::rect(r, line, ink);
        };
        for (at, _) in bar.cuts.iter().filter(|(_, bad)| !bad) {
            line(r, *at, 1., 0., Ink::Subtle);
        }
        for (at, _) in bar.cuts.iter().filter(|(_, bad)| *bad) {
            line(r, *at, 2., 0., Ink::Love);
        }
        for at in &bar.marks {
            line(r, *at, 2., 2., Ink::Gold);
        }
        if let Some(handle) = self.handle(track) {
            draw::rect(r, handle, alpha(hex(palette::TEXT), 0.18));
            draw::outline(r, handle, 1., Ink::Text);
        }
    }
}

#[derive(Default)]
struct State {
    /// The last thing that was said to be on the screen.
    shown: Option<Shown>,
    /// The handle is held.
    held: bool,
}

/// Where an event of the mouse or a finger is.
fn place(event: &Event, cursor: Cursor) -> Option<Point> {
    match event {
        Event::Touch(
            touch::Event::FingerPressed { position, .. }
            | touch::Event::FingerMoved { position, .. }
            | touch::Event::FingerLifted { position, .. }
            | touch::Event::FingerLost { position, .. },
        ) => Some(*position),
        _ => cursor.land().position(),
    }
}

impl<M> Widget<M, Theme, Renderer> for Stage<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn size(&self) -> Area<Length> {
        Area::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let area = limits.max();
        let loose = layout::Limits::new(Area::ZERO, area);
        let above = Area::new(area.width, (area.height - self.free).max(0.));
        let above = layout::Limits::new(Area::ZERO, above);
        let mut nodes: Vec<layout::Node> = self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .enumerate()
            .map(|(at, (part, tree))| {
                let limits = if at == 0 { &above } else { &loose };
                part.as_widget_mut().layout(tree, renderer, limits)
            })
            .collect();
        let mut foot = 0.;
        if let Some(at) = self.foot {
            foot = nodes[at].size().height;
            nodes[at].move_to_mut(Point::new(0., area.height - foot));
        }
        let up = self.up(area.height, foot);
        nodes[0].move_to_mut(Point::new(0., -up));
        if let Some(at) = self.words {
            let size = nodes[at].size();
            let corner = Point::new(
                area.width - size.width - 16.,
                area.height - foot - ABOVE - size.height,
            );
            nodes[at].move_to_mut(corner);
        }
        if let Some((at, (col, row))) = self.menu {
            let size = nodes[at].size();
            let cell = Grid::at(Point::new(0., -up), self.zoom).cells(row, col..col + 1);
            // under the pointer, or over it where there is no room
            let below = cell.y + cell.height;
            let y = if below + size.height <= area.height {
                below
            } else {
                cell.y - size.height
            };
            let x = (cell.x + cell.width).min(area.width - size.width);
            nodes[at].move_to_mut(Point::new(
                x.max(0.),
                y.clamp(0., (area.height - size.height).max(0.)),
            ));
        }
        layout::Node::with_children(area, nodes)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        if let Event::Window(window::Event::RedrawRequested(_)) = event {
            match self.shown.take() {
                Some((n, message)) if state.shown != Some(n) => {
                    state.shown = Some(n);
                    shell.publish(message);
                }
                Some(_) => {}
                None => state.shown = None,
            }
        }
        // the handle of the scrollback line
        if let (Some(track), Some(on_track)) = (self.track(layout), &self.on_track) {
            let part = |p: Point| ((p.y - track.y) / track.height).clamp(0., 1.);
            let reach = Rectangle {
                x: bounds.x + bounds.width - REACH,
                width: REACH,
                ..track
            };
            match event {
                Event::Mouse(mouse::Event::ButtonPressed(Button::Left)) => {
                    if let Some(at) = cursor.position().filter(|at| reach.contains(*at)) {
                        state.held = true;
                        shell.publish(on_track(part(at)));
                        shell.capture_event();
                        return;
                    }
                }
                Event::Mouse(mouse::Event::CursorMoved { position }) if state.held => {
                    shell.publish(on_track(part(*position)));
                    shell.capture_event();
                    return;
                }
                _ => {}
            }
        }
        if let Event::Mouse(mouse::Event::ButtonReleased(Button::Left)) = event
            && std::mem::take(&mut state.held)
        {
            shell.capture_event();
            return;
        }
        let at = place(event, cursor);
        let over = at.is_some_and(|at| layout.children().skip(1).any(|part| part.bounds().contains(at)));
        // Keys are never for a button that was clicked once: they all go to the grid, and from there to the
        // window.
        let keys = matches!(event, Event::Keyboard(_) | Event::InputMethod(_));
        if !keys {
            let parts = self
                .parts
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children());
            for ((part, tree), layout) in parts.skip(1) {
                part.as_widget_mut()
                    .update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
            }
        }
        let down = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(_)) | Event::Touch(touch::Event::FingerPressed { .. })
        );
        let wheel = matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. }));
        let grid = Rectangle {
            height: (bounds.height - self.free).max(0.),
            ..bounds
        };
        let outside = at.is_some_and(|at| !grid.contains(at));
        if down && (over || outside) {
            return;
        }
        let cursor = if outside || over && !wheel {
            cursor.levitate()
        } else {
            cursor
        };
        self.parts[0].as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.child(0),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> Interaction {
        if tree.state.downcast_ref::<State>().held {
            return Interaction::Grabbing;
        }
        if !cursor.is_over(layout.bounds()) {
            return Interaction::default();
        }
        let parts = self.parts.iter().zip(&tree.children).zip(layout.children());
        for ((part, tree), layout) in parts.rev() {
            if cursor.is_over(layout.bounds()) {
                return part
                    .as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer);
            }
        }
        Interaction::default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
    ) {
        let Some(clip) = layout.bounds().intersection(viewport) else {
            return;
        };
        let mut parts = self.parts.iter().zip(&tree.children).zip(layout.children());
        if let Some(((grid, tree), at)) = parts.next() {
            grid.as_widget()
                .draw(tree, renderer, theme, style, at, cursor, &clip);
        }
        let corner = layout.position() + Vector::new(0., layout.child(0).position().y - layout.position().y);
        renderer.with_layer(clip, |r| {
            if let Some(rows) = self.block.clone().filter(|rows| !rows.is_empty()) {
                let grid = Grid::at(corner, self.zoom);
                let (first, last) = (grid.cells(rows.start, 0..1), grid.cells(rows.end - 1, 0..1));
                let zoom = f32::from(self.zoom.times());
                let line = Rectangle {
                    x: first.x - 8. * zoom,
                    width: zoom,
                    height: last.y + last.height - first.y,
                    ..first
                };
                draw::rect(r, line, Ink::Subtle);
            }
            if let Some(track) = self.track(layout) {
                self.draw_bar(r, track);
            }
        });
        for ((part, tree), at) in parts {
            renderer.with_layer(clip, |r| {
                part.as_widget().draw(tree, r, theme, style, at, cursor, &clip);
            });
        }
    }
}

impl<'a, M: 'a> From<Stage<'a, M>> for Element<'a, M, Theme, Renderer> {
    fn from(stage: Stage<'a, M>) -> Self {
        Element::new(stage)
    }
}
