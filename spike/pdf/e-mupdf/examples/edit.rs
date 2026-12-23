//! edit FORM.pdf OUT.pdf: fill the first text field, highlight a word, save. edit BOOK.epub: lay it out.
use mupdf::pdf::{PdfDocument, PdfPage};
use mupdf::{Colorspace, Document, Matrix, TextPageFlags};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let t = std::time::Instant::now();
    if a[0].ends_with(".epub") {
        let mut doc = Document::open(a[0].as_str())?;
        doc.layout(480.0, 720.0, 12.0)?;
        let n = doc.page_count()?;
        println!("{n} pages, laid out in {:?}, {} chapters", t.elapsed(), doc.outlines()?.len());
        let page = doc.load_page(40)?;
        let px = page.to_pixmap(&Matrix::new_scale(1.0, 1.0), &Colorspace::device_rgb(), false, true)?;
        px.save_as(&a[1], mupdf::ImageFormat::PNG)?;
        println!("{:?}", &page.to_text_page(TextPageFlags::empty())?.to_text()?.chars().take(120).collect::<String>());
        return Ok(());
    }
    let mut doc = PdfDocument::open(a[0].as_str())?;
    let mut page = PdfPage::try_from(doc.load_page(0)?)?;
    let quads: Vec<_> = page.search("Taxpayer", 8)?.iter().cloned().collect();
    let mut w = page.widgets().find(|w| matches!(w.r#type(), Ok(mupdf::pdf::WidgetType::Text))).ok_or("no text field")?;
    println!("field {:?}, accepted {}", w.name()?, w.set_value(&mut doc, "Seance Lectern", true)?);
    w.update()?;
    println!("{} hits", quads.len());
    page.add_highlight_annotation(quads)?;
    page.update()?;
    doc.save(&a[1])?;
    Ok(())
}
