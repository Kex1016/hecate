//! Bindings from the headers of the PDFium that gets linked, so the two can't disagree. The
//! compiler finds both through the environment (nix/common.nix and the dev shell).

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/pdfium.h");
    println!("cargo:rustc-link-lib=dylib=pdfium");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    bindgen::Builder::default()
        .header("src/pdfium.h")
        .allowlist_function("(FPDF|FORM_).*")
        .allowlist_var("(FPDF|FORMTYPE|PDFACTION|PDFDEST).*")
        .allowlist_type("(FPDF|FS_|IFSDK).*")
        .derive_default(true)
        .layout_tests(false)
        .generate_comments(false)
        .generate()
        .expect("bindings from PDFium's headers (is pdfium in the build inputs?)")
        .write_to_file(out.join("pdfium.rs"))
        .expect("write the bindings");
}
