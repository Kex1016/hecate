//! The iced side: [`video`], the widget that shows a [`Player`], and [`host`], the root
//! wrapper that notices when a subsurface view wasn't drawn in a frame (scrolled out, hidden)
//! so it can be unmapped.
//!
//! Both need iced's wgpu renderer (render primitives); under tiny-skia nothing is drawn.

use haiiro_iced::iced;
use iced::advanced::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{self, Tree, Widget};
use iced::widget::stack;
use iced::{Color, Element, Length, Point, Rectangle, Size, mouse};
use iced_wgpu::graphics::Viewport;
use iced_wgpu::primitive::{self, Renderer as _};
use iced_wgpu::wgpu;

use crate::{Player, Route};

type R = iced::Renderer;

/// A view of `player`'s video, filling its space (letterboxed by mpv).
pub fn video(player: &Player) -> Video {
    Video {
        player: player.clone(),
        width: Length::Fill,
        height: Length::Fill,
        waiting: Color::BLACK,
    }
}

pub struct Video {
    player: Player,
    width: Length,
    height: Length,
    waiting: Color,
}

impl Video {
    pub fn width(mut self, w: impl Into<Length>) -> Self {
        self.width = w.into();
        self
    }
    pub fn height(mut self, h: impl Into<Length>) -> Self {
        self.height = h.into();
        self
    }
    /// What the view shows until mpv's first frame is up (default black).
    pub fn waiting(mut self, c: Color) -> Self {
        self.waiting = c;
        self
    }
}

impl<Message, Theme> Widget<Message, Theme, R> for Video {
    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(&mut self, _: &mut Tree, _: &R, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(self.width, self.height, Size::ZERO))
    }

    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::stateless()
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut R,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let view = layout.bounds();
        match self.player.route_ref() {
            Route::Sub(sub) => {
                // Until a frame is under the hole, paint it instead of showing what is behind
                // the window.
                if !sub.showing() {
                    renderer.fill_quad(
                        Quad {
                            bounds: view,
                            ..Quad::default()
                        },
                        self.waiting,
                    );
                }
                // `draw` knows bounds in its parent's coordinates (a scrollable translates its
                // content); the visible part relative to the view goes to a primitive, whose
                // bounds iced turns into window coordinates before `prepare`, which runs on
                // iced's thread right before the frame is committed.
                let crop = view
                    .intersection(viewport)
                    .map(|v| Rectangle::new(Point::new(v.x - view.x, v.y - view.y), v.size()))
                    .unwrap_or(Rectangle::new(Point::ORIGIN, Size::ZERO));
                renderer.draw_primitive(
                    view,
                    HolePrimitive {
                        sub: sub.clone(),
                        crop,
                    },
                );
            }
            Route::Sw(sw) => {
                if !sw.has_frame() {
                    renderer.fill_quad(
                        Quad {
                            bounds: view,
                            ..Quad::default()
                        },
                        self.waiting,
                    );
                }
                renderer.draw_primitive(view, crate::sw::SwPrimitive { sw: sw.clone() });
            }
        }
    }
}

impl<'a, Message: 'a, Theme: 'a> From<Video> for Element<'a, Message, Theme, R> {
    fn from(v: Video) -> Self {
        Element::new(v)
    }
}

/// Put `content` (holding [`video`]s of `players`) in a window. Required for subsurface
/// players: a view scrolled fully out of sight isn't drawn at all, and the marker under the
/// content is what notices and unmaps it. Use it at the root of the window, below everything.
pub fn host<'a, Message: 'a>(
    players: &[&Player],
    content: impl Into<Element<'a, Message, iced::Theme, R>>,
) -> Element<'a, Message, iced::Theme, R> {
    let subs: Vec<_> = players
        .iter()
        .filter_map(|p| match p.route_ref() {
            Route::Sub(s) => Some(s.clone()),
            Route::Sw(_) => None,
        })
        .collect();
    if subs.is_empty() {
        return content.into();
    }
    let marker: Element<'a, Message, iced::Theme, R> = Marker { subs }.into();
    stack![marker, content.into()].into()
}

struct Marker {
    subs: Vec<std::sync::Arc<crate::sub::Sub>>,
}

impl<Message, Theme> Widget<Message, Theme, R> for Marker {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &R, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut R,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        renderer.draw_primitive(
            layout.bounds(),
            FramePrimitive {
                subs: self.subs.clone(),
            },
        );
    }
}

impl<'a, Message: 'a, Theme: 'a> From<Marker> for Element<'a, Message, Theme, R> {
    fn from(m: Marker) -> Self {
        Element::new(m)
    }
}

pub struct HolePrimitive {
    sub: std::sync::Arc<crate::sub::Sub>,
    /// The visible part, relative to the view's origin (logical pixels).
    crop: Rectangle,
}

impl std::fmt::Debug for HolePrimitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HolePrimitive")
    }
}

pub struct NoPipeline;

impl primitive::Pipeline for NoPipeline {
    fn new(_: &wgpu::Device, _: &wgpu::Queue, _: wgpu::TextureFormat) -> Self {
        NoPipeline
    }
}

impl primitive::Primitive for HolePrimitive {
    type Pipeline = NoPipeline;

    fn prepare(
        &self,
        _: &mut NoPipeline,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let (view, visible, scale) = in_window(
            *bounds,
            self.crop,
            viewport.scale_factor(),
            haiiro_iced::access::scale(),
        );
        self.sub.place(view, visible, scale);
    }

    fn draw(&self, _: &NoPipeline, _: &mut wgpu::RenderPass<'_>) -> bool {
        true
    }
}

/// Where the subsurface goes, in the window's units: iced's `bounds` and the visible part
/// `crop` of them are in its own, `text` window units each, and `pixels` (which holds `text`
/// too) is what iced draws one of them with. The third value is the window's pixels per unit.
fn in_window(bounds: Rectangle, crop: Rectangle, pixels: f32, text: f32) -> (Rectangle, Rectangle, f32) {
    let visible = Rectangle {
        x: bounds.x + crop.x,
        y: bounds.y + crop.y,
        ..crop
    };
    (bounds * text, visible * text, pixels / text)
}

struct FramePrimitive {
    subs: Vec<std::sync::Arc<crate::sub::Sub>>,
}

impl std::fmt::Debug for FramePrimitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FramePrimitive")
    }
}

impl primitive::Primitive for FramePrimitive {
    type Pipeline = NoPipeline;

    fn prepare(&self, _: &mut NoPipeline, _: &wgpu::Device, _: &wgpu::Queue, _: &Rectangle, _: &Viewport) {
        for s in &self.subs {
            s.begin_frame();
        }
    }

    fn draw(&self, _: &NoPipeline, _: &mut wgpu::RenderPass<'_>) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_subsurface_covers_its_place_with_larger_text() {
        let bounds = Rectangle::new(Point::new(10., 20.), Size::new(100., 50.));
        let crop = Rectangle::new(Point::new(0., 5.), Size::new(100., 45.));
        // a window at 1.5 with text at 2: iced draws 3 pixels to one of its units
        let (view, visible, scale) = in_window(bounds, crop, 3., 2.);
        assert_eq!(view, Rectangle::new(Point::new(20., 40.), Size::new(200., 100.)));
        assert_eq!(
            visible,
            Rectangle::new(Point::new(20., 50.), Size::new(200., 90.))
        );
        assert_eq!(scale, 1.5);
    }
}
