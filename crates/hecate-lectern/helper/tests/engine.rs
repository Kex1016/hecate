//! The engine and its helper on well-formed files: what they say has to match what is drawn.

mod common;

use std::io::Write;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use common::{Pdf, open, options};
use futures_core::Stream;
use hecate_lectern_engine::{
    Area, Dest, Document, Error, Form, Image, PageMatches, Priority, Rect, RenderRequest, Rotation,
    SearchOptions, Searched, Source, Target,
};
use zeroize::Zeroizing;

const SCALE: f32 = 4.0;

fn draw(doc: &Document, page: u32, rotation: Rotation) -> Image {
    let size = doc.sizes(page..page + 1).wait().unwrap()[0].pixels(SCALE, rotation);
    let request = RenderRequest {
        rotation,
        ..RenderRequest::new(page, size)
    };
    let image = doc.render(request, Priority::Now).wait().unwrap();
    assert!(
        image.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255),
        "the paper is opaque"
    );
    image
}

/// The box around everything that isn't white, in points.
fn ink(image: &Image) -> Rect {
    let mut out: Option<Rect> = None;
    for (i, p) in image.pixels.as_chunks::<4>().0.iter().enumerate() {
        if p[..3].iter().any(|c| *c < 128) {
            let (x, y) = ((i as u32 % image.width) as f32, (i as u32 / image.width) as f32);
            let dot = Rect::new(x / SCALE, y / SCALE, (x + 1.0) / SCALE, (y + 1.0) / SCALE);
            out = Some(out.map_or(dot, |o| o.union(&dot)));
        }
    }
    out.expect("nothing is drawn")
}

#[track_caller]
fn assert_near(a: Rect, b: Rect, within: f32) {
    let off = [
        a.left - b.left,
        a.top - b.top,
        a.right - b.right,
        a.bottom - b.bottom,
    ];
    assert!(
        off.iter().all(|d| d.abs() <= within),
        "{a:?} is not within {within} of {b:?}"
    );
}

#[test]
fn facts_sizes_and_labels() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["one"]);
    pdf.text_page("/MediaBox [0 0 100 50] /Rotate 90", &["two"]);
    pdf.text_page("/MediaBox [0 0 100 50] /UserUnit 1", &["three"]);
    let info = pdf.add("<< /Title (A title) /Author <FEFF00C40062> /CreationDate (D:20261223) >>");
    pdf.trailer = format!("/Info {info} 0 R");
    pdf.catalog = "/PageLabels << /Nums [0 << /S /r >> 2 << /S /D /St 7 /P (A-) >>] >>".into();
    let doc = pdf.open();
    let info = doc.info();
    assert_eq!((info.pages, info.version), (3, Some(17)));
    assert_eq!(info.title.as_deref(), Some("A title"));
    assert_eq!(info.author.as_deref(), Some("Äb"));
    assert_eq!(
        (info.created.as_deref(), &info.subject),
        (Some("D:20261223"), &None)
    );
    assert_eq!(
        (info.encrypted, info.may_print, info.may_copy),
        (false, true, true)
    );
    assert_eq!((info.form, info.signatures, info.scripts), (Form::None, 0, 0));
    let sizes = doc.sizes(0..99).wait().unwrap();
    let sizes: Vec<_> = sizes
        .iter()
        .map(|s| (s.width, s.height, s.label.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(
        sizes,
        [(200.0, 300.0, "i"), (50.0, 100.0, "ii"), (100.0, 50.0, "A-7")]
    );
    assert_eq!(doc.sizes(3..4).wait().unwrap(), []);
    assert_eq!(doc.text(3, Priority::Now).wait().unwrap_err(), Error::NoSuchPage);
}

/// The page is cut to a part that doesn't begin at the origin, and turned every way.
#[test]
fn positions_match_what_is_drawn() {
    for turn in [0, 90, 180, 270] {
        let mut pdf = Pdf::new();
        let space = "/MediaBox [-50 -50 400 400] /CropBox [30 40 230 340]";
        let content = "BT /F1 40 Tf 60 200 Td (HH) Tj ET";
        let page = pdf.next() + 1;
        let link = page + 1;
        let entries = format!("{space} /Rotate {turn} /Annots [{link} 0 R]");
        pdf.page(&entries, content);
        // a link right around the letters, leading back to their lower left corner
        pdf.add(format!(
            "<< /Type /Annot /Subtype /Link /Border [0 0 0] /Rect [60 200 117.8 228.7] /Dest [{page} 0 R /XYZ 60 200 2] >>"
        ));
        let doc = pdf.open();
        let ink = ink(&draw(&doc, 0, Rotation::None));
        let text = doc.text(0, Priority::Now).wait().unwrap();
        assert_eq!(text.text(0..text.len()), "HH");
        let marked = text.rects(0..2);
        assert_eq!(marked.len(), 1);
        // a selection is as high as the line, so only that it covers the ink
        let around = marked[0].union(&ink);
        assert_near(around, marked[0], 1.0);
        assert!(
            marked[0].width().max(marked[0].height()) < 62.0,
            "{turn}: {marked:?}"
        );
        let items = doc.items(0, Priority::Now).wait().unwrap();
        assert_near(items.links[0].rects[0], ink, 4.0);
        let Target::Page(dest) = items.links[0].target else {
            panic!("{:?}", items.links)
        };
        assert_eq!((dest.page, dest.zoom), (0, Some(2.0)));
        let place = doc.locate(dest).wait().unwrap();
        let corner = match turn {
            0 => (ink.left, ink.bottom),
            90 => (ink.left, ink.top),
            180 => (ink.right, ink.top),
            _ => (ink.right, ink.bottom),
        };
        let off = (place.x.unwrap() - corner.0, place.y.unwrap() - corner.1);
        assert!(
            off.0.abs() < 4.0 && off.1.abs() < 4.0,
            "{turn}: {place:?} is not at {corner:?}"
        );
        // the reader's own turning, on top of the page's
        let size = &doc.sizes(0..1).wait().unwrap()[0];
        let mut rotation = Rotation::None;
        for _ in 0..4 {
            let turned = self::ink(&draw(&doc, 0, rotation));
            assert_near(turned, rotation.rect(ink, size.width, size.height), 0.6);
            rotation = rotation.clockwise();
        }
    }
}

#[test]
fn a_part_of_a_page_is_the_same_as_the_whole() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["The quick brown fox", "jumps over", "the lazy dog"]);
    let doc = pdf.open();
    for rotation in [Rotation::None, Rotation::Quarter] {
        let whole = draw(&doc, 0, rotation);
        let area = Area {
            x: 70,
            y: 100,
            width: 333,
            height: 211,
        };
        let size = (whole.width, whole.height);
        let request = RenderRequest {
            page: 0,
            size,
            area: Some(area),
            rotation,
        };
        let part = doc.render(request, Priority::Now).wait().unwrap();
        assert_eq!((part.width, part.height), (333, 211));
        let mut worst = 0;
        for y in 0..area.height {
            for x in 0..area.width * 4 {
                let a = whole.pixels[(((y + area.y) * whole.width + area.x) * 4 + x) as usize];
                let b = part.pixels[(y * part.width * 4 + x) as usize];
                worst = worst.max(a.abs_diff(b));
            }
        }
        // tiles must not show a seam
        assert!(worst <= 2, "off by {worst}");
    }
    let too_large = RenderRequest::new(0, (50_000, 50_000));
    assert_eq!(
        doc.render(too_large, Priority::Now).wait().unwrap_err(),
        Error::TooLarge
    );
}

#[test]
fn colours_are_in_the_right_order() {
    let mut pdf = Pdf::new();
    pdf.page(
        "/MediaBox [0 0 10 10]",
        "1 0 0 rg 0 0 5 10 re f 0 0 1 rg 5 0 5 10 re f",
    );
    let image = draw(&pdf.open(), 0, Rotation::None);
    assert_eq!(image.pixels[..4], [255, 0, 0, 255]);
    assert_eq!(
        image.pixels[(image.width as usize - 1) * 4..][..4],
        [0, 0, 255, 255]
    );
}

#[test]
fn text_is_selected_by_words_and_lines() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["Hello wide world", "second line"]);
    let doc = pdf.open();
    let text = doc.text(0, Priority::Now).wait().unwrap();
    assert_eq!(text.text(0..text.len()), "Hello wide world\nsecond line");
    let wide = text.rects(6..10)[0];
    let at = text
        .char_at((wide.left + wide.right) / 2.0, (wide.top + wide.bottom) / 2.0)
        .unwrap();
    assert_eq!(text.text(text.word_at(at).unwrap()), "wide");
    assert_eq!(text.text(text.line_at(at).unwrap()), "Hello wide world");
    assert_eq!(text.rects(6..text.len()).len(), 2);
    // it is drawn where the text says
    assert_near(
        ink(&draw(&doc, 0, Rotation::None)),
        text.rects(0..text.len())
            .into_iter()
            .reduce(|a, b| a.union(&b))
            .unwrap(),
        5.0,
    );
}

#[test]
fn a_word_split_over_lines_is_one_word() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["a remark-", "able find and a", "well-known one"]);
    let doc = pdf.open();
    let text = doc.text(0, Priority::Now).wait().unwrap();
    let copied = text.text(0..text.len());
    assert!(copied.contains("remarkable find"), "{copied:?}");
    assert!(copied.contains("well-known"), "{copied:?}");
    let found = doc
        .search("REMARKABLE", SearchOptions::default(), 0)
        .next()
        .unwrap();
    assert_eq!(found.matches.len(), 1);
    // marked on both lines
    assert_eq!(text.rects(found.matches[0].range.clone()).len(), 2);
}

#[test]
fn the_contents_keep_their_levels() {
    let mut pdf = Pdf::new();
    let page = pdf.text_page("", &["one"]);
    let first = pdf.next();
    let (one, two, child) = (first + 1, first + 2, first + 3);
    pdf.add(format!("<< /First {one} 0 R /Last {two} 0 R /Count 3 >>"));
    pdf.add(format!(
        "<< /Title (One) /Parent {first} 0 R /Next {two} 0 R /First {child} 0 R /Last {child} 0 R /Count 1 /Dest [{page} 0 R /FitH 280] >>"
    ));
    pdf.add(format!(
        "<< /Title (Two) /Parent {first} 0 R /Prev {one} 0 R /A << /S /URI /URI (https://example.org/) >> >>"
    ));
    pdf.add(format!("<< /Title (Child) /Parent {one} 0 R >>"));
    pdf.catalog = format!("/Outlines {first} 0 R");
    let doc = pdf.open();
    let outline = doc.outline().wait().unwrap();
    let shape: Vec<_> = outline
        .iter()
        .map(|i| (i.title.as_str(), i.depth, i.open))
        .collect();
    assert_eq!(shape, [("One", 0, true), ("Child", 1, false), ("Two", 0, false)]);
    let Target::Page(dest) = outline[0].target else {
        panic!("{outline:?}")
    };
    assert_eq!(dest, Dest::from_file(0, None, Some(280.0), None));
    let place = doc.locate(dest).wait().unwrap();
    assert_eq!((place.x, place.y), (None, Some(20.0)));
    assert_eq!(outline[1].target, Target::Nowhere);
    assert_eq!(outline[2].target, Target::Web("https://example.org/".into()));
}

#[test]
fn links_that_leave_the_document() {
    let mut pdf = Pdf::new();
    let first = pdf.next() + 2;
    let annots: String = (first..first + 4).map(|i| format!("{i} 0 R ")).collect();
    pdf.text_page(
        &format!("/Annots [{annots}]"),
        &["see https://example.org/written now"],
    );
    let link = |action: &str, y: u32| {
        format!(
            "<< /Type /Annot /Subtype /Link /Rect [10 {y} 50 {}] /A << {action} >> >>",
            y + 10
        )
    };
    pdf.add(link("/S /URI /URI (https://example.org/linked)", 10));
    pdf.add(link("/S /Launch /F (/bin/sh)", 30));
    pdf.add(link("/S /JavaScript /JS (app.alert\\(1\\))", 50));
    pdf.add(link("/S /URI /URI (file:///etc/passwd)", 70));
    let doc = pdf.open();
    let links = doc.items(0, Priority::Now).wait().unwrap().links;
    let targets: Vec<_> = links.iter().map(|l| l.target.clone()).collect();
    let refused = |s: &str| Target::Refused(s.into());
    let expected = [
        Target::Web("https://example.org/linked".into()),
        refused("/bin/sh"),
        refused(""),
        refused("file:///etc/passwd"),
        Target::Web("https://example.org/written".into()),
    ];
    assert_eq!(targets, expected);
    let text = doc.text(0, Priority::Now).wait().unwrap();
    let words = text.rects(4..31)[0];
    assert_near(links[4].rects[0], words, 4.0);
}

#[test]
fn pictures_and_fonts_are_listed_even_inside_forms() {
    let mut pdf = Pdf::new();
    let picture = pdf.stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
        [0],
    );
    let form = pdf.stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [1 0 0 1 20 30] /Resources << /XObject << /P {picture} 0 R >> >>"
        ),
        "q 40 0 0 50 0 0 cm /P Do Q",
    );
    let entries = format!("/Resources << /Font << /F1 3 0 R >> /XObject << /X {form} 0 R >> >>");
    pdf.page(&entries, "/X Do");
    pdf.page("", "BT /F1 12 Tf 20 20 Td (x) Tj ET");
    let doc = pdf.open();
    let items = doc.items(0, Priority::Now).wait().unwrap();
    assert_near(items.images[0], Rect::new(20.0, 220.0, 60.0, 270.0), 0.1);
    assert_near(ink(&draw(&doc, 0, Rotation::None)), items.images[0], 0.5);
    assert_eq!(doc.items(1, Priority::Now).wait().unwrap().fonts, ["Helvetica"]);
}

#[test]
fn form_fields_are_drawn() {
    let mut pdf = Pdf::new();
    let look = pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 50 20]",
        "0 g 0 0 50 20 re f",
    );
    let field = pdf.next() + 2;
    pdf.page(&format!("/Annots [{field} 0 R]"), "");
    pdf.add(format!(
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /F 4 /Rect [20 20 70 40] /AP << /N {look} 0 R >> >>"
    ));
    pdf.catalog = format!("/AcroForm << /Fields [{field} 0 R] >>");
    let doc = pdf.open();
    assert_eq!(doc.info().form, Form::Fields);
    assert_near(
        ink(&draw(&doc, 0, Rotation::None)),
        Rect::new(20.0, 260.0, 70.0, 280.0),
        0.5,
    );
}

fn book(pages: usize) -> Pdf {
    let mut pdf = Pdf::new();
    for i in 0..pages {
        pdf.text_page(
            "",
            &[
                &format!("Page {i}"),
                if i % 3 == 0 { "Caf\\351 needle" } else { "hay" },
            ],
        );
    }
    pdf
}

#[test]
fn a_search_goes_through_every_page_once() {
    let mut pdf = book(12);
    pdf.page("", "0 0 10 10 re f");
    let doc = pdf.open();
    for _ in 0..2 {
        // the second time from the text that was kept
        let found: Vec<PageMatches> = doc.search("cafe NEEDLE", SearchOptions::default(), 5).collect();
        let pages: Vec<u32> = found.iter().map(|f| f.page).collect();
        assert_eq!(pages, [5, 6, 7, 8, 9, 10, 11, 12, 0, 1, 2, 3, 4]);
        for f in &found {
            assert_eq!(
                f.matches.len(),
                usize::from(f.page % 3 == 0 && f.page != 12),
                "{f:?}"
            );
            assert_eq!(
                f.searched,
                if f.page == 12 {
                    Searched::NoText
                } else {
                    Searched::Yes
                }
            );
        }
    }
    assert_eq!(doc.search("  ", SearchOptions::default(), 0).count(), 0);
}

/// Runs a future or stream on this thread.
struct Unpark(std::thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block<T>(mut poll: impl FnMut(&mut Context<'_>) -> Poll<T>) -> T {
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        if let Poll::Ready(value) = poll(&mut Context::from_waker(&waker)) {
            return value;
        }
        std::thread::park_timeout(until.saturating_duration_since(Instant::now()));
        assert!(Instant::now() < until, "never woken");
    }
}

#[test]
fn a_search_is_a_stream_too() {
    let doc = book(9).open();
    let mut search = doc.search("needle", SearchOptions::default(), 0);
    let mut pages = vec![];
    while let Some(found) = block(|cx| Pin::new(&mut search).poll_next(cx)) {
        pages.extend(found.matches.iter().map(|_| found.page));
    }
    assert_eq!(pages, [0, 3, 6]);
}

#[test]
fn a_dropped_search_leaves_the_document_alone() {
    let doc = book(300).open();
    let mut search = doc.search("needle", SearchOptions::default(), 0);
    search.next().unwrap();
    drop(search);
    assert_eq!(
        doc.text(299, Priority::Now).wait().unwrap().text(0..8),
        "Page 299"
    );
}

/// The same small shape so often that drawing it takes seconds.
fn slow_page() -> String {
    let shape = "0 0 m 200 300 l 200 0 l 0 300 l 100 0 l 0 150 l h f*\n";
    format!("/G gs 0.5 g\n{}", shape.repeat(30_000))
}

const SLOW: &str = "/Resources << /ExtGState << /G << /ca 0.01 /BM /Luminosity >> >> >> ";

#[test]
fn a_page_no_longer_wanted_stops_at_once() {
    // PDFium notices by itself when its objects are quick to draw; with blending they aren't
    for resources in [SLOW, ""] {
        let mut pdf = Pdf::new();
        pdf.page(resources, slow_page());
        pdf.text_page("", &["next"]);
        let mut options = options();
        options.limits.processes = 1;
        let doc = open(&pdf.bytes(), options).unwrap();
        // parsed once, so what follows is only the drawing
        doc.items(0, Priority::Now).wait().unwrap();
        // more often than a page may fail: a cancelled page is no failure
        for _ in 0..4 {
            let slow = doc.render(RenderRequest::new(0, (1600, 2400)), Priority::Now);
            std::thread::sleep(Duration::from_millis(100));
            let started = Instant::now();
            drop(slow);
            draw(&doc, 1, Rotation::None);
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "{:?}",
                started.elapsed()
            );
        }
    }
}

#[test]
fn thumbnails_do_not_keep_the_page_waiting() {
    let mut pdf = Pdf::new();
    pdf.page(SLOW, slow_page());
    pdf.text_page("", &["next"]);
    let doc = pdf.open();
    let slow = doc.render(RenderRequest::new(0, (1600, 2400)), Priority::Idle);
    std::thread::sleep(Duration::from_millis(300));
    let started = Instant::now();
    draw(&doc, 1, Rotation::None);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    drop(slow);
}

#[test]
fn a_document_opens_from_a_path_and_survives_its_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a page.pdf");
    let mut pdf = Pdf::new();
    pdf.text_page("", &["before"]);
    std::fs::write(&path, pdf.bytes()).unwrap();
    let doc = Document::open(Source::Path(path.clone()), options())
        .wait()
        .unwrap();
    let mut new = std::fs::File::create(dir.path().join("new.pdf")).unwrap();
    new.write_all(b"not a PDF").unwrap();
    std::fs::rename(dir.path().join("new.pdf"), &path).unwrap();
    assert_eq!(doc.text(0, Priority::Now).wait().unwrap().text(0..99), "before");
    assert_eq!(
        Document::open(Source::Path(path), options()).wait().unwrap_err(),
        Error::NotPdf
    );
}

/// Made with `qpdf --encrypt secret owner 256 --`, from a page that says "locked".
const LOCKED: &[u8] = include_bytes!("locked.pdf");

#[test]
fn a_locked_document_asks_for_its_password() {
    let try_with = |password: Option<&str>| {
        let mut options = options();
        options.password = password.map(|p| Zeroizing::new(p.into()));
        open(LOCKED, options)
    };
    assert_eq!(try_with(None).unwrap_err(), Error::Password { wrong: false });
    for wrong in ["Secret", "", "with\0zero", &"x".repeat(5000)] {
        assert_eq!(
            try_with(Some(wrong)).unwrap_err(),
            Error::Password { wrong: true },
            "{wrong:?}"
        );
    }
    let doc = try_with(Some("secret")).unwrap();
    assert!(doc.info().encrypted);
    assert_eq!(doc.text(0, Priority::Idle).wait().unwrap().text(0..99), "locked");
}
