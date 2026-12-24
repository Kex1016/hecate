//! The document line at the window's right edge: the whole file from top to bottom, its chapters
//! cut in, with what was found, the notes, and where the reader is. Pressing it goes there.

use haiiro_iced::iced::advanced::widget::{Tree, Widget, tree};
use haiiro_iced::iced::advanced::{Clipboard, Layout, Shell, layout, renderer};
use haiiro_iced::iced::{self, Element, Event, Length, Point, Rectangle, Size, Theme, mouse};
use haiiro_iced::pointer::{Act, By, act};
use haiiro_iced::{Ink, draw};

/// The strip, and the track in its middle.
pub const WIDTH: f32 = 24.;
const TRACK: f32 = 12.;
/// Above and below the track.
const ENDS: f32 = 10.;
const HANDLE: f32 = 8.;

pub struct DocumentLine<'a, M> {
    /// How far down the reader is. This and all places are from 0, the top, to 1.
    pub at: f32,
    pub chapters: Vec<f32>,
    pub hits: Vec<f32>,
    pub notes: Vec<f32>,
    /// Where it is pressed or dragged to; true when it begins.
    pub go: Box<dyn Fn(f32, bool) -> M + 'a>,
}

#[derive(Default)]
struct State(Option<By>);

fn track(bounds: Rectangle) -> Rectangle {
    Rectangle {
        x: (bounds.x + (bounds.width - TRACK) / 2.).round(),
        y: bounds.y + ENDS,
        width: TRACK,
        height: (bounds.height - 2. * ENDS).max(1.),
    }
}

fn place(bounds: Rectangle, at: Point) -> f32 {
    let track = track(bounds);
    ((at.y - track.y) / track.height).clamp(0., 1.)
}

impl<M> Widget<M, Theme, iced::Renderer> for DocumentLine<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(WIDTH), Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::new(WIDTH, limits.max().height))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let State(held) = tree.state.downcast_mut::<State>();
        let (at, first) = match act(event) {
            Some(Act::Down(by)) if held.is_none() => {
                let Some(at) = cursor.position_over(bounds) else {
                    return;
                };
                *held = Some(by);
                (at, true)
            }
            Some(Act::Moved(by, at)) if *held == Some(by) => (at, false),
            Some(Act::Up(by) | Act::Lost(by)) if *held == Some(by) => {
                *held = None;
                shell.capture_event();
                return;
            }
            _ => return,
        };
        shell.publish((self.go)(place(bounds, at), first));
        shell.capture_event();
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut iced::Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let bounds = layout.bounds();
        draw::rect(renderer, bounds, Ink::Surface.color());
        let track = track(bounds);
        draw::rect(renderer, track, Ink::HighlightMed.color());
        draw::outline(renderer, track, 1., Ink::Muted.color());
        let y = |at: f32| (track.y + at.clamp(0., 1.) * track.height).round();
        // several in one place are drawn once
        let mut each = |places: &[f32], x: f32, width: f32, height: f32, ink: Ink| {
            let mut last = f32::NEG_INFINITY;
            for at in places.iter().map(|at| y(*at)) {
                if at != last {
                    let line = Rectangle::new(Point::new(x, at), Size::new(width, height));
                    draw::rect(renderer, line, ink.color());
                    last = at;
                }
            }
        };
        each(&self.chapters, track.x - 3., TRACK + 6., 1., Ink::Muted);
        each(&self.hits, track.x + 2., TRACK - 4., 2., Ink::Gold);
        each(&self.notes, track.x + TRACK / 2., TRACK / 2. - 1., 2., Ink::Iris);
        let handle = Rectangle {
            x: track.x - 3.,
            y: y(self.at) - HANDLE / 2.,
            width: TRACK + 6.,
            height: HANDLE,
        };
        draw::rect(renderer, draw::expand(handle, 2.), Ink::Surface.color());
        draw::rect(renderer, handle, Ink::Text.color());
    }
}

impl<'a, M: 'a> From<DocumentLine<'a, M>> for Element<'a, M> {
    fn from(line: DocumentLine<'a, M>) -> Self {
        Element::new(line)
    }
}
