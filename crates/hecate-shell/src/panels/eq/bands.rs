//! The ten bars of the equalizer (`EqualizerView.qml`): a hairline track each, filled from the
//! bottom to the gain, dragged with the pointer, stepped with the wheel or, once focused, with
//! the keys (left and right pick a band, up and down step it, Home and End jump to the ends).

use haiiro_iced::draw::{self, Renderer};
use haiiro_iced::iced;
use haiiro_iced::pointer::{self, Act, By};
use haiiro_iced::text::{Seg, draw_segs, seg};
use haiiro_iced::tokens::{Ink, Role};
use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell};
use iced::keyboard::{self, Key, key::Named};
use iced::{Element, Event, Length, Point, Rectangle, Size, mouse};

pub const BANDS: usize = 10;
/// The most a band is moved either way, dB.
pub const RANGE: f32 = 12.;
/// Height of the bars.
pub const BAR_HEIGHT: f32 = 220.;
/// Room above for the number.
const HEAD: f32 = 14.;
const GAP: f32 = 10.;

pub struct Bands<'a, M> {
    gains: [f32; BANDS],
    on_change: Box<dyn Fn(usize, f32) -> M + 'a>,
}

impl<'a, M> Bands<'a, M> {
    pub fn new(gains: [f32; BANDS], on_change: impl Fn(usize, f32) -> M + 'a) -> Self {
        Bands {
            gains,
            on_change: Box::new(on_change),
        }
    }
}

#[derive(Debug, Default)]
struct State {
    focused: bool,
    /// The band the keys act on.
    current: usize,
    dragging: Option<(By, usize)>,
}

impl widget::operation::Focusable for State {
    fn is_focused(&self) -> bool {
        self.focused
    }
    fn focus(&mut self) {
        self.focused = true;
    }
    fn unfocus(&mut self) {
        self.focused = false;
    }
}

/// The band's column: x and width.
pub fn column(bounds: Rectangle, index: usize) -> (f32, f32) {
    let w = (bounds.width - GAP * (BANDS as f32 - 1.)) / BANDS as f32;
    (bounds.x + index as f32 * (w + GAP), w)
}

/// Which band the x position is over.
pub fn band_at(bounds: Rectangle, x: f32) -> Option<usize> {
    (0..BANDS).find(|i| {
        let (cx, w) = column(bounds, *i);
        x >= cx && x <= cx + w + GAP / 2. && x >= cx - GAP / 2.
    })
}

/// The gain for a y position over the bar area (top is +12, bottom -12), in whole dB.
pub fn gain_at(bounds: Rectangle, y: f32) -> f32 {
    let top = bounds.y + HEAD;
    let f = 1. - ((y - top) / BAR_HEIGHT).clamp(0., 1.);
    (f * 2. * RANGE - RANGE).round().clamp(-RANGE, RANGE)
}

/// The fill's height inside a bar for a gain.
pub fn fill_height(gain: f32) -> f32 {
    ((BAR_HEIGHT - 2.) * (gain.clamp(-RANGE, RANGE) + RANGE) / (2. * RANGE)).round()
}

impl<'a, M: Clone> Widget<M, iced::Theme, Renderer> for Bands<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(HEAD + BAR_HEIGHT))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(
            Length::Fill,
            Length::Fixed(HEAD + BAR_HEIGHT),
            Size::new(300., HEAD + BAR_HEIGHT),
        ))
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, _: &Renderer, operation: &mut dyn Operation) {
        let state = tree.state.downcast_mut::<State>();
        operation.focusable(None, layout.bounds(), state);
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
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        let set = |shell: &mut Shell<'_, M>, this: &Self, i: usize, g: f32| {
            if (g - this.gains[i]).abs() > f32::EPSILON {
                shell.publish((this.on_change)(i, g));
            }
        };
        match pointer::act(event) {
            Some(Act::Down(by)) => {
                // it may never have come up
                state.dragging.take_if(|(b, _)| *b == by);
                if let Some(p) = cursor.position_over(bounds)
                    && let Some(i) = band_at(bounds, p.x)
                {
                    state.dragging = Some((by, i));
                    state.current = i;
                    state.focused = true;
                    set(shell, self, i, gain_at(bounds, p.y));
                    shell.capture_event();
                } else if state.focused {
                    state.focused = false;
                    shell.request_redraw();
                }
            }
            Some(Act::Moved(by, position)) => {
                if let Some((_, i)) = state.dragging.filter(|(b, _)| *b == by) {
                    set(shell, self, i, gain_at(bounds, position.y));
                    shell.capture_event();
                }
            }
            Some(Act::Up(by) | Act::Lost(by)) if state.dragging.is_some_and(|(b, _)| b == by) => {
                state.dragging = None;
                shell.capture_event();
            }
            _ => {}
        }
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if let Some(p) = cursor.position_over(bounds)
                    && let Some(i) = band_at(bounds, p.x)
                {
                    let y = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => *y,
                        mouse::ScrollDelta::Pixels { y, .. } => y / 40.,
                    };
                    if y != 0. {
                        set(shell, self, i, (self.gains[i] + y.signum()).clamp(-RANGE, RANGE));
                        shell.capture_event();
                    }
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) if state.focused => {
                let i = state.current;
                match key {
                    Key::Named(Named::ArrowLeft) => state.current = i.saturating_sub(1),
                    Key::Named(Named::ArrowRight) => state.current = (i + 1).min(BANDS - 1),
                    Key::Named(Named::ArrowUp) => set(shell, self, i, (self.gains[i] + 1.).min(RANGE)),
                    Key::Named(Named::ArrowDown) => set(shell, self, i, (self.gains[i] - 1.).max(-RANGE)),
                    Key::Named(Named::Home) => set(shell, self, i, RANGE),
                    Key::Named(Named::End) => set(shell, self, i, -RANGE),
                    _ => return,
                }
                shell.request_redraw();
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
        if state.dragging.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let b = layout.bounds();
        let hovered = cursor.position_over(b).and_then(|p| band_at(b, p.x));
        for i in 0..BANDS {
            let (x, w) = column(b, i);
            let bar = Rectangle {
                x: x.round(),
                y: b.y + HEAD,
                width: w.round(),
                height: BAR_HEIGHT,
            };
            draw::rect(renderer, bar, Ink::InkTrack);
            let h = fill_height(self.gains[i]);
            draw::rect(
                renderer,
                Rectangle {
                    x: bar.x + 1.,
                    y: bar.y + BAR_HEIGHT - 1. - h,
                    width: bar.width - 2.,
                    height: h,
                },
                Ink::Text,
            );
            draw::outline(renderer, bar, 1., Ink::Text);
            let active = hovered == Some(i) || state.dragging.is_some_and(|(_, d)| d == i);
            if active {
                let g = self.gains[i].round() as i32;
                let words: Vec<Seg> = vec![seg(format!("{}{g}", if g > 0 { "+" } else { "" }), Ink::Gold)];
                let n = words[0].text.chars().count() as f32;
                draw_segs(
                    renderer,
                    &words,
                    Point::new(bar.x + (bar.width - n * Role::Caption.ch()) / 2., b.y),
                    Role::Caption,
                    Ink::Gold.color(),
                    *viewport,
                );
            }
            if state.focused && state.current == i {
                draw::focus_ring(renderer, bar);
            }
        }
    }
}

impl<'a, M: Clone + 'a> From<Bands<'a, M>> for Element<'a, M> {
    fn from(b: Bands<'a, M>) -> Self {
        Element::new(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Rectangle {
        Rectangle {
            x: 10.,
            y: 100.,
            width: 540.,
            height: HEAD + BAR_HEIGHT,
        }
    }

    #[test]
    fn the_top_is_plus_twelve_and_the_bottom_minus_twelve() {
        let b = bounds();
        assert_eq!(gain_at(b, b.y + HEAD), 12.);
        assert_eq!(gain_at(b, b.y + HEAD + BAR_HEIGHT), -12.);
        assert_eq!(gain_at(b, b.y + HEAD + BAR_HEIGHT / 2.), 0.);
        // beyond the bar clamps
        assert_eq!(gain_at(b, b.y - 50.), 12.);
        assert_eq!(gain_at(b, b.y + 1000.), -12.);
    }

    #[test]
    fn a_flat_band_fills_half() {
        assert_eq!(fill_height(0.), 109.);
        assert_eq!(fill_height(-12.), 0.);
        assert_eq!(fill_height(12.), BAR_HEIGHT - 2.);
    }

    #[test]
    fn every_band_is_found_and_the_gaps_belong_to_a_neighbour() {
        let b = bounds();
        for i in 0..BANDS {
            let (x, w) = column(b, i);
            assert_eq!(band_at(b, x + w / 2.), Some(i));
        }
        assert_eq!(band_at(b, b.x - 20.), None);
    }
}
