//! Drawing the switcher: a haiiro window ("hecate: ~/windows", the 5 px double pine frame,
//! the label in a notch on its top edge), one card per window with its live surfaces scaled
//! into the preview, and a footer of key hints. Everything but the previews is solid fills
//! and cached text buffers, kept under stable ids so a frame where nothing moved has no
//! damage.

use std::time::Duration;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::element::surface::{
    WaylandSurfaceRenderElement, render_elements_from_surface_tree,
};
use smithay::backend::renderer::element::utils::RescaleRenderElement;
use smithay::backend::renderer::element::{Element, Id, Kind};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{Logical, Physical, Point, Rectangle, Scale, Size, Transform};

use super::layout::{self, Card, Geometry};
use crate::config::AnimStyle;
use crate::handlers::toplevel_icon::{self, Icon};
use crate::overview::render::Again;
use crate::render::pen::{self, Chrome, Inks, Kept, Pen, Seg, hints_that_fit, hints_width};
use crate::render::{HecateElement, WindowElement, label, pixelate, snapshot};
use crate::state::Hecate;
use crate::wm::{WindowExt, Wm};

/// What drawing keeps between frames.
#[derive(Default)]
pub struct Cache {
    /// Fills, lines and texts.
    pen: pen::Cache<Part>,
    /// Window icons by the icon's id and the size they were scaled to, in pixels.
    icons: Kept<(u64, i32), MemoryRenderBuffer>,
    /// Ids for the previews' surfaces: the desktop draws the same surfaces in the same
    /// frame, and two elements with one id confuse damage tracking.
    ids: Kept<Id, Id>,
    /// The picture the open and close transitions pixelate.
    pixel: pixelate::PixelCache,
}

impl Cache {
    pub fn clear(&mut self) {
        self.pen.clear();
        self.icons.clear();
        self.ids.clear();
        self.pixel.clear();
    }

    /// A drawing is over: what it didn't use (an old title, a window that closed) goes.
    fn end_drawing(&self) {
        self.pen.end_drawing();
        self.icons.end_drawing();
        self.ids.end_drawing();
    }

    /// Buffers and ids kept, all kinds together.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.pen.len() + self.icons.len() + self.ids.len()
    }
}

/// A solid part of the switcher. Cards are numbered by their place in the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Chrome(Chrome),
    CardFill(u16),
    PreviewFill(u16),
    /// A preview's line (0 outer, 1 inner when selected), by side.
    PreviewLine(u16, u8, u8),
}

impl From<Chrome> for Part {
    fn from(c: Chrome) -> Part {
        Part::Chrome(c)
    }
}

/// The key hints, as many as fit `room`.
fn footer(hold: bool, room: i32) -> Vec<Seg<'static>> {
    use Seg::*;
    let switch = if hold {
        vec![Text("release"), Gap(8), Key("alt"), Gap(8), Text("to switch")]
    } else {
        vec![Key("enter"), Gap(8), Text("switch")]
    };
    let hints = vec![
        (1, vec![Key("tab"), Gap(8), Text("next")]),
        (3, vec![Key("shift tab"), Gap(8), Text("back")]),
        (0, switch),
        (2, vec![Key("esc"), Gap(8), Text("stay")]),
    ];
    hints_that_fit(hints, room)
}

/// The footer's width, for the widest of its two forms (so the panel doesn't change size
/// with how it was opened).
pub fn footer_width() -> i32 {
    [true, false]
        .map(|hold| hints_width(&footer(hold, i32::MAX)))
        .into_iter()
        .max()
        .unwrap_or(0)
}

impl Cache {
    /// A window's icon at `loc`.
    fn icon(
        &self,
        out: &mut Vec<HecateElement>,
        renderer: &mut GlesRenderer,
        pen: &Pen<Part>,
        icon: &Icon,
        loc: Point<i32, Logical>,
    ) {
        let zoom = pen.zoom() as i32;
        let px = pen.look.px(layout::ICON) * zoom;
        let scaled = || {
            Some(MemoryRenderBuffer::from_slice(
                &icon.scaled(px),
                Fourcc::Argb8888,
                (px, px),
                zoom,
                Transform::Normal,
                None,
            ))
        };
        self.icons.with((icon.id, px), scaled, |buffer| {
            pen.memory(out, renderer, buffer, loc, None, "a window icon");
        });
    }
}

/// The window's `opacity` rule, as the desktop draws it.
fn opacity(window: &Window) -> f32 {
    window.data().rules.opacity.unwrap_or(1.0).clamp(0., 1.)
}

impl Hecate {
    /// The switcher on `output`, topmost first, over everything but the cursor and splash.
    pub(crate) fn push_alt_tab(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        output: &Output,
        now: Duration,
    ) {
        let t = &self.alt_tab;
        if !t.is_visible(now) {
            return;
        }
        let Some(g) = t.geometry.as_ref().filter(|g| g.output == output.name()) else {
            return;
        };
        let scale = Scale::from(output.current_scale().fractional_scale());
        let output_loc = Wm::output_geometry(output).loc;
        let closing = !t.open;
        let anim = t.anim.as_ref().filter(|a| !a.is_done(now));
        let cell = anim
            .filter(|a| a.style == AnimStyle::Pixelate)
            .map_or(1, |a| pixelate::cell_px(a.pixelate_cell(now, closing), scale));
        if cell > 1 {
            // The panel drawn at its own origin, then shown in blocks.
            let pen = Pen {
                cache: &t.cache.pen,
                output: output.name(),
                origin: g.panel.loc,
                scale,
                alpha: 1.0,
                look: t.look,
            };
            let mut body = Vec::new();
            self.alt_tab_elements(renderer, &mut body, g, &pen);
            t.cache.end_drawing();
            let loc: Point<i32, Physical> = (g.panel.loc - output_loc).to_physical_precise_round(scale);
            let e = t
                .cache
                .pixel
                .element(renderer, cell, loc, g.panel.size, scale, 1.0, |r, size| {
                    snapshot::render_to_texture(r, size, scale, &body)
                });
            if let Some(e) = e {
                out.push(HecateElement::Window(WindowElement::Pixelated(e)));
            }
            return;
        }
        t.cache.pixel.clear();
        let alpha = anim.map_or(1.0, |a| a.scale_alpha(now, closing).1);
        let pen = Pen {
            cache: &t.cache.pen,
            output: output.name(),
            origin: output_loc,
            scale,
            alpha,
            look: t.look,
        };
        self.alt_tab_elements(renderer, out, g, &pen);
        t.cache.end_drawing();
    }

    fn alt_tab_elements(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        g: &Geometry,
        pen: &Pen<Part>,
    ) {
        let t = &self.alt_tab;
        let inks = Inks::new(&self.config, t.look);
        for (slot, card) in g.cards.iter().enumerate() {
            let Some(window) = t.entries.get(card.index) else {
                continue;
            };
            self.alt_tab_card(
                renderer,
                out,
                pen,
                &inks,
                slot as u16,
                card,
                window,
                card.index == t.index,
            );
        }

        let hints = footer(!t.hold.is_empty(), t.look.units(g.footer.size.w) - 20);
        pen.footer(out, renderer, &inks, &hints, g.footer);
        pen.window(out, renderer, &inks, "hecate: ~/windows", g.panel);
    }

    /// One card: caption, preview with its frame, and the selection's overlay behind.
    #[allow(clippy::too_many_arguments)]
    fn alt_tab_card(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        pen: &Pen<Part>,
        inks: &Inks,
        slot: u16,
        card: &Card,
        window: &Window,
        selected: bool,
    ) {
        // Caption: "» app: title" (the card's number instead of » when not selected), with the
        // window's icon before the app when it has set one.
        let c = card.caption;
        let px = |length| pen.look.px(length);
        let pad = px(label::NOTCH_PAD_X as i32);
        let icon_w = px(layout::ICON);
        let marker = if selected {
            "» ".to_string()
        } else {
            format!("{} ", card.index + 1)
        };
        let mut x = c.loc.x;
        let end = c.loc.x + c.size.w;
        let marker_ink = if selected { inks.gold } else { inks.muted };
        x += pen.text(
            out,
            renderer,
            &marker,
            (x - pad, c.loc.y).into(),
            end - x,
            marker_ink,
            None,
        );
        if let Some(icon) = toplevel_icon::icon_of(window.toplevel_surface().wl_surface())
            && x + icon_w <= end
        {
            let y = c.loc.y + (c.size.h - icon_w) / 2;
            self.alt_tab.cache.icon(out, renderer, pen, &icon, (x, y).into());
            x += icon_w + px(layout::ICON_GAP);
        }
        let app_id = window.app_id();
        let app = label::app_name(&app_id);
        let title = window.title();
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if !app.is_empty() && !title.is_empty() {
            let ink = if selected { inks.foam } else { inks.subtle };
            x += pen.text(
                out,
                renderer,
                &format!("{app}: "),
                (x - pad, c.loc.y).into(),
                end - x,
                ink,
                None,
            );
        }
        let rest = if title.is_empty() { app_id.clone() } else { title };
        if x < end {
            pen.text(
                out,
                renderer,
                &rest,
                (x - pad, c.loc.y).into(),
                end - x,
                inks.text,
                None,
            );
        }

        // Preview: the window's surfaces, aspect kept, inside a 2 px line (or the selected
        // double line).
        let p = card.preview;
        if window.data().minimized {
            pen.text(
                out,
                renderer,
                "min",
                (p.loc.x + px(8), p.loc.y + px(8)).into(),
                p.size.w,
                inks.surface,
                Some(inks.gold),
            );
        }
        let line = if selected { inks.frame } else { inks.line };
        if selected {
            let inner = Rectangle::new(
                (p.loc.x + 3, p.loc.y + 3).into(),
                (p.size.w - 6, p.size.h - 6).into(),
            );
            pen.ring(
                out,
                |s| Part::PreviewLine(slot, 1, s),
                inner,
                layout::PREVIEW_LINE,
                line,
            );
        }
        pen.ring(
            out,
            |s| Part::PreviewLine(slot, 0, s),
            p,
            layout::PREVIEW_LINE,
            line,
        );
        let inside = Rectangle::new(
            (p.loc.x + layout::PREVIEW_LINE, p.loc.y + layout::PREVIEW_LINE).into(),
            (
                p.size.w - 2 * layout::PREVIEW_LINE,
                p.size.h - 2 * layout::PREVIEW_LINE,
            )
                .into(),
        );
        // The selected preview's second line takes 5 px; keep the window clear of it.
        let room = if selected {
            Rectangle::new(
                (p.loc.x + 5, p.loc.y + 5).into(),
                (p.size.w - 10, p.size.h - 10).into(),
            )
        } else {
            inside
        };
        let content = layout::fit(window.geometry().size, room);
        self.alt_tab_surfaces(renderer, out, pen, window, content);
        pen.solid(out, Part::PreviewFill(slot), inside, inks.base);
        if selected {
            pen.solid(out, Part::CardFill(slot), card.rect, inks.overlay);
        }
    }

    /// A window's surfaces (popups left out) scaled into `content`, under ids of their own.
    fn alt_tab_surfaces(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        pen: &Pen<Part>,
        window: &Window,
        content: Rectangle<i32, Logical>,
    ) {
        if content.size.w <= 0 || content.size.h <= 0 {
            return;
        }
        let scale = pen.scale;
        let full: Size<i32, Physical> = window.geometry().size.to_physical_precise_round(scale);
        let shown: Size<i32, Physical> = content.size.to_physical_precise_round(scale);
        let zoom = Scale::from((
            f64::from(shown.w.max(1)) / f64::from(full.w.max(1)),
            f64::from(shown.h.max(1)) / f64::from(full.h.max(1)),
        ));
        let anchor = content.loc - pen.origin;
        let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = render_elements_from_surface_tree(
            renderer,
            window.toplevel_surface().wl_surface(),
            (anchor - window.geometry().loc).to_physical_precise_round(scale),
            scale,
            pen.alpha * opacity(window),
            Kind::Unspecified,
        );
        let anchor = anchor.to_physical_precise_round(scale);
        for e in elems {
            let id = self
                .alt_tab
                .cache
                .ids
                .with(e.id().clone(), || Some(Id::new()), |id| id.clone());
            let Some(id) = id else { continue };
            let e = WindowElement::Again(Again::new(e, id));
            out.push(HecateElement::Scaled(RescaleRenderElement::from_element(
                e, anchor, zoom,
            )));
        }
    }
}
