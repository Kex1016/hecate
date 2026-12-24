//! What the compositor draws its own panels with (the Alt+Tab switcher, the snap picker): solid
//! fills, lines and text, kept under stable ids so that a frame where nothing moved has no
//! damage, and the haiiro inks.

use std::cell::RefCell;
use std::collections::HashMap;

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::solid::{SolidColorBuffer, SolidColorRenderElement};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::utils::{Logical, Point, Rectangle, Scale, Size, Transform};

use super::look::Look;
use super::{HecateElement, label};
use crate::alttab::layout::{FRAME, HINT_GAP, KEYCAP_H, LINE, LINE_H, NOTCH_OFFSET};
use crate::config::{Color, Config};

/// Things kept from one drawing to the next, and whether this drawing used them.
pub struct Kept<K, V>(RefCell<HashMap<K, (V, bool)>>);

impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<K: Eq + std::hash::Hash, V> Kept<K, V> {
    /// Run `f` on the value of `key`, made by `new` if there is none yet; None if `new` fails.
    pub fn with<R>(&self, key: K, new: impl FnOnce() -> Option<V>, f: impl FnOnce(&mut V) -> R) -> Option<R> {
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
    pub fn end_drawing(&self) {
        self.0
            .borrow_mut()
            .retain(|_, (_, used)| std::mem::replace(used, false));
    }

    pub fn clear(&mut self) {
        self.0.get_mut().clear();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }
}

/// Buffers kept between frames, for a panel whose solid parts are named by `P`.
pub struct Cache<P> {
    /// Fills and lines, per output and part.
    solids: Kept<(String, P), SolidColorBuffer>,
    /// Text buffers by what they were drawn from, with their size and the text's width at the
    /// usual text size.
    texts: Kept<TextKey, (MemoryRenderBuffer, Size<i32, Logical>, i32)>,
}

impl<P> Default for Cache<P> {
    fn default() -> Self {
        Self {
            solids: Kept::default(),
            texts: Kept::default(),
        }
    }
}

impl<P: Copy + Eq + std::hash::Hash> Cache<P> {
    pub fn clear(&mut self) {
        self.solids.clear();
        self.texts.clear();
    }

    /// A drawing is over: what it didn't use goes.
    pub fn end_drawing(&self) {
        self.solids.end_drawing();
        self.texts.end_drawing();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.solids.len() + self.texts.len()
    }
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
/// over the surface at the design system's opacities. Stronger contrast moves them up a step, as
/// in the kit.
pub struct Inks {
    pub surface: Color,
    pub base: Color,
    pub text: Color,
    pub frame: Color,
    pub gold: Color,
    pub foam: Color,
    pub muted: Color,
    pub subtle: Color,
    pub hairline: Color,
    /// A field's fill, just off the surface.
    pub sunken: Color,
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
    pub fn new(config: &Config, look: Look) -> Inks {
        let b = &config.border;
        let surface = b.background;
        let text = b.label.color;
        let over = |usual: f32, strong: f32| mix(surface, text, if look.strong { strong } else { usual });
        Inks {
            surface,
            base: config.general.background_color,
            text,
            frame: b.color.active,
            gold: b.tint.gold,
            foam: b.tint.foam,
            // inkMuted and inkHairline are the text at 55 % and 25 %.
            muted: over(0.55, 0.85),
            subtle: over(0.65, 1.),
            hairline: over(0.25, 0.7),
            sunken: mix(surface, text, 0.015),
            // overlay and highlightHigh sit just above the surface.
            overlay: over(0.045, 0.17),
            line: over(0.27, 1.),
        }
    }
}

/// The solid parts of what every panel has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Chrome {
    Fill,
    /// The frame's outer (0) and inner (1) line, by side.
    Frame(u8, u8),
    Hairline,
    /// A keycap's box, by keycap and side.
    Keycap(u8, u8),
}

/// A piece of a line of key hints.
#[derive(Debug, Clone, Copy)]
pub enum Seg<'a> {
    Key(&'a str),
    Text(&'a str),
    Gap(i32),
}

fn seg_width(s: Seg) -> i32 {
    match s {
        Seg::Key(k) => text_width(k) + 8 + 2,
        Seg::Text(t) => text_width(t),
        Seg::Gap(g) => g,
    }
}

pub fn hints_width(segs: &[Seg]) -> i32 {
    segs.iter().map(|s| seg_width(*s)).sum()
}

/// The key hints that fit `room`, next to each other. Each comes with how soon it goes when they
/// don't all fit: the highest first, and the last one never.
pub fn hints_that_fit<'a>(mut hints: Vec<(u8, Vec<Seg<'a>>)>, room: i32) -> Vec<Seg<'a>> {
    loop {
        let each: Vec<&[Seg]> = hints.iter().map(|(_, segs)| &segs[..]).collect();
        let segs = each.join(&Seg::Gap(HINT_GAP));
        if hints.len() <= 1 || hints_width(&segs) <= room {
            return segs;
        }
        let last = (0..hints.len()).max_by_key(|i| hints[*i].0);
        hints.remove(last.unwrap_or(0));
    }
}

/// How wide a line of text is.
pub fn text_width(s: &str) -> i32 {
    label::layout(s, usize::MAX).map_or(0, |l| l.width as i32)
}

/// Where elements go: logical positions are relative to `origin`, at `scale`, faded by
/// `alpha`. Text and what goes with it are drawn in the size that `look` says; positions are
/// where things are on the screen, whatever the text size.
pub struct Pen<'a, P> {
    pub cache: &'a Cache<P>,
    pub output: String,
    pub origin: Point<i32, Logical>,
    pub scale: Scale<f64>,
    pub alpha: f32,
    pub look: Look,
}

impl<P: Copy + Eq + std::hash::Hash> Pen<'_, P> {
    pub fn zoom(&self) -> usize {
        self.scale.x.ceil().max(1.) as usize
    }

    /// How wide a line of text is drawn.
    pub fn width(&self, text: &str) -> i32 {
        self.look.px(text_width(text))
    }

    pub fn solid(&self, out: &mut Vec<HecateElement>, part: P, rect: Rectangle<i32, Logical>, color: Color) {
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
    pub fn ring(
        &self,
        out: &mut Vec<HecateElement>,
        part: impl Fn(u8) -> P,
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
    pub fn text(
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
            max_width: self.look.units(max_width.max(0)),
            fg: fg.to_hex(),
            bg: bg.unwrap_or(clear).to_hex(),
            zoom: (self.scale.x * self.look.scale).ceil().max(1.) as usize,
        };
        let max_width = key.max_width as usize;
        let zoom = key.zoom;
        let rasterize = || {
            let line = label::layout(text, max_width).or_else(|| {
                let ascii: String = text.chars().map(|c| if c.is_ascii() { c } else { '?' }).collect();
                label::layout(&ascii, max_width)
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
            let size = Size::from((w as i32, h as i32)).downscale(zoom as i32);
            Some((buffer, size, line.width as i32))
        };
        self.cache
            .texts
            .with(key, rasterize, |(buffer, size, width)| {
                let drawn = Size::from((self.look.px(size.w), self.look.px(size.h)));
                self.memory(out, renderer, buffer, loc, Some((*size, drawn)), "a label");
                self.look.px(*width)
            })
            .unwrap_or(0)
    }

    /// A buffer drawn at `loc`; `stretch` is its own size and the one to draw it in, and `what` it
    /// is is for the log.
    pub fn memory(
        &self,
        out: &mut Vec<HecateElement>,
        renderer: &mut GlesRenderer,
        buffer: &MemoryRenderBuffer,
        loc: Point<i32, Logical>,
        stretch: Option<(Size<i32, Logical>, Size<i32, Logical>)>,
        what: &str,
    ) {
        match MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            (loc - self.origin).to_physical_precise_round(self.scale),
            buffer,
            Some(self.alpha),
            // Without its own size, only the part as large as the new one would be drawn.
            stretch.map(|(own, _)| Rectangle::from_size(own.to_f64())),
            stretch.map(|(_, drawn)| drawn),
            Kind::Unspecified,
        ) {
            Ok(e) => out.push(HecateElement::Memory(e)),
            Err(err) => tracing::warn!("error importing {what}: {err:?}"),
        }
    }
}

impl<P: Copy + Eq + std::hash::Hash + From<Chrome>> Pen<'_, P> {
    /// A panel's foot: key hints on a hairline along the top of `area`.
    pub fn footer(
        &self,
        out: &mut Vec<HecateElement>,
        renderer: &mut GlesRenderer,
        inks: &Inks,
        segs: &[Seg],
        area: Rectangle<i32, Logical>,
    ) {
        let pad = label::NOTCH_PAD_X as i32;
        let at = |x: i32, y: i32| area.loc + Point::from((self.look.px(x), self.look.px(y)));
        let (mut x, row_y) = (10, 7);
        let mut caps = 0u8;
        for seg in segs {
            let w = seg_width(*seg);
            match *seg {
                Seg::Gap(_) => {}
                Seg::Text(s) => {
                    self.text(
                        out,
                        renderer,
                        s,
                        at(x - pad, row_y + 1),
                        i32::MAX,
                        inks.muted,
                        None,
                    );
                }
                Seg::Key(k) => {
                    let loc = at(x + 5 - pad, row_y + 1);
                    self.text(out, renderer, k, loc, i32::MAX, inks.subtle, None);
                    let rect = Rectangle::from_extremities(at(x, row_y), at(x + w, row_y + KEYCAP_H));
                    let part = |side| Chrome::Keycap(caps, side).into();
                    self.ring(out, part, rect, 1, inks.muted);
                    caps += 1;
                }
            }
            x += w;
        }
        let line = Rectangle::new(area.loc, (area.size.w, 1).into());
        self.solid(out, Chrome::Hairline.into(), line, inks.hairline);
    }

    /// A haiiro window: `label` in its notch, centred on the frame's inner edge, and the double
    /// frame on the surface. Goes under what is drawn in it, so it comes after.
    pub fn window(
        &self,
        out: &mut Vec<HecateElement>,
        renderer: &mut GlesRenderer,
        inks: &Inks,
        label: &str,
        rect: Rectangle<i32, Logical>,
    ) {
        let px = |length| self.look.px(length);
        let notch = Point::from((
            rect.loc.x + FRAME + px(NOTCH_OFFSET),
            rect.loc.y + FRAME - px(LINE_H) / 2,
        ));
        let room = rect.size.w - 2 * (FRAME + px(NOTCH_OFFSET + label::NOTCH_PAD_X as i32));
        self.text(out, renderer, label, notch, room, inks.text, Some(inks.surface));
        let inner = Rectangle::new(
            (rect.loc.x + 3, rect.loc.y + 3).into(),
            (rect.size.w - 6, rect.size.h - 6).into(),
        );
        self.ring(out, |s| Chrome::Frame(1, s).into(), inner, LINE, inks.frame);
        self.ring(out, |s| Chrome::Frame(0, s).into(), rect, LINE, inks.frame);
        self.solid(out, Chrome::Fill.into(), rect, inks.surface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_go_by_how_little_they_matter() {
        let words = |room| {
            let hints = ["one", "two", "three"].map(Seg::Text);
            let hints = [1, 2, 0].into_iter().zip(hints.map(|h| vec![h])).collect();
            let left = hints_that_fit(hints, room);
            left.iter()
                .filter_map(|s| match s {
                    Seg::Text(w) => Some(*w),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // Eleven letters and two gaps.
        let all = 11 * 8 + 2 * HINT_GAP;
        assert_eq!(words(all), ["one", "two", "three"]);
        assert_eq!(words(all - 1), ["one", "three"]);
        assert_eq!(words(60), ["three"]);
        assert_eq!(words(0), ["three"], "never none");
    }
}
