use ::common::{Char, Doc, Image, Info};
use mupdf::pdf::PdfPage;
use mupdf::{Colorspace, Document, Matrix, Outline, TextPageFlags};

struct D(Document);

fn e(e: mupdf::Error) -> String {
    e.to_string()
}

fn count(o: &[Outline]) -> usize {
    o.iter().map(|o| 1 + count(&o.down)).sum()
}

impl Doc for D {
    fn pages(&self) -> usize {
        self.0.page_count().unwrap_or(0).max(0) as usize
    }
    fn render(&self, page: usize, scale: f32) -> Result<Image, String> {
        let page = self.0.load_page(page as i32).map_err(e)?;
        let px = page
            .to_pixmap(&Matrix::new_scale(scale, scale), &Colorspace::device_rgb(), false, true)
            .map_err(e)?;
        let (w, h, stride) = (px.width() as usize, px.height() as usize, px.stride() as usize);
        let rgb = px.samples().chunks(stride).flat_map(|r| &r[..w * 3]).copied().collect();
        Ok(Image { w, h, rgb })
    }
    fn text(&self, page: usize) -> Result<Vec<Char>, String> {
        let page = self.0.load_page(page as i32).map_err(e)?;
        let tp = page.to_text_page(TextPageFlags::empty()).map_err(e)?;
        let mut out = vec![];
        for block in tp.blocks() {
            for line in block.lines() {
                for c in line.chars() {
                    let q = c.quad();
                    let xs = [q.ul.x, q.ur.x, q.ll.x, q.lr.x];
                    let ys = [q.ul.y, q.ur.y, q.ll.y, q.lr.y];
                    let lo = |v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min) as f64;
                    let hi = |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max) as f64;
                    out.push(Char {
                        c: c.char().map(String::from).unwrap_or("\u{fffd}".into()),
                        b: [lo(xs), lo(ys), hi(xs), hi(ys)],
                    });
                }
                out.push(Char { c: "\n".into(), b: [0.0; 4] });
            }
        }
        Ok(out)
    }
    fn info(&self) -> Info {
        let mut links = 0;
        let mut fields = 0;
        for p in 0..self.pages() {
            if let Ok(page) = self.0.load_page(p as i32) {
                links += page.links().map(|l| l.count()).unwrap_or(0);
                if let Ok(p) = PdfPage::try_from(page) {
                    fields += p.widgets().count();
                }
            }
        }
        Info {
            outline: self.0.outlines().ok().map(|o| count(&o)),
            links: Some(links),
            fields: Some(fields),
        }
    }
}

/// Asian fonts are left out of the build (TOFU_CJK), so they come from the system.
struct Fonts;
impl mupdf::FontLoader for Fonts {
    fn load_cjk_font(&self, _: &str, o: mupdf::CjkFontOrdering, _: bool) -> Option<mupdf::Font> {
        use mupdf::CjkFontOrdering::*;
        let lang = match o {
            AdobeCns => "zh-tw",
            AdobeGb => "zh-cn",
            AdobeJapan => "ja",
            AdobeKorea => "ko",
        };
        let (path, index) = ::common::fc_match(&format!(":lang={lang}"))?;
        mupdf::Font::from_bytes_with_index("cjk", index as i32, &std::fs::read(path).ok()?).ok()
    }
}

fn main() {
    mupdf::set_font_loader(Fonts);
    ::common::run(|bytes, password, f| {
        let mut doc = Document::from_bytes(bytes, "application/pdf").map_err(e)?;
        if doc.needs_password().map_err(e)? && !doc.authenticate(password.unwrap_or("")).map_err(e)? {
            return Err("password".into());
        }
        doc.page_count().map_err(e)?;
        f(&D(doc));
        Ok(())
    });
}
