//! Drawing the switcher: a haiiro window ("hecate: ~/windows", the 5 px double pine frame,
//! the label in a notch on its top edge), one card per window with its live surfaces scaled
//! into the preview, and a footer of key hints. Everything but the previews is solid fills
//! and cached text buffers, kept under stable ids so a frame where nothing moved has no
//! damage.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::solid::{SolidColorBuffer, SolidColorRenderElement};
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
use crate::config::{AnimStyle, Color, Config};
use crate::handlers::toplevel_icon::{self, Icon};
use crate::overview::render::Again;
use crate::render::{HecateElement, WindowElement, label, pixelate, snapshot};
use crate::state::Hecate;
use crate::wm::{WindowExt, Wm};

/// Things kept from one drawing to the next, and whether this drawing used them.
struct Kept<K, V>(RefCell<HashMap<K, (V, bool)>>);

impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<K: Eq + std::hash::Hash, V> Kept<K, V> {
    /// Run `f` on the value of `key`, made by `new` if there is none yet; None if `new` fails.
    fn with<R>(&self, key: K, new: impl FnOnce() -> Option<V>, f: impl FnOnce(&mut V) -> R) -> Option<R> {
        use std::collections::hash_map::Entry;
        let mut map = self.0.borrow_mut();
        let (value, used) = match map.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert((new()?, true)),
        };
        *used = true;
        Some(f(value))
    }

    /// Drop what wasn't used since the last call.
    fn end_drawing(&self) {
        self.0
            .borrow_mut()
            .retain(|_, (_, used)| std::mem::replace(used, false));
    }
}

/// What drawing keeps between frames.
#[derive(Default)]
pub struct Cache {
    /// Fills and lines, per output and part.
    solids: Kept<(String, Part), SolidColorBuffer>,
    /// Text buffers by what they were drawn from.
    texts: Kept<TextKey, (MemoryRenderBuffer, i32)>,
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
        self.solids.0.get_mut().clear();
        self.texts.0.get_mut().clear();
        self.icons.0.get_mut().clear();
        self.ids.0.get_mut().clear();
        self.pixel.clear();
    }

    /// A drawing is over: what it didn't use (an old title, a window that closed) goes.
    fn end_drawing(&self) {
        self.solids.end_drawing();
        self.texts.end_drawing();
        self.icons.end_drawing();
        self.ids.end_drawing();
    }

    /// Buffers and ids kept, all kinds together.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.solids.0.borrow().len()
            + self.texts.0.borrow().len()
            + self.icons.0.borrow().len()
            + self.ids.0.borrow().len()
    }
}

/// A solid part of the switcher. Cards are numbered by their place in the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Fill,
    /// The frame's outer (0) and inner (1) line, by side.
    Frame(u8, u8),
    Hairline,
    /// A keycap's box, by keycap and side.
    Keycap(u8, u8),
    CardFill(u16),
    PreviewFill(u16),
    /// A preview's line (0 outer, 1 inner when selected), by side.
    PreviewLine(u16, u8, u8),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TextKey {
    text: String,
    max_width: i32,
    fg: String,
    bg: String,
    zoom: usize,
}

/// The haiiro inks, from the compositor's own colours: the frame's pine, the label's text,
/// the frame's background as the surface, and the tints. The in-between inks are the text
/// over the surface at the design system's opacities.
pub(crate) struct Inks {
    pub surface: Color,
    pub base: Color,
    pub text: Color,
    pub frame: Color,
    pub gold: Color,
    pub foam: Color,
    pub muted: Color,
    pub subtle: Color,
    pub hairline: Color,
    pub overlay: Color,
    pub line: Color,
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
}

impl Inks {
    pub fn new(config: &Config) -> Inks {
        let b = &config.border;
        let surface = b.background;
        let text = b.label.color;
        Inks {
            surface,
            base: config.general.background_color,
            text,
            frame: b.color.active,
            gold: b.tint.gold,
            foam: b.tint.foam,
            // inkMuted and inkHairline are the text at 55 % and 25 %.
            muted: mix(surface, text, 0.55),
            subtle: mix(surface, text, 0.65),
            hairline: mix(surface, text, 0.25),
            // overlay and highlightHigh sit just above the surface.
            overlay: mix(surface, text, 0.045),
            line: mix(surface, text, 0.27),
        }
    }
}

/// A piece of the footer.
#[derive(Debug, Clone, Copy)]
enum Seg {
    Key(&'static str),
    Text(&'static str),
    Gap(i32),
}

fn footer(hold: bool) -> Vec<Seg> {
    use Seg::*;
    let mut segs = vec![
        Key("tab"),
        Gap(8),
        Text("next"),
        Gap(layout::HINT_GAP),
        Key("shift tab"),
        Gap(8),
        Text("back"),
        Gap(layout::HINT_GAP),
    ];
    if hold {
        segs.extend([Text("release"), Gap(8), Key("alt"), Gap(8), Text("to switch")]);
    } else {
        segs.extend([Key("enter"), Gap(8), Text("switch")]);
    }
    segs.extend([Gap(layout::HINT_GAP), Key("esc"), Gap(8), Text("stay")]);
    segs
}

fn text_width(s: &str) -> i32 {
    label::layout(s, usize::MAX).map_or(0, |l| l.width as i32)
}

fn seg_width(s: Seg) -> i32 {
    match s {
        Seg::Key(k) => text_width(k) + 8 + 2,
        Seg::Text(t) => text_width(t),
        Seg::Gap(g) => g,
    }
}

/// The footer's width, for the widest of its two forms (so the panel doesn't change size
/// with how it was opened).
pub fn footer_width() -> i32 {
    [true, false]
        .map(|hold| footer(hold).into_iter().map(seg_width).sum::<i32>())
        .into_iter()
        .max()
        .unwrap_or(0)
}

/// Where elements go: logical positions are relative to `origin`, at `scale`, faded by
/// `alpha`.
struct Pen<'a> {
    cache: &'a Cache,
    output: String,
    origin: Point<i32, Logical>,
    scale: Scale<f64>,
    alpha: f32,
}

impl Pen<'_> {
    fn zoom(&self) -> usize {
        self.scale.x.ceil().max(1.) as usize
    }

    fn solid(&self, out: &mut Vec<HecateElement>, part: Part, rect: Rectangle<i32, Logical>, color: Color) {
        if rect.size.w <= 0 || rect.size.h <= 0 {
            return;
        }
        let element = self.cache.solids.with(
            (self.output.clone(), part),
            || Some(SolidColorBuffer::new(rect.size, color.premultiplied())),
            |buffer| {
                buffer.update(rect.size, color.premultiplied());
                SolidColorRenderElement::from_buffer(
                    buffer,
                    (rect.loc - self.origin).to_physical_precise_round(self.scale),
                    self.scale,
                    self.alpha,
                    Kind::Unspecified,
                )
            },
        );
        out.extend(element.map(HecateElement::Solid));
    }

    /// A `width` wide line around the inside of `rect`.
    fn ring(
        &self,
        out: &mut Vec<HecateElement>,
        part: impl Fn(u8) -> Part,
        rect: Rectangle<i32, Logical>,
        width: i32,
        color: Color,
    ) {
        let (x, y, w, h) = (rect.loc.x, rect.loc.y, rect.size.w, rect.size.h);
        let r = |x, y, w, h| Rectangle::<i32, Logical>::new((x, y).into(), (w, h).into());
        self.solid(out, part(0), r(x, y, w, width), color);
        self.solid(out, part(1), r(x, y + h - width, w, width), color);
        self.solid(out, part(2), r(x, y + width, width, h - 2 * width), color);
        self.solid(
            out,
            part(3),
            r(x + w - width, y + width, width, h - 2 * width),
            color,
        );
    }

    /// One line of text whose box (padding included) starts at `loc`, cut to `max_width`
    /// with "…". The box is `bg`, or clear. Returns the text's width, padding left out.
    #[allow(clippy::too_many_arguments)]
    fn text(
        &self,
        out: &mut Vec<HecateElement>,
        renderer: &mut GlesRenderer,
        text: &str,
        loc: Point<i32, Logical>,
        max_width: i32,
        fg: Color,
        bg: Option<Color>,
    ) -> i32 {
        let clear = Color {
            r: 0.,
            g: 0.,
            b: 0.,
            a: 0.,
        };
        let key = TextKey {
            text: text.to_string(),
            max_width,
            fg: fg.to_hex(),
            bg: bg.unwrap_or(clear).to_hex(),
            zoom: self.zoom(),
        };
        let zoom = key.zoom;
        let rasterize = || {
            let line = label::layout(text, max_width.max(0) as usize).or_else(|| {
                let ascii: String = text.chars().map(|c| if c.is_ascii() { c } else { '?' }).collect();
                label::layout(&ascii, max_width.max(0) as usize)
            })?;
            let (pixels, w, h) = label::rasterize_line(&line, fg, bg.unwrap_or(clear), zoom);
            let buffer = MemoryRenderBuffer::from_slice(
                &pixels,
                Fourcc::Argb8888,
                (w as i32, h as i32),
                zoom as i32,
                Transform::Normal,
                None,
            );
            Some((buffer, line.width as i32))
        };
        self.cache
            .texts
            .with(key, rasterize, |(buffer, width)| {
                self.memory(out, renderer, buffer, loc, "an Alt+Tab label");
                *width
            })
            .unwrap_or(0)
    }

    /// A buffer drawn at `loc`; `what` it is, for the log.
    fn memory(
        &self,
        out: &mut Vec<HecateElement>,
        renderer: &mut GlesRenderer,
        buffer: &MemoryRenderBuffer,
        loc: Point<i32, Logical>,
        what: &str,
    ) {
        match MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            (loc - self.origin).to_physical_precise_round(self.scale),
            buffer,
            Some(self.alpha),
            None,
            None,
            Kind::Unspecified,
        ) {
            Ok(e) => out.push(HecateElement::Memory(e)),
            Err(err) => tracing::warn!("error importing {what}: {err:?}"),
        }
    }
}

impl Pen<'_> {
    /// A window's icon, `ICON` wide, at `loc`.
    fn icon(
        &self,
        out: &mut Vec<HecateElement>,
        renderer: &mut GlesRenderer,
        icon: &Icon,
        loc: Point<i32, Logical>,
    ) {
        let zoom = self.zoom() as i32;
        let px = layout::ICON * zoom;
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
        self.cache.icons.with((icon.id, px), scaled, |buffer| {
            self.memory(out, renderer, buffer, loc, "a window icon");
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
                cache: &t.cache,
                output: output.name(),
                origin: g.panel.loc,
                scale,
                alpha: 1.0,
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
            cache: &t.cache,
            output: output.name(),
            origin: output_loc,
            scale,
            alpha,
        };
        self.alt_tab_elements(renderer, out, g, &pen);
        t.cache.end_drawing();
    }

    fn alt_tab_elements(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        g: &Geometry,
        pen: &Pen,
    ) {
        let t = &self.alt_tab;
        let inks = Inks::new(&self.config);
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

        // The footer: key hints on a hairline.
        let f = g.footer;
        let mut x = f.loc.x + 10;
        let row_y = f.loc.y + 7;
        let mut caps = 0u8;
        for seg in footer(!t.hold.is_empty()) {
            match seg {
                Seg::Gap(w) => x += w,
                Seg::Text(s) => {
                    let pad = label::NOTCH_PAD_X as i32;
                    x += pen.text(
                        out,
                        renderer,
                        s,
                        (x - pad, row_y + 1).into(),
                        1000,
                        inks.muted,
                        None,
                    );
                }
                Seg::Key(k) => {
                    let w = seg_width(seg);
                    let pad = label::NOTCH_PAD_X as i32;
                    pen.text(
                        out,
                        renderer,
                        k,
                        (x + 5 - pad, row_y + 1).into(),
                        1000,
                        inks.subtle,
                        None,
                    );
                    let rect = Rectangle::new((x, row_y).into(), (w, layout::KEYCAP_H).into());
                    let n = caps;
                    pen.ring(out, |side| Part::Keycap(n, side), rect, 1, inks.muted);
                    caps += 1;
                    x += w;
                }
            }
        }
        pen.solid(
            out,
            Part::Hairline,
            Rectangle::new(f.loc, (f.size.w, 1).into()),
            inks.hairline,
        );

        // The label in its notch, centred on the frame's inner edge.
        let p = g.panel;
        let notch_x = p.loc.x + layout::FRAME + layout::NOTCH_OFFSET;
        let notch_y = p.loc.y + layout::FRAME - layout::LINE_H / 2;
        let room = p.size.w - 2 * (layout::FRAME + layout::NOTCH_OFFSET) - 2 * label::NOTCH_PAD_X as i32;
        pen.text(
            out,
            renderer,
            "hecate: ~/windows",
            (notch_x, notch_y).into(),
            room,
            inks.text,
            Some(inks.surface),
        );

        // The double frame on the surface.
        let inner = Rectangle::new(
            (p.loc.x + 3, p.loc.y + 3).into(),
            (p.size.w - 6, p.size.h - 6).into(),
        );
        pen.ring(out, |s| Part::Frame(1, s), inner, layout::LINE, inks.frame);
        pen.ring(out, |s| Part::Frame(0, s), p, layout::LINE, inks.frame);
        pen.solid(out, Part::Fill, p, inks.surface);
    }

    /// One card: caption, preview with its frame, and the selection's overlay behind.
    #[allow(clippy::too_many_arguments)]
    fn alt_tab_card(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        pen: &Pen,
        inks: &Inks,
        slot: u16,
        card: &Card,
        window: &Window,
        selected: bool,
    ) {
        // Caption: "» app: title" (the card's number instead of » when not selected), with the
        // window's icon before the app when it has set one.
        let c = card.caption;
        let pad = label::NOTCH_PAD_X as i32;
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
            && x + layout::ICON <= end
        {
            let y = c.loc.y + (c.size.h - layout::ICON) / 2;
            pen.icon(out, renderer, &icon, (x, y).into());
            x += layout::ICON + layout::ICON_GAP;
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
                (p.loc.x + 8, p.loc.y + 8).into(),
                100,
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
        pen: &Pen,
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
            let id = pen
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
