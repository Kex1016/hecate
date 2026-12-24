//! Small drawing helpers shared by the custom widgets: filled rectangles, hairlines, the double
//! frame, the focus outline and one line of text in the haiiro face.

use iced::advanced::Renderer as _;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text::{self as core_text, Renderer as _};
use iced::alignment;
use iced::{Border, Color, Font, Pixels, Point, Rectangle, Size};

use crate::access::{self, px};
use crate::tokens::{FOCUS_RING, Ink, line_box};

/// The renderer every part draws with.
pub type Renderer = iced::Renderer;

/// A filled rectangle.
pub fn rect(renderer: &mut Renderer, bounds: Rectangle, color: impl Into<Color>) {
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border::default(),
            snap: true,
            ..Quad::default()
        },
        color.into(),
    );
}

/// A rectangle's outline, drawn inside its bounds. The width is in screen pixels at any text
/// size.
pub fn outline(renderer: &mut Renderer, bounds: Rectangle, width: f32, color: impl Into<Color>) {
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border {
                color: color.into(),
                width: px(width),
                radius: 0.0.into(),
            },
            snap: true,
            ..Quad::default()
        },
        Color::TRANSPARENT,
    );
}

/// A dashed outline: `dash` pixels on, `dash` off, `width` thick, inside the bounds. Solid
/// under stronger contrast.
pub fn dashed(renderer: &mut Renderer, bounds: Rectangle, width: f32, dash: f32, color: Color) {
    if access::strong() {
        return outline(renderer, bounds, width, color);
    }
    let width = px(width);
    let mut x = bounds.x;
    while x < bounds.x + bounds.width {
        let w = dash.min(bounds.x + bounds.width - x);
        rect(
            renderer,
            Rectangle::new(Point::new(x, bounds.y), Size::new(w, width)),
            color,
        );
        rect(
            renderer,
            Rectangle::new(
                Point::new(x, bounds.y + bounds.height - width),
                Size::new(w, width),
            ),
            color,
        );
        x += dash * 2.;
    }
    let mut y = bounds.y;
    while y < bounds.y + bounds.height {
        let h = dash.min(bounds.y + bounds.height - y);
        rect(
            renderer,
            Rectangle::new(Point::new(bounds.x, y), Size::new(width, h)),
            color,
        );
        rect(
            renderer,
            Rectangle::new(
                Point::new(bounds.x + bounds.width - width, y),
                Size::new(width, h),
            ),
            color,
        );
        y += dash * 2.;
    }
}

/// A horizontal hairline at `y`.
pub fn hline(renderer: &mut Renderer, x: f32, y: f32, width: f32, color: impl Into<Color>) {
    rect(
        renderer,
        Rectangle::new(Point::new(x, y), Size::new(width, px(1.))),
        color,
    );
}

/// The 5px double frame: 2px of ink, 1px of surface, 2px of ink, on a surface fill. Under
/// stronger contrast a pine frame is foam.
pub fn double_frame(renderer: &mut Renderer, bounds: Rectangle, tone: Color, fill: Color) {
    let tone = if access::strong() && tone == Ink::Pine.color() {
        Ink::Foam.color()
    } else {
        tone
    };
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border {
                color: tone,
                width: px(2.),
                radius: 0.0.into(),
            },
            snap: true,
            ..Quad::default()
        },
        fill,
    );
    outline(renderer, inset(bounds, px(3.)), 2., tone);
}

/// The foam focus outline: 2px wide, 2px outside the bounds.
pub fn focus_ring(renderer: &mut Renderer, bounds: Rectangle) {
    outline(
        renderer,
        expand(bounds, FOCUS_RING * 2.),
        FOCUS_RING,
        Ink::Foam.color(),
    );
}

/// The bounds grown by `by` on every side.
pub fn expand(bounds: Rectangle, by: f32) -> Rectangle {
    Rectangle {
        x: bounds.x - by,
        y: bounds.y - by,
        width: bounds.width + by * 2.,
        height: bounds.height + by * 2.,
    }
}

/// The bounds shrunk by `by` on every side.
pub fn inset(bounds: Rectangle, by: f32) -> Rectangle {
    expand(bounds, -by)
}

/// One line of text at `top_left`, in the font and size given, with a whole-pixel line box.
pub fn line(
    renderer: &mut Renderer,
    content: &str,
    top_left: Point,
    font: Font,
    size: f32,
    color: Color,
    clip: Rectangle,
) {
    if content.is_empty() {
        return;
    }
    let lh = line_box(size);
    renderer.fill_text(
        core_text::Text {
            content: content.to_string(),
            bounds: Size::new(f32::INFINITY, lh),
            size: Pixels(size),
            line_height: core_text::LineHeight::Absolute(Pixels(lh)),
            font,
            align_x: core_text::Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: core_text::Shaping::Advanced,
            wrapping: core_text::Wrapping::None,
        },
        top_left,
        color,
        clip,
    );
}

/// Draws `f` at `opacity` (a disabled part): every colour it draws with is passed through.
pub fn dim(color: Color, disabled: bool) -> Color {
    if disabled {
        crate::tokens::alpha(color, crate::tokens::DISABLED)
    } else {
        color
    }
}

/// Whether two rectangles overlap at all.
pub fn overlaps(a: Rectangle, b: Rectangle) -> bool {
    a.intersection(&b).is_some()
}

/// A renderer style with the body text colour.
pub fn style() -> renderer::Style {
    renderer::Style {
        text_color: Ink::Text.color(),
    }
}
