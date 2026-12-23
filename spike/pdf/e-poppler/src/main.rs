use cairo::{Context, Format, ImageSurface};
use ::common::{Char, Doc, Image, Info};
use glib::translate::ToGlibPtr;
use poppler::{Document, ffi};

struct D(Document);

impl Doc for D {
    fn pages(&self) -> usize {
        self.0.n_pages().max(0) as usize
    }
    fn render(&self, page: usize, scale: f32) -> Result<Image, String> {
        let page = self.0.page(page as i32).ok_or("no page")?;
        let (w, h) = page.size();
        let (w, h) = ((w * scale as f64).round() as i32, (h * scale as f64).round() as i32);
        let mut surface = ImageSurface::create(Format::Rgb24, w, h).map_err(|e| e.to_string())?;
        {
            let cr = Context::new(&surface).map_err(|e| e.to_string())?;
            cr.set_source_rgb(1.0, 1.0, 1.0);
            let _ = cr.paint();
            cr.scale(scale as f64, scale as f64);
            page.render(&cr);
        }
        let stride = surface.stride() as usize;
        let data = surface.data().map_err(|e| e.to_string())?;
        let rgb = data
            .chunks(stride)
            .flat_map(|r| r[..w as usize * 4].chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]))
            .collect();
        Ok(Image { w: w as usize, h: h as usize, rgb })
    }
    fn text(&self, page: usize) -> Result<Vec<Char>, String> {
        let page = self.0.page(page as i32).ok_or("no page")?;
        let text = page.text().unwrap_or_default();
        let mut rects = std::ptr::null_mut();
        let mut n = 0;
        // The Rust bindings leave the per-character boxes out, so this goes to the C function.
        let boxes: Vec<[f64; 4]> = unsafe {
            let raw: *mut ffi::PopplerPage = page.to_glib_none().0;
            if ffi::poppler_page_get_text_layout(raw, &mut rects, &mut n) == 0 {
                vec![]
            } else {
                let s = std::slice::from_raw_parts(rects, n as usize);
                let v = s.iter().map(|r| [r.x1, r.y1, r.x2, r.y2]).collect();
                glib::ffi::g_free(rects.cast());
                v
            }
        };
        // Right-to-left runs come wrapped in direction marks that have no box.
        let marks = |c: &char| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}');
        let text: String = if boxes.len() == text.chars().count() {
            text.into()
        } else {
            text.chars().filter(marks).collect()
        };
        if std::env::var_os("SHOW_COUNTS").is_some() {
            eprintln!("{} characters, {} boxes", text.chars().count(), boxes.len());
        }
        Ok(text
            .chars()
            .enumerate()
            .map(|(i, c)| Char { c: c.into(), b: boxes.get(i).copied().unwrap_or([0.0; 4]) })
            .collect())
    }
    fn info(&self) -> Info {
        let mut links = 0;
        let mut fields = 0;
        for p in 0..self.pages() {
            if let Some(p) = self.0.page(p as i32) {
                links += p.link_mapping().len();
                fields += p.form_field_mapping().len();
            }
        }
        // The outline iterator is not in the Rust bindings either.
        let outline = unsafe {
            unsafe fn walk(it: *mut ffi::PopplerIndexIter, left: &mut usize) {
                if it.is_null() {
                    return;
                }
                unsafe {
                    loop {
                        if *left == 0 {
                            break;
                        }
                        *left -= 1;
                        let child = ffi::poppler_index_iter_get_child(it);
                        walk(child, left);
                        if !child.is_null() {
                            ffi::poppler_index_iter_free(child);
                        }
                        if ffi::poppler_index_iter_next(it) == 0 {
                            break;
                        }
                    }
                }
            }
            let raw: *mut ffi::PopplerDocument = self.0.to_glib_none().0;
            let it = ffi::poppler_index_iter_new(raw);
            let mut left = 20_000;
            walk(it, &mut left);
            if !it.is_null() {
                ffi::poppler_index_iter_free(it);
            }
            20_000 - left
        };
        Info { outline: Some(outline), links: Some(links), fields: Some(fields) }
    }
}

fn main() {
    ::common::run(|bytes, password, f| {
        let doc = Document::from_data(bytes, password)
            .map_err(|e| e.to_string())?;
        f(&D(doc));
        Ok(())
    });
}
