//! [`Item`]: a part the pad can focus, with its pad actions, drawn with the pad focus frame.

use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell};
use iced::{Element, Event, Length, Padding, Point, Rectangle, Size, mouse};

use super::input::{Id, Pad};
use super::nav::Info;
use crate::draw::{self, Renderer};
use crate::fonts;
use crate::tokens::{Ink, line_box};

/// How the pad focus looks (pad.css).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    /// A tile (`.tile.focus`): the 3px rose frame over the tile's own border, and a rose `»`
    /// 32px to its left, outside.
    #[default]
    Tile,
    /// A 64px row (`.prow.focus`): the rose frame, the overlay fill, and the `»` inside the row
    /// in front of its content, which moves 28px right to make room.
    Row,
    /// A square-menu cell or a key (`.sq .cell.focus`): the rose frame, the overlay fill and rose
    /// text, no `»`.
    Cell,
}

/// Width of the focus frame.
pub const FRAME: f32 = 3.;
/// The `»` size: the 8x16 face at 2x.
const MARK_SIZE: f32 = 32.;
/// A tile's `»` sits this far left of the tile.
const MARK_OUTSIDE: f32 = 32.;
/// A row's `»` starts this far into the row, and its content moves this far right.
const ROW_MARK_X: f32 = 12.;
const ROW_SHIFT: f32 = 28.;

/// A focusable part for the pad. Give it the id the panel knows it by and what A, X and the
/// triggers do on it; [`super::perform`] finds it by its place on screen.
pub struct Item<'a, M> {
    id: Id,
    content: Element<'a, M>,
    on_a: Option<M>,
    on_x: Option<M>,
    step: Option<(M, M)>,
    hold: bool,
    look: Look,
    focused: bool,
    report: bool,
}

/// An [`Item`] around `content`, unfocused (see [`Pad::item`], which sets the focus for you).
pub fn item<'a, M>(id: impl Into<Id>, content: impl Into<Element<'a, M>>) -> Item<'a, M> {
    Item {
        id: id.into(),
        content: content.into(),
        on_a: None,
        on_x: None,
        step: None,
        hold: false,
        look: Look::Tile,
        focused: false,
        report: true,
    }
}

/// The pad focus frame alone, around anything: not a pad stop, no actions.
pub fn frame<'a, M: Clone + 'static>(
    content: impl Into<Element<'a, M>>,
    focused: bool,
    look: Look,
) -> Element<'a, M> {
    let mut it = item("", content).focused(focused).look(look);
    it.report = false;
    it.into()
}

impl Pad {
    /// An [`Item`] around `content`, focused when the pad's focus is on `id`.
    pub fn item<'a, M>(&self, id: impl Into<Id>, content: impl Into<Element<'a, M>>) -> Item<'a, M> {
        let id = id.into();
        let focused = self.is_focused(&id);
        item(id, content).focused(focused)
    }
}

impl<'a, M> Item<'a, M> {
    /// What A does on it.
    pub fn on_a(mut self, message: M) -> Self {
        self.on_a = Some(message);
        self
    }
    /// What X does on it (the panel's second action: dismiss, close window).
    pub fn on_x(mut self, message: M) -> Self {
        self.on_x = Some(message);
        self
    }
    /// What LT (`dec`) and RT (`inc`) do on it: a slider steps by 5%.
    pub fn on_step(mut self, dec: M, inc: M) -> Self {
        self.step = Some((dec, inc));
        self
    }
    /// A must be held for a second before `on_a` runs (reboot, shut down, quit game).
    pub fn hold(mut self, hold: bool) -> Self {
        self.hold = hold;
        self
    }
    /// How its focus looks.
    pub fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }
    /// Whether it has the focus (drawn with the frame).
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
    fn shift(&self) -> f32 {
        if self.focused && self.look == Look::Row {
            ROW_SHIFT
        } else {
            0.
        }
    }
}

impl<'a, M: Clone + 'static> Widget<M, iced::Theme, Renderer> for Item<'a, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let size = self.content.as_widget().size();
        let pad = Padding {
            left: self.shift(),
            ..Padding::ZERO
        };
        layout::padded(limits, size.width, size.height, pad, |limits| {
            self.content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, limits)
        })
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if self.report {
            let mut info = Info {
                id: self.id.clone(),
                on_a: self.on_a.clone(),
                on_x: self.on_x.clone(),
                step: self.step.clone(),
                hold: self.hold,
            };
            operation.custom(None, layout.bounds(), &mut info);
        }
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout.children().next().unwrap(),
                renderer,
                operation,
            );
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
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
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let focused = self.focused;
        if focused && matches!(self.look, Look::Row | Look::Cell) {
            draw::rect(renderer, bounds, Ink::Overlay.color());
        }
        let style = if focused && self.look == Look::Cell {
            renderer::Style {
                text_color: Ink::Rose.color(),
            }
        } else {
            *style
        };
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            &style,
            layout.children().next().unwrap(),
            cursor,
            viewport,
        );
        if focused {
            paint_focus(renderer, bounds, self.look, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, M, iced::Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}

/// The rose frame and `»` for `look` around `bounds`, as far as they are inside `viewport`.
pub fn paint_focus(renderer: &mut Renderer, bounds: Rectangle, look: Look, viewport: &Rectangle) {
    use iced::advanced::Renderer as _;
    // its own layer, so it lands over images (cover art), which iced draws after quads; the
    // tile's » is outside the bounds
    let room = draw::expand(bounds, MARK_OUTSIDE + 8.);
    let Some(clip) = room.intersection(viewport) else {
        return;
    };
    renderer.with_layer(clip, |renderer| {
        draw::outline(renderer, bounds, FRAME, Ink::Rose.color());
        let lh = line_box(MARK_SIZE);
        let y = (bounds.center_y() - lh / 2.).round();
        let x = match look {
            Look::Tile => bounds.x - MARK_OUTSIDE,
            Look::Row => bounds.x + ROW_MARK_X,
            Look::Cell => return,
        };
        draw::line(
            renderer,
            "\u{bb}",
            Point::new(x, y),
            fonts::MONO,
            MARK_SIZE,
            Ink::Rose.color(),
            // not `clip`: the software renderer cuts no text whose own clip is all inside the layer
            room,
        );
    });
}

impl<'a, M: Clone + 'static> From<Item<'a, M>> for Element<'a, M> {
    fn from(item: Item<'a, M>) -> Self {
        Element::new(item)
    }
}
