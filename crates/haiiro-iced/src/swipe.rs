//! A finger on rows that the app scrolls itself, because it draws only the ones on screen: it is a
//! tap, or it moves the rows. A list with all its rows in it has [`crate::scroll`] for that.
//!
//! [`swipes`] goes around rows that are parts (a table, a grid of pictures). A part that draws its
//! rows with its own hands (a file list, a text) keeps a [`Swipe`].

use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell, layout, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, mouse, touch};

use crate::draw::Renderer;

use crate::pointer::{Act, By, Taps, act};
use crate::scroll::SLOP;

/// What the finger did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Swiped {
    /// It is on the part, and there is nothing to do yet.
    Held,
    /// It was lifted where it was put down, here; `count` is 2 for the second tap in a row, then 3.
    Tap { at: Point, count: u8 },
    /// It moved this many whole rows and columns further, towards the end when positive.
    By { rows: i32, cols: i32 },
}

/// The finger a part holds. Whatever [`Swipe::on`] returns, the event was the part's: capture it.
#[derive(Debug, Default)]
pub struct Swipe {
    held: Option<Held>,
    taps: Taps,
}

#[derive(Debug, Clone, Copy)]
struct Held {
    finger: touch::Finger,
    from: Point,
    going: Option<Way>,
    /// The rows or columns told so far.
    told: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    Rows,
    Cols,
}

impl Swipe {
    /// It is moving the rows.
    fn scrolls(&self) -> bool {
        self.held.is_some_and(|h| h.going == Some(Way::Rows))
    }

    /// `over` says whether the pointer is on the part, `cell` how large a row and a column are.
    pub fn on(&mut self, event: &Event, over: bool, cell: Size) -> Option<Swiped> {
        let (Act::Down(By::Finger(finger))
        | Act::Moved(By::Finger(finger), _)
        | Act::Up(By::Finger(finger))
        | Act::Lost(By::Finger(finger))) = act(event)?
        else {
            return None;
        };
        if let Event::Touch(touch::Event::FingerPressed { position, .. }) = event {
            if self.held.is_some_and(|h| h.finger != finger) {
                return over.then_some(Swiped::Held);
            }
            // held already: its lift never came
            self.held = over.then_some(Held {
                finger,
                from: *position,
                going: None,
                told: 0,
            });
            return over.then_some(Swiped::Held);
        }
        let held = self.held.as_mut().filter(|h| h.finger == finger)?;
        match event {
            Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                let by = held.from - *position;
                let way = match held.going {
                    Some(way) => way,
                    None if by.x.abs().max(by.y.abs()) < SLOP => return Some(Swiped::Held),
                    None if by.y.abs() >= by.x.abs() => Way::Rows,
                    None => Way::Cols,
                };
                held.going = Some(way);
                let all = match way {
                    Way::Rows => by.y / cell.height,
                    Way::Cols => by.x / cell.width,
                }
                .round() as i32;
                let more = all - held.told;
                held.told = all;
                Some(match way {
                    _ if more == 0 => Swiped::Held,
                    Way::Rows => Swiped::By { rows: more, cols: 0 },
                    Way::Cols => Swiped::By { rows: 0, cols: more },
                })
            }
            Event::Touch(touch::Event::FingerLifted { .. }) => {
                let Held { from, going, .. } = *held;
                self.held = None;
                Some(match going {
                    Some(_) => Swiped::Held,
                    None => Swiped::Tap {
                        at: from,
                        count: self.taps.count(By::Finger(finger), from),
                    },
                })
            }
            _ => {
                self.held = None;
                Some(Swiped::Held)
            }
        }
    }
}

/// Rows that are parts, one `row` high each, and what to say when a finger moved them by so many.
/// The part under the finger loses it as soon as the rows move, so nothing is pressed.
pub fn swipes<'a, M>(
    content: impl Into<Element<'a, M>>,
    row: f32,
    on_rows: impl Fn(i32) -> M + 'a,
) -> Swipes<'a, M> {
    Swipes {
        content: content.into(),
        row,
        on_rows: Box::new(on_rows),
    }
}

/// See [`swipes`].
pub struct Swipes<'a, M> {
    content: Element<'a, M>,
    row: f32,
    on_rows: Box<dyn Fn(i32) -> M + 'a>,
}

impl<M> Widget<M, iced::Theme, Renderer> for Swipes<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Swipe>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Swipe::default())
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
        let swipe = tree.state.downcast_mut::<Swipe>();
        let cell = Size::new(layout.bounds().width.max(1.), self.row);
        let scrolled = swipe.scrolls();
        let did = swipe.on(event, cursor.is_over(layout.bounds()), cell);
        let scrolls = swipe.scrolls();
        let put_down = matches!(event, Event::Touch(touch::Event::FingerPressed { .. }));
        let content = self.content.as_widget_mut();
        let child = &mut tree.children[0];
        if did.is_none() || !(scrolls || scrolled && !put_down) {
            content.update(child, event, layout, cursor, renderer, clipboard, shell, viewport);
            return;
        }
        if !scrolled && let Event::Touch(touch::Event::FingerMoved { id, position }) = event {
            let lost = Event::Touch(touch::Event::FingerLost {
                id: *id,
                position: *position,
            });
            content.update(child, &lost, layout, cursor, renderer, clipboard, shell, viewport);
        }
        if let Some(Swiped::By { rows, .. }) = did {
            shell.publish((self.on_rows)(rows));
        }
        shell.capture_event();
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

impl<'a, M: 'a> From<Swipes<'a, M>> for Element<'a, M> {
    fn from(s: Swipes<'a, M>) -> Self {
        Element::new(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::press::card;
    use crate::testing::Ui;

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Press,
        Rows(i32),
    }

    #[test]
    fn a_swipe_over_rows_moves_them_and_presses_none() {
        let rows = || {
            iced::widget::column((0..10).map(|_| {
                card(0, iced::widget::Space::new().width(200).height(20))
                    .on_press(Msg::Press)
                    .into()
            }))
        };
        let mut ui = Ui::new(swipes(rows(), 20., Msg::Rows));
        assert_eq!(
            ui.touches(0, &[('d', 9., 9.), ('m', 12., 14.), ('u', 12., 14.)]),
            vec![Msg::Press]
        );
        let swipe = [
            ('d', 9., 150.),
            ('m', 9., 109.),
            ('m', 9., 150.),
            ('m', 9., 151.),
            ('u', 9., 151.),
        ];
        assert_eq!(ui.touches(0, &swipe), vec![Msg::Rows(2), Msg::Rows(-2)]);
        // no row is held down after it, nor by a finger whose lift went missing
        assert_eq!(ui.touches(0, &[('u', 9., 150.)]), vec![]);
        assert_eq!(
            ui.touches(0, &[('d', 9., 150.), ('m', 9., 110.)]),
            vec![Msg::Rows(2)]
        );
        assert_eq!(ui.touches(0, &[('d', 9., 9.), ('u', 9., 9.)]), vec![Msg::Press]);
        // taken away
        assert_eq!(
            ui.touches(0, &[('d', 9., 9.), ('l', 9., 9.), ('m', 9., 90.), ('u', 9., 9.)]),
            vec![]
        );
        // it starts beside them
        assert_eq!(
            ui.touches(0, &[('d', 390., 150.), ('m', 9., 50.), ('u', 9., 50.)]),
            vec![]
        );
        // a mouse doesn't swipe
        let p = Point::new(9., 9.);
        let mouse = [
            iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left),
            iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left),
        ];
        assert_eq!(
            ui.send_at(iced::mouse::Cursor::Available(p), &mouse.map(Event::Mouse)),
            vec![Msg::Press]
        );
    }
}
