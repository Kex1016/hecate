//! [`Scroll`]: a scrolling column that a finger can drag from anywhere in it.
//!
//! The toolkit's own scrolls under a finger only when the press lands between the parts: a row or
//! a button takes the press for itself. Here the list waits: once the finger has moved far enough up
//! or down, the part under it loses the finger (so nothing is pressed) and the list follows it.

use iced::advanced::widget::operation::{self, Operation, scrollable::AbsoluteOffset};
use iced::advanced::widget::{self, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell, layout, overlay, renderer};
use iced::widget::scrollable::{Scrollable, Viewport};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, mouse, touch};

use crate::draw::Renderer;

/// How far a finger moves before it is a swipe and not a tap.
pub(crate) const SLOP: f32 = 10.;

/// See the module docs.
pub struct Scroll<'a, M> {
    inner: Scrollable<'a, M>,
    /// Kept at its end: it counts its offset from there.
    from_end: bool,
}

impl<'a, M> From<Scrollable<'a, M>> for Scroll<'a, M> {
    /// Down from the top only: a vertical list that isn't anchored to its end.
    fn from(inner: Scrollable<'a, M>) -> Self {
        Self {
            inner,
            from_end: false,
        }
    }
}

impl<'a, M: 'a> Scroll<'a, M> {
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.inner = self.inner.id(id);
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.inner = self.inner.width(width);
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.inner = self.inner.height(height);
        self
    }

    pub fn on_scroll(mut self, f: impl Fn(Viewport) -> M + 'a) -> Self {
        self.inner = self.inner.on_scroll(f);
        self
    }

    /// Starts at the end and stays there while lines are added.
    pub fn anchor_bottom(mut self) -> Self {
        self.inner = self.inner.anchor_bottom();
        self.from_end = true;
        self
    }
}

impl<'a, M: 'a> From<Scroll<'a, M>> for Element<'a, M> {
    fn from(s: Scroll<'a, M>) -> Self {
        Element::new(Swipe {
            content: s.inner.into(),
            from_end: s.from_end,
        })
    }
}

struct Swipe<'a, M> {
    content: Element<'a, M>,
    from_end: bool,
}

/// The finger that pressed something in the list.
#[derive(Clone, Copy, Debug)]
struct Drag {
    finger: touch::Finger,
    last: Point,
    scrolling: bool,
}

/// Scrolls the list itself, not one inside it.
struct By(f32);

impl Operation for By {
    fn traverse(&mut self, _: &mut dyn FnMut(&mut dyn Operation)) {}

    fn scrollable(
        &mut self,
        _: Option<&widget::Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        _: Vector,
        state: &mut dyn operation::Scrollable,
    ) {
        state.scroll_by(AbsoluteOffset { x: 0., y: self.0 }, bounds, content_bounds);
    }
}

/// Is there anything left to scroll to that way? Asked of the list itself.
struct Room {
    down: bool,
    left: bool,
}

impl Operation for Room {
    fn traverse(&mut self, _: &mut dyn FnMut(&mut dyn Operation)) {}

    fn scrollable(
        &mut self,
        _: Option<&widget::Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        self.left = if self.down {
            translation.y + bounds.height + 0.5 < content_bounds.height
        } else {
            translation.y > 0.5
        };
    }
}

impl<M> Widget<M, iced::Theme, Renderer> for Swipe<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Option<Drag>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(None::<Drag>)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        let drag = *tree.state.downcast_ref::<Option<Drag>>();
        let child = &mut tree.children[0];
        let content = self.content.as_widget_mut();

        if let (Some(d), Event::Touch(touch::Event::FingerMoved { id, position })) = (drag, event)
            && d.finger == *id
        {
            let dy = d.last.y - position.y;
            let mut next = d;
            if !d.scrolling {
                content.update(child, event, layout, cursor, renderer, clipboard, shell, viewport);
                // a slider under the finger, or a list inside this one, takes the move
                if shell.is_event_captured() || dy.abs() < SLOP {
                    return;
                }
                // a list around this one may still have some
                let mut room = Room {
                    down: dy > 0.,
                    left: false,
                };
                content.operate(child, layout, renderer, &mut room);
                if !room.left {
                    return;
                }
                next.scrolling = true;
                let lost = Event::Touch(touch::Event::FingerLost {
                    id: *id,
                    position: *position,
                });
                content.update(child, &lost, layout, cursor, renderer, clipboard, shell, viewport);
            }
            next.last = *position;
            let by = if self.from_end { -dy } else { dy };
            content.operate(child, layout, renderer, &mut By(by));
            *tree.state.downcast_mut::<Option<Drag>>() = Some(next);
            shell.request_redraw();
            shell.capture_event();
            return;
        }

        content.update(child, event, layout, cursor, renderer, clipboard, shell, viewport);
        match event {
            Event::Touch(touch::Event::FingerPressed { id, position }) => {
                *tree.state.downcast_mut::<Option<Drag>>() =
                    (cursor.is_over(layout.bounds()) && shell.is_event_captured()).then_some(Drag {
                        finger: *id,
                        last: *position,
                        scrolling: false,
                    });
            }
            Event::Touch(touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. })
                if drag.is_some_and(|d| d.finger == *id) =>
            {
                *tree.state.downcast_mut::<Option<Drag>>() = None;
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests {
    use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, scroll_to};
    use iced::widget::{Space, column};

    use super::*;
    use crate::pad::{self, Look};
    use crate::testing::Ui;
    use crate::{Phase, Pixelate, TextInput};

    /// The rows of a 400 by 200 window with something on them, and only the list on it, from 50 to 130.
    /// `part` begins `down` in the list, which is scrolled by `by`.
    fn lit(part: Element<'_, ()>, down: f32, by: f32) -> Vec<usize> {
        let list = crate::scroll(column![
            Space::new().height(down),
            part,
            Space::new().height(500.)
        ])
        .id("list")
        .height(80.);
        let mut ui = Ui::new(column![Space::new().height(50.), list]);
        ui.operate(scroll_to::<()>(
            "list".into(),
            AbsoluteOffset { x: 0., y: by }.into(),
        ));
        let pixels = ui.draw();
        // the list's own bar is at the right edge
        let row = |y: usize| &pixels[y * 1600..y * 1600 + 4 * 380];
        let on = |y: &usize| row(*y).as_chunks::<4>().0.iter().any(|p| p[..3] != [0, 0, 0]);
        (0..200).filter(on).collect()
    }

    fn parts() -> [(&'static str, Element<'static, ()>); 4] {
        let room = |part: Element<'static, ()>| {
            let part = iced::widget::container(part).padding([0, 44]);
            Element::from(part.width(Length::Fill).height(40.))
        };
        [
            ("field", TextInput::new("19:00").into()),
            (
                "pad mark",
                room(
                    pad::item("a", Space::new().width(200.).height(40.))
                        .focused(true)
                        .look(Look::Tile)
                        .into(),
                ),
            ),
            ("blobs", room(crate::blobs::blobs().into())),
            (
                "pixels",
                room(
                    Pixelate::new(crate::text::body("19:00"), true)
                        .freeze(Phase::Cells(4))
                        .into(),
                ),
            ),
        ]
    }

    /// A part that leaves the list is cut where the list ends, like the rows around it.
    #[test]
    fn nothing_is_drawn_outside_the_list() {
        let mut wrong = vec![];
        for (down, by, seen) in [
            (0., 0., true),
            (0., 12., true),
            (65., 0., true),
            (0., 100., false),
            (300., 0., false),
        ] {
            for (name, part) in parts() {
                let rows = lit(part, down, by);
                if rows.is_empty() == seen || rows.iter().any(|y| !(50..130).contains(y)) {
                    wrong.push(format!("{name}, {down} down, scrolled by {by}: {rows:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
