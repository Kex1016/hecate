//! The still-image widget Scry and Satchel share: fit or a fixed scale, zoom about the cursor,
//! drag to pan, quarter-turn rotation (iced rotates on the GPU), flips (done once on the
//! pixels), and a black, checker or haiiro background. The app owns the [`View`] and gets a
//! new one through `on_change`; keys call [`View`]'s methods.
//!
//! [`Shown`] is a decoded still as an iced image handle (made on the decode worker, without
//! copying the pixels); [`prefetcher`] builds the decode-ahead pool that produces them.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use haiiro_iced::iced;
use haiiro_iced::tokens::{hex, palette};
use iced::advanced::image::{self as adv_image, FilterMethod, Handle};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::{Color, Element, Event, Length, Point, Radians, Rectangle, Size, Vector, mouse};

use crate::cache::Prefetcher;
use crate::decode::{self, Format, Still};

/// A decoded still ready for iced.
#[derive(Debug, Clone)]
pub struct Shown {
    pub handle: Handle,
    pub width: u32,
    pub height: u32,
    pub format: Format,
    /// Full size, orientation applied (the still may have been decoded smaller).
    pub source_size: (u32, u32),
    pub path: PathBuf,
}

impl Shown {
    pub fn new(still: Still) -> Self {
        let Still {
            width,
            height,
            rgba,
            format,
            source_size,
            path,
        } = still;
        Shown {
            handle: Handle::from_rgba(width, height, rgba),
            width,
            height,
            format,
            source_size,
            path,
        }
    }

    /// A mirrored copy (left to right, or top to bottom).
    pub fn flipped(&self, horizontal: bool) -> Shown {
        let Handle::Rgba { pixels, .. } = &self.handle else {
            return self.clone();
        };
        let mut still = Still {
            width: self.width,
            height: self.height,
            rgba: pixels.to_vec(),
            format: self.format,
            source_size: self.source_size,
            path: self.path.clone(),
        };
        if horizontal {
            still.flip_horizontal();
        } else {
            still.flip_vertical();
        }
        Shown::new(still)
    }
}

/// The decode-ahead pool for the widget: `workers` threads, `budget` bytes, stills decoded at
/// most `fit` pixels (`None`: full size; a preview pane passes its size).
pub fn prefetcher(
    workers: usize,
    budget: usize,
    fit: Option<(u32, u32)>,
    notify: impl Fn(&Path) + Send + Sync + 'static,
) -> Prefetcher<Shown> {
    let opts = decode::Options {
        fit,
        ..Default::default()
    };
    Prefetcher::new(
        workers,
        budget,
        opts,
        |still| {
            let n = still.bytes();
            (Shown::new(still), n)
        },
        notify,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Background {
    #[default]
    Haiiro,
    Black,
    Checker,
}

impl Background {
    pub fn next(self) -> Self {
        match self {
            Background::Haiiro => Background::Black,
            Background::Black => Background::Checker,
            Background::Checker => Background::Haiiro,
        }
    }
}

pub const MIN_SCALE: f32 = 0.02;
pub const MAX_SCALE: f32 = 64.0;
const STEP: f32 = 1.25;

/// How the still is shown. Owned by the app.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    /// `None`: fit inside the widget (never enlarged); `Some(s)`: `s` logical pixels per
    /// image pixel (1.0 is 1:1).
    pub scale: Option<f32>,
    /// Pan from centred, in logical pixels.
    pub offset: Vector,
    /// Clockwise quarter turns, 0 to 3.
    pub turns: u8,
    pub background: Background,
    /// The fit scale the widget last drew with, so keys can zoom from fit.
    fit: Cell<f32>,
}

impl Default for View {
    fn default() -> Self {
        View {
            scale: None,
            offset: Vector::ZERO,
            turns: 0,
            background: Background::default(),
            fit: Cell::new(1.0),
        }
    }
}

impl View {
    /// The scale in effect.
    pub fn current_scale(&self) -> f32 {
        self.scale.unwrap_or(self.fit.get())
    }
    pub fn fit(&mut self) {
        self.scale = None;
        self.offset = Vector::ZERO;
    }
    pub fn actual_size(&mut self) {
        self.scale = Some(1.0);
        self.offset = Vector::ZERO;
    }
    pub fn toggle_fit(&mut self) {
        if self.scale.is_none() {
            self.actual_size()
        } else {
            self.fit()
        }
    }
    pub fn zoom_in(&mut self) {
        self.zoom_about(STEP, Vector::ZERO);
    }
    pub fn zoom_out(&mut self) {
        self.zoom_about(1.0 / STEP, Vector::ZERO);
    }
    /// Zoom by `factor` keeping the point `at` (from the widget's centre) still.
    pub fn zoom_about(&mut self, factor: f32, at: Vector) {
        let old = self.current_scale();
        let new = (old * factor).clamp(MIN_SCALE, MAX_SCALE);
        let k = new / old;
        // The point under `at` is at `at - offset` from the image centre, scaled by k.
        self.offset = at - (at - self.offset) * k;
        self.scale = Some(new);
    }
    pub fn rotate_cw(&mut self) {
        self.turns = (self.turns + 1) % 4;
        self.offset = Vector::ZERO;
    }
    pub fn rotate_ccw(&mut self) {
        self.turns = (self.turns + 3) % 4;
        self.offset = Vector::ZERO;
    }
    pub fn pan(&mut self, by: Vector) {
        self.offset = self.offset + by;
    }
    /// Back to fit, unrotated (a new file).
    pub fn reset(&mut self) {
        let bg = self.background;
        *self = View {
            background: bg,
            ..View::default()
        };
    }

    /// Where the image goes in `bounds` for an image of `size` pixels: the rectangle of the
    /// unrotated image (iced rotates it about its centre), and the scale.
    pub fn placement(&self, bounds: Rectangle, size: Size) -> (Rectangle, f32) {
        let turned = if self.turns % 2 == 1 {
            Size::new(size.height, size.width)
        } else {
            size
        };
        let fit = (bounds.width / turned.width)
            .min(bounds.height / turned.height)
            .min(1.0);
        self.fit.set(fit.max(MIN_SCALE));
        let s = self.current_scale();
        let shown = Size::new(turned.width * s, turned.height * s);
        // Keep the image on screen: no pan along an axis that fits.
        let clamp = |o: f32, shown: f32, room: f32| {
            if shown <= room {
                0.0
            } else {
                o.clamp(-(shown - room) / 2.0, (shown - room) / 2.0)
            }
        };
        let off = Vector::new(
            clamp(self.offset.x, shown.width, bounds.width),
            clamp(self.offset.y, shown.height, bounds.height),
        );
        let c = bounds.center() + off;
        let (w, h) = (size.width * s, size.height * s);
        (
            Rectangle::new(Point::new(c.x - w / 2.0, c.y - h / 2.0), Size::new(w, h)),
            s,
        )
    }
}

/// The widget.
pub struct StillView<'a, Message> {
    shown: &'a Shown,
    view: &'a View,
    on_change: Option<Box<dyn Fn(View) -> Message + 'a>>,
    width: Length,
    height: Length,
}

/// A still in its [`View`].
pub fn still<'a, Message>(shown: &'a Shown, view: &'a View) -> StillView<'a, Message> {
    StillView {
        shown,
        view,
        on_change: None,
        width: Length::Fill,
        height: Length::Fill,
    }
}

impl<'a, Message> StillView<'a, Message> {
    /// Wheel zoom, drag pan and double-click fit/1:1 send the new view.
    pub fn on_change(mut self, f: impl Fn(View) -> Message + 'a) -> Self {
        self.on_change = Some(Box::new(f));
        self
    }
    pub fn width(mut self, w: impl Into<Length>) -> Self {
        self.width = w.into();
        self
    }
    pub fn height(mut self, h: impl Into<Length>) -> Self {
        self.height = h.into();
        self
    }
}

#[derive(Default)]
struct State {
    drag: Option<(Point, Vector)>,
    last_click: Option<Instant>,
}

const CHECK: f32 = 8.0;

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for StillView<'_, Message>
where
    Renderer: adv_image::Renderer<Handle = Handle>,
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(self.width, self.height, Size::ZERO))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let Some(on_change) = &self.on_change else { return };
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(p) = cursor.position_in(bounds) else {
                    return;
                };
                let lines = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / 40.0,
                };
                if lines == 0.0 {
                    return;
                }
                let mut v = self.view.clone();
                let at = Vector::new(p.x - bounds.width / 2.0, p.y - bounds.height / 2.0);
                v.zoom_about(1.1f32.powf(lines), at);
                shell.publish(on_change(v));
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(p) = cursor.position_over(bounds) else {
                    return;
                };
                let now = Instant::now();
                if state
                    .last_click
                    .is_some_and(|t| now - t < Duration::from_millis(350))
                {
                    state.last_click = None;
                    state.drag = None;
                    let mut v = self.view.clone();
                    v.toggle_fit();
                    shell.publish(on_change(v));
                } else {
                    state.last_click = Some(now);
                    state.drag = Some((p, self.view.offset));
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some((start, offset)) = state.drag {
                    let mut v = self.view.clone();
                    v.offset = offset + (*position - start);
                    // A pan from fit pins the fit scale, so the image doesn't jump.
                    v.scale = Some(v.current_scale());
                    shell.publish(on_change(v));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag = None;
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
        if state.drag.is_some() {
            mouse::Interaction::Grabbing
        } else if self.on_change.is_some() && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let size = Size::new(self.shown.width as f32, self.shown.height as f32);
        // Scale relative to the decoded pixels; a downscaled decode still zooms like the
        // full image would (1:1 means one source pixel per logical pixel).
        let k = self.shown.source_size.0 as f32 / self.shown.width.max(1) as f32;
        let (rect, s) = self
            .view
            .placement(bounds, Size::new(size.width * k, size.height * k));
        let turned = if self.view.turns % 2 == 1 {
            Rectangle::new(
                rect.center() - Vector::new(rect.height / 2.0, rect.width / 2.0),
                Size::new(rect.height, rect.width),
            )
        } else {
            rect
        };
        renderer.with_layer(bounds, |r| {
            let fill = |r: &mut Renderer, rect: Rectangle, c: Color| {
                r.fill_quad(
                    Quad {
                        bounds: rect,
                        ..Quad::default()
                    },
                    c,
                );
            };
            match self.view.background {
                Background::Black => fill(r, bounds, Color::BLACK),
                Background::Haiiro => fill(r, bounds, hex(palette::BASE)),
                Background::Checker => {
                    fill(r, bounds, hex(palette::BASE));
                    if let Some(area) = turned.intersection(&bounds) {
                        fill(r, area, hex(palette::OVERLAY));
                        let x0 = (area.x / CHECK).floor() as i32;
                        let y0 = (area.y / CHECK).floor() as i32;
                        let x1 = ((area.x + area.width) / CHECK).ceil() as i32;
                        let y1 = ((area.y + area.height) / CHECK).ceil() as i32;
                        for y in y0..y1 {
                            for x in x0..x1 {
                                if (x + y) % 2 == 0 {
                                    let cell = Rectangle::new(
                                        Point::new(x as f32 * CHECK, y as f32 * CHECK),
                                        Size::new(CHECK, CHECK),
                                    );
                                    if let Some(c) = cell.intersection(&area) {
                                        fill(r, c, hex(palette::HIGHLIGHT_MED));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            r.draw_image(
                adv_image::Image {
                    handle: self.shown.handle.clone(),
                    // Crisp pixels when zoomed in; smooth when shrunk.
                    filter_method: if s * k >= 2.0 {
                        FilterMethod::Nearest
                    } else {
                        FilterMethod::Linear
                    },
                    rotation: Radians(self.view.turns as f32 * std::f32::consts::FRAC_PI_2),
                    border_radius: Default::default(),
                    opacity: 1.0,
                    snap: self.view.turns == 0,
                },
                rect,
                bounds,
            );
        });
    }
}

impl<'a, Message: 'a, Theme: 'a, Renderer> From<StillView<'a, Message>>
    for Element<'a, Message, Theme, Renderer>
where
    Renderer: adv_image::Renderer<Handle = Handle> + 'a,
{
    fn from(w: StillView<'a, Message>) -> Self {
        Element::new(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_never_enlarges_and_turns_swap_sides() {
        let v = View::default();
        let b = Rectangle::new(Point::ORIGIN, Size::new(800.0, 600.0));
        let (r, s) = v.placement(b, Size::new(400.0, 300.0));
        assert_eq!(s, 1.0);
        assert_eq!(
            r,
            Rectangle::new(Point::new(200.0, 150.0), Size::new(400.0, 300.0))
        );
        let (_, s) = v.placement(b, Size::new(1600.0, 600.0));
        assert_eq!(s, 0.5);
        let mut v = View::default();
        v.rotate_cw();
        // A 1200x400 image on its side fits 600 tall: scale 0.5, drawn unrotated 600x200.
        let (r, s) = v.placement(b, Size::new(1200.0, 400.0));
        assert_eq!(s, 0.5);
        assert_eq!(r.size(), Size::new(600.0, 200.0));
        assert_eq!(r.center(), b.center());
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let mut v = View {
            scale: Some(1.0),
            ..Default::default()
        };
        let at = Vector::new(100.0, 50.0);
        v.zoom_about(2.0, at);
        assert_eq!(v.scale, Some(2.0));
        // The image point that was at `at` (100, 50 from the centre) is at 200, 100 from the
        // image centre now, so the image moved by -100, -50.
        assert_eq!(v.offset, Vector::new(-100.0, -50.0));
        v.zoom_about(1000.0, Vector::ZERO);
        assert_eq!(v.scale, Some(MAX_SCALE));
    }

    #[test]
    fn pan_is_clamped_to_the_image() {
        let mut v = View {
            scale: Some(1.0),
            ..Default::default()
        };
        v.pan(Vector::new(5000.0, 5000.0));
        let b = Rectangle::new(Point::ORIGIN, Size::new(100.0, 100.0));
        let (r, _) = v.placement(b, Size::new(300.0, 80.0));
        // 200 px of slack across: at most 100 either way; none down (it fits).
        assert_eq!(r.center().x, 50.0 + 100.0);
        assert_eq!(r.x, 0.0);
        assert_eq!(r.center().y, 50.0);
    }

    #[test]
    fn flips_make_new_handles() {
        let s = Shown::new(Still {
            width: 2,
            height: 1,
            rgba: vec![1, 0, 0, 255, 2, 0, 0, 255],
            format: Format::Png,
            source_size: (2, 1),
            path: PathBuf::new(),
        });
        let f = s.flipped(true);
        let Handle::Rgba { pixels, .. } = &f.handle else {
            panic!()
        };
        assert_eq!(pixels[0], 2);
        assert_ne!(f.handle.id(), s.handle.id());
    }
}
