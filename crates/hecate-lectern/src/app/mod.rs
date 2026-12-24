//! Lectern's window: the open files, what the keys do, and what is drawn around the page.
//!
//! The page itself is the library's [`Viewer`]. Here are its files (`Doc`), the keys (`keys`,
//! `update`), the lists at the left (`rail`), the document line (`line`), the rest of the window
//! (`view`), the pad (`pad`), and what is kept between two runs (`state`, `notes`).

pub mod config;
mod files;
mod keys;
mod line;
mod notes;
mod pad;
mod rail;
mod state;
#[cfg(test)]
mod tests;
mod update;
mod view;
mod watch;
mod when;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced::keyboard::key::Physical;
use haiiro_iced::iced::{self, Point, Size, Subscription, Task, event, keyboard, window};
use haiiro_iced::{Ink, access};
use hecate_keys::{Key, Keymap};
use hecate_lectern::engine::{self, Choices, SearchOptions};
use hecate_lectern::viewer::{Colour, Part};
use hecate_lectern::{Spot, Viewer};
use zeroize::Zeroizing;

use config::{Config, Dirs};
use keys::{Command, Tab};
use state::{Change, Entry, Known, Note, Place, Store};

/// What the keys do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Read,
    Select,
    /// In the list at the left.
    Rail,
    Link,
    /// A note is open.
    Note(u64),
    Form,
}

/// Something is asked, at the bottom of the window.
#[derive(Debug)]
pub enum Prompt {
    Find(String),
    Save {
        name: String,
        error: Option<String>,
        saving: bool,
    },
    Note {
        on: NoteFor,
        words: String,
    },
    /// A field of the form that takes text.
    Field {
        page: u32,
        id: u32,
        value: Zeroizing<String>,
        secret: bool,
        lines: bool,
        longest: Option<usize>,
    },
    /// A field of the form with a list to pick from.
    Pick {
        options: Choices,
        at: usize,
        many: bool,
    },
    /// A link out of the file: the whole address, before it is opened.
    Address(String),
}

#[derive(Debug, Clone)]
pub enum NoteFor {
    /// Text that is marked now.
    Marked(Vec<Part>),
    Kept(u64),
}

/// The list at the left.
#[derive(Debug)]
pub struct Rail {
    pub tab: Tab,
    /// Where the arrows are in each list.
    contents: usize,
    page: u32,
    note: usize,
    found: usize,
    offset: f32,
    /// As tall as it was drawn last.
    height: f32,
    /// Chapters the reader opened or closed themselves, and which it was.
    folds: std::collections::HashMap<usize, bool>,
    /// The list that was there before something was found.
    before_found: Option<Tab>,
}

/// An open file.
pub struct Doc {
    pub id: u64,
    pub path: PathBuf,
    /// `None` until what is kept about the file is read.
    pub viewer: Option<Viewer>,
    /// It is being looked up.
    looking: bool,
    /// It couldn't even be looked at.
    missing: Option<String>,
    fingerprint: String,
    /// What the file was like on disk when it was read.
    stamp: Option<watch::Stamp>,
    bytes: u64,
    /// What it is kept under, and what it would be if that belonged to another file.
    entry: String,
    fresh: String,
    real: PathBuf,
    marks: BTreeMap<char, Place>,
    notes: Vec<Note>,
    /// The file changed since the notes were placed.
    misplaced: bool,
    /// They are from an earlier time, and weren't looked for in the file yet.
    from_before: bool,
    /// The fingerprint of the file as it was when they were placed.
    placed_in: String,
    /// It was opened with a password: the words that are highlighted aren't kept.
    secret: bool,
    rail: Rail,
    /// The chapter the page is in, a line of the contents.
    chapter: Option<usize>,
    /// The page that was read last time around.
    page: u32,
    /// It opened where the reader stopped, then.
    resumed: Option<i64>,
    /// The page the hint about a scan was shown on.
    scan: Option<u32>,
    password: Zeroizing<String>,
    wrong: bool,
    /// Something was filled in that isn't in any file yet, and closing was asked for once.
    unsaved: bool,
    /// How often something was filled in.
    fills: u64,
    warned: bool,
    /// It changed on disk, and reading it again would lose what was filled in.
    stale: bool,
    touched: u64,
}

/// Changes to a file's notes that aren't on disk yet. They are written one after the other, all that
/// wait at once, also when the file was closed meanwhile.
struct Unwritten {
    entry: Entry,
    changes: Vec<Change>,
    writing: bool,
}

#[derive(Debug)]
pub struct Notice {
    pub text: String,
    pub ink: Ink,
}

pub struct App {
    dirs: Dirs,
    config: Config,
    keymap: Keymap,
    store: Store,
    docs: Vec<Doc>,
    at: usize,
    ids: u64,
    unwritten: BTreeMap<u64, Unwritten>,
    /// Without a file: those that were read before, and the one the arrows are on.
    recent: Vec<Entry>,
    recent_at: usize,

    mode: Mode,
    prompt: Option<Prompt>,
    /// `M` or `'` waits for its letter: whether it sets the mark.
    letter: Option<bool>,
    pending: Vec<Key>,
    count: String,
    /// What was typed of a link's letters.
    typed: String,
    /// In `select`: the marking has begun.
    anchored: bool,
    options: SearchOptions,
    facts: bool,
    help: bool,
    notice: Option<Notice>,
    /// Counts what may be out of date when it comes: notices, waiting keys, keeping places.
    ticket: u64,
    keeping: bool,
    /// The list at the left was asked for, or sent away.
    rail_shown: Option<bool>,
    leaving: bool,
    /// The places in the files are kept, so what still has to be written are notes.
    places_kept: bool,

    size: Size,
    /// The window's pixels in a logical one, without the text size.
    scale: f32,
    fullscreen: bool,
    pad: pad::PadState,
}

/// A key that no field took.
#[derive(Debug, Clone)]
pub struct Press {
    key: Option<Key>,
    physical: Physical,
    repeat: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    Key(Press),
    KeyUp(Physical),
    /// The first key of `1`, which begins a number or is a key of its own.
    Waited(u64),
    Resized(Size),
    Scale(f32),
    CloseRequested,
    Dropped(PathBuf),

    Viewer(u64, hecate_lectern::Message),
    Known(u64, Result<Known, String>),
    Recent(Vec<Entry>),
    Notes(u64, Result<Vec<Note>, String>),
    /// The notes were looked for in the file as it is now.
    Placed(u64, Vec<Note>),
    Touched(PathBuf),
    /// A while after it was touched.
    Settled(u64, u64),
    Changed(u64, Result<(watch::Stamp, String), String>),

    Run(Command),
    ShowDoc(u64),
    ShowTab(Tab),
    RailGo(usize),
    RailFold(usize),
    RailScrolled(f32, f32),
    OpenRecent(usize),
    Line(f32, bool),
    NoteColour(Colour),

    Typed(Zeroizing<String>),
    Submit,
    Picked(usize),
    /// Yes or no to opening an address.
    Answer(bool),
    /// A field of the form was pressed in the list of them: its page and number.
    Field(u32, u32),
    Case,
    Word,
    SaveName(String),
    /// The file, and how often something was filled in before the copy was begun.
    Saved(u64, u64, Result<PathBuf, String>),
    Did(Result<(), String>),
    NoticeGone(u64),
    Keep(u64),
    Left,

    Pad(haiiro_iced::pad::route::Routed),
    PadTick,
    PadAct(usize),
    /// Nothing to do.
    Done,
}

impl Doc {
    fn new(id: u64, path: PathBuf) -> Doc {
        Doc {
            id,
            path,
            viewer: None,
            looking: false,
            missing: None,
            fingerprint: String::new(),
            stamp: None,
            bytes: 0,
            entry: String::new(),
            fresh: String::new(),
            real: PathBuf::new(),
            marks: BTreeMap::new(),
            notes: vec![],
            misplaced: false,
            from_before: false,
            placed_in: String::new(),
            secret: false,
            rail: Rail {
                tab: Tab::Contents,
                contents: 0,
                page: 0,
                note: 0,
                found: 0,
                offset: 0.,
                height: 0.,
                folds: Default::default(),
                before_found: None,
            },
            chapter: None,
            page: 0,
            resumed: None,
            scan: None,
            password: Zeroizing::default(),
            wrong: false,
            unsaved: false,
            fills: 0,
            warned: false,
            stale: false,
            touched: 0,
        }
    }

    /// The viewer, once its pages are there.
    fn open(&self) -> Option<&Viewer> {
        self.viewer.as_ref().filter(|v| v.document().is_some())
    }

    fn file_name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.to_string_lossy().into_owned(),
            |n| engine::one_line(&n.to_string_lossy(), 200),
        )
    }

    /// The number the reader knows a page by.
    fn page_name(&self, page: u32) -> String {
        let label = self.viewer.as_ref().and_then(|v| v.label(page));
        label.map_or_else(|| (page + 1).to_string(), str::to_owned)
    }

    fn note(&self, id: u64) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    /// What is highlighted. In a locked file it is read from the page, once that is there.
    fn quote(&self, note: &Note) -> String {
        if !note.quote.is_empty() {
            return note.quote.clone();
        }
        let text = self.viewer.as_ref().and_then(|v| v.text(note.page));
        text.filter(|t| !note.lost && note.to <= t.len())
            .map_or_else(String::new, |t| t.text(note.from..note.to))
    }

    /// What to keep about it.
    fn entry(&self, now: i64) -> Entry {
        let viewer = self.viewer.as_ref().filter(|v| v.document().is_some());
        Entry {
            id: self.entry.clone(),
            path: self.real.clone(),
            // until the notes are placed in a file that changed, they are the old one's
            fingerprint: self.placed_in.clone(),
            place: viewer.map_or_else(Place::default, |v| v.spot().into()),
            marks: self.marks.clone(),
            look: viewer.map(|v| v.look().into()),
            read: now,
            notes: self.notes.len(),
        }
    }
}

impl App {
    pub fn new(files: Vec<PathBuf>, dirs: Dirs) -> (App, Task<Message>) {
        let (config, mut wrong) = Config::load(&dirs);
        let keymap = keys::load(&dirs.config);
        wrong.extend(keymap.diagnostics().iter().map(|d| d.message.clone()));
        for w in &wrong {
            tracing::warn!("{w}");
        }
        let mut app = App {
            store: Store::new(&dirs.state),
            dirs,
            config,
            keymap,
            docs: vec![],
            at: 0,
            ids: 0,
            unwritten: BTreeMap::new(),
            recent: vec![],
            recent_at: 0,
            mode: Mode::Read,
            prompt: None,
            letter: None,
            pending: vec![],
            count: String::new(),
            typed: String::new(),
            anchored: false,
            options: SearchOptions::default(),
            facts: false,
            help: false,
            notice: None,
            ticket: 0,
            keeping: false,
            rail_shown: None,
            leaving: false,
            places_kept: false,
            size: Size::new(1280., 800.),
            scale: 1.,
            fullscreen: false,
            pad: pad::PadState::default(),
        };
        let mut tasks = vec![
            window::latest()
                .and_then(window::scale_factor)
                .map(Message::Scale),
        ];
        for file in files {
            app.add(file);
        }
        tasks.push(if app.docs.is_empty() {
            app.read_recent()
        } else {
            app.show(0)
        });
        if let Some(first) = wrong.first() {
            tasks.push(app.tell(first.clone(), Ink::Gold));
        }
        (app, Task::batch(tasks))
    }

    fn read_recent(&self) -> Task<Message> {
        let store = self.store.clone();
        Task::perform(files::beside(move || Ok(store.recent())), |r| {
            Message::Recent(r.unwrap_or_default())
        })
    }

    /// Adds a file without showing it. One that is open already stays the only one.
    fn add(&mut self, path: PathBuf) -> usize {
        if let Some(at) = self.docs.iter().position(|d| d.path == path) {
            return at;
        }
        self.ids += 1;
        self.docs.push(Doc::new(self.ids, path));
        self.docs.len() - 1
    }

    fn doc(&self) -> Option<&Doc> {
        self.docs.get(self.at)
    }

    fn doc_mut(&mut self) -> Option<&mut Doc> {
        self.docs.get_mut(self.at)
    }

    /// The viewer in front, once its pages are there.
    fn viewer(&self) -> Option<&Viewer> {
        self.doc()?.open()
    }

    /// The part of the keymap that counts now.
    fn section(&self) -> &'static str {
        if matches!(self.prompt, Some(Prompt::Find(_))) {
            return "find";
        }
        match self.mode {
            _ if self.docs.is_empty() => "rail",
            Mode::Read => "read",
            Mode::Select => "select",
            Mode::Rail => "rail",
            Mode::Link => "link",
            Mode::Note(_) => "note",
            Mode::Form => "form",
        }
    }

    fn is_locked(&self) -> bool {
        self.doc()
            .and_then(|d| d.viewer.as_ref())
            .is_some_and(|v| v.locked().is_some())
    }

    fn title(&self) -> String {
        match self.doc() {
            Some(doc) => format!("lectern: {}", doc.file_name()),
            None => "lectern".into(),
        }
    }

    /// Whether the list at the left is there: as asked for, or when there is room and something
    /// to show.
    fn rail_open(&self) -> bool {
        let Some(doc) = self.doc() else { return false };
        if doc.open().is_none() || self.mode == Mode::Form {
            return false;
        }
        if self.mode == Mode::Rail {
            return true;
        }
        let has_contents = doc
            .viewer
            .as_ref()
            .and_then(|v| v.outline())
            .is_some_and(|o| !o.is_empty());
        self.rail_shown.unwrap_or(match self.config.rail {
            config::Rail::On => true,
            config::Rail::Off => false,
            config::Rail::Auto => self.size.width >= 1000. && (has_contents || self.is_finding()),
        })
    }

    fn is_finding(&self) -> bool {
        self.viewer().is_some_and(|v| v.find().is_some())
    }

    fn density(&self) -> f32 {
        self.scale * access::scale()
    }

    /// Says something at the bottom for a while.
    fn tell(&mut self, text: impl Into<String>, ink: Ink) -> Task<Message> {
        let text = engine::one_line(&text.into(), 300);
        // the longer it is, the longer it stays
        let time = Duration::from_millis(3000 + 40 * text.chars().count() as u64);
        self.notice = Some(Notice { text, ink });
        self.ticket += 1;
        after(time, Message::NoticeGone(self.ticket))
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut all = vec![
            event::listen_with(|event, status, _| match event {
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key,
                    modified_key,
                    modifiers,
                    physical_key,
                    repeat,
                    ..
                }) if status == event::Status::Ignored => Some(Message::Key(Press {
                    key: keys::from_iced(&key, &modified_key, modifiers),
                    physical: physical_key,
                    repeat,
                })),
                iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
                    Some(Message::KeyUp(physical_key))
                }
                iced::Event::Window(event) => match event {
                    window::Event::Resized(size) => Some(Message::Resized(size)),
                    window::Event::Rescaled(scale) => Some(Message::Scale(scale)),
                    window::Event::CloseRequested => Some(Message::CloseRequested),
                    window::Event::FileDropped(path) => Some(Message::Dropped(path)),
                    _ => None,
                },
                _ => None,
            }),
            haiiro_iced::pad::route::subscription().map(Message::Pad),
        ];
        let files: Vec<PathBuf> = self.docs.iter().map(|d| d.path.clone()).collect();
        if !files.is_empty() {
            all.push(watch::subscription(files).map(Message::Touched));
        }
        if let Some(every) = self.pad.ticking() {
            all.push(iced::time::every(every).map(|_| Message::PadTick));
        }
        Subscription::batch(all)
    }
}

/// A message after some time.
fn after(time: Duration, message: Message) -> Task<Message> {
    Task::perform(async move { tokio::time::sleep(time).await }, move |()| {
        message.clone()
    })
}

/// The line of the contents that a page is in.
fn chapter(contents: Option<&Arc<Vec<engine::OutlineItem>>>, page: u32) -> Option<usize> {
    let mut last: Option<(usize, u32)> = None;
    for (i, item) in contents?.iter().enumerate() {
        if let engine::Target::Page(to) = &item.target
            && to.page <= page
            && last.is_none_or(|(_, before)| to.page >= before)
        {
            last = Some((i, to.page));
        }
    }
    last.map(|(i, _)| i)
}

/// Whether a place is where a file begins anyway.
fn is_start(spot: Spot) -> bool {
    spot.page == 0 && spot.down < 0.3
}

/// Runs the window.
pub fn run(files: Vec<PathBuf>) -> iced::Result {
    haiiro_iced::app(iced::application(
        move || App::new(files.clone(), Dirs::from_env()),
        App::update,
        App::view,
    ))
    .subscription(App::subscription)
    .title(App::title)
    .theme(|_: &App| haiiro_iced::theme())
    .style(|_, _| iced::theme::Style {
        background_color: iced::Color::TRANSPARENT,
        text_color: Ink::Text.color(),
    })
    .window(window::Settings {
        size: Size::new(1280., 800.),
        min_size: Some(Size::new(480., 320.)),
        transparent: true,
        decorations: false,
        exit_on_close_request: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: "hecate-lectern".into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .run()
}

fn names(path: &Path, home: &Path) -> (String, String) {
    let full = engine::one_line(&files::home_relative(path, home), 1000);
    match full.rsplit_once('/') {
        Some((folder, name)) => (format!("{folder}/"), name.to_owned()),
        None => (String::new(), full),
    }
}

/// Where the page's part is, for something drawn beside it.
fn beside_mark(viewer: &Viewer, note: &Note) -> Option<Point> {
    let rect = note.rects.last()?;
    let on = viewer.rect_on_stage(note.page, *rect);
    Some(Point::new(on.x + on.width + 24., on.y - 40.))
}
