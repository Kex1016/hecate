//! Slider, the bare level track (OSD), and Progress with its job states.

use std::ops::RangeInclusive;

use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{column, row};
use iced::{Element, Event, Length, Point, Rectangle, Size, mouse};

use crate::deco::deco;
use crate::draw::{self, Renderer};
use crate::pointer::{self, Act, By};
use crate::press::{Message, said};
use crate::text::{text, width};
use crate::tokens::{DISABLED, Ink, Role, alpha};

/// Height of a track, its 1px border included.
pub const TRACK: f32 = 10.;

/// Paints a level track: 1px border in `tone`, ink-track inside, filled from the left to
/// `fraction` in `fill`. The fill moves in whole pixels: no easing, no glow.
pub fn paint_track(r: &mut Renderer, b: Rectangle, fraction: f32, tone: Ink, fill: Ink) {
    draw::rect(r, b, Ink::InkTrack);
    let inner = draw::inset(b, 1.);
    let w = (inner.width * fraction.clamp(0., 1.)).round();
    if w > 0. {
        draw::rect(r, Rectangle { width: w, ..inner }, fill);
    }
    draw::outline(r, b, 1., tone);
}

fn fraction(value: f32, range: &RangeInclusive<f32>) -> f32 {
    let span = range.end() - range.start();
    if span <= 0. {
        0.
    } else {
        ((value - range.start()) / span).clamp(0., 1.)
    }
}

/// A Progress track you can drag: a 10px track filled in text, and a 6x16 thumb ringed in
/// surface. Arrows step, Page Up/Down step ten times, Home/End jump to the ends.
///
/// ```ignore
/// Slider::new(0.0..=100.0, self.volume, Message::Volume).step(1.0)
/// ```
pub struct Slider<'a, M> {
    range: RangeInclusive<f32>,
    value: f32,
    step: f32,
    on_change: Box<dyn Fn(f32) -> M + 'a>,
    on_release: Option<M>,
    width: Length,
    disabled: bool,
    show_focus: bool,
    thumb: bool,
    id: Option<widget::Id>,
}

impl<'a, M: Message> Slider<'a, M> {
    /// A slider over `range` showing `value`.
    pub fn new(range: RangeInclusive<f32>, value: f32, on_change: impl Fn(f32) -> M + 'a) -> Self {
        Self {
            range,
            value,
            step: 1.,
            on_change: Box::new(on_change),
            on_release: None,
            width: Length::Fill,
            disabled: false,
            show_focus: false,
            thumb: true,
            id: None,
        }
    }

    /// How far one arrow press moves it, and what dragging snaps to.
    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// Sent when a drag ends (apply an expensive change once).
    pub fn on_release(mut self, message: M) -> Self {
        self.on_release = Some(message);
        self
    }

    /// The width of the track.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Takes no input, at reduced opacity.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Draws the focus outline whatever the focus (for galleries).
    pub fn show_focus(mut self, show: bool) -> Self {
        self.show_focus = show;
        self
    }

    /// An id, to focus it from a task.
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    fn snap(&self, value: f32) -> f32 {
        let start = *self.range.start();
        let stepped = if self.step > 0. {
            start + ((value - start) / self.step).round() * self.step
        } else {
            value
        };
        stepped.clamp(start, *self.range.end())
    }

    /// Which slider it is, whatever its value: what it says at its start.
    fn moves(&self) -> u64 {
        said(&(self.on_change)(*self.range.start()))
    }

    fn at(&self, bounds: Rectangle, x: f32) -> f32 {
        let f = ((x - bounds.x) / bounds.width).clamp(0., 1.);
        self.snap(self.range.start() + f * (self.range.end() - self.range.start()))
    }
}

#[derive(Debug, Default)]
struct SliderState {
    focused: bool,
    dragging: Option<By>,
    /// What it moved when it was pressed. Another slider at its place is not dragged along.
    moves: u64,
    /// A finger that is down here and hasn't gone sideways: it may be a swipe through the list the
    /// slider is in.
    waiting: Option<(By, Point)>,
}

/// How far a finger goes sideways before it drags. Less than a list waits for a swipe.
const SIDEWAYS: f32 = 6.;

impl widget::operation::Focusable for SliderState {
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

impl<'a, M: Message> Widget<M, iced::Theme, Renderer> for Slider<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SliderState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SliderState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        // 16px high so the thumb (4px over the track's top) fits in the box
        layout::Node::new(limits.resolve(self.width, Length::Shrink, Size::new(120., 16.)))
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, _: &Renderer, operation: &mut dyn Operation) {
        if !self.disabled {
            let state = tree.state.downcast_mut::<SliderState>();
            operation.focusable(self.id.as_ref(), layout.bounds(), state);
        }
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
        let state = tree.state.downcast_mut::<SliderState>();
        let act = pointer::act(event);
        if let Some(Act::Down(by)) = act {
            // it may never have come up
            state.dragging.take_if(|b| *b == by);
            state.waiting.take_if(|(b, _)| *b == by);
        }
        if self.disabled {
            return;
        }
        let bounds = layout.bounds();
        if matches!(act, Some(Act::Moved(..) | Act::Up(_)))
            && (state.dragging.is_some() || state.waiting.is_some())
            && state.moves != self.moves()
        {
            // the one that was dragged stays where it is
            state.waiting = None;
            if state.dragging.take().is_some()
                && let Some(m) = &self.on_release
            {
                shell.publish(m.clone());
            }
            shell.request_redraw();
            return;
        }
        let change = |shell: &mut Shell<'_, M>, this: &Self, v: f32| {
            if (v - this.value).abs() > f32::EPSILON {
                shell.publish((this.on_change)(v));
            }
        };
        match act {
            Some(Act::Down(by)) => {
                if state.focused {
                    state.focused = false;
                    shell.request_redraw();
                }
                if let Some(p) = cursor.position_over(bounds) {
                    state.moves = self.moves();
                    if by == By::Mouse {
                        state.dragging = Some(by);
                        change(shell, self, self.at(bounds, p.x));
                    } else {
                        state.waiting = Some((by, p));
                    }
                    shell.capture_event();
                }
            }
            Some(Act::Moved(by, position)) if state.waiting.is_some_and(|(b, _)| b == by) => {
                let Some((_, from)) = state.waiting else { return };
                let here = cursor.position().unwrap_or(position);
                let (dx, dy) = ((here.x - from.x).abs(), (here.y - from.y).abs());
                if dx >= SIDEWAYS && dx > dy {
                    state.waiting = None;
                    state.dragging = Some(by);
                    change(shell, self, self.at(bounds, position.x));
                    shell.capture_event();
                }
            }
            Some(Act::Up(by)) if state.waiting.is_some_and(|(b, _)| b == by) => {
                state.waiting = None;
                if let Some(p) = cursor.position_over(bounds) {
                    change(shell, self, self.at(bounds, p.x));
                    if let Some(m) = &self.on_release {
                        shell.publish(m.clone());
                    }
                    shell.capture_event();
                }
            }
            Some(Act::Lost(by)) if state.waiting.is_some_and(|(b, _)| b == by) => {
                state.waiting = None;
            }
            Some(Act::Moved(by, position)) if state.dragging == Some(by) => {
                change(shell, self, self.at(bounds, position.x));
                shell.capture_event();
            }
            // a lost finger leaves the slider where it dragged it
            Some(Act::Up(by) | Act::Lost(by)) if state.dragging == Some(by) => {
                state.dragging = None;
                if let Some(m) = &self.on_release {
                    shell.publish(m.clone());
                }
                shell.capture_event();
            }
            _ => {}
        }
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(bounds) => {
                let y = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / 40.,
                };
                if y != 0. {
                    change(shell, self, self.snap(self.value + y.signum() * self.step));
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) if state.focused => {
                let big = self.step * 10.;
                let v = match key {
                    Key::Named(Named::ArrowLeft | Named::ArrowDown) => self.value - self.step,
                    Key::Named(Named::ArrowRight | Named::ArrowUp) => self.value + self.step,
                    Key::Named(Named::PageDown) => self.value - big,
                    Key::Named(Named::PageUp) => self.value + big,
                    Key::Named(Named::Home) => *self.range.start(),
                    Key::Named(Named::End) => *self.range.end(),
                    _ => return,
                };
                change(shell, self, self.snap(v));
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
        let state = tree.state.downcast_ref::<SliderState>();
        if self.disabled {
            mouse::Interaction::default()
        } else if state.dragging.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Grab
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
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<SliderState>();
        let b = layout.bounds();
        let track = Rectangle {
            y: b.y + 4.,
            height: TRACK,
            ..b
        };
        let f = fraction(self.value, &self.range);
        let ink = |i: Ink| {
            if self.disabled {
                alpha(i.color(), DISABLED)
            } else {
                i.color()
            }
        };
        // the track, by hand so disabled can dim it
        draw::rect(renderer, track, Ink::InkTrack);
        let inner = draw::inset(track, 1.);
        let w = (inner.width * f).round();
        draw::rect(renderer, Rectangle { width: w, ..inner }, ink(Ink::Text));
        draw::outline(renderer, track, 1., ink(Ink::Text));
        if self.thumb {
            let x = (track.x + track.width * f - 3.)
                .round()
                .clamp(track.x - 3., track.x + track.width - 3.);
            let thumb = Rectangle {
                x,
                y: b.y,
                width: 6.,
                height: 16.,
            };
            draw::rect(renderer, draw::expand(thumb, 2.), Ink::Surface);
            draw::rect(renderer, thumb, ink(Ink::Text));
        }
        if !self.disabled && (state.focused || self.show_focus) {
            draw::focus_ring(renderer, draw::expand(b, 2.));
        }
    }
}

impl<'a, M: Message + 'a> From<Slider<'a, M>> for Element<'a, M> {
    fn from(s: Slider<'a, M>) -> Self {
        Element::new(s)
    }
}

/// A slider row as the design system lays it out: the name in 8ch on the left, the track, and
/// the number in 3ch on the right.
pub fn slider_row<'a, M: Message + 'a>(name: impl Into<String>, slider: Slider<'a, M>) -> Element<'a, M> {
    let number = format!("{:.0}", slider.value);
    row![
        text(Role::Body, name).width(width(Role::Body, 8)),
        slider,
        text(Role::Body, number).right().width(width(Role::Body, 3)),
    ]
    .spacing(12)
    .align_y(iced::Alignment::Center)
    .into()
}

/// The bare level track (no thumb), filled to `fraction`: the OSD's level, a meter.
pub fn level<'a, M: 'a>(fraction: f32) -> Element<'a, M> {
    deco(iced::widget::Space::new())
        .width(Length::Fill)
        .height(TRACK)
        .under(move |r, b| paint_track(r, b, fraction, Ink::Text, Ink::Text))
        .into()
}

/// Where a job is, for [`progress`]. The state is always written as a word; colour repeats it.
#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    /// Not started: an empty dashed track, the word in subtle.
    Waiting,
    /// Preparing: the fill in subtle. Nothing sent yet.
    Preparing(f32),
    /// Running: the fill in text.
    Running(f32),
    /// Done: a full foam fill, the word in foam.
    Done,
    /// Failed at a fraction: a love fill and border, and the reason in place of the count.
    Failed(f32, String),
}

/// A Progress: the word and the count above a 10px track, 14px head, 4px apart.
///
/// `word` names the step ("copying", "waiting"), `count` is the tabular count ("3 / 12").
pub fn progress<'a, M: 'a>(word: impl Into<String>, count: impl Into<String>, job: Job) -> Element<'a, M> {
    let (word_ink, count_ink, fill, tone, f, count) = match &job {
        Job::Waiting => (Ink::Subtle, Ink::InkMuted, Ink::Text, Ink::Text, 0., count.into()),
        Job::Preparing(f) => (
            Ink::Subtle,
            Ink::InkMuted,
            Ink::Subtle,
            Ink::Text,
            *f,
            count.into(),
        ),
        Job::Running(f) => (Ink::Text, Ink::InkMuted, Ink::Text, Ink::Text, *f, count.into()),
        Job::Done => (Ink::Foam, Ink::InkMuted, Ink::Foam, Ink::Text, 1., count.into()),
        Job::Failed(f, why) => (Ink::Love, Ink::Love, Ink::Love, Ink::Love, *f, why.clone()),
    };
    let dashed = matches!(job, Job::Waiting);
    let track = deco(iced::widget::Space::new())
        .width(Length::Fill)
        .height(TRACK)
        .under(move |r, b| {
            if dashed {
                draw::rect(r, b, Ink::InkTrack);
                draw::dashed(r, b, 1., 2., Ink::Text.color());
            } else {
                paint_track(r, b, f, tone, fill);
            }
        });
    column![
        row![
            text(Role::Code, word).ink(word_ink).width(Length::Fill),
            text(Role::Code, count).ink(count_ink),
        ],
        track,
    ]
    .spacing(4)
    .into()
}

/// Progress bars stacked 10px apart.
pub fn progress_stack<'a, M: 'a>(bars: impl IntoIterator<Item = Element<'a, M>>) -> Element<'a, M> {
    iced::widget::Column::with_children(bars).spacing(10).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fraction_clamps() {
        assert_eq!(fraction(50., &(0.0..=100.)), 0.5);
        assert_eq!(fraction(150., &(0.0..=100.)), 1.);
        assert_eq!(fraction(1., &(1.0..=1.)), 0.);
    }

    #[test]
    fn values_snap_to_the_step() {
        let s: Slider<'_, f32> = Slider::new(0.0..=100.0, 50., |v| v).step(5.);
        assert_eq!(s.snap(52.), 50.);
        assert_eq!(s.snap(53.), 55.);
        assert_eq!(s.snap(140.), 100.);
        let r = Rectangle::new(iced::Point::ORIGIN, Size::new(200., 16.));
        assert_eq!(s.at(r, 100.), 50.);
        assert_eq!(s.at(r, -10.), 0.);
    }
}
