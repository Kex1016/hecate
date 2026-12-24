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

/// The most dashes in one line, as a side of a [`dashed`] outline. At the usual 2px that is a side of 16,384px,
/// longer than any screen.
const MOST_DASHES: f32 = 4096.;

/// Where the dashes of a line lie: their start and length, `dash` on and `dash` off. `None` when
/// they would be more than [`MOST_DASHES`]. They are counted beforehand: far from zero, adding a
/// dash to an `f32` changes nothing.
pub(crate) fn dashes(start: f32, length: f32, dash: f32) -> Option<impl Iterator<Item = (f32, f32)>> {
    let count = (length / (dash * 2.)).ceil();
    // a dash of nothing makes this infinite or NaN
    (count <= MOST_DASHES).then(|| {
        (0..count.max(0.) as u32).map(move |i| {
            let at = i as f32 * dash * 2.;
            (start + at, dash.min(length - at))
        })
    })
}

/// A dashed outline: `dash` pixels on, `dash` off, `width` thick, inside the bounds. Solid
/// under stronger contrast, and when a side is too long to draw in dashes.
pub fn dashed(renderer: &mut Renderer, bounds: Rectangle, width: f32, dash: f32, color: Color) {
    let across = dashes(bounds.x, bounds.width, dash);
    let down = dashes(bounds.y, bounds.height, dash);
    let (Some(across), Some(down), false) = (across, down, access::strong()) else {
        return outline(renderer, bounds, width, color);
    };
    let width = px(width);
    for (x, w) in across {
        for y in [bounds.y, bounds.y + bounds.height - width] {
            let dash = Rectangle::new(Point::new(x, y), Size::new(w, width));
            rect(renderer, dash, color);
        }
    }
    for (y, h) in down {
        for x in [bounds.x, bounds.x + bounds.width - width] {
            let dash = Rectangle::new(Point::new(x, y), Size::new(width, h));
            rect(renderer, dash, color);
        }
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

#[cfg(test)]
mod tests {
    use iced::advanced::renderer::Headless as _;

    use super::*;

    /// `bounds` dashed in white, on 40 by 40 pixels: which are lit.
    fn drawn(bounds: Rectangle, dash: f32) -> Vec<(usize, usize)> {
        lit(|r| dashed(r, bounds, 1., dash, Color::WHITE))
    }

    fn lit(paint: impl FnOnce(&mut Renderer)) -> Vec<(usize, usize)> {
        let mut r = Renderer::Secondary(iced_tiny_skia::Renderer::new(crate::fonts::MONO, Pixels(16.)));
        r.with_layer(Rectangle::with_size(Size::new(40., 40.)), paint);
        let rgba = r.screenshot(Size::new(40, 40), 1., Color::BLACK);
        let lit = (0..1600).filter(|i| rgba[i * 4] > 128);
        lit.map(|i| (i % 40, i / 40)).collect()
    }

    fn all(start: f32, length: f32, dash: f32) -> Vec<(f32, f32)> {
        dashes(start, length, dash).unwrap().collect()
    }

    #[test]
    fn dashes_fill_the_line_and_the_last_is_cut() {
        assert_eq!(all(10., 9., 2.), [(10., 2.), (14., 2.), (18., 1.)]);
        assert_eq!(all(10., 8., 2.), [(10., 2.), (14., 2.)]);
        assert_eq!(all(10., 0., 2.), []);
        assert_eq!(all(10., -5., 2.), []);
        // the widest screens still have them
        assert_eq!(all(0., 7680., 2.).len(), 1920);
    }

    #[test]
    fn a_dashed_line_ends_too() {
        let line = |x, width| lit(|r| crate::dither::dashed_line(r, x, 5., width, Color::WHITE));
        assert_eq!(line(5., 9.), [5, 6, 9, 10, 13].map(|x| (x, 5)));
        assert_eq!(line(5., 160_000_000.).len(), 35, "solid");
        // so far out that adding a dash to an `f32` changes nothing
        assert_eq!(line(70_000_000., 10.), []);
    }

    #[test]
    fn a_line_without_end_has_no_dashes() {
        for (length, dash) in [
            (16_385., 2.),
            (160_000_000., 4.),
            (f32::MAX, 4.),
            (f32::INFINITY, 4.),
            (f32::NAN, 4.),
            (100., 0.),
            (100., -1.),
            (100., f32::NAN),
            (100., f32::MIN_POSITIVE),
        ] {
            let n = dashes(0., length, dash).map(Iterator::count);
            assert!(n.is_none_or(|n| n == 0), "{length} by {dash}: {n:?}");
        }
        // short, but so far out that a dash doesn't change where it is
        assert_eq!(all(1e9, 100., 4.).len(), 13);
    }

    /// A box larger than anything is drawn at once: its edges are where they belong, and solid.
    #[test]
    fn a_box_without_end_is_solid() {
        let at = |w, h| Rectangle::new(Point::new(5., 5.), Size::new(w, h));
        let top = |lit: &[(usize, usize)]| lit.iter().filter(|(_, y)| *y == 5).count();
        assert_eq!(
            top(&drawn(at(20., 20.), 2.)),
            10 + 1,
            "dashes, and the right side's"
        );
        for long in [20_000., 160_000_000., 1e12, 1e30] {
            assert_eq!(top(&drawn(at(long, 20.), 2.)), 35, "{long}");
            let tall = drawn(at(20., long), 2.);
            assert_eq!(tall.iter().filter(|(x, _)| *x == 5).count(), 35, "{long}");
            // its near edges are out of sight, so nothing is
            let around = Rectangle::new(Point::new(-long / 2., -long / 2.), Size::new(long, long));
            assert_eq!(drawn(around, 2.), [], "{long}");
        }
    }
}
