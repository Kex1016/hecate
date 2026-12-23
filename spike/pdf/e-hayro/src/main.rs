use ::common::{Char, Doc, Image, Info};
use std::sync::Arc;

use hayro::hayro_interpret::font::{FontQuery, Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::{BfString, CidFamily};
use hayro::hayro_interpret::hayro_syntax::Pdf;
use hayro::hayro_interpret::hayro_syntax::object::{Array, Dict, Name};
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, ImageDrawProps, InterpreterSettings,
    SoftMask, TransformExt, interpret_page,
};
use hayro::kurbo::{Affine, BezPath, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

struct D<'a> {
    pdf: &'a Pdf,
    cache: RenderCache<'a>,
    settings: InterpreterSettings,
}

/// Collects glyphs with their text; everything else is dropped.
#[derive(Default)]
struct TextDevice {
    out: Vec<Char>,
}

impl<'a> Device<'a> for TextDevice {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {}
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for g in run.glyphs() {
            let text = match g.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s.to_string(),
                None => "\u{fffd}".into(),
            };
            let adv = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(t) => t.advance_width(),
            }
            .unwrap_or(500.0) as f64;
            let b = (props.transform * g.transform())
                .transform_rect_bbox(Rect::new(0.0, -200.0, adv, 800.0));
            self.out.push(Char { c: text, b: [b.x0, b.y0, b.x1, b.y1] });
        }
    }
    fn draw_image(&mut self, _: hayro::hayro_interpret::Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

impl Doc for D<'_> {
    fn pages(&self) -> usize {
        self.pdf.pages().len()
    }
    fn render(&self, page: usize, scale: f32) -> Result<Image, String> {
        let page = &self.pdf.pages()[page];
        let px = render(
            page,
            &self.cache,
            &self.settings,
            &RenderSettings::default(),
            &PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE },
        );
        let rgb = px.data().iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        Ok(Image { w: px.width() as usize, h: px.height() as usize, rgb })
    }
    fn text(&self, page: usize) -> Result<Vec<Char>, String> {
        let page = &self.pdf.pages()[page];
        let (w, h) = page.render_dimensions();
        let cache = hayro::hayro_interpret::InterpreterCache::new();
        let t: Affine = page.initial_transform(true).to_kurbo();
        let mut ctx = Context::new(
            t,
            Rect::new(0.0, 0.0, w as f64, h as f64),
            &cache,
            page.xref(),
            self.settings.clone(),
        );
        let mut dev = TextDevice::default();
        interpret_page(page, &mut ctx, &mut dev);
        Ok(lines(dev.out))
    }
    fn info(&self) -> Info {
        // Nothing ready-made: outline, links and fields are read from the raw objects.
        let xref = self.pdf.xref();
        let root: Option<Dict<'_>> = xref.get(xref.root_id());
        let mut links = 0;
        let mut fields = 0;
        for p in self.pdf.pages().iter() {
            if let Some(a) = p.raw().get::<Array<'_>>("Annots") {
                for d in a.iter::<Dict<'_>>() {
                    match d.get::<Name<'_>>("Subtype").as_deref() {
                        Some(b"Link") => links += 1,
                        Some(b"Widget") => fields += 1,
                        _ => {}
                    }
                }
            }
        }
        let mut outline = 0;
        let mut stack: Vec<Dict<'_>> = root
            .and_then(|r| r.get::<Dict<'_>>("Outlines"))
            .and_then(|o| o.get::<Dict<'_>>("First"))
            .into_iter()
            .collect();
        while let Some(d) = stack.pop() {
            outline += 1;
            if outline > 20_000 {
                break;
            }
            stack.extend(d.get::<Dict<'_>>("Next"));
            stack.extend(d.get::<Dict<'_>>("First"));
        }
        Info { outline: Some(outline), links: Some(links), fields: Some(fields) }
    }
}

/// The least a viewer needs before search and copy work: breaks and spaces from the gaps between
/// glyphs, in the order the file draws them. No columns, no right-to-left order, no hyphens.
fn lines(glyphs: Vec<Char>) -> Vec<Char> {
    let mut out: Vec<Char> = Vec::with_capacity(glyphs.len() * 5 / 4);
    let mut last: Option<[f64; 4]> = None;
    for g in glyphs {
        if let Some(l) = last {
            let size = (l[3] - l[1]).max(1.0);
            if (g.b[3] - l[3]).abs() > size * 0.5 {
                out.push(Char { c: "\n".into(), b: [0.0; 4] });
            } else if g.b[0] - l[2] > size * 0.15 && g.c != " " && out.last().is_some_and(|c| c.c != " ") {
                out.push(Char { c: " ".into(), b: [l[2], l[1], g.b[0], l[3]] });
            }
        }
        last = Some(g.b);
        out.push(g);
    }
    out
}

/// hayro's own 14 fonts for Latin text, the system's for everything else.
fn settings() -> InterpreterSettings {
    let default = InterpreterSettings::default();
    let own = default.font_resolver.clone();
    InterpreterSettings {
        font_resolver: Arc::new(move |q| {
            if let FontQuery::Fallback(f) = q {
                let lang = match f.character_collection.as_ref().map(|c| &c.family) {
                    Some(CidFamily::AdobeJapan1) => Some("ja"),
                    Some(CidFamily::AdobeGB1) => Some("zh-cn"),
                    Some(CidFamily::AdobeCNS1) => Some("zh-tw"),
                    Some(CidFamily::AdobeKorea1) => Some("ko"),
                    _ => None,
                };
                if let Some(lang) = lang
                    && let Some((path, index)) = common::fc_match(&format!(":lang={lang}"))
                    && let Ok(data) = std::fs::read(path)
                {
                    return Some((Arc::new(data), index));
                }
            }
            own(q)
        }),
        ..default
    }
}

fn main() {
    ::common::run(|bytes, password, f| {
        let pdf = Pdf::new_with_password(bytes.to_vec(), password.unwrap_or(""))
            .map_err(|e| format!("{e:?}"))?;
        f(&D { pdf: &pdf, cache: RenderCache::new(), settings: settings() });
        Ok(())
    });
}
