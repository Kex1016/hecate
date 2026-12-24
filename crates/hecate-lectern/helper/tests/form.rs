//! Filling in a form, and copies with what was filled in and with highlights in them.

mod common;

use std::fs::File;
use std::io::Read;

use common::{Pdf, open, options};
use hecate_lectern_engine::{
    Document, Error, Field, FieldKind, Fill, Form, Highlight, Image, Options, Priority, Rect, RenderRequest,
    Source,
};
use zeroize::Zeroizing;

/// Two pages: one with a field of each kind, one with a second place for "name".
fn form(more: &str) -> Pdf {
    let mut pdf = Pdf::new();
    let first = pdf.next();
    // the content, then the page, then the fields
    let field = |i: usize| first + 2 + i;
    let annots: String = (0..11).map(|i| format!("{} 0 R ", field(i))).collect();
    pdf.text_page(&format!("/Annots [{annots}]"), &["A form"]);
    let page = first + 1;
    let da = "/DA (/F1 10 Tf 0 g) /F 4";
    let widget = |rect: &str| format!("/Type /Annot /Subtype /Widget /P {page} 0 R /Rect [{rect}] {da}");
    let name = field(11);
    pdf.add(format!("<< {} /Parent {name} 0 R >>", widget("20 230 120 245")));
    pdf.add(format!(
        "<< {} /FT /Tx /T (address) /TU (Where you live) /Ff 4096 /V (Mill Lane) >>",
        widget("20 180 120 220")
    ));
    pdf.add(format!(
        "<< {} /FT /Tx /T (code) /MaxLen 4 /Ff 2 >>",
        widget("20 160 60 172")
    ));
    let box_ = |on: &str| {
        format!(
            "/AP << /N << /{on} {} 0 R /Off {} 0 R >> >>",
            field(13),
            field(14)
        )
    };
    pdf.add(format!(
        "<< {} /FT /Btn /T (tea) /V /Off /AS /Off {} >>",
        widget("20 140 30 150"),
        box_("Yes")
    ));
    let size = field(12);
    for (i, on) in ["small", "large"].into_iter().enumerate() {
        let x = 20 + 20 * i;
        pdf.add(format!(
            "<< {} /Parent {size} 0 R /AS /Off {} >>",
            widget(&format!("{x} 120 {} 130", x + 10)),
            box_(on)
        ));
    }
    pdf.add(format!(
        "<< {} /FT /Ch /T (land) /Ff 131072 /Opt [(Norway) (Sweden) (Finland)] >>",
        widget("20 100 120 112")
    ));
    pdf.add(format!(
        "<< {} /FT /Ch /T (days) /Ff 2097152 /Opt [(Mon) (Tue) (Wed)] >>",
        widget("20 60 120 95")
    ));
    pdf.add(format!(
        "<< {} /FT /Tx /T (fixed) /Ff 1 /V (as is) >>",
        widget("20 45 120 57")
    ));
    pdf.add(format!("<< {} /FT /Sig /T (signed) >>", widget("20 30 120 42")));
    pdf.add(format!(
        "<< {} /FT /Btn /T (send) /Ff 65536 >>",
        widget("130 30 180 42")
    ));
    let other = field(17);
    pdf.add(format!(
        "<< /FT /Tx /T (name) /V () /Kids [{} 0 R {other} 0 R] >>",
        field(0)
    ));
    pdf.add(format!(
        "<< /FT /Btn /T (size) /Ff 49152 /V /Off /Kids [{} 0 R {} 0 R] >>",
        field(4),
        field(5)
    ));
    pdf.stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
        "0 g 2 2 6 6 re f",
    );
    pdf.stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", "");
    pdf.page(&format!("/Annots [{other} 0 R]"), "");
    assert_eq!(pdf.next(), other);
    pdf.add(format!(
        "<< /Type /Annot /Subtype /Widget /Parent {name} 0 R /Rect [20 200 120 215] {da} >>"
    ));
    let fields: String = [11, 1, 2, 3, 12, 6, 7, 8, 9, 10]
        .map(|i| format!("{} 0 R ", field(i)))
        .concat();
    pdf.catalog = format!("/AcroForm << /Fields [{fields}] /DR {} >> {more}", common::FONT);
    pdf
}

fn save(doc: &Document, marks: Vec<Highlight>) -> Result<Vec<u8>, Error> {
    let to = tempfile::tempfile().unwrap();
    doc.save(marks, to.try_clone().unwrap()).wait()?;
    let mut bytes = vec![];
    std::io::Seek::rewind(&mut &to).unwrap();
    (&to).read_to_end(&mut bytes).unwrap();
    Ok(bytes)
}

fn named<'a>(fields: &'a [Field], name: &str) -> &'a Field {
    fields
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no {name}: {fields:?}"))
}

fn text(field: &Field) -> &str {
    match &field.kind {
        FieldKind::Text { value, .. } | FieldKind::Choice { value, .. } => value,
        other => panic!("{other:?}"),
    }
}

fn draw(doc: &Document, page: u32) -> Image {
    doc.render(RenderRequest::new(page, (400, 600)), Priority::Now)
        .wait()
        .unwrap()
}

/// How much of a part of the page isn't white, in pixels.
fn inked(image: &Image, rect: Rect) -> usize {
    let inside = |i: usize| {
        let (x, y) = ((i as u32 % image.width) as f32, (i as u32 / image.width) as f32);
        rect.contains(x / 2.0, y / 2.0)
    };
    let pixels = image.pixels.as_chunks::<4>().0.iter().enumerate();
    pixels
        .filter(|(i, p)| inside(*i) && p[..3].iter().any(|c| *c < 200))
        .count()
}

#[test]
fn the_fields_are_read() {
    let doc = form("").open();
    assert_eq!(doc.info().form, Form::Fields);
    let fields = doc.fields(0, Priority::Now).wait().unwrap();
    assert_eq!(fields.len(), 11, "{fields:#?}");
    let name = named(&fields, "name");
    assert_eq!(
        (name.rect, name.label.as_deref()),
        (Rect::new(20.0, 55.0, 120.0, 70.0), None)
    );
    let address = named(&fields, "address");
    assert_eq!(address.label.as_deref(), Some("Where you live"));
    assert!(matches!(
        address.kind,
        FieldKind::Text {
            lines: true,
            secret: false,
            ..
        }
    ));
    assert_eq!(text(address), "Mill Lane");
    assert!(address.is_filled() && address.is_open());
    let code = named(&fields, "code");
    assert!(code.required && matches!(code.kind, FieldKind::Text { longest: Some(4), .. }));
    assert_eq!(named(&fields, "tea").kind, FieldKind::Check { on: false });
    assert!(matches!(
        &named(&fields, "size").kind,
        FieldKind::Radio { on: false, .. }
    ));
    let FieldKind::Choice {
        options,
        writable: false,
        ..
    } = &named(&fields, "land").kind
    else {
        panic!("{fields:?}");
    };
    assert_eq!(
        options.iter().collect::<Vec<_>>(),
        ["Norway", "Sweden", "Finland"]
    );
    assert!(matches!(
        named(&fields, "days").kind,
        FieldKind::List { many: true, .. }
    ));
    assert!(!named(&fields, "fixed").is_open());
    assert_eq!(named(&fields, "signed").kind, FieldKind::Signature);
    assert_eq!(named(&fields, "send").kind, FieldKind::Button);
    assert!(doc.fields(9, Priority::Now).wait().is_err());
}

#[test]
fn a_field_is_filled_in_everywhere_and_the_file_stays_as_it_is() {
    let bytes = form("").bytes();
    let mut file = tempfile::NamedTempFile::new().unwrap();
    std::io::Write::write_all(&mut file, &bytes).unwrap();
    let doc = Document::open(Source::Path(file.path().into()), options())
        .wait()
        .unwrap();
    let name = Rect::new(20.0, 55.0, 120.0, 70.0);
    assert_eq!(inked(&draw(&doc, 0), name), 0);
    let id = named(&doc.fields(0, Priority::Now).wait().unwrap(), "name").id;
    let fields = doc.fill(0, id, Fill::Text("Ada Møller".into())).wait().unwrap();
    assert_eq!(text(named(&fields, "name")), "Ada Møller");
    assert!(doc.is_filled());
    assert!(inked(&draw(&doc, 0), name) > 50);
    // the same field on the other page
    let there = doc.fields(1, Priority::Now).wait().unwrap();
    assert_eq!(text(&there[0]), "Ada Møller");
    assert!(inked(&draw(&doc, 1), Rect::new(20.0, 85.0, 120.0, 100.0)) > 50);
    // two readers at once show the same
    let pictures: Vec<_> = (0..8)
        .map(|i| doc.render(RenderRequest::new(i % 2, (400, 600)), Priority::Idle))
        .collect();
    let shown: Vec<Image> = pictures.into_iter().map(|p| p.wait().unwrap()).collect();
    assert!(shown.iter().step_by(2).all(|p| inked(p, name) > 50));
    // emptied again
    let fields = doc.fill(0, id, Fill::Text(String::new())).wait().unwrap();
    assert_eq!(text(named(&fields, "name")), "");
    assert_eq!(std::fs::read(file.path()).unwrap(), bytes);
}

#[test]
fn every_kind_takes_what_fits_it() {
    let doc = form("").open();
    let before = doc.fields(0, Priority::Now).wait().unwrap();
    let fill = |name: &str, fill: Fill| doc.fill(0, named(&before, name).id, fill).wait();
    let now = fill("tea", Fill::On(true)).unwrap();
    assert_eq!(named(&now, "tea").kind, FieldKind::Check { on: true });
    let now = fill("tea", Fill::On(true)).unwrap();
    assert_eq!(named(&now, "tea").kind, FieldKind::Check { on: true });
    let now = fill("tea", Fill::On(false)).unwrap();
    assert_eq!(named(&now, "tea").kind, FieldKind::Check { on: false });
    let sizes: Vec<u32> = before.iter().filter(|f| f.name == "size").map(|f| f.id).collect();
    for on in [0, 1, 0] {
        let now = doc.fill(0, sizes[on], Fill::On(true)).wait().unwrap();
        let which: Vec<bool> = now
            .iter()
            .filter_map(|f| match f.kind {
                FieldKind::Radio { on, .. } => Some(on),
                _ => None,
            })
            .collect();
        assert_eq!(which, [on == 0, on == 1]);
    }
    let now = fill("land", Fill::Chosen(vec![1])).unwrap();
    assert_eq!(text(named(&now, "land")), "Sweden");
    for chosen in [vec![0, 2], vec![1], vec![]] {
        let now = fill("days", Fill::Chosen(chosen.clone())).unwrap();
        assert!(
            matches!(&named(&now, "days").kind, FieldKind::List { chosen: c, .. } if *c == chosen),
            "{now:?}"
        );
    }
    let now = fill("code", Fill::Text("123456".into())).unwrap();
    assert_eq!(text(named(&now, "code")), "1234");
    let now = fill("address", Fill::Text("Mill Lane 4\nSelby\u{7}".into())).unwrap();
    assert_eq!(text(named(&now, "address")), "Mill Lane 4\nSelby");
    // and nothing else
    for (name, wrong) in [
        ("land", Fill::Text("Mars".into())),
        ("land", Fill::Chosen(vec![9])),
        ("land", Fill::Chosen(vec![])),
        ("tea", Fill::Text("yes".into())),
        ("name", Fill::On(true)),
        ("fixed", Fill::Text("other".into())),
        ("signed", Fill::Text("me".into())),
        ("send", Fill::On(true)),
    ] {
        assert_eq!(
            fill(name, wrong.clone()).unwrap_err(),
            Error::NotAField,
            "{name} {wrong:?}"
        );
    }
    assert_eq!(
        doc.fill(0, 999, Fill::On(true)).wait().unwrap_err(),
        Error::NotAField
    );
    let now = doc.fields(0, Priority::Now).wait().unwrap();
    assert_eq!(text(named(&now, "fixed")), "as is");
    assert_eq!(text(named(&now, "address")), "Mill Lane 4\nSelby");
}

#[test]
fn a_copy_has_what_was_filled_in() {
    let original = form("");
    let doc = original.open();
    let fields = doc.fields(0, Priority::Now).wait().unwrap();
    doc.fill(0, named(&fields, "name").id, Fill::Text("Ada".into()))
        .wait()
        .unwrap();
    doc.fill(0, named(&fields, "tea").id, Fill::On(true))
        .wait()
        .unwrap();
    doc.fill(0, named(&fields, "land").id, Fill::Chosen(vec![2]))
        .wait()
        .unwrap();
    let bytes = save(&doc, vec![]).unwrap();
    // the file itself is at its beginning, so a signature on it still says what it said
    assert!(bytes.starts_with(&original.bytes()));
    let copy = open(&bytes, options()).unwrap();
    let there = copy.fields(0, Priority::Now).wait().unwrap();
    assert_eq!(text(named(&there, "name")), "Ada");
    assert_eq!(text(named(&there, "land")), "Finland");
    assert_eq!(named(&there, "tea").kind, FieldKind::Check { on: true });
    assert_eq!(text(&copy.fields(1, Priority::Now).wait().unwrap()[0]), "Ada");
    assert!(inked(&draw(&copy, 0), Rect::new(20.0, 55.0, 120.0, 70.0)) > 10);
    // a copy of the copy
    let again = save(&copy, vec![]).unwrap();
    assert_eq!(
        open(&again, options())
            .unwrap()
            .fields(0, Priority::Now)
            .wait()
            .unwrap(),
        there
    );
}

/// Adobe's programs show the form in XML instead of the fields, and nothing is filled in there.
#[test]
fn a_copy_that_is_filled_in_has_no_other_form() {
    let mut pdf = form("");
    let xml = pdf.next();
    pdf.stream("", "<template>(/XFA [</template>");
    pdf.catalog = pdf
        .catalog
        .replace("/AcroForm <<", &format!("/AcroForm << /XFA {xml} 0 R"));
    let doc = pdf.open();
    assert_eq!(doc.info().form, Form::Xfa);
    let bytes = save(&doc, vec![mark(0, vec![Rect::new(20., 20., 60., 30.)], "")]).unwrap();
    assert!(bytes.starts_with(&pdf.bytes()));
    assert_eq!(open(&bytes, options()).unwrap().info().form, Form::Xfa);

    let fields = doc.fields(0, Priority::Now).wait().unwrap();
    let words = "a ( and /XFA [";
    doc.fill(0, named(&fields, "name").id, Fill::Text(words.into()))
        .wait()
        .unwrap();
    let copy = open(&save(&doc, vec![]).unwrap(), options()).unwrap();
    assert_eq!(copy.info().form, Form::Fields);
    let there = copy.fields(0, Priority::Now).wait().unwrap();
    assert_eq!(text(named(&there, "name")), words);
}

/// A name that has the word for a stream in it is no stream.
#[test]
fn a_font_called_bitstream_hides_no_other_form() {
    for (what, more) in [
        ("a font", "/DR << /Font << /BitstreamVeraSans 3 0 R >> >>"),
        ("a key", "/Substream 1 /upstream (a) /stream /x"),
        ("a text", "/Zz (\nstream\n)"),
    ] {
        for apart in [false, true] {
            let mut pdf = widgets(&["/FT /Tx /T (name) /F 4 /Rect [20 200 120 220]"]);
            let xml = pdf.next();
            pdf.stream("", "<template/>");
            let form = pdf.catalog.trim_start_matches("/AcroForm ").to_owned();
            let form = form.replacen("<<", &format!("<< {more} /XFA {xml} 0 R"), 1);
            pdf.catalog = format!("/AcroForm {form}");
            if apart {
                pdf.catalog = format!("/AcroForm {} 0 R", pdf.next());
                pdf.add(form);
            }
            let doc = pdf.open();
            assert_eq!(doc.info().form, Form::Xfa, "{what}");
            doc.fill(0, 0, Fill::Text("Ada".into())).wait().unwrap();
            let copy = open(&save(&doc, vec![]).unwrap(), options()).unwrap();
            assert_eq!(copy.info().form, Form::Fields, "{what}, {apart}");
        }
    }
}

/// A page with these fields.
fn widgets(fields: &[&str]) -> Pdf {
    let mut pdf = Pdf::new();
    let first = pdf.next() + 2;
    let all: String = (0..fields.len())
        .map(|i| format!("{} 0 R ", first + i))
        .collect();
    pdf.text_page(&format!("/Annots [{all}]"), &["A form"]);
    for field in fields {
        pdf.add(format!(
            "<< /Type /Annot /Subtype /Widget /DA (/F1 10 Tf 0 g) {field} >>"
        ));
    }
    pdf.catalog = format!("/AcroForm << /Fields [{all}] /DR {} >>", common::FONT);
    pdf
}

#[test]
fn only_fields_that_can_be_seen_are_there_to_fill_in() {
    let doc = widgets(&[
        "/FT /Tx /T (seen) /F 4 /Rect [20 200 120 220]",
        "/FT /Tx /T (hidden) /F 2 /Rect [20 200 120 220]",
        "/FT /Tx /T (not to view) /F 36 /Rect [20 170 120 190]",
        "/FT /Tx /T (invisible) /F 1 /Rect [20 140 120 160]",
        "/FT /Tx /T (off the page) /F 4 /Rect [2000 140 2120 160]",
        "/FT /Tx /T (just off it) /F 4 /Rect [-100 140 0 160]",
        "/FT /Tx /T (without a size) /F 4 /Rect [20 100 20 100]",
        "/FT /Tx /T (without a height) /F 4 /Rect [20 100 120 100]",
        "/FT /Tx /T (at the edge) /F 4 /Rect [-50 100 50 120]",
    ])
    .open();
    let fields = doc.fields(0, Priority::Now).wait().unwrap();
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["seen", "at the edge"]);
    for id in 1..8 {
        let filled = doc.fill(0, id, Fill::Text("typed".into())).wait();
        assert_eq!(filled.unwrap_err(), Error::NotAField, "{id}");
    }
    assert!(!doc.is_filled());
    doc.fill(0, 0, Fill::Text("typed".into())).wait().unwrap();
}

/// Leaving one field can hide another, without a script. What was filled in there stays.
#[test]
fn a_field_that_was_filled_in_and_then_hidden_is_saved() {
    let doc = widgets(&[
        "/FT /Tx /T (street) /F 4 /Rect [20 200 120 220]",
        "/FT /Tx /T (town) /F 4 /Rect [20 170 120 190] /AA << /Bl << /S /Hide /T (street) >> >>",
    ])
    .open();
    doc.fill(0, 0, Fill::Text("Mill Lane".into())).wait().unwrap();
    let now = doc.fill(0, 1, Fill::Text("Selby".into())).wait().unwrap();
    assert_eq!(now.len(), 1, "{now:?}");
    let bytes = save(&doc, vec![]).unwrap();
    assert!(bytes.windows(9).any(|w| w == b"Mill Lane"));
}

/// Another program writes the file over in place, and the field that was filled in isn't there any
/// more, or doesn't take it, or is another one.
#[test]
fn a_copy_without_what_was_filled_in_is_an_error() {
    let field = "/FT /Tx /T (name) /F 4 /Rect [20 200 120 220]";
    let other = field.replace("(name)", "(town)");
    let fixed = format!("{field} /Ff 1");
    for (what, now) in [
        ("read only", &[fixed.as_str()][..]),
        ("another", &[&other]),
        ("none", &[]),
    ] {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), widgets(&[field]).bytes()).unwrap();
        let doc = Document::open(Source::Path(file.path().into()), options())
            .wait()
            .unwrap();
        doc.fill(0, 0, Fill::Text("Ada".into())).wait().unwrap();
        std::fs::write(file.path(), widgets(now).bytes()).unwrap();
        for _ in 0..2 {
            assert_eq!(
                save(&doc, vec![]).unwrap_err(),
                Error::NotInCopy("name".into()),
                "{what}"
            );
            assert!(doc.is_filled(), "{what}");
        }
        // when the field is there again, so is what was filled in
        std::fs::write(file.path(), widgets(&[field]).bytes()).unwrap();
        let copy = open(&save(&doc, vec![]).unwrap(), options()).unwrap();
        assert_eq!(text(&copy.fields(0, Priority::Now).wait().unwrap()[0]), "Ada");
    }
}

fn mark(page: u32, rects: Vec<Rect>, note: &str) -> Highlight {
    Highlight {
        page,
        rects,
        colour: [246, 193, 119],
        note: note.into(),
    }
}

#[test]
fn a_copy_has_the_highlights() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["The pines stand", "in the dark"]);
    pdf.text_page("/Rotate 90", &["On its side"]);
    let doc = pdf.open();
    let place = Rect::new(20.0, 20.0, 100.0, 34.0);
    let marks = vec![
        mark(
            0,
            vec![place, Rect::new(20.0, 34.0, 60.0, 48.0)],
            "mørk\nand quiet",
        ),
        mark(1, vec![place], ""),
        mark(7, vec![place], "on no page"),
    ];
    let bytes = save(&doc, marks).unwrap();
    assert!(bytes.starts_with(&pdf.bytes()));
    let copy = open(&bytes, options()).unwrap();
    for page in 0..2 {
        let (before, after) = (draw(&doc, page), draw(&copy, page));
        let gold = |image: &Image| {
            let pixels = image.pixels.as_chunks::<4>().0.iter().enumerate();
            let near = |p: &[u8; 4]| p[0] > 230 && p[2] < 160 && p[1] > 150;
            let mut at: Option<Rect> = None;
            let across = image.width as f32 / doc.sizes(page..page + 1).wait().unwrap()[0].width;
            let down = image.height as f32 / doc.sizes(page..page + 1).wait().unwrap()[0].height;
            for (i, _) in pixels.filter(|(_, p)| near(p)) {
                let (x, y) = (
                    (i as u32 % image.width) as f32 / across,
                    (i as u32 / image.width) as f32 / down,
                );
                let dot = Rect::new(x, y, x, y);
                at = Some(at.map_or(dot, |a| a.union(&dot)));
            }
            at
        };
        assert_eq!(gold(&before), None);
        let found = gold(&after).unwrap_or_else(|| panic!("page {page} has no highlight"));
        let wanted = if page == 0 {
            Rect::new(20.0, 20.0, 100.0, 48.0)
        } else {
            place
        };
        let off = [
            found.left - wanted.left,
            found.top - wanted.top,
            found.right - wanted.right,
            found.bottom - wanted.bottom,
        ];
        assert!(
            off.iter().all(|d| d.abs() < 2.0),
            "page {page}: {found:?} for {wanted:?}"
        );
        // the text shows through
        assert!(
            after
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[..3].iter().all(|c| *c < 60))
        );
    }
    // it isn't in the document that is being read
    assert_eq!(draw(&doc, 0).pixels, draw(&pdf.open(), 0).pixels);
}

#[test]
fn a_locked_file_gives_a_locked_copy() {
    let password = Some(Zeroizing::new("secret".to_string()));
    let with = |password| Options {
        password,
        ..options()
    };
    let bytes = include_bytes!("locked.pdf");
    let doc = open(bytes, with(password.clone())).unwrap();
    let marks = vec![mark(0, vec![Rect::new(10.0, 10.0, 50.0, 20.0)], "a secret")];
    let copy = save(&doc, marks).unwrap();
    assert!(!copy.windows(8).any(|w| w == b"a secret"));
    assert_eq!(
        open(&copy, options()).unwrap_err(),
        Error::Password { wrong: false }
    );
    assert_eq!(
        open(&copy, with(password)).unwrap().page_count(),
        doc.page_count()
    );
}

#[test]
fn files_that_were_put_right_are_copied_whole() {
    let mut pdf = Pdf::new();
    pdf.text_page("", &["Without its table"]);
    let whole = pdf.bytes();
    let at = whole.windows(10).position(|w| w == b"startxref\n").unwrap();
    let lost = [&whole[..at], b"startxref\n5\n%%EOF\n"].concat();
    let mut before = b"some mail header\r\n\r\n".to_vec();
    before.extend(&whole);
    for (what, bytes) in [("a lost table", &lost[..]), ("something before it", &before[..])] {
        let doc = open(bytes, options()).unwrap();
        let copy = save(&doc, vec![mark(0, vec![Rect::new(20.0, 20.0, 90.0, 34.0)], "")]).unwrap();
        let copy = open(&copy, options()).unwrap();
        let text = copy.text(0, Priority::Now).wait().unwrap();
        assert_eq!(text.text(0..text.len()).trim(), "Without its table", "{what}");
    }
}

#[test]
fn a_copy_that_cant_be_written_says_so() {
    let doc = form("").open();
    let read_only = File::open("/dev/null").unwrap();
    assert!(matches!(
        doc.save(vec![], read_only).wait().unwrap_err(),
        Error::Io { .. }
    ));
    let too_many = vec![mark(0, vec![], ""); 10_001];
    assert_eq!(save(&doc, too_many).unwrap_err(), Error::TooLarge);
}

/// What is said to fit does.
#[test]
fn as_many_notes_as_are_allowed_are_saved() {
    let mut pdf = Pdf::new();
    for page in 0..50 {
        pdf.text_page("", &[&format!("page {page}")]);
    }
    let doc = pdf.open();
    let place = Rect::new(20.0, 20.0, 60.0, 30.0);
    let many = |count: u32, lines: usize, letters: usize| -> Vec<Highlight> {
        (0..count)
            .map(|i| mark(i % 50, vec![place; lines], &"n".repeat(letters)))
            .collect()
    };
    for (count, lines, letters) in [(10_000, 1, 300), (100, 2000, 10), (200, 1, 32_768)] {
        let bytes = save(&doc, many(count, lines, letters))
            .unwrap_or_else(|e| panic!("{count} of {lines} lines and {letters} letters: {e}"));
        let there = bytes.windows(18).filter(|w| w == b"/Subtype/Highlight").count();
        assert_eq!(there, count as usize);
        assert_eq!(open(&bytes, options()).unwrap().page_count(), 50);
    }
    // together they are too much
    assert_eq!(save(&doc, many(600, 1, 32_768)).unwrap_err(), Error::TooLarge);
}
