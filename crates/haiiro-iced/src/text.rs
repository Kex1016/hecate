//! Text in the haiiro faces: type roles, inks, coloured segments, tracked capitals and the hard
//! base shadow of free widgets.
//!
//! ```ignore
//! column![
//!     text(Role::Body, "Hello. I'm cakes.").ink(Ink::Text),
//!     label("last played"),
//!     rich([seg("@", Ink::Love), seg(" ~/about ", Ink::Foam), seg("»", Ink::Rose)]),
//! ]
//! ```

use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, Widget};
use iced::advanced::{Layout, text as core_text};
use iced::widget::{Space, container, rich_text, span, stack, text as iced_text};
use iced::{Alignment, Color, Element, Font, Length, Pixels, Point, Rectangle, Size, mouse};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::access;
use crate::draw::{self, Renderer};
use crate::fonts;
use crate::tokens::{Ink, Role, SHADOW_FREE, SHADOW_TITLE, line_box};

/// A piece of text in one ink.
#[derive(Clone, Debug, PartialEq)]
pub struct Seg {
    /// The words.
    pub text: String,
    /// Their colour; `None` takes the colour around it.
    pub ink: Option<Ink>,
}

/// A piece of text in an ink: `seg("~/about", Ink::Foam)`.
pub fn seg(text: impl Into<String>, ink: Ink) -> Seg {
    Seg {
        text: text.into(),
        ink: Some(ink),
    }
}

/// A piece of text in the colour around it.
pub fn plain(text: impl Into<String>) -> Seg {
    Seg {
        text: text.into(),
        ink: None,
    }
}

impl From<&str> for Seg {
    fn from(text: &str) -> Self {
        plain(text)
    }
}

impl From<String> for Seg {
    fn from(text: String) -> Self {
        plain(text)
    }
}

/// How many cells of the mono face a string takes: one per glyph, two for a wide (CJK) glyph,
/// which Unifont draws 16 pixels wide. The faces are fixed-width, so widths are known without
/// measuring.
pub fn cells(text: &str) -> usize {
    text.graphemes(true)
        .map(|g| UnicodeWidthStr::width(g).max(1))
        .sum()
}

/// `text` broken at its spaces into lines of at most `cols` cells, for a place that must know its
/// lines before they are laid out (a surface's height, a text cut after so many lines). A word
/// longer than a line is broken where the line ends. The first line starts after `taken` cells of
/// something else. Stops after `max` lines, so a long text costs no more than what is shown of it.
pub fn wrapped(text: &str, cols: usize, taken: usize, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut used = taken;
    for para in text.lines() {
        let mut line = String::new();
        let mut first = true;
        for word in para.split(' ') {
            // a word's width matters up to a line's
            let mut w = 0;
            for g in word.graphemes(true) {
                w += cells(g);
                if w > cols {
                    break;
                }
            }
            if !first && used + 1 + w <= cols {
                line.push(' ');
                used += 1;
            } else if !first && word.is_empty() {
                // a space at the end of a full line
                continue;
            } else if !first || used > 0 && used + w > cols {
                out.push(std::mem::take(&mut line));
                used = 0;
            }
            first = false;
            for g in word.graphemes(true) {
                if out.len() >= max {
                    return out;
                }
                let w = cells(g);
                if used > 0 && used + w > cols {
                    out.push(std::mem::take(&mut line));
                    used = 0;
                }
                line.push_str(g);
                used += w;
            }
        }
        if out.len() >= max {
            return out;
        }
        out.push(line);
        used = 0;
    }
    out
}

/// The width of `n` cells at a role's size, tracking included.
pub fn width(role: Role, n: usize) -> f32 {
    let ch = if role.caps() {
        access::snap(role.ch())
    } else {
        role.ch()
    };
    (ch + role.tracking()) * n as f32
}

/// One line (or paragraph) of text in a type role. Build it with [`text`], [`label`],
/// [`caption`], [`display`] or [`free`], then turn it into an [`Element`].
#[derive(Clone, Debug)]
pub struct Line {
    content: String,
    role: Role,
    ink: Option<Ink>,
    font: Font,
    size: f32,
    line: f32,
    wrap: bool,
    width: Length,
    align: Alignment,
    shadow: Option<f32>,
    truncate: bool,
}

/// Text in a type role. Roles written in capitals (label, heading, badge) come out uppercase
/// with their tracking. The colour is the one around it (a button's, a row's) until [`Line::ink`].
pub fn text(role: Role, content: impl Into<String>) -> Line {
    let size = role.size();
    Line {
        content: content.into(),
        role,
        ink: None,
        font: fonts::MONO,
        size,
        line: role.line_box(),
        wrap: false,
        width: Length::Shrink,
        align: Alignment::Start,
        shadow: None,
        truncate: false,
    }
}

/// Body text, 16px.
pub fn body(content: impl Into<String>) -> Line {
    text(Role::Body, content)
}

/// A `.lab` heading: 12px capitals in ink-muted, over a group of rows or a value.
pub fn label(content: impl Into<String>) -> Line {
    text(Role::Label, content).ink(Ink::InkMuted)
}

/// A caption: 12px, subtle. Hints, descriptions, notes.
pub fn caption(content: impl Into<String>) -> Line {
    text(Role::Caption, content).ink(Ink::Subtle)
}

/// Jacquard 24 at `size` pixels, line height 1. Never below 28px, never for labels or body.
pub fn display(content: impl Into<String>, size: f32) -> Line {
    Line {
        font: fonts::DISPLAY,
        size,
        line: size.round(),
        ..text(Role::Body, content)
    }
}

/// Text on the blobs (a free widget): the hard 2px base shadow under every glyph.
pub fn free(role: Role, content: impl Into<String>) -> Line {
    text(role, content).shadow(SHADOW_FREE)
}

impl Line {
    /// The colour.
    pub fn ink(mut self, ink: Ink) -> Self {
        self.ink = Some(ink);
        self
    }

    /// The colour, or the one around it.
    pub fn ink_maybe(mut self, ink: Option<Ink>) -> Self {
        self.ink = ink;
        self
    }

    /// The bold cut (weight 700), in the same cells as the regular face.
    pub fn bold(mut self) -> Self {
        self.font.weight = fonts::MONO_BOLD.weight;
        self
    }

    /// The italic cut; with [`Line::bold`], bold italic.
    pub fn italic(mut self) -> Self {
        self.font.style = fonts::MONO_ITALIC.style;
        self
    }

    /// A size outside the type roles (a figure in a free widget), with a whole-pixel line box.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self.line = line_box(size);
        self
    }

    /// Wraps at word boundaries instead of running on in one line.
    pub fn wrap(mut self) -> Self {
        self.wrap = true;
        self
    }

    /// The width of the line's box.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Centres the text in its box.
    pub fn center(mut self) -> Self {
        self.align = Alignment::Center;
        self
    }

    /// Puts the text at the right of its box (numbers in a column).
    pub fn right(mut self) -> Self {
        self.align = Alignment::End;
        self
    }

    /// A hard base shadow `offset` pixels down and right: 2 for free widgets, 8 for a title.
    pub fn shadow(mut self, offset: f32) -> Self {
        self.shadow = Some(offset);
        self
    }

    /// Cuts the line at whole cells with `…` when its box is narrower than the text (list rows,
    /// paths). Give it a width.
    pub fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }

    /// The display title's 8px shadow.
    pub fn title_shadow(self) -> Self {
        self.shadow(SHADOW_TITLE)
    }

    /// The face it is set in.
    #[cfg(test)]
    pub(crate) fn font(&self) -> Font {
        self.font
    }

    /// The text as written on screen (capitals for the capital roles).
    pub fn shown(&self) -> String {
        if self.role.caps() {
            self.content.to_uppercase()
        } else {
            self.content.clone()
        }
    }

    fn plain_widget<'a, M: 'a>(&self, color: Option<Color>) -> Element<'a, M> {
        let align = match self.align {
            Alignment::Start => iced::alignment::Horizontal::Left,
            Alignment::Center => iced::alignment::Horizontal::Center,
            Alignment::End => iced::alignment::Horizontal::Right,
        };
        let mut t = iced_text(self.shown())
            .font(self.font)
            .size(self.size)
            .line_height(core_text::LineHeight::Absolute(Pixels(self.line)))
            .shaping(core_text::Shaping::Advanced)
            .wrapping(if self.wrap {
                core_text::Wrapping::Word
            } else {
                core_text::Wrapping::None
            })
            .width(self.width)
            .align_x(align);
        if let Some(color) = color {
            t = t.color(color);
        }
        t.into()
    }
}

impl<'a, M: 'a> From<Line> for Element<'a, M> {
    fn from(line: Line) -> Self {
        let color = line.ink.map(Ink::color);
        if (line.role.caps() || line.truncate) && line.font.family == fonts::MONO.family && !line.wrap {
            let tracking = if line.role.caps() {
                line.role.tracking()
            } else {
                0.
            };
            return Tracked {
                content: line.shown(),
                font: line.font,
                size: line.size,
                line: line.line,
                tracking,
                color,
                shadow: line.shadow,
                width: line.width,
                truncate: line.truncate,
                align: line.align,
            }
            .into();
        }
        match line.shadow {
            None => line.plain_widget(color),
            Some(offset) => {
                let shade = line.plain_widget(Some(Ink::Base.color()));
                let face = line.plain_widget(color);
                stack![
                    container(shade).padding(iced::Padding {
                        top: offset,
                        left: offset,
                        ..iced::Padding::ZERO
                    }),
                    container(face).padding(iced::Padding {
                        bottom: offset,
                        right: offset,
                        ..iced::Padding::ZERO
                    }),
                ]
                .into()
            }
        }
    }
}

/// Segments as one run of text that wraps like a paragraph. Write the spaces yourself.
pub fn rich<'a, M: 'a>(segs: impl IntoIterator<Item = impl Into<Seg>>) -> Element<'a, M> {
    rich_role(Role::Body, segs)
}

/// [`rich`] in another type role.
pub fn rich_role<'a, M: 'a>(role: Role, segs: impl IntoIterator<Item = impl Into<Seg>>) -> Element<'a, M> {
    let spans: Vec<_> = segs
        .into_iter()
        .map(|s| {
            let s: Seg = s.into();
            span::<(), iced::Font>(s.text).color_maybe(s.ink.map(Ink::color))
        })
        .collect();
    rich_text(spans)
        .font(fonts::MONO)
        .size(role.size())
        .line_height(core_text::LineHeight::Absolute(Pixels(role.line_box())))
        .into()
}

/// One line of segments drawn straight with the renderer, at whole cells (no layout of its own).
/// The frame label and the prompt field draw with this.
pub fn draw_segs(
    renderer: &mut Renderer,
    segs: &[Seg],
    top_left: Point,
    role: Role,
    default: Color,
    clip: Rectangle,
) -> f32 {
    let mut x = top_left.x;
    for s in segs {
        let color = s.ink.map(Ink::color).unwrap_or(default);
        draw::line(
            renderer,
            &s.text,
            Point::new(x, top_left.y),
            fonts::MONO,
            role.size(),
            color,
            clip,
        );
        x += cells(&s.text) as f32 * role.ch();
    }
    x - top_left.x
}

/// A line placed glyph by glyph on the cell grid: capitals with their tracking (iced has no
/// letter-spacing), and lines cut at whole cells with `…`.
struct Tracked {
    content: String,
    font: Font,
    size: f32,
    line: f32,
    tracking: f32,
    color: Option<Color>,
    shadow: Option<f32>,
    width: Length,
    truncate: bool,
    align: Alignment,
}

impl Tracked {
    fn step(&self) -> f32 {
        access::snap(self.size / 2.) + self.tracking
    }

    fn natural(&self) -> Size {
        let shadow = self.shadow.unwrap_or(0.);
        Size::new(
            self.step() * cells(&self.content) as f32 + shadow,
            self.line + shadow,
        )
    }

    /// The graphemes that fit in `room` pixels, with `…` in the last cell when cut.
    fn fitted(&self, room: f32) -> (Vec<&str>, f32) {
        let step = self.step();
        let total = cells(&self.content) as f32 * step;
        let mut out = Vec::new();
        if !self.truncate || total <= room + 0.5 {
            return (self.content.graphemes(true).collect(), total);
        }
        let budget = ((room / step).floor() as usize).saturating_sub(1);
        let mut used = 0;
        for g in self.content.graphemes(true) {
            let w = UnicodeWidthStr::width(g).max(1);
            if used + w > budget {
                break;
            }
            used += w;
            out.push(g);
        }
        out.push("…");
        (out, (used + 1) as f32 * step)
    }
}

impl<M> Widget<M, iced::Theme, Renderer> for Tracked {
    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let natural = self.natural();
        layout::Node::new(limits.resolve(self.width, Length::Shrink, natural))
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let color = self.color.unwrap_or(style.text_color);
        let step = self.step();
        let shadow = self.shadow.unwrap_or(0.);
        let (glyphs, used) = self.fitted(b.width - shadow);
        let start = match self.align {
            Alignment::Start => b.x,
            Alignment::Center => b.x + ((b.width - shadow - used) / 2.).max(0.).floor(),
            Alignment::End => b.x + (b.width - shadow - used).max(0.),
        };
        let mut passes = Vec::with_capacity(2);
        if let Some(offset) = self.shadow {
            passes.push((offset, Ink::Base.color()));
        }
        passes.push((0., color));
        for (offset, color) in passes {
            let mut x = start + offset;
            for g in &glyphs {
                if *g != " " {
                    draw::line(
                        renderer,
                        g,
                        Point::new(access::snap(x), b.y + offset),
                        self.font,
                        self.size,
                        color,
                        *viewport,
                    );
                }
                x += step * UnicodeWidthStr::width(*g).max(1) as f32;
            }
        }
    }
}

impl<'a, M: 'a> From<Tracked> for Element<'a, M> {
    fn from(t: Tracked) -> Self {
        Element::new(t)
    }
}

/// An empty line box at the body size: the design system's `<p></p>` gap.
pub fn gap_line<'a, M: 'a>() -> Element<'a, M> {
    Space::new().height(crate::tokens::LINE).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_count_glyphs_and_wide_glyphs() {
        assert_eq!(cells("attic"), 5);
        assert_eq!(cells("»"), 1);
        assert_eq!(cells("őű"), 2);
        assert_eq!(cells("灰色"), 4);
    }

    #[test]
    fn text_is_broken_at_its_spaces() {
        assert_eq!(
            wrapped("Mod+N the quick panel", 10, 0, 9),
            ["Mod+N the", "quick", "panel"]
        );
        assert_eq!(wrapped("exactly ten", 7, 0, 9), ["exactly", "ten"]);
        // after the 8 cells of a `sender: `
        assert_eq!(wrapped("hi there", 11, 8, 9), ["hi", "there"]);
        assert_eq!(wrapped("hello", 11, 8, 9), ["", "hello"]);
        // a word longer than a line, wide glyphs, and the text's own breaks
        assert_eq!(wrapped("a /nix/store/x", 5, 0, 9), ["a", "/nix/", "store", "/x"]);
        assert_eq!(wrapped("灰色の猫", 5, 0, 9), ["灰色", "の猫"]);
        assert_eq!(wrapped("one\n\ntwo", 9, 0, 9), ["one", "", "two"]);
        assert!(wrapped("", 9, 0, 9).is_empty());
        // spaces at the end of a full line
        assert_eq!(wrapped("exactly ", 7, 0, 9), ["exactly"]);
        assert_eq!(wrapped("exactly  ten", 7, 0, 9), ["exactly", "ten"]);
        // no more than asked for
        assert_eq!(wrapped("a b c d", 1, 0, 2), ["a", "b"]);
        assert_eq!(wrapped("abcdef", 2, 0, 2), ["ab", "cd"]);
        assert_eq!(wrapped("a\nb\nc", 9, 0, 2), ["a", "b"]);
    }

    #[test]
    fn widths_follow_the_grid() {
        assert_eq!(width(Role::Body, 10), 80.);
        assert_eq!(width(Role::Label, 4), 28.);
        // the boards' badge: 11px with 0.06em, 6.16px a glyph
        assert_eq!(width(Role::Badge, 4), 24.);
    }

    #[test]
    fn capital_roles_are_shown_in_capitals() {
        assert_eq!(label("last played").shown(), "LAST PLAYED");
        assert_eq!(body("about").shown(), "about");
    }

    #[test]
    fn bold_and_italic_add_up() {
        assert_eq!(body("a").bold().italic().font, fonts::MONO_BOLD_ITALIC);
        assert_eq!(body("a").italic().bold().font, fonts::MONO_BOLD_ITALIC);
        assert_eq!(body("a").italic().font, fonts::MONO_ITALIC);
        assert_eq!(body("a").bold().font, fonts::MONO_BOLD);
    }

    #[test]
    fn truncation_cuts_at_whole_cells() {
        let t = Tracked {
            content: "steam-library".into(),
            font: fonts::MONO,
            size: 16.,
            line: 18.,
            tracking: 0.,
            color: None,
            shadow: None,
            width: Length::Fill,
            truncate: true,
            align: Alignment::Start,
        };
        let (g, used) = t.fitted(48.);
        assert_eq!(g.concat(), "steam…");
        assert_eq!(used, 48.);
        assert_eq!(t.fitted(200.).0.concat(), "steam-library");
    }
}
