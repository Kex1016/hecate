//! Where the parts of the screen go: the clock, an alarm, the login window (with the failure
//! under it) and what is along the bottom, measured instead of guessed.
//!
//! On a tall enough screen the clock and the login window stand where the design puts them. What
//! doesn't fit gives way in this order: the login window moves up until it, and the failure
//! window under it, end above the bottom; the clock moves up, then a smaller one takes its place,
//! then there is none. The password is always there.

use haiiro_iced::draw::Renderer;
use haiiro_iced::iced;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, mouse};

use super::Message;

/// Between two parts, and between a part and the top of the screen, at least.
const GAP: f32 = 16.;

/// The parts, in the order they are kept.
const CLOCK: usize = 0;
const SMALL_CLOCK: usize = 1;
const ALARM: usize = 2;
const LOGIN: usize = 3;
const BOTTOM: usize = 4;

/// Where the parts end up. `None`: left out.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Tops {
    clock: Option<f32>,
    small_clock: Option<f32>,
    alarm: f32,
    login: f32,
    bottom: f32,
}

/// From the parts' heights. `clock_top` and `login_top` are where they want to be.
fn tops(room: f32, heights: [f32; 5], clock_top: f32, login_top: f32) -> Tops {
    let [clock, small, alarm, login, bottom] = heights;
    let bottom_top = (room - bottom).max(0.);
    let over = if alarm > 0. { alarm + GAP } else { 0. };
    let last = (bottom_top - GAP - login).max(0.);
    // an alarm that has no room over the login window pushes it down, as far as there is room
    let first = if alarm > 0. { over + GAP } else { 0. };
    let login_at = login_top.max(first).min(last);
    let ceiling = login_at - over;
    let fits = |h: f32| {
        let top = clock_top.min(ceiling - GAP - h);
        (top >= GAP).then_some(top.round())
    };
    let clock = fits(clock);
    Tops {
        clock,
        small_clock: if clock.is_none() { fits(small) } else { None },
        alarm: (ceiling).max(0.).round(),
        login: login_at.round(),
        bottom: bottom_top.round(),
    }
}

pub(super) struct Arrange<'a> {
    parts: [Element<'a, Message>; 5],
    clock_top: f32,
    login_top: f32,
}

impl<'a> Arrange<'a> {
    pub(super) fn new(
        [clock, small_clock]: [Element<'a, Message>; 2],
        alarm: Element<'a, Message>,
        login: Element<'a, Message>,
        bottom: Element<'a, Message>,
    ) -> Self {
        Arrange {
            parts: [clock, small_clock, alarm, login, bottom],
            clock_top: 0.,
            login_top: 0.,
        }
    }

    /// Where the clock and the login window go when there is room.
    pub(super) fn at(mut self, clock_top: f32, login_top: f32) -> Self {
        self.clock_top = clock_top;
        self.login_top = login_top;
        self
    }
}

/// The parts that were not left out, with their trees and places.
fn there(layout: Layout<'_>) -> impl Iterator<Item = (usize, Layout<'_>)> {
    layout
        .children()
        .enumerate()
        .filter(|(_, l)| l.bounds().height > 0.)
}

impl Widget<Message, iced::Theme, Renderer> for Arrange<'_> {
    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let full = limits.max();
        let loose = layout::Limits::new(Size::ZERO, full);
        let mut nodes: Vec<layout::Node> = self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .map(|(part, tree)| part.as_widget_mut().layout(tree, renderer, &loose))
            .collect();
        let heights = std::array::from_fn(|i| nodes[i].size().height);
        let at = tops(full.height, heights, self.clock_top, self.login_top);
        for (i, top) in [
            (CLOCK, at.clock),
            (SMALL_CLOCK, at.small_clock),
            (ALARM, Some(at.alarm)),
            (LOGIN, Some(at.login)),
            (BOTTOM, Some(at.bottom)),
        ] {
            let Some(top) = top else {
                nodes[i] = layout::Node::new(Size::ZERO);
                continue;
            };
            let x = ((full.width - nodes[i].size().width) / 2.).max(0.).round();
            nodes[i].move_to_mut(Point::new(x, top));
        }
        layout::Node::with_children(full, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.traverse(&mut |operation| {
            for (i, l) in there(layout) {
                self.parts[i]
                    .as_widget_mut()
                    .operate(&mut tree.children[i], l, renderer, operation);
            }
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
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        for (i, l) in there(layout) {
            self.parts[i].as_widget_mut().update(
                &mut tree.children[i],
                event,
                l,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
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
        there(layout)
            .map(|(i, l)| {
                self.parts[i]
                    .as_widget()
                    .mouse_interaction(&tree.children[i], l, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        for (i, l) in there(layout) {
            self.parts[i]
                .as_widget()
                .draw(&tree.children[i], r, theme, style, l, cursor, viewport);
        }
    }
}

impl<'a> From<Arrange<'a>> for Element<'a, Message> {
    fn from(a: Arrange<'a>) -> Self {
        Element::new(a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The heights at normal text: clock, small clock, no alarm, login and failure, the strip.
    const PARTS: [f32; 5] = [248., 170., 0., 320., 50.];

    #[test]
    fn a_tall_screen_has_everything_where_it_was_drawn() {
        let at = tops(1080., PARTS, 144., 564.);
        assert_eq!((at.clock, at.login, at.bottom), (Some(144.), 564., 1030.));
        assert_eq!(at.small_clock, None);
    }

    #[test]
    fn what_does_not_fit_moves_up_and_the_clock_gives_way() {
        for room in [900., 768., 720., 600., 480., 384., 360.] {
            let at = tops(room, PARTS, room * 120. / 900., room * 470. / 900.);
            if room > 400. {
                assert!(at.login + PARTS[LOGIN] + GAP <= at.bottom, "{room}: {at:?}");
            }
            assert!(at.login >= 0., "{room}");
            for (top, height) in [(at.clock, PARTS[CLOCK]), (at.small_clock, PARTS[SMALL_CLOCK])] {
                if let Some(top) = top {
                    assert!(top >= GAP && top + height + GAP <= at.login, "{room}: {at:?}");
                }
            }
        }
        // 720 keeps a clock, 480 has no room for one
        let at = tops(720., PARTS, 96., 376.);
        assert!(at.clock.is_some() || at.small_clock.is_some(), "{at:?}");
        let at = tops(480., PARTS, 64., 251.);
        assert_eq!((at.clock, at.small_clock), (None, None));
    }

    #[test]
    fn an_alarm_stands_between_the_clock_and_the_login_window() {
        let mut parts = PARTS;
        parts[ALARM] = 110.;
        let at = tops(1080., parts, 144., 564.);
        assert_eq!(at.alarm, 564. - GAP - 110.);
        assert!(at.clock.unwrap() + PARTS[CLOCK] + GAP <= at.alarm);
        // where the clock has no room the alarm still does
        let at = tops(600., parts, 80., 313.);
        assert_eq!((at.clock, at.small_clock), (None, None));
        assert!(at.alarm >= 0. && at.alarm + 110. <= at.login, "{at:?}");
    }
}
