//! Files made to hurt. Whatever they do, every request ends in time, the document's other pages
//! stay readable, and nothing reaches the program that opened them.

mod common;

use std::time::{Duration, Instant};

use common::{Pdf, open, options};
use hecate_lectern_engine::{
    Document, Error, MAX_CHARS, MAX_PAGES, MAX_SIDE, Options, Priority, RenderRequest, SearchOptions,
    Searched, Stop, Target,
};

/// Reads a page in every way. Each has to end well before the limit; how is up to the file.
fn read(doc: &Document, page: u32) -> Vec<Error> {
    let started = Instant::now();
    let results = [
        doc.render(RenderRequest::new(page, (200, 300)), Priority::Now)
            .wait()
            .err(),
        doc.text(page, Priority::Now).wait().err(),
        doc.items(page, Priority::Now).wait().err(),
        doc.outline().wait().err(),
    ];
    assert!(
        started.elapsed() < Duration::from_secs(45),
        "{:?}",
        started.elapsed()
    );
    results.into_iter().flatten().collect()
}

/// Short limits, for files that are meant to run into them.
fn short() -> Options {
    let mut options = options();
    options.limits.page = Duration::from_secs(1);
    options
}

/// `page` may do anything, but page `good` is still there afterwards.
#[track_caller]
fn survives(doc: &Document, page: u32, good: u32) {
    read(doc, page);
    assert_eq!(read(doc, good), []);
    assert_eq!(doc.text(good, Priority::Now).wait().unwrap().text(0..99), "good");
}

#[test]
fn what_is_not_a_pdf() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["good"]);
    let whole = pdf.bytes();
    let mut files = vec![
        vec![],
        b"%PDF-1.7".to_vec(),
        vec![0; 5000],
        b"\xff\xd8\xff\xe0 picture".to_vec(),
    ];
    files.extend((1..12).map(|n| whole[..whole.len() * n / 12].to_vec()));
    for file in files {
        match open(&file, options()) {
            Ok(doc) => drop(read(&doc, 0)),
            Err(e) => assert_eq!(e, Error::NotPdf),
        }
    }
    // these two can be repaired: the table of objects is wrong, but the objects are all there
    let mut garbage = b"garbage before\n".to_vec();
    garbage.extend(&whole);
    let end = whole.len() - "startxref 000 %%EOF".len();
    for file in [&garbage[..], &whole[..end]] {
        assert_eq!(read(&open(file, options()).unwrap(), 0), []);
    }
}

#[test]
fn impossible_page_sizes() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["good"]);
    let boxes = [
        "0 0 1e30 1e30",
        "0 0 0 0",
        "5 5 -5 -5",
        "0 0 99999999999999 1",
        "a b c d",
        "0 0 1",
        "-1e9 0 0 0.0001",
    ];
    for b in boxes {
        pdf.text_page(&format!("/MediaBox [{b}] /Rotate 45 /UserUnit 1e9"), &["odd"]);
    }
    let doc = pdf.open();
    for (page, size) in doc.sizes(0..99).wait().unwrap().iter().enumerate() {
        for side in [size.width, size.height] {
            assert!((1.0..=MAX_SIDE).contains(&side), "page {page}: {size:?}");
        }
        survives(&doc, page as u32, 0);
    }
}

#[test]
fn page_trees_that_lie() {
    let mut pdf = Pdf::new();
    let page = pdf.text_page("", &["good"]);
    let trees = [
        format!("<< /Type /Pages /Kids [{page} 0 R] /Count 2147483647 >>"),
        format!("<< /Type /Pages /Kids [{page} 0 R] /Count -5 >>"),
        format!("<< /Type /Pages /Kids [{page} 0 R 2 0 R 2 0 R] /Count 3 >>"),
        "<< /Type /Pages /Kids [2 0 R 2 0 R] /Count 1000000 >>".into(),
        "<< /Type /Pages /Kids [99 0 R 1 0 R 3 0 R] /Count 3 >>".into(),
    ];
    for tree in trees {
        let mut pdf = pdf.clone();
        pdf.page_tree(tree.clone());
        match open(&pdf.bytes(), options()) {
            Ok(doc) => {
                let pages = doc.page_count();
                assert!((1..=MAX_PAGES).contains(&pages), "{tree}: {pages}");
                for page in [0, 1, pages - 1] {
                    read(&doc, page);
                }
                let sizes = doc.sizes(0..pages).wait().unwrap();
                assert_eq!(sizes.len(), pages.min(1024) as usize);
            }
            Err(e) => assert_eq!(e, Error::NotPdf, "{tree}"),
        }
    }
}

#[test]
fn contents_that_lead_back_into_themselves() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["good"]);
    let root = pdf.next();
    let (a, b) = (root + 1, root + 2);
    pdf.add(format!("<< /First {a} 0 R /Last {b} 0 R >>"));
    pdf.add(format!(
        "<< /Title (A) /Next {b} 0 R /First {a} 0 R /Dest [9999 /Fit] >>"
    ));
    pdf.add(format!(
        "<< /Title (B) /Next {a} 0 R /First {root} 0 R /A << /S /GoTo /D (nowhere) >> >>"
    ));
    pdf.catalog = format!("/Outlines {root} 0 R");
    let doc = pdf.open();
    let outline = doc.outline().wait().unwrap();
    assert!((2..=4).contains(&outline.len()), "{outline:?}");
    assert!(outline.iter().all(|i| i.target == Target::Nowhere), "{outline:?}");
    survives(&doc, 0, 0);
}

#[test]
fn endless_contents() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["good"]);
    let root = pdf.next();
    let count = 60_000;
    pdf.add(format!(
        "<< /First {} 0 R /Last {} 0 R >>",
        root + 1,
        root + count
    ));
    for i in 1..=count {
        // every one a level below the one before
        pdf.add(format!(
            "<< /Title (Line {i}) /First {} 0 R /Next {} 0 R >>",
            root + i + 1,
            root + i + 1
        ));
    }
    pdf.catalog = format!("/Outlines {root} 0 R");
    let doc = pdf.open();
    let outline = doc.outline().wait().unwrap();
    assert_eq!(outline.len(), 20_000);
    assert!(outline.iter().all(|i| i.depth < 64));
}

#[test]
fn nesting_without_end() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["good"]);
    // forms that draw themselves, and each other twice
    let me = pdf.next();
    let form = |name: usize| {
        format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 200 300] /Resources << /XObject << /X {name} 0 R >> >>"
        )
    };
    pdf.stream(&form(me), "/X Do /X Do");
    pdf.page(&format!("/Resources << /XObject << /X {me} 0 R >> >>"), "/X Do");
    let first = pdf.next();
    for i in 0..60 {
        pdf.stream(&form(first + i + 1), "/X Do /X Do");
    }
    pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 200 300]",
        "0 0 10 10 re f",
    );
    pdf.page(
        &format!("/Resources << /XObject << /X {first} 0 R >> >>"),
        "/X Do",
    );
    pdf.page("", "q ".repeat(200_000));
    pdf.page("", "[".repeat(200_000));
    pdf.page("", "<<".repeat(200_000));
    pdf.page(&format!("/Annots {}", "[".repeat(100_000)), "");
    let doc = open(&pdf.bytes(), short()).unwrap();
    for page in 1..doc.page_count() {
        survives(&doc, page, 0);
    }
}

#[test]
fn pictures_that_claim_to_be_enormous() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["good"]);
    let picture = |width: u64, height: u64, rest: &str| {
        format!("/Type /XObject /Subtype /Image /Width {width} /Height {height} {rest}")
    };
    // 128 zeros for every two bytes
    let zeros = [129, 0].repeat(3_000_000);
    let gray = "/ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /RunLengthDecode";
    let pictures = [
        (picture(20_000, 19_200, gray), &zeros[..]),
        (picture(100_000, 100_000, gray), &zeros[..100]),
        (picture(2_147_483_647, 2_147_483_647, gray), &zeros[..100]),
        (
            picture(
                60_000,
                60_000,
                "/ImageMask true /BitsPerComponent 1 /Filter /CCITTFaxDecode",
            ),
            &zeros[..100],
        ),
        (
            picture(
                65_000,
                65_000,
                "/ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /JPXDecode",
            ),
            b"\xff\x4f\xff\x51",
        ),
        (picture(0, 0, gray), &[]),
    ];
    for (entries, data) in pictures {
        let picture = pdf.stream(&entries, data);
        let entries = format!("/Resources << /XObject << /P {picture} 0 R >> >>");
        pdf.page(&entries, "q 200 0 0 300 0 0 cm /P Do Q");
    }
    let doc = open(&pdf.bytes(), short()).unwrap();
    for page in 1..doc.page_count() {
        survives(&doc, page, 0);
    }
}

#[test]
fn a_page_that_needs_too_much_memory_fails_alone() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["good"]);
    let zeros = [129, 0].repeat(3_000_000);
    let entries = "/Type /XObject /Subtype /Image /Width 20000 /Height 19200 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let picture = pdf.stream(&format!("{entries} /Filter /RunLengthDecode"), zeros);
    pdf.page(
        &format!("/Resources << /XObject << /P {picture} 0 R >> >>"),
        "q 200 0 0 300 0 0 cm /P Do Q",
    );
    let mut options = options();
    options.limits.memory = 256 << 20;
    let doc = open(&pdf.bytes(), options).unwrap();
    survives(&doc, 1, 0);
}

#[test]
fn a_page_with_endless_text_is_read_to_a_point() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["good"]);
    let line = "(needle needle needle needle needle needle needle) Tj T*\n";
    pdf.page("", format!("BT /F1 1 Tf 1 TL 0 300 Td {} ET", line.repeat(6000)));
    let doc = pdf.open();
    let text = doc.text(1, Priority::Now).wait().unwrap();
    assert!(text.is_cut());
    assert!(text.len() <= MAX_CHARS && text.len() > MAX_CHARS / 2);
    let found = doc.search("needle", SearchOptions::default(), 1).next().unwrap();
    assert_eq!((found.searched, found.matches.len()), (Searched::Partly, 10_000));
    survives(&doc, 1, 0);
}

#[test]
fn a_page_that_takes_forever_is_given_up() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["good"]);
    let shape = "0 0 m 200 300 l 200 0 l 0 300 l 100 0 l 0 150 l h f*\n";
    let blend = "/Resources << /ExtGState << /G << /ca 0.5 /BM /Luminosity >> >> >>";
    pdf.page(blend, format!("/G gs 0.5 g\n{}", shape.repeat(50_000)));
    let doc = open(&pdf.bytes(), short()).unwrap();
    let slow = || {
        doc.render(RenderRequest::new(1, (2000, 3000)), Priority::Now)
            .wait()
            .unwrap_err()
    };
    for _ in 0..2 {
        assert_eq!(slow(), Error::Stopped(Stop::TooSlow));
        assert_eq!(read(&doc, 0), []);
    }
    // by now it is known
    let started = Instant::now();
    assert_eq!(slow(), Error::Stopped(Stop::TooSlow));
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(read(&doc, 0), []);
}

/// Bytes changed at random, in files that use every part of the engine. The same ones each
/// time; `examples/check-set.rs --damage` does it with real files and as often as you like.
#[test]
fn damaged_files() {
    let mut pdf = Pdf::new();
    let page = pdf.next() + 1;
    let link = page + 1;
    pdf.text_page(
        &format!("/Rotate 90 /Annots [{link} 0 R]"),
        &["good words https://example.org/"],
    );
    pdf.add(format!(
        "<< /Type /Annot /Subtype /Link /Rect [9 9 90 90] /Dest [{page} 0 R /XYZ 1 2 3] >>"
    ));
    let root = pdf.add(format!("<< /First {} 0 R >>", link + 2));
    pdf.add(format!(
        "<< /Title (Line) /Dest [{page} 0 R /FitH 10] /Next {} 0 R >>",
        link + 2
    ));
    pdf.catalog = format!("/Outlines {root} 0 R /PageLabels << /Nums [0 << /S /r >>] >>");
    let whole = pdf.bytes();
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 16) as usize % below
    };
    let mut opened = 0;
    for round in 0..150 {
        let mut file = whole.clone();
        for _ in 0..1 + random(8) {
            let at = random(file.len());
            file[at] = if round % 2 == 0 {
                b"0123456789[]<>()/ "[random(18)]
            } else {
                random(256) as u8
            };
        }
        match open(&file, short()) {
            Ok(doc) => {
                read(&doc, 0);
                opened += 1;
            }
            Err(Error::Helper(e)) => panic!("{e}"),
            Err(_) => {}
        }
    }
    assert!(opened > 50, "{opened}");
}
