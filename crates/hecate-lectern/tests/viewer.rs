//! The widget on real files: what is on screen, and what the pointer, fingers and keys do to it.

#[path = "rig/mod.rs"]
mod rig;

use std::path::Path;
use std::time::{Duration, Instant};

use haiiro_iced::iced::{Element, Size, Task, keyboard::Modifiers};
use hecate_lectern::engine::{Error, SearchOptions, Target};
use hecate_lectern::viewer::{Colour, Mark, Move};
use hecate_lectern::{Event, Fit, Look, Message, Options, Spot, Viewer};
use rig::{Program, Rig, pdf::Pdf};

struct Reader {
    viewer: Viewer,
    events: Vec<Event>,
}

impl Program for Reader {
    type Message = Message;

    fn view(&self) -> Element<'_, Message> {
        self.viewer.view()
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.viewer.update(message);
        self.events.extend(self.viewer.events());
        task
    }
}

type Reading = Rig<Reader>;

fn open(path: &Path, options: Options) -> Reading {
    rig::helper();
    let (viewer, task) = Viewer::open(path, options);
    let reader = Reader {
        viewer,
        events: vec![],
    };
    let mut rig = Rig::new(reader, task, Size::new(500., 400.), 1.);
    rig.until("it is open, or not", |r| !r.viewer.is_opening());
    rig
}

fn book(pdf: &Pdf) -> (tempfile::TempDir, Reading) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("book.pdf");
    std::fs::write(&path, pdf.bytes()).unwrap();
    let mut rig = open(&path, Options::default());
    rig.until("the page is sharp", |r| r.viewer.drawing().is_none());
    (dir, rig)
}

fn pages(n: u32) -> Pdf {
    let mut pdf = Pdf::new();
    for i in 1..=n {
        pdf.text_page("", &[&format!("this is page {i}"), "a second line of it"]);
    }
    pdf
}

/// Runs what a method of the viewer asks for.
fn act(rig: &mut Reading, f: impl FnOnce(&mut Viewer) -> Task<Message>) {
    let task = f(&mut rig.program.viewer);
    let events = rig.program.viewer.events();
    rig.program.events.extend(events);
    rig.run(task);
    rig.turn();
}

fn sharp(rig: &mut Reading) {
    rig.until("the pages are sharp", |r| r.viewer.drawing().is_none());
}

const PAPER: [u8; 3] = [255; 3];
const AROUND: [u8; 3] = [0x0d, 0x0c, 0x14];

#[test]
fn a_page_fills_the_width_and_scrolls() {
    let (_dir, mut rig) = book(&pages(5));
    let v = &rig.program.viewer;
    // 200 points over 500 pixels, 24 left on each side
    assert_eq!((v.page(), v.page_count(), v.visible()), (0, 5, vec![0]));
    assert!((v.zoom() - 452. / 200. * 0.75).abs() < 1e-3);
    assert_eq!(rig.colour(10., 200.), AROUND);
    assert_eq!(rig.colour(200., 20.), PAPER);
    rig.shot("read");
    rig.point(250., 200.);
    rig.wheel(-4.);
    rig.wheel(-4.);
    sharp(&mut rig);
    assert_eq!(rig.program.viewer.visible(), [0, 1]);
    rig.wheel(-1000.);
    rig.until("the last page", |r| r.viewer.page() == 4);
    sharp(&mut rig);
    rig.wheel(1000.);
    rig.until("the first page", |r| r.viewer.page() == 0);
    assert_eq!(rig.program.viewer.progress(), 0.);
}

#[test]
fn it_opens_where_it_was_left() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("book.pdf");
    std::fs::write(&path, pages(9).bytes()).unwrap();
    let spot = Spot { page: 6, down: 0.25 };
    let options = Options {
        at: Some(spot),
        ..Options::default()
    };
    let mut rig = open(&path, options);
    sharp(&mut rig);
    let now = rig.program.viewer.spot();
    assert_eq!(now.page, 6);
    assert!((now.down - 0.25).abs() < 0.01, "{now:?}");
    // and stays there when the look changes
    let look = Look {
        fit: Fit::Zoom(0.8),
        ..Look::default()
    };
    act(&mut rig, |v| v.set_look(look));
    assert_eq!(rig.program.viewer.spot().page, 6);
}

#[test]
fn one_page_at_a_time_turns_at_its_ends() {
    let (_dir, mut rig) = book(&pages(5));
    let look = Look {
        continuous: false,
        fit: Fit::Page,
        ..Look::default()
    };
    act(&mut rig, |v| v.set_look(look));
    sharp(&mut rig);
    assert_eq!(rig.program.viewer.visible(), [0]);
    rig.point(250., 200.);
    rig.wheel(-1.);
    assert_eq!(rig.program.viewer.visible(), [1]);
    rig.wheel(1.);
    assert_eq!(rig.program.viewer.visible(), [0]);
    act(&mut rig, |v| v.set_look(Look { pairs: true, ..look }));
    act(&mut rig, |v| v.turn(1));
    sharp(&mut rig);
    assert_eq!(rig.program.viewer.shown_pages(), 1..3);
    assert_eq!(rig.program.viewer.visible(), [1, 2]);
    rig.shot("pairs");
}

#[test]
fn ctrl_and_the_wheel_zoom_where_the_pointer_is() {
    let (_dir, mut rig) = book(&pages(3));
    rig.point(120., 90.);
    let at = haiiro_iced::iced::Point::new(120., 90.);
    let before = rig.program.viewer.page_under(at, false).unwrap();
    rig.modifiers(Modifiers::CTRL);
    rig.wheel(5.);
    let after = rig.program.viewer.page_under(at, false).unwrap();
    assert!(rig.program.viewer.zoom() > 2.);
    assert_eq!(before.0, after.0);
    assert!((before.1 - after.1).abs() < 0.5 && (before.2 - after.2).abs() < 0.5);
    sharp(&mut rig);
}

#[test]
fn a_very_large_page_is_drawn_in_parts() {
    let (_dir, mut rig) = book(&pages(1));
    act(&mut rig, |v| v.zoom_to(16., None));
    sharp(&mut rig);
    rig.shot("large");
    rig.point(250., 200.);
    rig.wheel(-9.);
    sharp(&mut rig);
}

fn drag(rig: &mut Reading, from: (f32, f32), to: (f32, f32)) {
    rig.press(from.0, from.1);
    rig.point((from.0 + to.0) / 2., (from.1 + to.1) / 2.);
    rig.point(to.0, to.1);
    rig.release();
}

/// Where a word is on the stage: its left end's and its right end's middle.
fn word(rig: &Reading, page: u32, word: &str) -> ((f32, f32), (f32, f32)) {
    let v = &rig.program.viewer;
    let text = v.text(page).unwrap();
    let all = text.text(0..text.len());
    let at = all.find(word).unwrap();
    let r = v.rect_on_stage(page, text.rects(at..at + word.len())[0]);
    let y = r.y + r.height / 2.;
    ((r.x + 1., y), (r.x + r.width - 1., y))
}

fn read(rig: &mut Reading) {
    rig.until("the text is there", |r| {
        r.viewer.visible().iter().all(|p| r.viewer.text(*p).is_some())
    });
}

#[test]
fn dragging_marks_text_and_it_is_copied() {
    let (_dir, mut rig) = book(&pages(3));
    read(&mut rig);
    let (from, _) = word(&rig, 0, "is page");
    let (_, to) = word(&rig, 0, "second");
    drag(&mut rig, from, to);
    assert_eq!(
        rig.program.viewer.selected_text(0).as_deref(),
        Some("is page 1\na second")
    );
    assert_eq!(rig.program.viewer.selected_size(), Some((17, 2)));
    rig.shot("select");
    act(&mut rig, |v| v.copy());
    rig.until("copied", |r| !r.events.iter().all(|e| *e == Event::Opened));
    assert_eq!(
        rig.program.events.last(),
        Some(&Event::Copied("is page 1\na second".into()))
    );
    std::thread::sleep(std::time::Duration::from_millis(320));
    // a click takes it away, a double click takes a word, a third the line
    rig.click(from.0, from.1);
    assert!(rig.program.viewer.selection().is_none());
    rig.click(to.0, to.1);
    rig.click(to.0, to.1);
    assert_eq!(rig.program.viewer.selected_text(0).as_deref(), Some("second"));
    rig.click(to.0, to.1);
    let line = rig.program.viewer.selected_text(0).unwrap();
    assert_eq!(line.trim_end(), "a second line of it");
}

#[test]
fn keys_mark_text_over_pages() {
    let (_dir, mut rig) = book(&pages(3));
    read(&mut rig);
    assert!(rig.program.viewer.start_caret());
    act(&mut rig, |v| v.move_caret(Move::Word(1), true));
    act(&mut rig, |v| v.move_caret(Move::Word(1), true));
    assert_eq!(rig.program.viewer.selected_text(0).as_deref(), Some("this is"));
    act(&mut rig, |v| v.move_caret(Move::Word(-1), true));
    assert_eq!(rig.program.viewer.selected_text(0).as_deref(), Some("this "));
    act(&mut rig, |v| v.move_caret(Move::Line(1), true));
    act(&mut rig, |v| v.move_caret(Move::LineEnd, true));
    let text = rig.program.viewer.selected_text(0).unwrap();
    assert_eq!(text.trim_end(), "this is page 1\na second line of it");
    for _ in 0..3 {
        act(&mut rig, |v| v.move_caret(Move::Char(1), true));
        rig.until("the next page's text", |r| r.viewer.text(1).is_some());
    }
    rig.shot("caret");
    assert!(rig.program.viewer.caret().unwrap().page == 1);
}

#[test]
fn a_search_shows_the_first_match_and_walks() {
    let (_dir, mut rig) = book(&pages(12));
    act(&mut rig, |v| v.go_to_page(4));
    act(&mut rig, |v| v.search("page", SearchOptions::default()));
    rig.until("found", |r| r.viewer.find().is_some_and(|f| f.is_done()));
    read(&mut rig);
    let find = rig.program.viewer.find().unwrap();
    assert_eq!((find.total(), find.pages()), (12, 12));
    assert_eq!(find.at().unwrap().page, 4, "from where the reader is");
    sharp(&mut rig);
    rig.shot("find");
    act(&mut rig, |v| v.next_hit(false));
    assert_eq!(rig.program.viewer.page(), 3);
    act(&mut rig, |v| v.search("second page", SearchOptions::default()));
    rig.until("not found", |r| r.viewer.find().is_some_and(|f| f.is_done()));
    let find = rig.program.viewer.find().unwrap();
    assert_eq!(find.total(), 0);
    assert!(!find.nothing_to_search());
}

fn linked() -> Pdf {
    let mut pdf = Pdf::new();
    let first = pdf.next() + 1;
    let link = |rect: &str, what: &str| {
        format!("<< /Type /Annot /Subtype /Link /Rect [{rect}] /Border [0 0 0] {what} >>")
    };
    pdf.text_page(
        &format!(
            "/Annots [{} {}]",
            link(
                "20 200 120 220",
                &format!("/Dest [{} 0 R /XYZ 0 150 null]", first + 2)
            ),
            link(
                "20 150 120 170",
                "/A << /S /URI /URI (https://haiiro.example/a) >>"
            )
        ),
        &["links"],
    );
    pdf.text_page("", &["there"]);
    pdf.text_page("", &["after"]);
    pdf
}

#[test]
fn links_are_followed_by_click_and_by_letter() {
    let (_dir, mut rig) = book(&linked());
    rig.until("the links are there", |r| r.viewer.page_items(0).is_some());
    let on = |rig: &Reading, y: f32| {
        let r = rig
            .program
            .viewer
            .rect_on_stage(0, hecate_lectern::engine::Rect::new(70., y, 70., y));
        (r.x, r.y)
    };
    let (x, y) = on(&rig, 90.);
    rig.click(x, y);
    rig.until("the other page", |r| r.viewer.page() == 1);
    let down = rig.program.viewer.spot().down;
    assert!(
        (0.3..0.55).contains(&down),
        "150 of 300 points, a gap above: {down}"
    );
    let (went, task) = rig.program.viewer.go_back();
    rig.run(task);
    assert!(went);
    assert_eq!(rig.program.viewer.page(), 0);
    sharp(&mut rig);
    assert!(rig.program.viewer.show_hints());
    let hints: Vec<_> = rig.program.viewer.hints().to_vec();
    assert_eq!(
        hints.iter().map(|h| h.label.as_str()).collect::<Vec<_>>(),
        ["a", "s"]
    );
    rig.shot("links");
    let target = hints[1].target.clone();
    act(&mut rig, |v| v.follow(target));
    let out = Target::Web("https://haiiro.example/a".into());
    assert_eq!(rig.program.events.last(), Some(&Event::Link(out)));
}

#[test]
fn fingers_scroll_tap_and_pinch() {
    let (_dir, mut rig) = book(&linked());
    rig.until("the links are there", |r| r.viewer.page_items(0).is_some());
    let at = rig.program.viewer.spot().down;
    rig.finger(0, 'd', 250., 300.);
    rig.finger(0, 'm', 250., 200.);
    rig.finger(0, 'm', 250., 100.);
    rig.finger(0, 'u', 250., 100.);
    assert!(rig.program.viewer.spot().down > at + 0.2);
    let zoom = rig.program.viewer.zoom();
    rig.finger(1, 'd', 200., 200.);
    rig.finger(2, 'd', 300., 200.);
    rig.finger(2, 'm', 400., 200.);
    rig.finger(1, 'u', 200., 200.);
    rig.finger(2, 'u', 400., 200.);
    assert!((rig.program.viewer.zoom() / zoom - 2.).abs() < 0.05);
    assert!(rig.program.viewer.selection().is_none());
    // two taps fit the page, two more the width
    for fit in [Fit::Width, Fit::Page] {
        for _ in 0..2 {
            rig.finger(0, 'd', 480., 30.);
            rig.finger(0, 'u', 480., 30.);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(rig.program.viewer.look().fit, fit);
        std::thread::sleep(std::time::Duration::from_millis(320));
    }
}

#[test]
fn dark_pages_and_marks() {
    let (_dir, mut rig) = book(&pages(2));
    read(&mut rig);
    let text = rig.program.viewer.text(0).unwrap().clone();
    let marks = [(1, 0..4, Colour::Gold, false), (2, 20..26, Colour::Foam, true)];
    rig.program.viewer.set_marks(
        marks
            .into_iter()
            .map(|(id, range, colour, note)| Mark {
                id,
                page: 0,
                rects: text.rects(range),
                colour,
                note,
            })
            .collect(),
    );
    rig.shot("marks");
    let ((x, y), _) = word(&rig, 0, "this");
    rig.click(x, y);
    assert_eq!(rig.program.events.last(), Some(&Event::Mark(1)));
    let look = Look {
        dark: true,
        ..Look::default()
    };
    act(&mut rig, |v| v.set_look(look));
    sharp(&mut rig);
    assert_eq!(rig.colour(200., 20.), [0x1f, 0x1d, 0x2e]);
    rig.shot("dark");
}

#[test]
fn a_file_that_changes_is_read_again_in_place() {
    let (dir, mut rig) = book(&pages(4));
    act(&mut rig, |v| v.go_to_page(2));
    std::fs::write(dir.path().join("book.pdf"), pages(8).bytes()).unwrap();
    act(&mut rig, |v| v.reload());
    rig.until("the new pages", |r| r.viewer.page_count() == 8);
    sharp(&mut rig);
    assert_eq!(rig.program.viewer.page(), 2);
    // half written: the old pages stay
    std::fs::write(dir.path().join("book.pdf"), "%PDF-1.7\n").unwrap();
    act(&mut rig, |v| v.reload());
    std::thread::sleep(std::time::Duration::from_millis(300));
    rig.turn();
    assert_eq!(rig.program.viewer.page_count(), 8);
}

#[test]
fn a_locked_file_asks_and_a_broken_one_says_so() {
    let locked = Path::new(env!("CARGO_MANIFEST_DIR")).join("helper/tests/locked.pdf");
    let rig = open(&locked, Options::default());
    assert_eq!(rig.program.viewer.locked(), Some(false));
    let options = |word: &str| Options {
        password: Some(word.to_owned().into()),
        ..Options::default()
    };
    assert_eq!(open(&locked, options("no")).program.viewer.locked(), Some(true));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.pdf");
    std::fs::write(&path, "hello").unwrap();
    let rig = open(&path, Options::default());
    assert_eq!(rig.program.viewer.error(), Some(&Error::NotPdf));
    assert_eq!(rig.program.events, [Event::Failed(Error::NotPdf)]);
}

/// How long a reader waits, on real files: `LECTERN_BOOKS=folder cargo test --release -p
/// hecate-lectern --test viewer -- --ignored --nocapture waits`.
#[test]
#[ignore = "times real files"]
fn waits() {
    let folder = std::env::var_os("LECTERN_BOOKS").expect("$LECTERN_BOOKS names a folder of PDF files");
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    for path in files {
        // once to have the file and the helper in memory
        for warm in [false, true] {
            let began = Instant::now();
            rig::helper();
            let (viewer, task) = Viewer::open(&path, Options::default());
            let reader = Reader {
                viewer,
                events: vec![],
            };
            let mut rig = Rig::new(reader, task, Size::new(1100., 900.), 1.);
            rig.until("it is open, or not", |r| !r.viewer.is_opening());
            if rig.program.viewer.document().is_none() {
                break;
            }
            sharp(&mut rig);
            let first = began.elapsed();
            if !warm {
                continue;
            }
            let (mut key, mut still) = (Duration::ZERO, vec![]);
            for n in 0..40 {
                let pressed = Instant::now();
                act(&mut rig, |v| v.scroll_screens(if n % 8 == 7 { 20. } else { 0.5 }));
                key = key.max(pressed.elapsed());
                sharp(&mut rig);
                still.push(pressed.elapsed());
            }
            still.sort();
            println!(
                "{:>40} {:5} pages: first {first:4.0?}, key at most {key:.1?}, sharp {:.0?} (median), {:.0?} (most)",
                path.file_name().unwrap().to_string_lossy(),
                rig.program.viewer.page_count(),
                still[still.len() / 2],
                still[still.len() - 1],
            );
        }
    }
}
