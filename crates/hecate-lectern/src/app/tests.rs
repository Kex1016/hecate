//! The whole app without a window: files are opened, keys pressed and what comes of it looked at.

#[path = "../../tests/rig/mod.rs"]
mod rig;

use std::path::{Path, PathBuf};

use haiiro_iced::iced::{Element, Size, Task};
use haiiro_iced::pad::route::Routed;
use haiiro_iced::pad::{Cmd, Dir, Kind};
use rig::pdf::{FONT, Pdf};
use rig::{Program, Rig};

use super::keys::Tab;
use super::pad::Pane;
use super::state::Store;
use super::*;

impl Program for App {
    type Message = Message;
    fn view(&self) -> Element<'_, Message> {
        App::view(self)
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        App::update(self, message)
    }
}

type Desk = Rig<App>;

/// A home of its own.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Home {
        rig::helper();
        Home(tempfile::tempdir().unwrap())
    }

    fn dirs(&self) -> Dirs {
        Dirs {
            home: self.0.path().into(),
            config: self.0.path().join("config"),
            state: self.0.path().join("state"),
        }
    }

    fn file(&self, name: &str, pdf: &Pdf) -> PathBuf {
        self.bytes(name, &pdf.bytes())
    }

    fn bytes(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn start(&self, files: &[&Path], size: Size) -> Desk {
        let files = files.iter().map(|f| f.to_path_buf()).collect();
        let (app, task) = App::new(files, self.dirs());
        let mut desk = Rig::new(app, task, size, 1.);
        desk.say(Message::Resized(size));
        desk
    }

    /// Opens files and waits for the first to be drawn.
    fn open(&self, files: &[&Path]) -> Desk {
        let mut desk = self.start(files, Size::new(1280., 800.));
        drawn(&mut desk);
        desk
    }
}

fn drawn(desk: &mut Desk) {
    desk.until("the page", |a| a.viewer().is_some_and(|v| v.drawing().is_none()));
}

/// One key, as the keymap writes it.
fn press(desk: &mut Desk, key: &str) {
    hold(desk, key, false);
    desk.say(Message::KeyUp(PHYSICAL));
    desk.turn();
}

const PHYSICAL: keyboard::key::Physical = keyboard::key::Physical::Code(keyboard::key::Code::KeyA);

fn hold(desk: &mut Desk, key: &str, repeat: bool) {
    let key = hecate_keys::Key::parse(key).unwrap();
    desk.say(Message::Key(Press {
        key: Some(key),
        physical: PHYSICAL,
        repeat,
    }));
    desk.turn();
}

/// A key as the window gets it, for the field that has the keys.
fn letter(c: &str) -> iced::Event {
    let key = keyboard::Key::Character(c.into());
    iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: PHYSICAL,
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: Some(c.into()),
        repeat: false,
    })
}

fn keys(desk: &mut Desk, keys: &str) {
    for key in keys.split(' ') {
        press(desk, key);
    }
}

fn write(desk: &mut Desk, text: &str) {
    desk.say(Message::Typed(Zeroizing::new(text.to_owned())));
}

/// Waits until a page is there: links and chapters are looked up in the file first.
#[track_caller]
fn arrive(desk: &mut Desk, page: u32) {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while self::page(desk) != page {
        desk.turn();
        let now = self::page(desk);
        assert!(std::time::Instant::now() < end, "on page {now}, not {page}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn save_as(desk: &mut Desk, path: &Path) {
    desk.until("a name for it", |a| matches!(a.prompt, Some(Prompt::Save { .. })));
    write(desk, &path.display().to_string());
}

fn page(desk: &Desk) -> u32 {
    desk.program.viewer().unwrap().page()
}

fn said(desk: &Desk) -> String {
    let notice = desk.program.notice.as_ref();
    notice.map(|n| n.text.clone()).unwrap_or_default()
}

/// Chapters of ten pages each; the second has two parts.
fn novel(pages: u32) -> Pdf {
    let mut pdf = Pdf::new();
    let mut numbers = vec![];
    for n in 1..=pages {
        let line = format!("Page {n} of the walk past the lantern");
        let lines = [line.as_str(), "a second line of words", "owl moth fern"];
        numbers.push(pdf.text_page("", &lines));
    }
    if pages <= 20 {
        return pdf;
    }
    let root = pdf.next();
    let to = |page: u32| format!("/Dest [{} 0 R /XYZ 0 280 null]", numbers[page as usize]);
    pdf.add(format!(
        "<< /Type /Outlines /First {} 0 R /Last {} 0 R /Count 3 >>",
        root + 1,
        root + 5
    ));
    pdf.add(format!(
        "<< /Title (Evening) /Parent {root} 0 R /Next {} 0 R {} >>",
        root + 2,
        to(0)
    ));
    pdf.add(format!(
        "<< /Title (Midnight) /Parent {root} 0 R /Prev {} 0 R /Next {} 0 R /First {} 0 R /Last {} 0 R /Count -2 {} >>",
        root + 1, root + 5, root + 3, root + 4, to(10)
    ));
    pdf.add(format!(
        "<< /Title (Owls) /Parent {} 0 R /Next {} 0 R {} >>",
        root + 2,
        root + 4,
        to(12)
    ));
    pdf.add(format!(
        "<< /Title (Moths) /Parent {} 0 R /Prev {} 0 R {} >>",
        root + 2,
        root + 3,
        to(15)
    ));
    pdf.add(format!(
        "<< /Title (Dawn) /Parent {root} 0 R /Prev {} 0 R {} >>",
        root + 2,
        to(20)
    ));
    pdf.catalog = format!("/Outlines {root} 0 R");
    pdf
}

fn form() -> Pdf {
    let mut pdf = Pdf::new();
    let first = pdf.next() + 2;
    let all: Vec<String> = (first..first + 4).map(|n| format!("{n} 0 R")).collect();
    pdf.text_page(&format!("/Annots [{}]", all.join(" ")), &["A form"]);
    let da = "/Type /Annot /Subtype /Widget /DA (/F1 10 Tf 0 g) /F 4";
    for (kind, rect) in [
        ("/FT /Tx /T (name) /TU (Your name)", "20 200 120 220"),
        ("/FT /Tx /T (story) /Ff 4096", "20 140 120 190"),
        (
            "/FT /Ch /Ff 131072 /T (land) /Opt [(Norway) (Sweden) (Finland)]",
            "20 110 120 130",
        ),
        ("/FT /Tx /T (secret) /Ff 8192", "20 80 120 100"),
    ] {
        pdf.add(format!("<< {da} {kind} /Rect [{rect}] >>"));
    }
    pdf.catalog = format!("/AcroForm << /Fields [{}] /DR {FONT} >>", all.join(" "));
    pdf
}

fn ready_form(desk: &mut Desk) {
    desk.until("the fields", |a| {
        a.viewer()
            .is_some_and(|v| v.fields().count() == 4 && v.drawing().is_none())
    });
}

#[test]
fn a_book_opens_with_its_contents_and_is_read_by_key() {
    let home = Home::new();
    let book = home.file("books/night-walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    assert!(desk.program.rail_open());
    assert_eq!(desk.program.doc().unwrap().chapter, Some(0));
    desk.shot("app-read");
    keys(&mut desk, "l l");
    assert_eq!(page(&desk), 2);
    keys(&mut desk, "1 2 G");
    assert_eq!(page(&desk), 11);
    assert_eq!(desk.program.doc().unwrap().chapter, Some(1));
    press(&mut desk, "H");
    assert_eq!(page(&desk), 2);
    press(&mut desk, "L");
    assert_eq!(page(&desk), 11);
    // a number that is no page says so
    keys(&mut desk, "9 9 G");
    assert_eq!(page(&desk), 11);
    assert!(said(&desk).contains("the last is 30"), "{}", said(&desk));
    press(&mut desk, "G");
    assert_eq!(page(&desk), 29);
    keys(&mut desk, "g g");
    assert_eq!(page(&desk), 0);
    // marks
    keys(&mut desk, "l l l M a g g ' a");
    assert_eq!(page(&desk), 3);
    keys(&mut desk, "' z");
    assert!(said(&desk).contains('z'), "{}", said(&desk));
}

#[test]
fn the_contents_are_walked_unfolded_and_followed() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    keys(&mut desk, "t j l j");
    assert_eq!(desk.program.mode, Mode::Rail);
    desk.shot("app-contents");
    press(&mut desk, "<Space>");
    arrive(&mut desk, 12);
    assert_eq!(desk.program.mode, Mode::Rail);
    keys(&mut desk, "j <Enter>");
    arrive(&mut desk, 15);
    assert_eq!(desk.program.mode, Mode::Read);
    // the pages, small
    press(&mut desk, "T");
    assert_eq!(desk.program.doc().unwrap().rail.tab, Tab::Pages);
    desk.until("the small pages", |a| {
        a.viewer().is_some_and(|v| (10..18).all(|p| v.thumb(p).is_some()))
    });
    desk.shot("app-pages");
    keys(&mut desk, "k k <Enter>");
    assert_eq!(page(&desk), 11);
}

#[test]
fn where_it_was_left_is_kept() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    keys(&mut desk, "1 8 G M x D");
    press(&mut desk, "q");
    desk.until_closed();
    assert_eq!(Store::new(&home.dirs().state).recent().len(), 1);
    drop(desk);

    // without a file, what was read is listed
    let mut desk = home.start(&[], Size::new(1280., 800.));
    desk.until("the list", |a| !a.recent.is_empty());
    desk.shot("app-recent");
    press(&mut desk, "<Enter>");
    drawn(&mut desk);
    assert_eq!(page(&desk), 17);
    assert!(desk.program.viewer().unwrap().look().dark);
    assert!(desk.program.doc().unwrap().resumed.is_some());
    keys(&mut desk, "g g ' x");
    assert_eq!(page(&desk), 17);
}

#[test]
fn words_are_found_and_the_list_goes_away_again() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    press(&mut desk, "/");
    write(&mut desk, "page 2");
    desk.say(Message::Submit);
    desk.until("the matches", |a| {
        a.viewer()
            .unwrap()
            .find()
            .is_some_and(|f| f.is_done() && f.total() == 11)
    });
    assert_eq!(page(&desk), 1);
    assert_eq!(desk.program.doc().unwrap().rail.tab, Tab::Found);
    drawn(&mut desk);
    desk.shot("app-find");
    press(&mut desk, "n");
    assert_eq!(page(&desk), 19);
    keys(&mut desk, "<Esc>");
    assert!(desk.program.viewer().unwrap().find().is_none());
    assert_eq!(desk.program.doc().unwrap().rail.tab, Tab::Contents);

    // from the middle on: the list has the matches before it too
    keys(&mut desk, "1 5 G /");
    write(&mut desk, "page 2");
    desk.say(Message::Submit);
    desk.until("the matches", |a| {
        a.viewer().unwrap().find().is_some_and(|f| f.is_done())
    });
    assert_eq!(page(&desk), 19);
    assert_eq!(desk.program.doc().unwrap().rail.found, 1);
    press(&mut desk, "<Esc>");

    press(&mut desk, "/");
    write(&mut desk, "dragon");
    desk.say(Message::Submit);
    desk.until("the end", |a| {
        a.viewer().unwrap().find().is_some_and(|f| f.is_done())
    });
    desk.shot("app-find-nothing");
}

/// Marks the second line's first two words with a note.
fn noted(desk: &mut Desk, words: &str) {
    desk.until("the text", |a| a.viewer().unwrap().text(0).is_some());
    keys(desk, "v j 0 <Space> w w");
    desk.turn();
    desk.shot("app-select");
    press(desk, "c");
    assert!(matches!(desk.program.prompt, Some(Prompt::Note { .. })));
    write(desk, words);
    desk.shot("app-note-prompt");
    desk.say(Message::Submit);
    desk.until("the note", |a| {
        a.docs[0].notes.len() == 1 && a.unwritten.is_empty()
    });
}

#[test]
fn a_note_is_written_kept_coloured_and_removed() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    noted(&mut desk, "why a second one?");
    let note = desk.program.docs[0].notes[0].clone();
    assert_eq!(note.note, "why a second one?");
    assert!(note.quote.starts_with("a second"), "{}", note.quote);
    let id = note.id;
    keys(&mut desk, "<Esc> a <Enter>");
    assert_eq!(desk.program.mode, Mode::Note(id));
    drawn(&mut desk);
    desk.shot("app-note");
    press(&mut desk, "3");
    desk.until("the colour", |a| a.unwritten.is_empty());
    drop(desk);

    let mut desk = home.open(&[&book]);
    desk.until("the notes", |a| a.docs[0].notes.len() == 1);
    let kept = &desk.program.docs[0].notes[0];
    assert_eq!(Colour::from(kept.colour), Colour::Rose);
    // a copy has them inside
    press(&mut desk, "s");
    let copy = home.0.path().join("copies/with notes.pdf");
    std::fs::create_dir(copy.parent().unwrap()).unwrap();
    save_as(&mut desk, &copy);
    desk.shot("app-save");
    desk.say(Message::Submit);
    desk.until("the copy", |a| a.prompt.is_none());
    assert!(copy.exists(), "{}", said(&desk));
    let inside = std::fs::read(&copy).unwrap();
    assert!(inside.windows(10).any(|w| w == b"/Highlight"));
    // the file itself is as it was
    assert_eq!(std::fs::read(&book).unwrap(), novel(30).bytes());

    keys(&mut desk, "a d");
    desk.until("it to go", |a| {
        a.docs[0].notes.is_empty() && a.unwritten.is_empty()
    });
}

#[test]
fn notes_move_with_their_words() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    noted(&mut desk, "here");
    drop(desk);
    // the same book with two more pages in front
    let mut longer = Pdf::new();
    longer.text_page("", &["A new title page"]);
    longer.text_page("", &["And a preface"]);
    for n in 1..=5 {
        let line = format!("Page {n} of the walk past the lantern");
        longer.text_page("", &[&line, "a second line of words", "owl moth fern"]);
    }
    home.file("walks.pdf", &longer);
    let mut desk = home.open(&[&book]);
    desk.until("the note to be placed", |a| {
        a.docs[0].notes.first().is_some_and(|n| n.page == 2)
    });
}

/// All that is kept about the files, as one text.
fn kept(home: &Home) -> String {
    let dir = home.0.path().join("state/hecate-lectern");
    let notes = std::fs::read_dir(dir.join("notes"))
        .into_iter()
        .flatten()
        .flatten();
    let files = notes.map(|e| e.path()).chain([dir.join("places.json")]);
    files.filter_map(|f| std::fs::read_to_string(f).ok()).collect()
}

fn close(mut desk: Desk) {
    press(&mut desk, "q");
    desk.until_closed();
}

#[test]
fn a_copy_that_was_opened_leaves_the_notes_with_the_original() {
    let home = Home::new();
    let book = home.file("thesis.pdf", &novel(5));
    let mut desk = home.open(&[&book]);
    noted(&mut desk, "important");
    close(desk);
    let copy = home.0.path().join("backup.pdf");
    std::fs::copy(&book, &copy).unwrap();
    let desk = home.open(&[&copy]);
    assert_eq!(desk.program.docs[0].notes.len(), 1);
    close(desk);
    // LaTeX makes it anew
    home.file("thesis.pdf", &novel(6));
    let mut desk = home.open(&[&book]);
    desk.until("the notes to be placed", |a| {
        a.unwritten.is_empty() && a.docs[0].placed_in == a.docs[0].fingerprint
    });
    assert_eq!(desk.program.docs[0].notes[0].note, "important");
    assert!(!desk.program.docs[0].notes[0].lost);
}

#[test]
fn quitting_writes_all_notes_first() {
    let home = Home::new();
    let books = ["a.pdf", "b.pdf"].map(|name| home.file(name, &novel(if name == "a.pdf" { 5 } else { 6 })));
    let mut desk = home.open(&[&books[0], &books[1]]);
    desk.until("the text", |a| a.viewer().unwrap().text(0).is_some());
    let viewer = desk.program.docs[0].viewer.as_mut().unwrap();
    viewer.start_caret();
    viewer.select_page();
    let part = viewer.selected_parts().unwrap().remove(0);
    // all before the disk has answered once
    for _ in 0..30 {
        let note = super::notes::made(part.clone(), Colour::Gold, "x", 1);
        let task = desk
            .program
            .change_notes(0, super::state::Change::Put(Box::new(note)));
        desk.run(task);
    }
    // one file is closed, then the window
    press(&mut desk, "q");
    drawn(&mut desk);
    close(desk);
    assert_eq!(kept(&home).matches("\"quote\"").count(), 30);
}

#[test]
fn the_words_of_a_locked_file_are_not_kept() {
    let home = Home::new();
    let bytes = include_bytes!("../../tests/locked-novel.pdf");
    let book = home.bytes("locked.pdf", bytes);
    let unlocked = || {
        let mut desk = home.start(&[&book], Size::new(1280., 800.));
        desk.until("the lock", App::is_locked);
        write(&mut desk, "secret");
        desk.say(Message::Submit);
        drawn(&mut desk);
        desk
    };
    let mut desk = unlocked();
    noted(&mut desk, "mine");
    let doc = &desk.program.docs[0];
    let words = doc.quote(&doc.notes[0]);
    assert!(words.starts_with("a second"), "{words}");
    let rects = doc.notes[0].rects.clone();
    close(desk);
    let kept = kept(&home);
    assert!(kept.contains("mine") && !kept.contains("second"), "{kept}");
    // nothing says where the words went when the file changes, so the highlights stay in their place
    home.bytes("locked.pdf", &[&bytes[..], b"\n%\n"].concat());
    let mut desk = unlocked();
    desk.until("the notes to be placed", |a| {
        a.unwritten.is_empty() && a.docs[0].placed_in == a.docs[0].fingerprint
    });
    let note = &desk.program.docs[0].notes[0];
    assert_eq!((note.lost, &note.rects), (false, &rects));
    assert!(said(&desk).contains("look whether"), "{}", said(&desk));
}

/// Another program writes the file over in its place: what was filled in fits nowhere any more.
#[test]
fn nothing_is_called_saved_that_is_not_in_the_copy() {
    let home = Home::new();
    let file = home.file("form.pdf", &form());
    let mut desk = home.open(&[&file]);
    ready_form(&mut desk);
    keys(&mut desk, "<Enter> <Enter>");
    write(&mut desk, "Ada Lovelace");
    desk.say(Message::Submit);
    desk.until("it to be in", |a| a.docs[0].unsaved);
    let other = String::from_utf8(form().bytes()).unwrap();
    std::fs::write(
        &file,
        other.replace("/T (name) /TU (Your name)", "/T (name) /Ff 1 /TU (Yours)"),
    )
    .unwrap();
    desk.say(Message::Touched(file.clone()));
    desk.until("the change", |a| a.docs[0].stale);
    press(&mut desk, "<Esc>");
    press(&mut desk, "s");
    let copy = home.0.path().join("copy.pdf");
    save_as(&mut desk, &copy);
    desk.say(Message::Submit);
    desk.until("the answer", |a| {
        matches!(&a.prompt, Some(Prompt::Save { error: Some(_), .. }))
    });
    desk.shot("app-save-not");
    assert!(!copy.exists() && desk.program.docs[0].unsaved);
    // and a copy from before the last thing that was filled in is no reason to forget that
    let fills = desk.program.docs[0].fills;
    desk.say(Message::Saved(1, fills - 1, Ok(copy.clone())));
    assert!(desk.program.docs[0].unsaved);
    desk.say(Message::Saved(1, fills, Ok(copy)));
    assert!(!desk.program.docs[0].unsaved);
}

#[test]
fn a_form_is_filled_in_and_closing_warns_once() {
    let home = Home::new();
    let path = home.file("form.pdf", &form());
    let mut desk = home.open(&[&path]);
    ready_form(&mut desk);
    press(&mut desk, "<Enter>");
    assert_eq!(desk.program.mode, Mode::Form);
    desk.shot("app-form");
    press(&mut desk, "<Enter>");
    assert!(matches!(desk.program.prompt, Some(Prompt::Field { .. })));
    write(&mut desk, "Ada Lovelace");
    desk.say(Message::Submit);
    desk.until("the name", |a| a.viewer().unwrap().filled().0 == 1);
    // the next field takes several lines, where enter is one more of them
    keys(&mut desk, "<Tab> <Enter>");
    assert!(matches!(
        desk.program.prompt,
        Some(Prompt::Field { lines: true, .. })
    ));
    write(&mut desk, "one\ntwo");
    desk.shot("app-form-lines");
    press(&mut desk, "<Tab>");
    assert!(desk.program.prompt.is_none(), "a list opens when asked");
    desk.until("the story", |a| a.viewer().unwrap().filled().0 == 2);
    press(&mut desk, "<Enter>");
    assert!(matches!(desk.program.prompt, Some(Prompt::Pick { .. })));
    desk.shot("app-form-pick");
    keys(&mut desk, "<Down> <Enter>");
    desk.until("the land", |a| a.viewer().unwrap().filled().0 == 3);
    press(&mut desk, "<Esc>");
    assert_eq!(desk.program.mode, Mode::Read);
    press(&mut desk, "q");
    assert_eq!(desk.program.docs.len(), 1);
    assert!(!said(&desk).is_empty());
    // a held key is no second answer
    hold(&mut desk, "q", true);
    assert!(!desk.program.leaving);
    desk.say(Message::KeyUp(PHYSICAL));
    // saved, there is nothing left to warn about
    press(&mut desk, "s");
    let copy = home.0.path().join("filled.pdf");
    save_as(&mut desk, &copy);
    desk.say(Message::Submit);
    desk.until("the copy", |a| a.prompt.is_none());
    assert!(copy.exists());
    press(&mut desk, "q");
    desk.until_closed();
}

#[test]
fn a_file_that_is_there_is_not_written_over() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(3));
    let other = home.bytes("other.pdf", b"mine");
    let mut desk = home.open(&[&book]);
    press(&mut desk, "s");
    save_as(&mut desk, &other);
    desk.say(Message::Submit);
    desk.until("the answer", |a| {
        matches!(&a.prompt, Some(Prompt::Save { error: Some(_), .. }))
    });
    assert_eq!(std::fs::read(&other).unwrap(), b"mine");
    desk.shot("app-save-taken");
}

#[test]
fn links_out_of_the_file_show_their_whole_address() {
    let home = Home::new();
    let mut pdf = Pdf::new();
    pdf.text_page(
        "/Annots [<< /Type /Annot /Subtype /Link /Rect [20 200 120 220] /Border [0 0 0] \
         /A << /S /URI /URI (https://haiiro.example/a?b=c) >> >>]",
        &["a link"],
    );
    let path = home.file("link.pdf", &pdf);
    let mut desk = home.open(&[&path]);
    desk.until("the links", |a| a.viewer().unwrap().page_items(0).is_some());
    press(&mut desk, "f");
    assert_eq!(desk.program.mode, Mode::Link);
    desk.shot("app-links");
    press(&mut desk, "a");
    let Some(Prompt::Address(address)) = &desk.program.prompt else {
        panic!("{:?}", desk.program.prompt);
    };
    assert_eq!(address, "https://haiiro.example/a?b=c");
    desk.shot("app-address");
    // the key that is still held down doesn't open it
    hold(&mut desk, "<Enter>", true);
    assert!(desk.program.prompt.is_some());
    desk.say(Message::KeyUp(PHYSICAL));
    press(&mut desk, "<Esc>");
    assert!(desk.program.prompt.is_none());
}

/// Somebody decides by the address, and the end of a site's name says whose it is.
#[test]
fn the_end_of_a_long_address_is_on_screen() {
    let home = Home::new();
    let front = [
        "signin".repeat(10),
        "account".repeat(8),
        "session".repeat(8),
        "x".repeat(40),
    ]
    .join(".");
    let site = |end: &str| format!("https://www.bank.example.{front}.{end}/");
    let long = format!("https://a.example/{}", "b".repeat(8000));
    let shown = |address: &str, size: Size, name: &str| {
        let mut pdf = Pdf::new();
        let link = "/Type /Annot /Subtype /Link /Rect [20 200 120 220]";
        pdf.text_page(
            &format!("/Annots [<< {link} /A << /S /URI /URI ({address}) >> >>]"),
            &["a link"],
        );
        let path = home.file("link.pdf", &pdf);
        let mut desk = home.start(&[&path], size);
        desk.until("the links", |a| {
            a.viewer().is_some_and(|v| v.page_items(0).is_some())
        });
        drawn(&mut desk);
        keys(&mut desk, "f a");
        assert!(matches!(&desk.program.prompt, Some(Prompt::Address(a)) if a == address));
        desk.shot(name);
        desk.pixels().2
    };
    for (width, height) in [(1280., 800.), (640., 480.), (480., 320.)] {
        let size = Size::new(width, height);
        let of = |end: &str| shown(&site(end), size, &format!("app-address-{width}"));
        // one letter of the name's end makes a difference that is seen
        assert!(of("evil.example") != of("evil.examplf"), "{width}");
        shown(&long, size, &format!("app-address-long-{width}"));
    }
}

#[test]
fn broken_and_locked_files_say_so_and_the_window_stays() {
    let home = Home::new();
    let bad = home.bytes("bad.pdf", b"this is a letter, not a PDF");
    let gone = home.0.path().join("gone.pdf");
    let locked = home.bytes("locked.pdf", include_bytes!("../../helper/tests/locked.pdf"));
    let good = home.file("good.pdf", &novel(3));
    let mut desk = home.start(&[&bad, &gone, &locked, &good], Size::new(1280., 800.));
    let failed = |a: &App| {
        let doc = a.doc().unwrap();
        doc.missing.is_some() || doc.viewer.as_ref().is_some_and(|v| v.error().is_some())
    };
    desk.until("the error", failed);
    desk.shot("app-broken");
    press(&mut desk, "<Tab>");
    desk.until("the error", failed);
    press(&mut desk, "<Tab>");
    desk.until("the lock", App::is_locked);
    desk.shot("app-locked");
    write(&mut desk, "wrong");
    desk.say(Message::Submit);
    desk.until("the answer", |a| a.doc().unwrap().wrong);
    write(&mut desk, "secret");
    desk.say(Message::Submit);
    drawn(&mut desk);
    press(&mut desk, "<Tab>");
    drawn(&mut desk);
    assert_eq!(desk.program.docs.len(), 4);
    desk.shot("app-tabs");
}

#[test]
fn a_file_changed_by_another_program_is_read_again() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    keys(&mut desk, "5 G");
    home.file("walks.pdf", &novel(25));
    desk.say(Message::Touched(book.clone()));
    desk.until("the new one", |a| {
        a.viewer()
            .is_some_and(|v| v.page_count() == 25 && v.drawing().is_none())
    });
    assert_eq!(page(&desk), 4);
}

#[test]
fn every_key_is_listed_and_facts_are_shown() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    press(&mut desk, "~");
    assert!(desk.program.help);
    desk.shot("app-help");
    press(&mut desk, "<Esc>");
    assert!(!desk.program.help);
    press(&mut desk, "i");
    desk.turn();
    desk.shot("app-facts");
    keys(&mut desk, "i d");
    drawn(&mut desk);
    desk.shot("app-spread");
}

#[test]
fn letters_typed_before_the_field_has_the_keys_are_kept() {
    let home = Home::new();
    let book = home.file("book.pdf", &novel(6));
    let mut desk = home.open(&[&book]);
    keys(&mut desk, "/ w o x");
    let words = |desk: &Desk| match &desk.program.prompt {
        Some(Prompt::Find(words)) => words.clone(),
        _ => panic!("not finding"),
    };
    assert_eq!(words(&desk), "wox");
    // the field has them now, and goes on where the letters ended
    desk.events(&[letter("d")]);
    assert_eq!(words(&desk), "woxd");
    // what the keymap has for the prompt still does its thing
    press(&mut desk, "<Esc>");
    assert!(desk.program.prompt.is_none());
}

#[test]
fn a_finger_uses_the_list_and_the_line() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    // the second line of the contents
    desk.finger(1, 'd', 100., 106.);
    desk.finger(1, 'u', 100., 106.);
    arrive(&mut desk, 10);
    // near the end of the line at the right
    desk.finger(1, 'd', 1268., 740.);
    desk.finger(1, 'u', 1268., 740.);
    desk.turn();
    assert!(page(&desk) > 26, "{}", page(&desk));
}

#[test]
fn everything_fits_a_small_window_with_the_largest_text() {
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let paper = home.file("form.pdf", &form());
    // 1366x768 with the text at 150%
    let size = Size::new(1366. / 1.5, 768. / 1.5);
    let mut desk = home.start(&[&book, &paper], size);
    drawn(&mut desk);
    desk.shot("small-read");
    press(&mut desk, "t");
    desk.shot("small-contents");
    keys(&mut desk, "<Esc> ~");
    desk.shot("small-help");
    keys(&mut desk, "<Esc> <Tab>");
    ready_form(&mut desk);
    keys(&mut desk, "<Enter>");
    desk.shot("small-form");
}

fn pad(desk: &mut Desk, cmds: &[Cmd]) {
    for cmd in cmds {
        desk.say(Message::Pad(Routed::Cmd(cmd.clone())));
        desk.turn();
    }
}

#[test]
fn a_pad_reads_and_goes_places() {
    use Cmd::{A, B, Move, Tab as Shoulder, Y};
    let home = Home::new();
    let book = home.file("walks.pdf", &novel(30));
    let mut desk = home.open(&[&book]);
    desk.say(Message::Pad(Routed::On(Kind::X360)));
    desk.turn();
    drawn(&mut desk);
    desk.shot("pad-read");
    pad(&mut desk, &[Shoulder(1), Shoulder(1)]);
    assert_eq!(page(&desk), 2);
    // the second line of what it can do is not the first
    pad(&mut desk, &[Y]);
    assert!(matches!(desk.program.pad.pane, Some(Pane::Actions(0))));
    desk.shot("pad-actions");
    pad(&mut desk, &[Move(Dir::Up), Move(Dir::Down), A]);
    assert!(matches!(desk.program.pad.pane, Some(Pane::Digits(..))));
    // a digit more, from 03 to 13
    pad(&mut desk, &[Move(Dir::Left), Move(Dir::Up)]);
    desk.shot("pad-digits");
    pad(&mut desk, &[A]);
    assert_eq!(page(&desk), 12);
    pad(&mut desk, &[B]);
    pad(&mut desk, &[Cmd::X]);
    assert!(matches!(desk.program.pad.pane, Some(Pane::Contents)));
    desk.shot("pad-contents");
    pad(&mut desk, &[Move(Dir::Up), Move(Dir::Up), Move(Dir::Up), A]);
    arrive(&mut desk, 0);
    // on the desktop again, nothing of it is left
    desk.say(Message::Pad(Routed::Off));
    assert!(desk.program.pad.pane.is_none() && desk.program.pad.on.is_none());
}

#[test]
fn a_pad_fills_in_a_form() {
    use Cmd::{A, B, Move};
    let home = Home::new();
    let path = home.file("form.pdf", &form());
    let mut desk = home.open(&[&path]);
    ready_form(&mut desk);
    desk.say(Message::Pad(Routed::On(Kind::X360)));
    press(&mut desk, "<Enter>");
    pad(&mut desk, &[Move(Dir::Down), Move(Dir::Down), A]);
    assert!(matches!(desk.program.prompt, Some(Prompt::Pick { .. })));
    pad(&mut desk, &[Move(Dir::Down), A]);
    desk.until("the land", |a| a.viewer().unwrap().filled().0 == 1);
    desk.shot("pad-form");
    pad(&mut desk, &[B]);
    assert_eq!(desk.program.mode, Mode::Read);
}
