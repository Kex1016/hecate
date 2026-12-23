//! edit FORM.pdf OUT.pdf: fill the first text field, highlight a word, save.
use pdfium_render::prelude::*;

fn main() -> Result<(), PdfiumError> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let lib = std::env::var("PDFIUM_LIB").unwrap();
    let pdfium = Pdfium::new(Pdfium::bind_to_library(format!("{lib}/libpdfium.so"))?);
    let doc = pdfium.load_pdf_from_file(&a[0], None)?;
    let mut page = doc.pages().get(0)?;
    for mut an in page.annotations().iter() {
        if let Some(t) = an.as_form_field_mut().and_then(|f| f.as_text_field_mut()) {
            t.set_value("Seance Lectern")?;
            println!("field {:?} now {:?}", t.name(), t.value());
            break;
        }
    }
    let hits: Vec<PdfRect> = {
        let text = page.text()?;
        let search = text.search("Taxpayer", &PdfSearchOptions::new())?;
        search.iter(PdfSearchDirection::SearchForward).flat_map(|s| s.iter().map(|x| x.bounds()).collect::<Vec<_>>()).collect()
    };
    println!("{} hits", hits.len());
    for r in hits {
        let mut h = page.annotations_mut().create_highlight_annotation()?;
        h.set_bounds(r)?;
        h.attachment_points_mut().create_attachment_point_at_end(PdfQuadPoints::from_rect(&r))?;
        h.set_stroke_color(PdfColor::new(255, 230, 0, 255))?;
    }
    doc.save_to_file(&a[1])
}
