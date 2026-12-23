use ::common::{Char, Doc, Image, Info};
use pdfium_render::prelude::*;

struct D<'a>(PdfDocument<'a>);

fn e(e: PdfiumError) -> String {
    format!("{e:?}")
}

impl Doc for D<'_> {
    fn pages(&self) -> usize {
        self.0.pages().len() as usize
    }
    fn render(&self, page: usize, scale: f32) -> Result<Image, String> {
        let page = self.0.pages().get(page as _).map_err(e)?;
        let cfg = PdfRenderConfig::new()
            .scale_page_by_factor(scale)
            .render_annotations(true)
            .render_form_data(true);
        let bmp = page.render_with_config(&cfg).map_err(e)?;
        let (w, h) = (bmp.width() as usize, bmp.height() as usize);
        let rgba = bmp.as_rgba_bytes();
        let rgb = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        Ok(Image { w, h, rgb })
    }
    fn text(&self, page: usize) -> Result<Vec<Char>, String> {
        let page = self.0.pages().get(page as _).map_err(e)?;
        let height = page.height().value as f64;
        let text = page.text().map_err(e)?;
        Ok(text
            .chars()
            .iter()
            .map(|c| {
                let b = c.loose_bounds().map(|r| {
                    [
                        r.left().value as f64,
                        height - r.top().value as f64,
                        r.right().value as f64,
                        height - r.bottom().value as f64,
                    ]
                });
                Char {
                    c: c.unicode_char().map(String::from).unwrap_or("\u{fffd}".into()),
                    b: b.unwrap_or([0.0; 4]),
                }
            })
            .collect())
    }
    fn info(&self) -> Info {
        let mut links = 0;
        let mut fields = 0;
        for p in self.0.pages().iter() {
            links += p.links().iter().count();
            fields += p.annotations().iter().filter(|a| a.as_form_field().is_some()).count();
        }
        Info {
            outline: Some(self.0.bookmarks().iter().count()),
            links: Some(links),
            fields: Some(fields),
        }
    }
}

fn main() {
    let lib = std::env::var("PDFIUM_LIB").expect("PDFIUM_LIB");
    let pdfium =
        Pdfium::new(Pdfium::bind_to_library(format!("{lib}/libpdfium.so")).expect("libpdfium"));
    ::common::run(|bytes, password, f| {
        let doc = pdfium.load_pdf_from_byte_slice(bytes, password).map_err(e)?;
        f(&D(doc));
        Ok(())
    });
}
