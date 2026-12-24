//! Drawing the picker, the frame where a window will land, and the edge two neighbours share
//! while it is dragged.

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::output::Output;
use smithay::utils::{Logical, Physical, Point, Rectangle, Scale, Size, Transform};

use super::layout::{Geometry, OUTLINE, Zone, zone_in_tile};
use super::seam::{Seam, Together};
use super::{By, Landing, Picker, short_name};
use crate::alttab::layout::{HINT_GAP, LINE_H};
use crate::config::{AnimStyle, Color};
use crate::render::pen::{self, Chrome, Inks, Kept, Pen, Seg, hints_that_fit, hints_width, text_width};
use crate::render::{HecateElement, WindowElement, label, pixelate, snapshot};
use crate::state::Hecate;
use crate::wm::Wm;

/// The design system's rose, which outlines the layout that is picked. The compositor's own
/// colours have no name for it.
const ROSE: Color = Color {
    r: 0xeb as f32 / 255.,
    g: 0xbc as f32 / 255.,
    b: 0xba as f32 / 255.,
    a: 1.,
};

/// The landing frame: its line, a dash and the space after it, and how much gold is inside.
const LAND_LINE: i32 = 2;
const DASH: (usize, usize) = (6, 4);
const LAND_TINT: f32 = 0.08;
/// The shared edge's line.
const SEAM_LINE: i32 = 4;

const DRAG_HINT: &str = "drop on a zone · esc or moving away puts the picker back";

/// What drawing keeps between frames.
#[derive(Default)]
pub struct Cache {
    pen: pen::Cache<Part>,
    dashes: Kept<Dashes, MemoryRenderBuffer>,
    /// The veil over the desktop, by its size in pixels, its dots' and their colour.
    veil: Kept<((i32, i32), i32, String), MemoryRenderBuffer>,
    /// The picture the open and close transitions pixelate.
    pixel: pixelate::PixelCache,
}

impl Cache {
    /// A drawing is over: what it didn't use goes.
    fn end_drawing(&self) {
        self.pen.end_drawing();
        self.dashes.end_drawing();
        self.veil.end_drawing();
    }
}

/// A solid part. Tiles and zones are numbered by their place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Chrome(Chrome),
    TileLine(u8, u8),
    ZoneFill(u8, u8),
    ZoneLine(u8, u8, u8),
    Land,
    /// A shared edge, across (0) or down (1) the screen.
    Seam(u8),
    SizesFill,
    SizesLine(u8),
}

impl From<Chrome> for Part {
    fn from(c: Chrome) -> Part {
        Part::Chrome(c)
    }
}

/// A dashed line. Which one it is keeps two that look alike apart.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Dashes {
    line: u8,
    length: i32,
    down: bool,
    color: String,
    zoom: usize,
}

type Text<'a> = (&'a str, Color);

/// The key hints, as many as fit `room`; the digits are the numbers of the picked layout's zones.
fn footer(digits: &str, room: i32) -> Vec<Seg<'_>> {
    use Seg::*;
    let hints = vec![
        (0, vec![Key("← →"), Gap(8), Text("layout")]),
        (1, vec![Key(digits), Gap(8), Text("into that zone")]),
        (4, vec![Key("tab"), Gap(8), Text("next zone")]),
        (2, vec![Key("enter"), Gap(8), Text("place it")]),
        (3, vec![Key("esc"), Gap(8), Text("close")]),
    ];
    hints_that_fit(hints, room)
}

/// The widest line under the tiles, so that the panel fits it.
pub fn footer_width(key: bool) -> i32 {
    if key {
        // The bind on the right, too.
        hints_width(&footer("1 2 3 4", i32::MAX)) + 20 + HINT_GAP + text_width("Mod+Ctrl+S")
    } else {
        text_width(DRAG_HINT)
    }
}

/// Pixels of a dashed line, `len` pixels long and `width` across, opaque where a dash is.
fn dashes(len: usize, width: usize, down: bool, zoom: usize, color: Color) -> Vec<u8> {
    let ink = argb(color);
    let on = |i: usize| (i / zoom) % (DASH.0 + DASH.1) < DASH.0;
    let mut out = Vec::with_capacity(len * width * 4);
    let (rows, columns) = if down { (len, width) } else { (width, len) };
    for y in 0..rows {
        for x in 0..columns {
            let i = if down { y } else { x };
            out.extend_from_slice(if on(i) { &ink } else { &[0; 4] });
        }
    }
    out
}

/// Every other dot of a `w` x `h` picture, in dots of `cell` pixels.
fn veil(w: usize, h: usize, cell: usize, color: Color) -> Vec<u8> {
    let ink = argb(color);
    let row = |odd: usize| -> Vec<u8> {
        (0..w)
            .flat_map(|x| {
                if (x / cell + odd).is_multiple_of(2) {
                    ink
                } else {
                    [0; 4]
                }
            })
            .collect()
    };
    let rows = [row(0), row(1)];
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        out.extend_from_slice(&rows[(y / cell) % 2]);
    }
    out
}

/// A bind the way the help shows it: a letter as its key is marked, "Mod+S".
fn key_label(bind: &str) -> String {
    match bind.rsplit_once('+') {
        Some((mods, key)) if key.len() == 1 => format!("{mods}+{}", key.to_uppercase()),
        _ => bind.to_owned(),
    }
}

fn argb(color: Color) -> [u8; 4] {
    let byte = |c: f32| (c * 255.).round() as u8;
    [byte(color.b), byte(color.g), byte(color.r), 255]
}

/// `rect` grown by `by` on every side.
fn grown(rect: Rectangle<i32, Logical>, by: i32) -> Rectangle<i32, Logical> {
    Rectangle::new(
        (rect.loc.x - by, rect.loc.y - by).into(),
        (rect.size.w + 2 * by, rect.size.h + 2 * by).into(),
    )
}

/// Text drawn one after the other from `at`, no further than `end`.
fn line(
    out: &mut Vec<HecateElement>,
    renderer: &mut GlesRenderer,
    pen: &Pen<Part>,
    texts: &[Text],
    at: Point<i32, Logical>,
    end: i32,
) {
    let mut x = at.x;
    for (text, ink) in texts {
        if x >= end {
            break;
        }
        let loc = (x - pen.look.px(label::NOTCH_PAD_X as i32), at.y).into();
        x += pen.text(out, renderer, text, loc, end - x, *ink, None);
    }
}

impl Hecate {
    /// Draw the picker on `output`, over the windows and the shell's layers, with the frame
    /// where a window will land and the edge neighbours share. Never called while the session is
    /// locked.
    pub(crate) fn push_snap_picker(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        output: &Output,
    ) {
        let s = &self.snap_layouts;
        if s.picker.is_none() && s.drag.is_none() && s.together.is_none() {
            s.cache.end_drawing();
            return;
        }
        let picker = s.picker.as_ref().filter(|p| p.output == *output);
        let (landing, window, by_number) = match (&s.drag, picker) {
            (Some(d), _) => (d.landing.clone(), Some(&d.window), None),
            (None, Some(p)) if p.by == By::Key && !p.closing => (
                p.landing(self.config.general.gaps),
                Some(&p.window),
                p.at.map(|(_, j)| j + 1),
            ),
            _ => (None, None, None),
        };
        let landing = landing.filter(|l| l.output == *output);
        let together = s.together.as_ref().filter(|t| t.output == *output);
        if picker.is_none() && landing.is_none() && together.is_none() {
            return;
        }
        let inks = Inks::new(&self.config, s.look);
        let pen = Pen {
            cache: &s.cache.pen,
            output: output.name(),
            origin: Wm::output_geometry(output).loc,
            scale: Scale::from(output.current_scale().fractional_scale()),
            alpha: 1.0,
            look: s.look,
        };
        if let Some(p) = picker {
            self.push_picker(renderer, out, p, &pen, &inks);
        }
        if let Some(t) = together {
            self.push_seams(renderer, out, t, &pen, &inks);
        }
        if let (Some(l), Some(window)) = (&landing, window) {
            let name = by_number.map_or(l.name.to_owned(), |n| format!("zone {n}"));
            let text = format!("{}: {name}", short_name(window));
            let panel = picker.map(|p| p.geometry.panel);
            self.push_landing(renderer, out, l, &text, panel, &pen, &inks);
        }
        if let Some(p) = picker.filter(|p| p.by == By::Key && !p.closing) {
            self.push_veil(renderer, out, p, &pen, &inks);
        }
        s.cache.end_drawing();
    }

    /// The panel, in blocks while it comes and goes.
    fn push_picker(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        p: &Picker,
        pen: &Pen<Part>,
        inks: &Inks,
    ) {
        let now = self.wm.clock.now();
        let cache = &self.snap_layouts.cache;
        let anim = p.anim.as_ref().filter(|a| !a.is_done(now));
        let cell = anim.filter(|a| a.style == AnimStyle::Pixelate).map_or(1, |a| {
            pixelate::cell_px(a.pixelate_cell(now, p.closing), pen.scale)
        });
        let panel = p.geometry.panel;
        if cell > 1 {
            // The panel drawn at its own origin, then shown in blocks.
            let mut body = Vec::new();
            let own = Pen {
                cache: pen.cache,
                output: pen.output.clone(),
                origin: panel.loc,
                scale: pen.scale,
                alpha: 1.0,
                look: pen.look,
            };
            self.picker_elements(renderer, &mut body, p, &own, inks);
            let loc: Point<i32, Physical> = (panel.loc - pen.origin).to_physical_precise_round(pen.scale);
            let draw = |r: &mut GlesRenderer, size| snapshot::render_to_texture(r, size, pen.scale, &body);
            let e = cache
                .pixel
                .element(renderer, cell, loc, panel.size, pen.scale, 1.0, draw);
            out.extend(e.map(|e| HecateElement::Window(WindowElement::Pixelated(e))));
            return;
        }
        cache.pixel.clear();
        let faded = Pen {
            cache: pen.cache,
            output: pen.output.clone(),
            origin: pen.origin,
            scale: pen.scale,
            alpha: anim.map_or(1.0, |a| a.scale_alpha(now, p.closing).1),
            look: pen.look,
        };
        self.picker_elements(renderer, out, p, &faded, inks);
    }

    fn picker_elements(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        p: &Picker,
        pen: &Pen<Part>,
        inks: &Inks,
    ) {
        let g: &Geometry = &p.geometry;
        let key = p.by == By::Key;
        let px = |length| pen.look.px(length);
        let centred = |text: &str, x: i32, room: i32| x + (room - pen.width(text).min(room)) / 2;
        let room = |tile: &Rectangle<i32, Logical>| tile.size.w + OUTLINE;
        // Larger text or a small screen: only the picked layout says its name.
        let all_named = p
            .layouts
            .iter()
            .zip(&g.tiles)
            .all(|(l, t)| pen.width(l.name) <= room(t));
        for (i, (layout, tile)) in p.layouts.iter().zip(&g.tiles).enumerate() {
            let here = p.at.filter(|(at, _)| *at == i);
            for (j, (zone, _)) in layout.zones.iter().enumerate() {
                let rect = zone_in_tile(*zone, *tile);
                let on = here.is_some_and(|(_, at)| at == j);
                if key && here.is_some() {
                    let n = (j + 1).to_string();
                    let at = (
                        centred(&n, rect.loc.x, rect.size.w),
                        rect.loc.y + (rect.size.h - px(LINE_H)) / 2,
                    );
                    let ink = if on { inks.text } else { inks.subtle };
                    line(out, renderer, pen, &[(&n, ink)], at.into(), i32::MAX);
                }
                let (i, j) = (i as u8, j as u8);
                let (fill, edge) = match on {
                    true => (inks.frame, inks.foam),
                    // The whole screen isn't cut up: one lighter zone.
                    false if *zone == Zone::WHOLE => (inks.overlay, inks.line),
                    false => (inks.sunken, inks.line),
                };
                pen.ring(out, |s| Part::ZoneLine(i, j, s), rect, 1, edge);
                pen.solid(out, Part::ZoneFill(i, j), rect, fill);
            }
            let outline = if here.is_some() { ROSE } else { inks.hairline };
            pen.ring(
                out,
                |s| Part::TileLine(i as u8, s),
                grown(*tile, OUTLINE),
                1,
                outline,
            );
            if key && (all_named || here.is_some()) {
                let w = pen.width(layout.name);
                let (first, last) = (g.prompt.x, 2 * g.panel.loc.x + g.panel.size.w - g.prompt.x);
                let x = tile.loc.x + (tile.size.w - w) / 2;
                let x = x.min(last - w).max(first);
                let at = (x, tile.loc.y + tile.size.h + OUTLINE + px(6));
                let ink = if here.is_some() { inks.text } else { inks.muted };
                line(out, renderer, pen, &[(layout.name, ink)], at.into(), last);
            }
        }
        if key {
            let zones = p.at.map_or(1, |(i, _)| p.layouts[i].zones.len());
            let digits = ["1", "1 2", "1 2 3", "1 2 3 4"][zones.clamp(1, 4) - 1];
            let bind = self.binds.iter().find_map(|b| {
                let ours = b.value.action == Some(crate::config::action::Action::SnapPicker);
                ours.then(|| key_label(&b.combo.to_string()))
            });
            let end = g.footer.loc.x + g.footer.size.w - px(10);
            let hints = footer(digits, pen.look.units(g.footer.size.w) - 20);
            // The bind has what room the hints leave.
            let hints_end = g.footer.loc.x + px(10 + hints_width(&hints) + HINT_GAP);
            if let Some(bind) = bind.filter(|b| hints_end + pen.width(b) <= end) {
                let at = (end - pen.width(&bind), g.footer.loc.y + px(8));
                line(out, renderer, pen, &[(&bind, inks.muted)], at.into(), end);
            }
            pen.footer(out, renderer, inks, &hints, g.footer);
            let what = crate::wm::WindowExt::title(&p.window);
            let what = what.split_whitespace().collect::<Vec<_>>().join(" ");
            let what = match what.as_str() {
                "" => short_name(&p.window),
                title => format!("{}: {title}", short_name(&p.window)),
            };
            let prompt: [Text; 5] = [
                ("@", self.config.border.tint.love),
                (" ~/snap", inks.foam),
                (" » ", ROSE),
                ("place ", inks.gold),
                (&what, inks.text),
            ];
            line(out, renderer, pen, &prompt, g.prompt, end);
        } else {
            let f = g.footer;
            let at = (centred(DRAG_HINT, f.loc.x, f.size.w), f.loc.y);
            let end = f.loc.x + f.size.w;
            line(out, renderer, pen, &[(DRAG_HINT, inks.muted)], at.into(), end);
        }
        let label = if key { "hecate: ~/snap" } else { "snap" };
        pen.window(out, renderer, inks, label, g.panel);
    }

    /// The dashed gold frame where the window will land, and what it lands in.
    #[allow(clippy::too_many_arguments)]
    fn push_landing(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        landing: &Landing,
        text: &str,
        panel: Option<Rectangle<i32, Logical>>,
        pen: &Pen<Part>,
        inks: &Inks,
    ) {
        let r = landing.rect;
        // In the corner, or below the picker when that covers it.
        let px = |length| pen.look.px(length);
        let mut at = Point::from((r.loc.x + px(12), r.loc.y + px(8)));
        let end = r.loc.x + r.size.w - px(12);
        let size = Size::from((pen.width(text), px(LINE_H)));
        if let Some(p) = panel.filter(|p| p.overlaps(Rectangle::new(at, size))) {
            at.y = p.loc.y + p.size.h + px(8);
        }
        if at.y + size.h < r.loc.y + r.size.h {
            line(out, renderer, pen, &[(text, inks.gold)], at, end);
        }
        let (x, y, w, h) = (r.loc.x, r.loc.y, r.size.w, r.size.h);
        let sides = [
            ((x, y), w, false),
            ((x, y + h - LAND_LINE), w, false),
            ((x, y), h, true),
            ((x + w - LAND_LINE, y), h, true),
        ];
        for (i, (at, length, down)) in sides.into_iter().enumerate() {
            self.push_dashes(renderer, out, i as u8, at.into(), length, down, inks.gold, pen);
        }
        let tint = Color {
            a: LAND_TINT,
            ..inks.gold
        };
        pen.solid(out, Part::Land, r, tint);
    }

    #[allow(clippy::too_many_arguments)]
    fn push_dashes(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        which: u8,
        at: Point<i32, Logical>,
        length: i32,
        down: bool,
        color: Color,
        pen: &Pen<Part>,
    ) {
        if length <= 0 {
            return;
        }
        let zoom = pen.zoom();
        let key = Dashes {
            line: which,
            length,
            down,
            color: color.to_hex(),
            zoom,
        };
        let new = || {
            let (len, width) = (length * zoom as i32, LAND_LINE * zoom as i32);
            let size = if down { (width, len) } else { (len, width) };
            let pixels = dashes(len as usize, width as usize, down, zoom, color);
            Some(buffer(&pixels, size, zoom as i32))
        };
        self.snap_layouts.cache.dashes.with(key, new, |b| {
            pen.memory(out, renderer, b, at, None, "a dashed line");
        });
    }

    /// The desktop below the bar steps back while the picker has the keys.
    fn push_veil(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        p: &Picker,
        pen: &Pen<Part>,
        inks: &Inks,
    ) {
        let zoom = pen.zoom() as i32;
        let size = Size::<i32, Physical>::from((p.area.size.w * zoom, p.area.size.h * zoom));
        if size.w <= 0 || size.h <= 0 {
            return;
        }
        let new = || {
            let pixels = veil(size.w as usize, size.h as usize, zoom as usize, inks.base);
            Some(buffer(&pixels, (size.w, size.h), zoom))
        };
        let key = ((size.w, size.h), zoom, inks.base.to_hex());
        self.snap_layouts.cache.veil.with(key, new, |b| {
            pen.memory(out, renderer, b, p.area.loc, None, "the snap picker's veil");
        });
    }

    /// The edges being dragged: a gold line on each, a dashed one where it was, and the sizes on
    /// both sides beside the pointer.
    fn push_seams(
        &self,
        renderer: &mut GlesRenderer,
        out: &mut Vec<HecateElement>,
        t: &Together,
        pen: &Pen<Part>,
        inks: &Inks,
    ) {
        let seams = [(0u8, true, t.x), (1, false, t.y)];
        let seams = seams.iter().filter_map(|(i, down, s)| Some((*i, *down, (*s)?)));
        // "1106 | 786 was 1266 | 626", each way that moves.
        let pair = |(a, b): (i32, i32)| format!("{a} | {b}");
        let all = |of: fn(&Seam) -> (i32, i32)| {
            let each: Vec<String> = seams.clone().map(|(_, _, s)| pair(of(&s))).collect();
            each.join(", ")
        };
        let now = all(Seam::now);
        let was = format!(" was {}", all(|s| s.sizes));
        let px = |length| pen.look.px(length);
        let size = Size::from((pen.width(&now) + pen.width(&was) + px(20), px(LINE_H + 12)));
        let pointer = self.pointer_location.to_i32_round::<i32>();
        let at = crate::wm::geometry::clamp_into(
            t.area,
            Rectangle::new((pointer.x + px(24), pointer.y - size.h / 2).into(), size),
        );
        let texts: [Text; 2] = [(&now, inks.gold), (&was, inks.muted)];
        line(
            out,
            renderer,
            pen,
            &texts,
            (at.x + px(10), at.y + px(6)).into(),
            i32::MAX,
        );
        let rect = Rectangle::new(at, size);
        pen.ring(out, Part::SizesLine, rect, 1, inks.line);
        pen.solid(out, Part::SizesFill, rect, inks.overlay);

        for (i, down, s) in seams {
            let (from, to) = s.span;
            let across = |middle: i32, width: i32| -> Rectangle<i32, Logical> {
                let start = middle - width / 2;
                if down {
                    Rectangle::new((start, from).into(), (width, to - from).into())
                } else {
                    Rectangle::new((from, start).into(), (to - from, width).into())
                }
            };
            pen.solid(
                out,
                Part::Seam(i),
                across(s.start + s.moved, SEAM_LINE),
                inks.gold,
            );
            if s.moved != 0 {
                let was = across(s.start, LAND_LINE).loc;
                self.push_dashes(renderer, out, 4 + i, was, to - from, down, inks.muted, pen);
            }
        }
    }
}

fn buffer(pixels: &[u8], size: (i32, i32), zoom: i32) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(pixels, Fourcc::Argb8888, size, zoom, Transform::Normal, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashes_start_with_a_dash() {
        let on = |px: &[u8]| px[3] == 255;
        let ink = Color::rgb(1, 2, 3);
        let across = dashes(12, 1, false, 1, ink);
        let seen: Vec<bool> = across.chunks(4).map(on).collect();
        assert_eq!(seen[..6], [true; 6]);
        assert_eq!(seen[6..10], [false; 4]);
        assert_eq!(across[..4], [3, 2, 1, 255]);
        // Down the screen every row is one step.
        let down = dashes(12, 2, true, 1, ink);
        assert!(on(&down[5 * 8..]) && !on(&down[6 * 8..]));
    }

    #[test]
    fn a_letters_key_is_a_capital() {
        assert_eq!(key_label("Mod+s"), "Mod+S");
        assert_eq!(key_label("Mod+Print"), "Mod+Print");
    }

    #[test]
    fn the_veil_covers_every_other_dot() {
        let v = veil(5, 4, 1, Color::rgb(0, 0, 0));
        assert_eq!(v.len(), 5 * 4 * 4);
        let on: Vec<bool> = v.chunks(4).map(|p| p[3] == 255).collect();
        assert!(on[0] && !on[1] && !on[5] && on[6]);
    }
}
