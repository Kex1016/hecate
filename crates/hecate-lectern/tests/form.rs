//! Filling in a form through the widget: the page that shows it is drawn again.

mod rig;

use haiiro_iced::iced::{Element, Size, Task};
use hecate_lectern::engine::{FieldKind, Fill};
use hecate_lectern::{Event, Message, Options, Viewer};
use rig::pdf::Pdf;
use rig::{Program, Rig};

struct One(Viewer);

impl Program for One {
    type Message = Message;
    fn view(&self) -> Element<'_, Message> {
        self.0.view()
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        self.0.update(message)
    }
}

#[test]
fn a_field_is_clicked_and_filled_in() {
    rig::helper();
    let mut pdf = Pdf::new();
    let first = pdf.next() + 2;
    let annots = format!("/Annots [{first} 0 R {} 0 R {} 0 R]", first + 1, first + 2);
    pdf.text_page(&annots, &["A form"]);
    let da = "/Type /Annot /Subtype /Widget /DA (/F1 10 Tf 0 g) /F 4";
    for (kind, rect) in [
        ("/FT /Tx /T (name)", "20 200 120 220"),
        (
            "/FT /Ch /Ff 131072 /T (land) /Opt [(Norway) (Sweden)]",
            "20 170 120 190",
        ),
        ("/FT /Tx /T (fixed) /Ff 1", "20 140 120 160"),
    ] {
        pdf.add(format!("<< {da} {kind} /Rect [{rect}] >>"));
    }
    pdf.catalog = format!(
        "/AcroForm << /Fields [{first} 0 R {} 0 R {} 0 R] /DR {} >>",
        first + 1,
        first + 2,
        rig::pdf::FONT
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("form.pdf");
    std::fs::write(&path, pdf.bytes()).unwrap();
    let (viewer, task) = Viewer::open(path, Options::default());
    let mut rig = Rig::new(One(viewer), task, Size::new(400., 600.), 1.);
    rig.until("the fields", |p| {
        p.0.fields().count() == 3 && p.0.drawing().is_none()
    });
    assert_eq!(rig.program.0.filled(), (0, 2));
    let events = |rig: &mut Rig<One>| rig.program.0.events();
    events(&mut rig);
    let at = |rig: &Rig<One>, name: &str| {
        let (page, field) = rig.program.0.fields().find(|(_, f)| f.name == name).unwrap();
        rig.program.0.rect_on_stage(page, field.rect)
    };
    // one that can't be changed isn't there to be clicked
    let fixed = at(&rig, "fixed").center();
    rig.click(fixed.x, fixed.y);
    assert!(events(&mut rig).is_empty());
    let name = at(&rig, "name");
    rig.click(name.center_x(), name.center_y());
    let Some(Event::Field(page, id)) = events(&mut rig).pop() else {
        panic!("no field");
    };
    let task = rig.program.0.go_to_field(page, id);
    rig.run(task);
    assert_eq!(rig.program.0.field().unwrap().1.name, "name");
    let dark = |rig: &mut Rig<One>| {
        let (w, _, pixels) = rig.pixels();
        let inside = |i: usize| {
            name.contains(haiiro_iced::iced::Point::new(
                (i as u32 % w) as f32,
                (i as u32 / w) as f32,
            ))
        };
        let ink = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(i, p)| inside(*i) && p[0] < 100);
        ink.count()
    };
    assert_eq!(dark(&mut rig), 0);
    let task = rig.program.0.fill(Fill::Text("Ada Lovelace".into()));
    rig.run(task);
    rig.until("the page with it", |p| {
        p.0.filled() == (1, 2) && p.0.drawing().is_none()
    });
    assert!(dark(&mut rig) > 40);
    assert_eq!(events(&mut rig), [Event::Filled]);
    // the next one is the list; the one after it the first again
    let task = rig.program.0.step_field(true);
    rig.run(task);
    let task = rig.program.0.step_choice(true);
    rig.run(task);
    let land = |p: &One| matches!(&p.0.field().unwrap().1.kind, FieldKind::Choice { value, .. } if value == "Norway");
    rig.until("Norway", land);
    let task = rig.program.0.step_field(true);
    rig.run(task);
    assert_eq!(rig.program.0.field().unwrap().1.name, "name");
    rig.shot("widget-form");
}

/// Every page has the same long list of fields, so a small file has a great many.
#[test]
fn a_form_without_end_has_an_end_here() {
    rig::helper();
    for (count, value, kind) in [(1000, 3000, "/FT /Tx"), (4000, 10, "/FT /Btn /Ff 32768")] {
        let mut pdf = Pdf::new();
        let list = pdf.next();
        let all: String = (0..count).map(|i| format!("{} 0 R ", list + 2 + i)).collect();
        pdf.add(format!("[{all}]"));
        pdf.add(format!("({})", "v".repeat(value)));
        let value = list + 1;
        for i in 0..count {
            pdf.add(format!(
                "<< /Type /Annot /Subtype /Widget /DA (/F1 10 Tf 0 g) {kind} /T (n{i}) /V {value} 0 R /F 4 \
                 /Rect [20 200 120 220] >>"
            ));
        }
        for _ in 0..100 {
            pdf.page(&format!("/Annots {list} 0 R"), "");
        }
        pdf.catalog = format!("/AcroForm << /Fields [{all}] /DR {} >>", rig::pdf::FONT);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("form.pdf");
        std::fs::write(&path, pdf.bytes()).unwrap();
        let (viewer, task) = Viewer::open(path, Options::default());
        let mut rig = Rig::new(One(viewer), task, Size::new(400., 600.), 1.);
        rig.until("the fields", |p| p.0.has_more_fields());
        for _ in 0..50 {
            rig.turn();
        }
        let there = rig.program.0.fields().count();
        let weight: usize = rig.program.0.fields().map(|(_, f)| f.weight()).sum();
        assert!(
            there < 10_000 + count && weight < 32 << 20,
            "{there} fields, {weight} bytes"
        );
        let now = std::time::Instant::now();
        drop(rig.program.0.step_field(true));
        assert!(now.elapsed().as_millis() < 500, "{:?}", now.elapsed());
    }
}
