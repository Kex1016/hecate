//! PDFs written by hand, so a test says exactly what is in its file and nothing binary goes
//! into the repository.
#![allow(dead_code)]

use std::io::Write;

use hecate_lectern_engine::{Document, Error, Options, Source};

/// A file made of numbered objects: 1 is the catalog, 2 the page tree, 3 a font, the rest are
/// added.
#[derive(Clone)]
pub struct Pdf {
    objects: Vec<Vec<u8>>,
    pages: Vec<usize>,
    /// More entries for the catalog and the trailer.
    pub catalog: String,
    pub trailer: String,
}

pub const FONT: &str = "<< /Font << /F1 3 0 R >> >>";

impl Pdf {
    pub fn new() -> Pdf {
        let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";
        Pdf {
            objects: vec![vec![], vec![], font.into()],
            pages: vec![],
            catalog: String::new(),
            trailer: String::new(),
        }
    }

    /// Adds an object and gives its number.
    pub fn add(&mut self, object: impl Into<Vec<u8>>) -> usize {
        self.objects.push(object.into());
        self.objects.len()
    }

    /// The number the next object gets.
    pub fn next(&self) -> usize {
        self.objects.len() + 1
    }

    pub fn stream(&mut self, entries: &str, data: impl AsRef<[u8]>) -> usize {
        let data = data.as_ref();
        let mut object = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
        object.extend_from_slice(data);
        object.extend_from_slice(b"\nendstream");
        self.add(object)
    }

    /// Adds a page with its own entries, such as the size, and gives its object's number.
    pub fn page(&mut self, entries: &str, content: impl AsRef<[u8]>) -> usize {
        let content = self.stream("", content);
        let resources = if entries.contains("/Resources") {
            String::new()
        } else {
            format!("/Resources {FONT}")
        };
        let size = if entries.contains("/MediaBox") {
            ""
        } else {
            "/MediaBox [0 0 200 300]"
        };
        let page =
            format!("<< /Type /Page /Parent 2 0 R /Contents {content} 0 R {resources} {size} {entries} >>");
        let page = self.add(page);
        self.pages.push(page);
        page
    }

    /// A page with a line of text for each of `lines`, 12 points high, from the top.
    pub fn text_page(&mut self, entries: &str, lines: &[&str]) -> usize {
        let mut content = String::from("BT /F1 12 Tf 14 TL 20 270 Td\n");
        for line in lines {
            content += &format!("({line}) Tj T*\n");
        }
        self.page(entries, content + "ET")
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut objects = self.objects.clone();
        objects[0] = format!("<< /Type /Catalog /Pages 2 0 R {} >>", self.catalog).into();
        if objects[1].is_empty() {
            let kids: String = self.pages.iter().map(|p| format!("{p} 0 R ")).collect();
            objects[1] = format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", self.pages.len()).into();
        }
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut places = vec![];
        for (i, object) in objects.iter().enumerate() {
            places.push(out.len());
            writeln!(out, "{} 0 obj", i + 1).unwrap();
            out.extend_from_slice(object);
            out.extend_from_slice(b"\nendobj\n");
        }
        let start = out.len();
        writeln!(out, "xref\n0 {}\n0000000000 65535 f ", objects.len() + 1).unwrap();
        for place in places {
            writeln!(out, "{place:010} 00000 n ").unwrap();
        }
        let size = objects.len() + 1;
        write!(
            out,
            "trailer\n<< /Size {size} /Root 1 0 R {} >>\nstartxref\n{start}\n%%EOF\n",
            self.trailer
        )
        .unwrap();
        out
    }

    /// Replaces the page tree.
    pub fn page_tree(&mut self, tree: impl Into<Vec<u8>>) {
        self.objects[1] = tree.into();
    }

    pub fn open(&self) -> Document {
        open(&self.bytes(), options()).expect("open")
    }
}

/// The limits are the real ones, except that nothing in these tests may take long.
pub fn options() -> Options {
    // SAFETY: every test sets the same value, before the engine's threads read it.
    static HELPER: std::sync::Once = std::sync::Once::new();
    HELPER.call_once(|| unsafe {
        std::env::set_var(
            "HECATE_LECTERN_HELPER",
            env!("CARGO_BIN_EXE_hecate-lectern-helper"),
        );
    });
    Options::default()
}

pub fn open(bytes: &[u8], options: Options) -> Result<Document, Error> {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(bytes).unwrap();
    Document::open(Source::File(file), options).wait()
}
