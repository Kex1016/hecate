//! What the tests share: files to open, and how they are opened.
#![allow(dead_code, unused_imports)]

mod pdf;

use std::io::Write;

use hecate_lectern_engine::{Document, Error, Options, Source};

pub use pdf::{FONT, Pdf};

impl Pdf {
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
