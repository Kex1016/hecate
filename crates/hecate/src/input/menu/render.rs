//! Drawing the window menu.

use smithay::backend::renderer::gles::GlesRenderer;
use smithay::output::Output;
use smithay::utils::{Logical, Point, Rectangle, Scale};

use super::List;
use super::layout::{ROW_H, Rect};
use super::look::Look;
use super::rows::{End, Row};
use crate::alttab::layout::{KEYCAP_H, LINE_H};
use crate::config::{Color, Config};
use crate::render::pen::{self, Inks, Pen, text_width};
use crate::render::{HecateElement, label};
use crate::state::Hecate;

pub type Cache = pen::Cache<Part>;

/// The design system's rose, which marks the picked row. The compositor's own colours have no
/// name for it.
const ROSE: Color = Color::rgb(0xeb, 0xbc, 0xba);
/// highlightMed over the surface, as a share of the text (the picked row).
const PICKED: f32 = 0.17;
/// The hard shadow a menu casts, and how dark it is.
const SHADOW: i32 = 8;
const SHADE: f32 = 0.55;

const HINTS: &str = "↑↓ · → open · a letter jumps · esc";

/// A solid part of a box: the menu's (0) or the one beside it (1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Fill(u8),
    Shadow(u8),
    Line(u8, u8),
    Picked(u8),
    Rule(u8, u8),
    /// A keycap's box, by row and side.
    Keycap(u8, u8, u8),
    Hairline,
}

/// The menu's inks: stronger contrast moves them up a step, as in the kit.
struct Palette {
    fill: Color,
    line: Color,
    rule: Color,
    picked: Color,
    text: Color,
    /// A keycap's letters, and the hints.
    subtle: Color,
    /// A row that is only to be read, and what opens something.
    muted: Color,
    love: Color,
    foam: Color,
    shade: Color,
}

impl Palette {
    fn new(config: &Config, look: Look) -> Palette {
        let inks = Inks::new(config);
        let over = |t: f32| Color {
            r: inks.surface.r + (inks.text.r - inks.surface.r) * t,
            g: inks.surface.g + (inks.text.g - inks.surface.g) * t,
            b: inks.surface.b + (inks.text.b - inks.surface.b) * t,
            a: 1.,
        };
        let step = |usual: Color, strong: Color| if look.strong { strong } else { usual };
        Palette {
            fill: step(inks.overlay, over(PICKED)),
            line: step(inks.line, inks.text),
            rule: step(inks.hairline, over(0.7)),
            picked: step(over(PICKED), over(0.3)),
            text: inks.text,
            subtle: step(inks.subtle, inks.text),
            muted: step(inks.muted, over(0.85)),
            love: config.border.tint.love,
            foam: inks.foam,
            shade: Color {
                a: SHADE,
                ..inks.base
            },
        }
    }
}

/// Where the menu's units go: the text and the places of things grow with the text size, lines
/// don't.
struct Brush<'a> {
    text: Pen<'a, Part>,
    /// In the screen's own units.
    solid: Pen<'a, Part>,
    grow: f64,
}

impl Brush<'_> {
    fn place(&self, r: Rect) -> Rectangle<i32, Logical> {
        let at = |v: i32| (v as f64 * self.grow).round() as i32;
        let (x, y) = (at(r.loc.x), at(r.loc.y));
        let size = (at(r.loc.x + r.size.w) - x, at(r.loc.y + r.size.h) - y);
        Rectangle::new((x, y).into(), size.into())
    }

    fn fill(&self, out: &mut Vec<HecateElement>, part: Part, r: Rect, color: Color) {
        self.solid.solid(out, part, self.place(r), color);
    }

    fn ring(&self, out: &mut Vec<HecateElement>, part: impl Fn(u8) -> Part, r: Rect, color: Color) {
        self.solid.ring(out, part, self.place(r), 1, color);
    }

    /// A line across the top of `r`.
    fn rule(&self, out: &mut Vec<HecateElement>, part: Part, r: Rect, color: Color) {
        let mut line = self.place(r);
        line.size.h = 1;
        self.solid.solid(out, part, line, color);
    }

    fn write(
        &self,
        out: &mut Vec<HecateElement>,
        renderer: &mut GlesRenderer,
        text: &str,
        at: (i32, i32),
        room: i32,
        ink: Color,
    ) {
        let at = Point::from((at.0 - label::NOTCH_PAD_X as i32, at.1));
        self.text.text(out, renderer, text, at, room, ink, None);
    }
}

impl Hecate {
    /// Draw the window menu on `output`, over the windows and the shell's layers. Never called
    /// while the session is locked.
    pub(crate) fn push_window_menu(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        output: &Output,
    ) {
        let menu = &self.window_menu;
        let Some(m) = &menu.open else {
            menu.cache.end_drawing();
            return;
        };
        if m.output != *output {
            return;
        }
        let scale = output.current_scale().fractional_scale();
        let pen = |scale: f64| Pen {
            cache: &menu.cache,
            output: output.name(),
            // The menu is laid out from its screen's top left.
            origin: (0, 0).into(),
            scale: Scale::from(scale),
            alpha: 1.,
        };
        let brush = Brush {
            text: pen(scale * m.look.scale),
            solid: pen(scale),
            grow: m.look.scale,
        };
        let inks = Palette::new(&self.config, m.look);
        if let Some((_, list)) = &m.beside {
            push_box(renderer, out, 1, list, &brush, &inks);
        }
        push_box(renderer, out, 0, &m.main, &brush, &inks);
        menu.cache.end_drawing();
    }
}

fn push_box(
    renderer: &mut GlesRenderer,
    out: &mut Vec<HecateElement>,
    which: u8,
    list: &List,
    brush: &Brush,
    inks: &Palette,
) {
    let block = &list.block;
    for (i, (row, rect)) in list.rows.iter().zip(&block.rows).enumerate() {
        let Some(rect) = *rect else { continue };
        let picked = list.at == Some(i);
        push_row(renderer, out, (which, i as u8), row, rect, picked, brush, inks);
        if picked {
            brush.fill(out, Part::Picked(which), rect, inks.picked);
        }
    }
    for (i, rule) in block.rules.iter().enumerate() {
        brush.rule(out, Part::Rule(which, i as u8), *rule, inks.rule);
    }
    if let Some(foot) = block.foot {
        let at = (foot.loc.x + 8, foot.loc.y + 1 + (foot.size.h - 1 - LINE_H) / 2);
        brush.write(out, renderer, HINTS, at, foot.size.w - 16, inks.subtle);
        brush.rule(out, Part::Hairline, foot, inks.rule);
    }
    brush.ring(out, |s| Part::Line(which, s), block.panel, inks.line);
    brush.fill(out, Part::Fill(which), block.panel, inks.fill);
    let shadow = Rect::new(
        block.panel.loc + smithay::utils::Point::new(SHADOW, SHADOW),
        block.panel.size,
    );
    brush.fill(out, Part::Shadow(which), shadow, inks.shade);
}

#[allow(clippy::too_many_arguments)]
fn push_row(
    renderer: &mut GlesRenderer,
    out: &mut Vec<HecateElement>,
    (which, i): (u8, u8),
    row: &Row,
    rect: Rect,
    picked: bool,
    brush: &Brush,
    inks: &Palette,
) {
    let line_y = rect.loc.y + (ROW_H - LINE_H) / 2;
    // The picked row's words make room for its mark.
    let x = rect.loc.x + if picked { 16 } else { 8 };
    let mut end = rect.loc.x + rect.size.w - 12;
    let ink = match row {
        Row { what: None, .. } => inks.muted,
        Row { love: true, .. } => inks.love,
        _ => inks.text,
    };
    if picked {
        brush.write(out, renderer, "»", (rect.loc.x + 4, line_y), 8, ROSE);
    }
    let sign = match &row.end {
        End::Nothing => None,
        End::Check => Some(("✓", inks.foam)),
        End::More => Some(("›", inks.muted)),
        End::Key(key) => {
            // A long bind leaves room for the row's own words.
            let w = (text_width(key) + 10).min(rect.size.w / 2);
            let cap = Rect::new(
                (end - w, rect.loc.y + (ROW_H - KEYCAP_H) / 2).into(),
                (w, KEYCAP_H).into(),
            );
            brush.write(out, renderer, key, (cap.loc.x + 5, line_y), w - 10, inks.subtle);
            brush.ring(out, |s| Part::Keycap(which, i, s), cap, inks.muted);
            end = cap.loc.x;
            None
        }
    };
    if let Some((sign, ink)) = sign {
        end -= text_width(sign);
        brush.write(out, renderer, sign, (end, line_y), i32::MAX, ink);
    }
    brush.write(out, renderer, &row.text, (x, line_y), end - 8 - x, ink);
}
