//! A key for a finger: it types when it is touched, not when it is let go, so fast typing with
//! two thumbs loses nothing, and it stays lit while that finger is down. A click works too.

use iced::advanced::widget::{Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell, layout, renderer};
use iced::{Element, Event, Length, Rectangle, Size, mouse, touch};

use crate::draw::{self, Renderer};
use crate::tokens::Ink;

/// Who holds the key down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    Mouse,
    Finger(touch::Finger),
}

#[derive(Default)]
struct State {
    down: Option<By>,
}

/// How a key looks while nobody touches it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Face {
    Outline,
    /// Filled with this ink, base words.
    Filled(Ink),
    /// Words alone.
    Plain,
}

pub(super) struct TapKey<'a, M> {
    label: Element<'a, M>,
    face: Face,
    on_tap: M,
    width: Length,
    height: f32,
}

/// `label` must leave its colour to the key.
pub(super) fn tap_key<'a, M>(
    label: impl Into<Element<'a, M>>,
    face: Face,
    width: impl Into<Length>,
    height: f32,
    on_tap: M,
) -> TapKey<'a, M> {
    TapKey {
        label: label.into(),
        face,
        on_tap,
        width: width.into(),
        height,
    }
}

impl<M: Clone> Widget<M, iced::Theme, Renderer> for TapKey<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.label)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.label));
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Fixed(self.height))
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let size = limits
            .width(self.width)
            .height(self.height)
            .resolve(self.width, self.height, Size::ZERO);
        let label = self.label.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        let label = label.align(iced::Alignment::Center, iced::Alignment::Center, size);
        layout::Node::with_children(size, vec![label])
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
        let by = match event {
            Event::Touch(touch::Event::FingerPressed { id, .. }) => By::Finger(*id),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => By::Mouse,
            // let go, wherever the finger has slid to
            Event::Touch(touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. })
                if state.down == Some(By::Finger(*id)) =>
            {
                state.down = None;
                shell.request_redraw();
                return;
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.down == Some(By::Mouse) =>
            {
                state.down = None;
                shell.request_redraw();
                return;
            }
            _ => return,
        };
        if shell.is_event_captured() || !cursor.is_over(layout.bounds()) {
            return;
        }
        state.down = Some(by);
        shell.publish(self.on_tap.clone());
        shell.capture_event();
        shell.request_redraw();
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        theme: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let down = tree.state.downcast_ref::<State>().down.is_some();
        let ink = match (down, self.face) {
            (true, _) => {
                draw::rect(r, b, Ink::Foam);
                Ink::Base
            }
            (false, Face::Filled(ink)) => {
                draw::rect(r, b, ink);
                // pine is too dark for base words
                if ink == Ink::Pine { Ink::Text } else { Ink::Base }
            }
            (false, Face::Outline) => {
                draw::outline(r, b, 1., Ink::HighlightMed);
                Ink::Text
            }
            (false, Face::Plain) => Ink::Muted,
        };
        let style = renderer::Style {
            text_color: ink.color(),
        };
        let label = layout.children().next().unwrap();
        self.label
            .as_widget()
            .draw(&tree.children[0], r, theme, &style, label, cursor, viewport);
    }
}

impl<'a, M: Clone + 'a> From<TapKey<'a, M>> for Element<'a, M> {
    fn from(k: TapKey<'a, M>) -> Self {
        Element::new(k)
    }
}

#[cfg(test)]
mod tests {
    use iced::touch::{Event as Touch, Finger};
    use iced::{Point, mouse::Cursor};

    use super::*;
    use crate::testing::Ui;

    fn down(id: u64) -> Event {
        Event::Touch(Touch::FingerPressed {
            id: Finger(id),
            position: Point::ORIGIN,
        })
    }

    fn up(id: u64) -> Event {
        Event::Touch(Touch::FingerLifted {
            id: Finger(id),
            position: Point::ORIGIN,
        })
    }

    #[test]
    fn a_key_types_when_a_finger_lands_on_it_and_is_lit_until_that_finger_goes() {
        let key = tap_key(crate::text::body("q"), Face::Outline, 88., 60., 'q');
        let mut ui = Ui::new(key);
        let on = Cursor::Available(Point::new(20., 20.));
        let beside = Cursor::Available(Point::new(200., 20.));
        let lit = |ui: &Ui<'_, char>| ui.tree.state.downcast_ref::<State>().down.is_some();

        assert_eq!(ui.send_at(beside, &[down(1), up(1)]), []);
        assert_eq!(ui.send_at(on, &[down(1)]), ['q'], "before it is let go");
        assert!(lit(&ui));
        assert_eq!(
            ui.send_at(beside, &[down(2), up(2)]),
            [],
            "another finger elsewhere"
        );
        assert!(lit(&ui), "the first one is still there");
        assert_eq!(ui.send_at(beside, &[up(1)]), [], "slid off and let go");
        assert!(!lit(&ui));
        assert_eq!(ui.send_at(on, &[down(1), up(1), down(1), up(1)]), ['q', 'q']);
    }
}
