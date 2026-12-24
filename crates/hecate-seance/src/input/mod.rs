//! Seance's own hands: the keys, the mouse and the clipboard over a terminal.
//!
//! At the prompt everything goes to the program, except the few chords the keymap has. Scroll mode,
//! find, selecting and links are modes with single keys, as in every hecate app; a program can't take
//! those keys away, because it never hears of them.
//!
//! What a program may do to the clipboard is asked here, and so is a paste that would run. The rules:
//!
//! - text of a program is shown as [`crate::widget::plain`] text or with marks, never as it is
//! - a yes needs the whole question to have been on the screen for a while ([`Arm`]), and a key or a
//!   button that went down after that
//! - an answer belongs to its question by number, so it never answers the next one
//!
//! # For the window
//!
//! Keep a [`Hand`] for every terminal, open the terminal with [`guest`], and then:
//!
//! ```no_run
//! use hecate_seance::input::{self, Hand, Host, Look};
//! use hecate_seance::widget::{Event, Input, Options, Term};
//! # use haiiro_iced::iced::{Element, Task};
//! # fn chord(_: &hecate_seance::widget::KeyPress) -> Option<input::Command> { None }
//! # #[derive(Clone, Debug)]
//! enum Message { Term(Event), Hand(input::Message) }
//! struct Tab { term: Term, hand: Hand }
//!
//! # impl Tab {
//! fn update(&mut self, message: Message) -> Task<Message> {
//!     let Tab { term, hand } = self;
//!     match message {
//!         Message::Term(event) => hand.event(term, &event, true),
//!         // keys first go past the hand, then through the keymap, and what is left is the hand's again
//!         Message::Hand(input::Message::Input(Input::Key(key))) if !hand.takes(&key) => {
//!             match chord(&key) {
//!                 Some(command) => hand.run(term, command),
//!                 None => hand.input(term, Input::Key(key)),
//!             }
//!         }
//!         Message::Hand(input::Message::Input(input)) => hand.input(term, input),
//!         Message::Hand(input::Message::Host(Host::Edit { .. })) => { /* a tab with the editor */ Task::none() }
//!         Message::Hand(message) => hand.update(term, message),
//!     }
//!     .map(Message::Hand)
//! }
//! fn view(&self) -> Element<'_, Message> {
//!     self.hand.view(&self.term, Look::default()).map(Message::Hand)
//! }
//! # }
//! ```

mod arm;
mod command;
mod desk;
mod find;
mod line;
mod links;
mod mouse;
mod preview;
mod reader;
mod rows;
mod stage;
#[cfg(test)]
mod tests;
mod view;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::channel::oneshot;
use haiiro_iced::iced::keyboard::Key;
use haiiro_iced::iced::keyboard::key::{Named, Physical};
use haiiro_iced::iced::mouse::Button;
use haiiro_iced::iced::{Task, clipboard};
use haiiro_iced::pad;

use crate::widget::{
    self, Action, Clipboard, Event, Folder, Guest, Input, KeyPress, Mouse, MouseAct, Spot, Term, Zoom,
};
pub use arm::{Arm, DELAY};
pub use command::{Chip, Command, NAMES, Wrong};
use desk::Offer;
use find::Query;
use line::{Line, edits};
use links::{Link, Opens, Target};
use preview::{Clean, Preview};
pub use reader::{Along, Kind, Step};
use reader::{Reader, Seen, Told};

/// How long the foot says what happened.
const SAID: Duration = Duration::from_secs(3);
/// The bar under a sleeping yes is drawn this often.
const TICK: Duration = Duration::from_millis(40);
/// A drag past the edge scrolls this often.
const PULL: Duration = Duration::from_millis(50);
/// Paths in view are looked up for this long; one on a machine that doesn't answer is no link.
const LOOK_UP: Duration = Duration::from_millis(400);

/// Whether a program may read the clipboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Read {
    #[default]
    Ask,
    Never,
}

/// Whether a program may write it. Only the one in the tab in front ever may.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Write {
    #[default]
    Yes,
    Ask,
    Never,
}

/// A paste with several lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lines {
    /// Asks when they would run as they land.
    #[default]
    IfTheyRun,
    Ask,
    Paste,
}

/// The rows of the settings page that are for here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub read: Read,
    pub write: Write,
    pub lines: Lines,
}

/// How the window shows a terminal.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub zoom: Zoom,
    /// See [`widget::View::scale`].
    pub scale: f32,
    /// The terminal has the keys, or a question about it does.
    pub focused: bool,
    /// Questions are asked for this gamepad, in a window over the grid, and modes have no status line.
    pub pad: Option<pad::Kind>,
    /// How long A was held, from 0 to 1.
    pub held: f32,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            zoom: Zoom::One,
            scale: 1.,
            focused: true,
            pad: None,
            held: 0.,
        }
    }
}

/// An answer by gamepad: [`Hand::pad`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answered {
    /// B.
    Safe,
    /// A, held long enough where it has to be.
    Yes,
    /// X is 0, Y is 1.
    Other(u8),
}

/// What only the window can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Host {
    /// Open a file in the text editor. The path is a whole one, and the file is there.
    Edit {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
}

/// What comes back to [`Hand::update`], except [`Message::Input`] and [`Message::Host`].
#[derive(Clone, Debug)]
pub enum Message {
    /// Something was done to the terminal. A key goes past [`Hand::takes`] first, and then through the
    /// keymap; everything else goes to [`Hand::input`].
    Input(Input),
    /// For the window.
    Host(Host),
    /// The rest is the hand's own.
    Own(Own),
}

/// What the hand tells itself.
#[derive(Clone, Debug)]
pub enum Own {
    #[doc(hidden)]
    Run(Command),
    #[doc(hidden)]
    Clipboard { text: Option<String>, selection: bool },
    #[doc(hidden)]
    Offered(u64, Offered),
    #[doc(hidden)]
    Shown(u64),
    #[doc(hidden)]
    Tick(u64),
    #[doc(hidden)]
    Quiet(u64),
    #[doc(hidden)]
    Pull(u64),
    #[doc(hidden)]
    Answer(u64, Answered),
    #[doc(hidden)]
    Page(u64, i32),
    #[doc(hidden)]
    Links(u64, Labels),
    #[doc(hidden)]
    Under(u64, Labels),
    #[doc(hidden)]
    Follow(u64, bool),
    #[doc(hidden)]
    Menu(u64, usize),
    #[doc(hidden)]
    CloseMenu,
    #[doc(hidden)]
    Track(f32),
    #[doc(hidden)]
    Failed(String),
}

/// What was on the clipboard.
#[derive(Clone, Debug)]
pub struct Offered(Offer);

/// Links that were looked at closer.
#[derive(Clone, Debug)]
pub struct Labels(Vec<Link>);

/// The half of a [`Hand`] that lives beside its terminal: `Options { guest: Some(input::guest()), .. }`.
pub fn guest() -> Box<dyn FnOnce() -> Box<dyn Guest> + Send> {
    Box::new(|| Box::<Reader>::default())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// The program has the keys.
    Prompt,
    /// `wheel`: it began with the wheel, and ends with it at the newest line.
    Scroll {
        wheel: bool,
    },
    Find,
    Select,
    Links,
}

/// Who a question is about.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Who {
    /// 0 when it isn't known.
    pid: i32,
    name: String,
    /// The machine, as the shell there says.
    host: Option<String>,
    /// It is the very program that asks, not one that others talk through, or a shell.
    known: bool,
}

#[derive(Debug)]
enum About {
    /// A paste that would run.
    Paste { selection: bool, runs: bool },
    /// The program wants to know what is on the clipboard. `None` while that is looked at.
    Read { primary: bool, offer: Option<Offer> },
    /// It wants to copy something.
    Write { primary: bool },
}

#[derive(Debug)]
struct Ask {
    id: u64,
    about: About,
    who: Who,
    preview: Preview,
}

struct Links_ {
    id: u64,
    links: Vec<Link>,
    labels: Vec<String>,
    /// Looked up already.
    ready: bool,
    typed: String,
    picked: Option<usize>,
    /// Came from scroll mode.
    scroll: bool,
}

struct Menu {
    id: u64,
    spot: Spot,
    on: usize,
    /// The command under it, by its lasting row, and how much it printed.
    output: Option<(u64, u64)>,
    link: Option<Link>,
}

/// What a button that is held down is for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// The program's.
    Program,
    /// It selects.
    Select { block: bool, spot: Spot },
    /// Ctrl went down with it: a link, or a block once it moves.
    Link(Spot),
    /// Nothing more comes of it.
    Done,
}

/// A program that may read the clipboard while it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Grant {
    pid: i32,
    /// When it started, or another could come by its number.
    since: u64,
}

/// Something the foot says for a moment.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Said {
    id: u64,
    word: &'static str,
    text: String,
    bad: bool,
}

/// The keys, the mouse and the clipboard of one terminal.
pub struct Hand {
    settings: Settings,
    mode: Mode,
    /// Numbers for questions and everything else that is answered later.
    last: u64,
    /// How many things the other half was told.
    told: u64,
    arm: Arm,
    /// The key that went past [`Hand::takes`] and if it was up before.
    fresh: Option<(Physical, bool)>,
    /// Keys the program was told of, so it hears when they come up.
    down: Vec<Physical>,
    asks: VecDeque<Ask>,
    /// Pastes on their way to the terminal's thread.
    pastes: HashMap<u64, (Clean, bool)>,
    line: Line,
    query: Query,
    /// Find began in scroll mode.
    from_scroll: bool,
    links: Option<Links_>,
    menu: Option<Menu>,
    /// The link under the pointer while ctrl is held.
    hover: Option<Link>,
    /// A click or a hover whose link is looked up.
    under: Option<(u64, Why)>,
    said: Option<Said>,
    folder: Option<Folder>,
    grant: Option<Grant>,
    drag: Option<Drag>,
    pulls: Option<u64>,
    spot: Option<Spot>,
    ctrl: bool,
    offered: Arc<dyn Fn(bool) -> Offer + Send + Sync>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    Open,
    Hover,
    Menu,
}

impl std::fmt::Debug for Hand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hand")
            .field("mode", &self.mode)
            .field("asks", &self.asks.len())
            .finish_non_exhaustive()
    }
}

/// Runs `f` where it may take its time.
fn away<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
    then: impl Fn(T) -> Own + Send + 'static,
) -> Task<Message> {
    let (tell, told) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = tell.send(f());
    });
    Task::future(told).then(move |out| match out {
        Ok(out) => Task::done(Message::Own(then(out))),
        Err(_) => Task::none(),
    })
}

fn after(time: Duration, own: Own) -> Task<Message> {
    Task::future(async move {
        tokio::time::sleep(time).await;
        Message::Own(own)
    })
}

impl Hand {
    pub fn new(settings: Settings) -> Hand {
        Hand {
            settings,
            mode: Mode::Prompt,
            last: 0,
            told: 0,
            arm: Arm::default(),
            fresh: None,
            down: Vec::new(),
            asks: VecDeque::new(),
            pastes: HashMap::new(),
            line: Line::default(),
            query: Query::default(),
            from_scroll: false,
            links: None,
            menu: None,
            hover: None,
            under: None,
            said: None,
            folder: None,
            grant: None,
            drag: None,
            pulls: None,
            spot: None,
            ctrl: false,
            offered: Arc::new(desk::offered),
        }
    }

    pub fn set(&mut self, settings: Settings) {
        self.settings = settings;
        if settings.read == Read::Never {
            self.grant = None;
        }
    }

    /// The section of the keymap for the mode the terminal is in: `scroll`, `find` or `select`.
    pub fn section(&self) -> Option<&'static str> {
        match self.mode {
            Mode::Prompt | Mode::Links => None,
            Mode::Scroll { .. } => Some("scroll"),
            Mode::Find => Some("find"),
            Mode::Select => Some("select"),
        }
    }

    /// Something is asked. In a tab that isn't in front it waits until that is.
    pub fn asks(&self) -> bool {
        !self.asks.is_empty()
    }

    fn id(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// Has the other half do something.
    fn tell(&mut self, term: &Term, f: impl FnOnce(&mut Reader, &mut widget::Core) + Send + 'static) {
        self.told += 1;
        let told = self.told;
        let cover = view::cover(self.mode, term.frame().size.zoom);
        term.guest::<Reader>(move |reader, core| {
            reader.heard = told;
            reader.cover = cover;
            f(reader, core);
            core.redraw();
        });
    }

    fn say(&mut self, word: &'static str, text: impl Into<String>, bad: bool) -> Task<Message> {
        let id = self.id();
        self.said = Some(Said {
            id,
            word,
            text: text.into(),
            bad,
        });
        after(SAID, Own::Quiet(id))
    }

    /// What the frame says about this half's work.
    fn seen(term: &Term) -> Option<Seen> {
        term.frame().guest::<Seen>().cloned()
    }

    // --- keys

    /// The window lost the keyboard: whatever is held comes up somewhere else.
    pub fn left_window(&mut self) {
        self.arm.left_window();
        self.down.clear();
        self.ctrl = false;
        self.hover = None;
        self.drag = None;
    }

    /// Every key goes past here first, those that come up too. `true` when it is for a question, the find
    /// line or a link: then it goes to [`Hand::input`] and nowhere else.
    pub fn takes(&mut self, key: &KeyPress) -> bool {
        if key.action == Action::Release {
            self.arm.release(&key.physical);
            self.fresh = None;
            return true;
        }
        let fresh = self.arm.press(&key.physical, key.action == Action::Repeat);
        self.fresh = Some((key.physical, fresh));
        if self.asks() {
            return true;
        }
        if self.menu.is_some() {
            // a shortcut goes past the menu, which is over then
            if !(key.mods.control() || key.mods.alt()) || key.is_modifier() {
                return true;
            }
            self.menu = None;
        }
        match self.mode {
            Mode::Links => true,
            Mode::Find => edits(key),
            _ => false,
        }
    }

    /// Something was done to the terminal, or a key was left over from the keymap.
    pub fn input(&mut self, term: &Term, input: Input) -> Task<Message> {
        match input {
            Input::Key(key) => self.key(term, key),
            Input::Text(text) => match self.mode {
                _ if self.asks() || self.menu.is_some() => Task::none(),
                Mode::Prompt => {
                    self.typed(term);
                    term.text(text);
                    Task::none()
                }
                Mode::Find => {
                    self.line.insert(&text);
                    self.look(term)
                }
                _ => Task::none(),
            },
            Input::Mouse(mouse) => self.pointed(term, mouse),
        }
    }

    fn key(&mut self, term: &Term, key: KeyPress) -> Task<Message> {
        let ctrl = key.key == Key::Named(Named::Control);
        if key.action == Action::Release {
            if ctrl {
                self.ctrl = false;
                self.hover = None;
            }
            self.arm.release(&key.physical);
            if let Some(at) = self.down.iter().position(|k| *k == key.physical) {
                self.down.swap_remove(at);
                term.key(key);
            }
            return Task::none();
        }
        let fresh = match self.fresh.take() {
            Some((physical, fresh)) if physical == key.physical => fresh,
            _ => self.arm.press(&key.physical, key.action == Action::Repeat),
        };
        if self.asks() {
            return self.answer_key(term, &key, fresh);
        }
        if self.menu.is_some() {
            return self.menu_key(term, &key, fresh);
        }
        self.ctrl |= ctrl;
        match self.mode {
            Mode::Prompt => {
                if !key.is_modifier() {
                    self.typed(term);
                }
                if !self.down.contains(&key.physical) {
                    self.down.push(key.physical);
                }
                term.key(key);
                Task::none()
            }
            Mode::Links => self.link_key(term, &key, fresh),
            Mode::Find => {
                if self.line.key(&key) {
                    return self.look(term);
                }
                Task::none()
            }
            Mode::Scroll { .. } | Mode::Select => Task::none(),
        }
    }

    /// Something goes to the program: what is selected isn't any more.
    fn typed(&mut self, term: &Term) {
        self.hover = None;
        if Self::seen(term).is_some_and(|s| s.selected.is_some()) {
            self.tell(term, Reader::unselect);
        }
    }

    // --- commands

    /// Does what a key of the keymap, or a button of the window, is for. While something is asked nothing
    /// is done.
    pub fn run(&mut self, term: &Term, command: Command) -> Task<Message> {
        if self.asks() {
            return Task::none();
        }
        self.menu = None;
        if self.mode == Mode::Links && command != Command::Links {
            self.end_links(term);
        }
        match command {
            Command::Scroll => {
                self.scroll(term);
                self.tell(term, Reader::enter);
            }
            Command::Back => self.back(term),
            Command::Step(step) => {
                self.scroll(term);
                self.tell(term, move |r, core| r.step(core, step));
            }
            Command::Along(along) => {
                self.scroll(term);
                self.tell(term, move |r, core| r.along(core, along));
            }
            Command::Find => return self.find(term),
            Command::Go { older } => {
                if self.mode != Mode::Find {
                    self.scroll(term);
                }
                self.tell(term, move |r, core| r.go(core, older));
            }
            Command::Keep => {
                if self.mode == Mode::Find {
                    self.mode = Mode::Scroll { wheel: false };
                    if self.query.text.is_empty() {
                        self.back(term);
                    } else {
                        self.tell(term, Reader::enter);
                    }
                }
            }
            Command::Toggle(chip) => {
                match chip {
                    Chip::Regex => self.query.regex ^= true,
                    Chip::Case => self.query.case ^= true,
                    Chip::Word => self.query.word ^= true,
                }
                if self.mode == Mode::Find {
                    return self.look(term);
                }
            }
            Command::FindSelection => self.tell(term, Reader::look),
            Command::Select(kind) => {
                // the same key again ends it, which only the other half can tell
                self.scroll(term);
                self.mode = Mode::Select;
                self.tell(term, move |r, core| r.select(core, kind));
            }
            Command::SelectOutput => {
                self.scroll(term);
                self.mode = Mode::Select;
                self.tell(term, Reader::select_output);
            }
            Command::CopyOutput => self.tell(term, Reader::copy_output),
            Command::EditOutput => self.tell(term, Reader::open_output),
            Command::Copy { one_line } => self.tell(term, move |r, core| r.copy(core, one_line)),
            Command::Paste { selection } => {
                self.end_modes(term);
                let read = if selection {
                    clipboard::read_primary()
                } else {
                    clipboard::read()
                };
                return read.map(move |text| Message::Own(Own::Clipboard { text, selection }));
            }
            Command::Links => return self.find_links(term),
            Command::Forget => {
                self.end_modes(term);
                self.tell(term, Reader::forget);
            }
            Command::Reset => {
                self.end_modes(term);
                term.reset();
                self.tell(term, Reader::leave);
            }
        }
        Task::none()
    }

    /// Scroll mode, unless a mode is on that has more keys.
    fn scroll(&mut self, term: &Term) {
        if self.mode == Mode::Find {
            self.mode = Mode::Scroll { wheel: false };
        }
        if self.mode == Mode::Prompt {
            self.mode = Mode::Scroll { wheel: false };
            self.typed(term);
        }
        if self.mode == (Mode::Scroll { wheel: true }) {
            self.mode = Mode::Scroll { wheel: false };
        }
    }

    fn back(&mut self, term: &Term) {
        match self.mode {
            Mode::Prompt => {}
            Mode::Scroll { .. } => self.end_modes(term),
            Mode::Select => {
                self.mode = Mode::Scroll { wheel: false };
                self.tell(term, Reader::unselect);
            }
            Mode::Find => {
                self.query.text.clear();
                if self.from_scroll {
                    self.mode = Mode::Scroll { wheel: false };
                    self.tell(term, Reader::end_find);
                } else {
                    self.end_modes(term);
                }
            }
            Mode::Links => self.end_links(term),
        }
    }

    fn end_modes(&mut self, term: &Term) {
        if self.mode != Mode::Prompt {
            self.mode = Mode::Prompt;
            self.links = None;
            self.tell(term, Reader::leave);
        }
    }

    // --- finding

    fn find(&mut self, term: &Term) -> Task<Message> {
        if self.mode != Mode::Find {
            self.from_scroll = matches!(self.mode, Mode::Scroll { .. } | Mode::Select);
            self.typed(term);
        }
        self.mode = Mode::Find;
        self.line = Line::new(std::mem::take(&mut self.query.text));
        self.look(term)
    }

    fn look(&mut self, term: &Term) -> Task<Message> {
        self.query.text.clone_from(&self.line.text);
        let query = self.query.clone();
        self.tell(term, move |r, core| r.find(core, query));
        Task::none()
    }

    // --- links

    fn find_links(&mut self, term: &Term) -> Task<Message> {
        let scroll = match self.mode {
            Mode::Links => return Task::none(),
            Mode::Prompt => false,
            _ => true,
        };
        let id = self.open_links(scroll);
        self.tell(term, move |r, core| r.links(core, id));
        Task::none()
    }

    fn open_links(&mut self, scroll: bool) -> u64 {
        let id = self.id();
        self.mode = Mode::Links;
        self.links = Some(Links_ {
            id,
            links: Vec::new(),
            labels: Vec::new(),
            ready: false,
            typed: String::new(),
            picked: None,
            scroll,
        });
        self.arm.ask();
        id
    }

    fn end_links(&mut self, term: &Term) {
        let scroll = self.links.take().is_some_and(|l| l.scroll);
        if scroll {
            self.mode = Mode::Scroll { wheel: false };
            self.tell(term, Reader::unlabel);
        } else {
            self.end_modes(term);
        }
    }

    /// Where paths on the screen start from: the folder of the shell, when it is on this machine.
    fn base(&self, term: &Term) -> Option<PathBuf> {
        match &self.folder {
            Some(Folder { host: Some(_), .. }) => None,
            Some(Folder { path, .. }) => Some(path.clone()),
            None => {
                let front = term.front()?;
                let through = through(&front.name);
                let folder = std::fs::read_link(format!("/proc/{}/cwd", front.pid)).ok();
                folder.filter(|_| !through)
            }
        }
    }

    /// Looks which of the paths are there.
    fn check(
        &self,
        term: &Term,
        links: Vec<Link>,
        then: impl Fn(Labels) -> Own + Send + 'static,
    ) -> Task<Message> {
        let base = self.base(term);
        away(
            move || {
                let (tell, told) = std::sync::mpsc::channel();
                let sure: Vec<Link> = links.iter().filter(|l| !l.guess).cloned().collect();
                std::thread::spawn(move || {
                    let _ = tell.send(links::check(links, base.as_deref()));
                });
                Labels(told.recv_timeout(LOOK_UP).unwrap_or_else(|_| {
                    let sure = sure.into_iter().filter(|l| matches!(l.target, Target::Web(_)));
                    sure.collect()
                }))
            },
            then,
        )
    }

    fn got_links(&mut self, term: &Term, links: Vec<Link>) -> Task<Message> {
        let Some(state) = &mut self.links else {
            return Task::none();
        };
        state.labels = links::labels(links.len());
        state.links = links;
        state.ready = true;
        if state.links.is_empty() {
            self.end_links(term);
            return self.say("LINK", "no links in view", false);
        }
        let labelled = state
            .links
            .iter()
            .cloned()
            .zip(state.labels.iter().cloned())
            .collect();
        self.tell(term, move |r, core| r.label(core, labelled));
        self.pick(term)
    }

    /// Sees what the letters typed so far name.
    fn pick(&mut self, term: &Term) -> Task<Message> {
        let Some(state) = self.links.as_mut().filter(|s| s.ready && s.picked.is_none()) else {
            return Task::none();
        };
        state.picked = state.labels.iter().position(|l| *l == state.typed);
        if state.picked.is_none() && !state.labels.iter().any(|l| l.starts_with(&state.typed)) {
            state.typed.clear();
        }
        let (typed, picked) = (state.typed.clone(), state.picked);
        if picked.is_some() {
            self.arm.ask();
        }
        self.tell(term, move |r, core| r.pick(core, typed, picked));
        Task::none()
    }

    fn picked(&self) -> Option<&Link> {
        let state = self.links.as_ref()?;
        state.links.get(state.picked?)
    }

    fn link_key(&mut self, term: &Term, key: &KeyPress, fresh: bool) -> Task<Message> {
        if key.is_modifier() {
            return Task::none();
        }
        let id = self.links.as_ref().map_or(0, |l| l.id);
        match &key.key {
            Key::Named(Named::Escape) => self.end_links(term),
            Key::Named(Named::Enter) if fresh => return self.follow(term, id, true),
            Key::Named(Named::Backspace) => {
                if let Some(state) = &mut self.links {
                    state.picked = None;
                    state.typed.pop();
                }
                return self.pick(term);
            }
            _ => {
                if key.mods.control() || key.mods.alt() || key.mods.logo() || !fresh {
                    return Task::none();
                }
                let Some(letter) = key.text.as_deref().and_then(|t| t.chars().next()) else {
                    return Task::none();
                };
                if letter == 'y' {
                    return self.follow(term, id, false);
                }
                if let Some(state) = self.links.as_mut().filter(|s| s.picked.is_none()) {
                    state.typed.push(letter);
                }
                return self.pick(term);
            }
        }
        Task::none()
    }

    /// Opens the link that was picked, or copies its address.
    fn follow(&mut self, term: &Term, id: u64, open: bool) -> Task<Message> {
        if self.links.as_ref().is_none_or(|l| l.id != id) {
            return Task::none();
        }
        let Some(link) = self.picked().cloned() else {
            return Task::none();
        };
        if !open {
            self.end_links(term);
            return Task::batch([
                clipboard::write(link.target.address()),
                self.say("COPY", "the address is on the clipboard", false),
            ]);
        }
        if !link.target.opens() || link.tricks && !self.arm.waited() {
            return Task::none();
        }
        self.end_links(term);
        self.open(link.target)
    }

    fn open(&mut self, target: Target) -> Task<Message> {
        let what = match target {
            Target::Web(url) => url.into(),
            Target::File { path, line, column } => match links::opens(&path, line) {
                Opens::Editor => return Task::done(Message::Host(Host::Edit { path, line, column })),
                Opens::Desktop => path.into_os_string(),
            },
            Target::Other(_) => return Task::none(),
        };
        match desk::open(&what) {
            Ok(()) => Task::none(),
            Err(why) => self.say("LINK", why, true),
        }
    }

    /// The pointer is on something with ctrl held: shows where it would go.
    fn hover(&mut self, term: &Term) {
        self.hover = None;
        if !self.ctrl || self.mode == Mode::Links || self.drag.is_some() {
            return;
        }
        if let Some(spot) = self.spot {
            self.look_under(term, spot, Why::Hover);
        }
    }

    fn look_under(&mut self, term: &Term, spot: Spot, why: Why) {
        let id = self.id();
        self.under = Some((id, why));
        self.tell(term, move |r, core| r.under(core, id, spot));
    }

    fn got_under(&mut self, term: &Term, id: u64, mut links: Vec<Link>) -> Task<Message> {
        let Some((_, why)) = self.under.take_if(|(n, _)| *n == id) else {
            return Task::none();
        };
        let link = if links.is_empty() {
            None
        } else {
            Some(links.swap_remove(0))
        };
        match why {
            Why::Hover => self.hover = link.filter(|_| self.ctrl),
            Why::Menu => {
                if let Some(menu) = self.menu.as_mut().filter(|m| m.id == id) {
                    menu.link = link.filter(|l| l.target.opens() && !l.tricks);
                }
            }
            Why::Open => {
                let Some(link) = link else { return Task::none() };
                if self.asks() || self.mode == Mode::Links {
                    return Task::none();
                }
                self.hover = None;
                if link.target.opens() && !link.tricks {
                    return self.open(link.target);
                }
                // it says one place and goes to another, or it only can be copied: that is shown first
                self.open_links(self.mode != Mode::Prompt);
                return self.got_links(term, vec![link]).chain(self.pick_first(term));
            }
        }
        Task::none()
    }

    fn pick_first(&mut self, term: &Term) -> Task<Message> {
        if let Some(state) = &mut self.links {
            state.typed = state.labels.first().cloned().unwrap_or_default();
        }
        self.pick(term)
    }

    // --- the clipboard

    /// Who gets what is typed now.
    fn who(&self, term: &Term) -> Who {
        let host = self.folder.as_ref().and_then(|f| f.host.clone());
        match term.front() {
            Some(front) => Who {
                pid: front.pid,
                known: host.is_none() && !front.first && !through(&front.name),
                name: front.name,
                host,
            },
            None => Who {
                pid: 0,
                name: "this program".into(),
                host,
                known: false,
            },
        }
    }

    fn ask(&mut self, term: &Term, about: About, who: Who, text: Clean) {
        let id = self.id();
        let mut preview = Preview::new(text);
        let (cols, room) = view::room(&term.frame());
        preview.fit(cols, room);
        self.asks.push_back(Ask {
            id,
            about,
            who,
            preview,
        });
        if self.asks.len() == 1 {
            self.next();
        }
    }

    /// The question at the front is a new one.
    fn next(&mut self) {
        self.arm.ask();
        self.menu = None;
        self.hover = None;
        self.drag = None;
    }

    /// The question is on the screen for the first time, or what it is about has only now been seen.
    fn shown(&mut self, id: u64) -> Task<Message> {
        if self.mode == Mode::Links && self.links.as_ref().is_some_and(|l| l.id == id) {
            self.arm.drawn();
            return after(TICK, Own::Tick(id));
        }
        let Some(ask) = self.asks.front_mut().filter(|a| a.id == id) else {
            return Task::none();
        };
        if let About::Read { primary, offer: None } = ask.about {
            let offered = self.offered.clone();
            return away(
                move || offered(primary),
                move |offer| Own::Offered(id, Offered(offer)),
            );
        }
        ask.preview.seen();
        self.arm.drawn();
        after(TICK, Own::Tick(id))
    }

    fn got_offer(&mut self, term: &Term, id: u64, offer: Offer) -> Task<Message> {
        let next = self.id();
        let Some(ask) = self.asks.front_mut().filter(|a| a.id == id) else {
            return Task::none();
        };
        let About::Read { offer: place, .. } = &mut ask.about else {
            return Task::none();
        };
        let why = match &offer {
            Offer::Text(text) => {
                ask.preview = Preview::new(Clean::new(text));
                let (cols, room) = view::room(&term.frame());
                ask.preview.fit(cols, room);
                *place = Some(offer);
                // Now there is something to read before the answer. An answer to what was there before isn't
                // one to this.
                ask.id = next;
                self.arm.ask();
                return Task::none();
            }
            Offer::Secret => "what is on the clipboard is a password, and stays here",
            Offer::Empty => "there is no text on the clipboard",
            Offer::Large => "there is more on the clipboard than a program gets",
            Offer::Unknown => "can't tell what is on the clipboard, so it stays here",
        };
        let who = ask.who.name.clone();
        self.end_ask(term, None);
        self.say("CLIP", format!("{who} asked for the clipboard: {why}"), false)
    }

    /// The question at the front is answered. `text` is what a program that asked for the clipboard gets.
    fn end_ask(&mut self, term: &Term, text: Option<String>) {
        let Some(ask) = self.asks.pop_front() else { return };
        if matches!(ask.about, About::Read { .. }) {
            term.answer_clipboard(text);
        }
        self.next();
    }

    fn answer_key(&mut self, term: &Term, key: &KeyPress, fresh: bool) -> Task<Message> {
        let Some(ask) = self.asks.front_mut() else {
            return Task::none();
        };
        let id = ask.id;
        let plain = !(key.mods.control() || key.mods.alt() || key.mods.logo());
        let letter = key.text.as_deref().filter(|_| plain && fresh);
        let answer = match &key.key {
            Key::Named(Named::Escape) if fresh => Answered::Safe,
            // what isn't read yet is shown first
            Key::Named(Named::Enter) if fresh && !ask.preview.read => {
                ask.preview.page(true);
                ask.preview.seen();
                return Task::none();
            }
            Key::Named(Named::Enter) if fresh => Answered::Yes,
            Key::Named(named) => {
                match named {
                    Named::ArrowDown => ask.preview.scroll(1),
                    Named::ArrowUp => ask.preview.scroll(-1),
                    Named::PageDown => ask.preview.page(true),
                    Named::PageUp => ask.preview.page(false),
                    Named::Home => ask.preview.end(false),
                    Named::End => ask.preview.end(true),
                    _ => return Task::none(),
                }
                ask.preview.seen();
                return Task::none();
            }
            _ => match (letter, &ask.about) {
                (Some("1"), About::Paste { .. }) | (Some("a"), About::Read { .. }) => Answered::Other(0),
                _ => return Task::none(),
            },
        };
        if answer != Answered::Safe && !self.arm.waited() {
            return Task::none();
        }
        self.answer(term, id, answer)
    }

    /// An answer that was given for sure: the wait is over, and a yes has seen the end.
    fn answer(&mut self, term: &Term, id: u64, answer: Answered) -> Task<Message> {
        let Some(ask) = self.asks.front().filter(|a| a.id == id) else {
            return Task::none();
        };
        if answer != Answered::Safe && !(ask.preview.read && self.arm.waited()) {
            return Task::none();
        }
        if answer != Answered::Safe && self.who(term).pid != ask.who.pid {
            // what was asked for one program isn't answered for another
            self.end_ask(term, None);
            return self.say(
                "SEANCE",
                "another program is in front now, so nothing was done",
                false,
            );
        }
        match (&ask.about, answer) {
            (_, Answered::Safe) => self.end_ask(term, None),
            (About::Paste { .. }, Answered::Yes) => {
                let text = ask.preview.text().text.clone();
                self.end_ask(term, None);
                self.send(term, text, true);
            }
            (About::Paste { .. }, Answered::Other(0)) => {
                let text = ask.preview.text().first().to_owned();
                self.end_ask(term, None);
                self.send(term, text, true);
            }
            (About::Read { offer, .. }, answer) => {
                let text = match offer {
                    Some(Offer::Text(text)) => text.clone(),
                    _ => return Task::none(),
                };
                if answer != Answered::Yes {
                    let grant = ask.who.known.then_some(ask.who.pid).and_then(|pid| {
                        Some(Grant {
                            pid,
                            since: started(pid)?,
                        })
                    });
                    if answer != Answered::Other(0) || grant.is_none() {
                        return Task::none();
                    }
                    self.grant = grant;
                }
                self.end_ask(term, Some(text));
            }
            (About::Write { primary }, Answered::Yes) => {
                let (primary, text) = (*primary, ask.preview.text().text.clone());
                let who = ask.who.clone();
                self.end_ask(term, None);
                return self.copied(&who, text, primary);
            }
            _ => {}
        }
        Task::none()
    }

    /// An answer by gamepad. [`Hand::asks`] says when A, B, X and Y are for here; A counts once it was held.
    pub fn pad(&mut self, term: &Term, button: Answered) -> Task<Message> {
        let Some(ask) = self.asks.front_mut() else {
            return Task::none();
        };
        if button == Answered::Yes && !ask.preview.read {
            ask.preview.page(true);
            ask.preview.seen();
            return Task::none();
        }
        let id = ask.id;
        self.answer(term, id, button)
    }

    fn send(&mut self, term: &Term, text: String, anyway: bool) -> u64 {
        let id = self.id();
        self.tell(term, move |r, core| r.paste(core, id, &text, anyway));
        id
    }

    fn paste(&mut self, term: &Term, text: Option<String>, selection: bool) -> Task<Message> {
        let text = text.map(|t| Clean::new(&t)).unwrap_or_default();
        if self.asks() {
            return Task::none();
        }
        if text.text.is_empty() {
            let what = if selection {
                "nothing is selected"
            } else {
                "there is no text on the clipboard"
            };
            return self.say("PASTE", what, false);
        }
        let several = text.ended() > 0;
        if several && self.settings.lines == Lines::Ask {
            let who = self.who(term);
            self.ask(
                term,
                About::Paste {
                    selection,
                    runs: false,
                },
                who,
                text,
            );
            return Task::none();
        }
        let anyway = self.settings.lines == Lines::Paste;
        let id = self.send(term, text.text.clone(), anyway);
        self.pastes.insert(id, (text, selection));
        Task::none()
    }

    fn pasted(&mut self, term: &Term, id: u64, became: widget::Paste) -> Task<Message> {
        let Some((text, selection)) = self.pastes.remove(&id) else {
            return Task::none();
        };
        match became {
            widget::Paste::WouldRun => {
                let who = self.who(term);
                self.ask(
                    term,
                    About::Paste {
                        selection,
                        runs: true,
                    },
                    who,
                    text,
                );
                Task::none()
            }
            widget::Paste::Sent if !text.left_out.is_empty() => {
                let what = count(text.left_out.len(), "control character");
                self.say("PASTE", format!("{what} left out of the paste"), false)
            }
            _ => Task::none(),
        }
    }

    /// A program copied something.
    fn copied(&mut self, who: &Who, text: String, primary: bool) -> Task<Message> {
        let what = match text.lines().count() {
            0 | 1 => count(text.chars().count(), "character"),
            lines => count(lines, "line"),
        };
        let write = if primary {
            clipboard::write_primary(text)
        } else {
            clipboard::write(text)
        };
        Task::batch([
            write,
            self.say("COPY", format!("{} copied {what}", view::named(who)), false),
        ])
    }

    fn asked_clipboard(&mut self, term: &Term, clipboard: &Clipboard, in_front: bool) -> Task<Message> {
        match clipboard {
            Clipboard::Write { text, primary } => {
                if !in_front || text.is_empty() || self.settings.write == Write::Never {
                    return Task::none();
                }
                let who = self.who(term);
                if self.settings.write == Write::Yes {
                    return self.copied(&who, text.clone(), *primary);
                }
                // One at a time: a second can't take the place of the one that is being read.
                if !self.asks.iter().any(|a| matches!(a.about, About::Write { .. })) {
                    self.ask(term, About::Write { primary: *primary }, who, Clean::new(text));
                }
                Task::none()
            }
            Clipboard::Read { primary } => {
                if self.settings.read == Read::Never {
                    term.answer_clipboard(None);
                    return Task::none();
                }
                let who = self.who(term);
                let about = About::Read {
                    primary: *primary,
                    offer: None,
                };
                let granted = self
                    .grant
                    .is_some_and(|g| g.pid == who.pid && who.known && started(g.pid) == Some(g.since));
                if granted && in_front && !self.asks() {
                    let (offered, primary) = (self.offered.clone(), *primary);
                    return away(move || offered(primary), |offer| Own::Offered(0, Offered(offer)));
                }
                self.ask(term, about, who, Clean::default());
                Task::none()
            }
        }
    }

    // --- the mouse

    fn pointed(&mut self, term: &Term, mouse: Mouse) -> Task<Message> {
        let Mouse { act, spot, mods, .. } = mouse;
        let frame = term.frame();
        self.spot = (act != MouseAct::Left).then_some(spot);
        self.ctrl = mods.control();
        if self.asks() {
            if let (Some(ask), MouseAct::Wheel { rows, .. }) = (self.asks.front_mut(), act) {
                ask.preview.scroll(rows as isize);
                ask.preview.seen();
            }
            return Task::none();
        }
        let program = frame.mouse && !mods.shift() && self.mode == Mode::Prompt;
        match act {
            MouseAct::Wheel { rows, cols } => {
                self.menu = None;
                let rows = if rows == 0 && mods.shift() { cols } else { rows };
                if program {
                    self.tell(term, move |r, core| r.pointing.tell(core, mouse));
                } else if self.mode == Mode::Prompt && frame.alternate {
                    if !mods.shift() {
                        self.tell(term, move |r, core| r.pointing.arrows(core, rows));
                    }
                } else if rows != 0 && self.mode != Mode::Links {
                    if self.mode == Mode::Prompt {
                        if rows > 0 || frame.scroll.top == 0 {
                            return Task::none();
                        }
                        self.mode = Mode::Scroll { wheel: true };
                    }
                    self.tell(term, move |r, core| r.wheel(core, rows));
                }
            }
            MouseAct::Down { button, count } => {
                if self.menu.take().is_some() {
                    self.drag = Some(Drag::Done);
                    return Task::none();
                }
                self.hover = None;
                if program {
                    self.drag = Some(Drag::Program);
                    self.tell(term, move |r, core| r.pointing.tell(core, mouse));
                    return Task::none();
                }
                self.drag = Some(Drag::Done);
                if self.mode == Mode::Links {
                    return self.click_link(term, spot);
                }
                match button {
                    Button::Left if mods.control() => self.drag = Some(Drag::Link(spot)),
                    Button::Left => {
                        self.drag = Some(Drag::Select { block: false, spot });
                        if self.mode == Mode::Select {
                            self.mode = Mode::Scroll { wheel: false };
                        }
                        self.tell(term, move |r, core| r.press(core, spot, count));
                    }
                    Button::Middle => return self.run(term, Command::Paste { selection: true }),
                    Button::Right => {
                        self.look_under(term, spot, Why::Menu);
                        self.menu = Some(Menu {
                            id: self.last,
                            spot,
                            on: 0,
                            output: None,
                            link: None,
                        });
                        let id = self.last;
                        self.tell(term, move |r, core| r.printed_at(core, id, spot));
                    }
                    _ => {}
                }
            }
            MouseAct::Move => match self.drag {
                Some(Drag::Program) => self.tell(term, move |r, core| r.pointing.tell(core, mouse)),
                Some(Drag::Link(from)) => {
                    self.drag = Some(Drag::Select { block: true, spot });
                    self.tell(term, move |r, core| {
                        r.press(core, from, 1);
                        r.drag(core, spot, true);
                    });
                }
                Some(Drag::Select { block, .. }) => {
                    let spot = under_foot(spot, &frame, self.mode);
                    self.drag = Some(Drag::Select { block, spot });
                    self.tell(term, move |r, core| {
                        r.drag(core, Spot { beyond: 0, ..spot }, block)
                    });
                    if spot.beyond != 0 && self.pulls.is_none() {
                        let id = self.id();
                        self.pulls = Some(id);
                        return after(PULL, Own::Pull(id));
                    }
                }
                Some(Drag::Done) => {}
                None if program && frame.motion => {
                    self.tell(term, move |r, core| r.pointing.tell(core, mouse));
                }
                None => {
                    if self.ctrl {
                        self.hover(term);
                    } else {
                        self.hover = None;
                    }
                }
            },
            MouseAct::Up { .. } => match self.drag.take() {
                Some(Drag::Program) => self.tell(term, move |r, core| r.pointing.tell(core, mouse)),
                Some(Drag::Select { .. }) => self.tell(term, move |r, core| r.let_go(core, spot)),
                Some(Drag::Link(spot)) => self.look_under(term, spot, Why::Open),
                Some(Drag::Done) | None => {}
            },
            MouseAct::Left => self.hover = None,
        }
        Task::none()
    }

    /// The pointer is held past an edge: the view goes on without it moving.
    fn pull(&mut self, term: &Term, id: u64) -> Task<Message> {
        if self.pulls != Some(id) {
            return Task::none();
        }
        match self.drag {
            Some(Drag::Select { block, spot }) if spot.beyond != 0 => {
                self.tell(term, move |r, core| r.drag(core, spot, block));
                after(PULL, Own::Pull(id))
            }
            _ => {
                self.pulls = None;
                Task::none()
            }
        }
    }

    fn click_link(&mut self, term: &Term, spot: Spot) -> Task<Message> {
        let id = self.links.as_ref().map_or(0, |l| l.id);
        self.tell(term, move |r, core| r.label_at(core, id, spot));
        Task::none()
    }

    // --- the menu

    fn menu_key(&mut self, term: &Term, key: &KeyPress, fresh: bool) -> Task<Message> {
        let seen = Self::seen(term).unwrap_or_default();
        let Some(menu) = &mut self.menu else {
            return Task::none();
        };
        let items = view::items(menu, &seen);
        let on = |from: usize, down: bool| {
            let mut at = from;
            for _ in 0..items.len() {
                at = (at + if down { 1 } else { items.len() - 1 }) % items.len();
                if items[at].on {
                    break;
                }
            }
            at
        };
        match &key.key {
            Key::Named(Named::Escape) => self.menu = None,
            Key::Named(Named::ArrowDown) => menu.on = on(menu.on, true),
            Key::Named(Named::ArrowUp) => menu.on = on(menu.on, false),
            Key::Named(Named::Enter) if fresh => {
                let (id, at) = (menu.id, menu.on);
                return self.choose(term, id, at);
            }
            _ => {
                let typed = key.text.as_deref().filter(|_| fresh && !key.mods.control());
                let at = typed.and_then(|t| items.iter().position(|i| i.on && i.key == t));
                if let Some(at) = at {
                    let id = menu.id;
                    return self.choose(term, id, at);
                }
            }
        }
        Task::none()
    }

    fn choose(&mut self, term: &Term, id: u64, at: usize) -> Task<Message> {
        let seen = Self::seen(term).unwrap_or_default();
        let Some(menu) = self.menu.take_if(|m| m.id == id) else {
            return Task::none();
        };
        let mut items = view::items(&menu, &seen);
        if at >= items.len() || !items[at].on {
            return Task::none();
        }
        match items.swap_remove(at).does {
            view::Does::Run(command) => self.run(term, command),
            view::Does::CopyOutput(row) => {
                self.tell(term, move |r, core| r.copy_output_at(core, row));
                Task::none()
            }
            view::Does::Open(link) => self.open(link.target),
        }
    }

    // --- what comes back

    /// Hand every event of the terminal over, also those of a tab that isn't in front.
    pub fn event(&mut self, term: &Term, event: &Event, in_front: bool) -> Task<Message> {
        match event {
            Event::Frame => self.frame(term),
            Event::Folder(folder) => {
                self.folder = Some(folder.clone());
                Task::none()
            }
            Event::Clipboard(clipboard) => self.asked_clipboard(term, clipboard, in_front),
            Event::Guest(told) => match told.downcast_ref::<Told>() {
                Some(told) => self.told(term, told.clone()),
                None => Task::none(),
            },
            Event::Exit(_) => {
                // nobody is left who could get an answer
                self.asks.clear();
                self.pastes.clear();
                self.grant = None;
                self.next();
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn frame(&mut self, term: &Term) -> Task<Message> {
        let frame = term.frame();
        let (cols, room) = view::room(&frame);
        for ask in &mut self.asks {
            ask.preview.fit(cols, room);
        }
        let Some(seen) = frame.guest::<Seen>() else {
            return Task::none();
        };
        if seen.heard != self.told {
            return Task::none();
        }
        match self.mode {
            Mode::Scroll { wheel: true } if frame.scroll.at_bottom() => self.end_modes(term),
            // a full screen program came or went, and with it the text that was read
            Mode::Scroll { .. } | Mode::Select if seen.lost => self.end_modes(term),
            Mode::Select if seen.selected.is_none() => self.mode = Mode::Scroll { wheel: false },
            _ => {}
        }
        Task::none()
    }

    fn told(&mut self, term: &Term, told: Told) -> Task<Message> {
        match told {
            Told::Copy(text) => {
                let what = match text.lines().count() {
                    0 | 1 => count(text.chars().count(), "character"),
                    lines => count(lines, "line"),
                };
                if self.mode == Mode::Select {
                    self.back(term);
                }
                Task::batch([
                    clipboard::write(text),
                    self.say("COPY", format!("copied {what}"), false),
                ])
            }
            Told::Primary(text) => clipboard::write_primary(text),
            Told::Paste(id, became) => self.pasted(term, id, became),
            Told::Output(text) => match desk::edit(&text) {
                Ok(()) => Task::none(),
                Err(why) => self.say("SCRL", why, true),
            },
            Told::Nothing(why) => self.say("SCRL", why, false),
            Told::Dragged => {
                if matches!(self.mode, Mode::Scroll { .. }) {
                    self.mode = Mode::Select;
                }
                Task::none()
            }
            Told::Links(id, links) if self.links.as_ref().is_some_and(|l| l.id == id && !l.ready) => {
                self.check(term, links, move |links| Own::Links(id, links))
            }
            Told::Links(..) => Task::none(),
            Told::Label(id, at) => {
                if let Some(state) = self.links.as_mut().filter(|l| l.id == id) {
                    state.picked = None;
                    state.typed = state.labels.get(at).cloned().unwrap_or_default();
                }
                self.pick(term)
            }
            Told::Under(id, links) if self.under.is_some_and(|(n, _)| n == id) => {
                self.check(term, links, move |links| Own::Under(id, links))
            }
            Told::Under(..) => Task::none(),
            Told::Printed(id, output) => {
                if let Some(menu) = self.menu.as_mut().filter(|m| m.id == id) {
                    menu.output = output;
                }
                Task::none()
            }
            Told::Look(text) => {
                if self.asks() {
                    return Task::none();
                }
                self.from_scroll = true;
                self.query = Query {
                    text,
                    regex: false,
                    ..self.query.clone()
                };
                self.mode = Mode::Scroll { wheel: false };
                let query = self.query.clone();
                self.tell(term, move |r, core| {
                    r.unselect(core);
                    r.enter(core);
                    r.find(core, query);
                });
                Task::none()
            }
        }
    }

    /// Everything that isn't [`Message::Input`] or [`Message::Host`].
    pub fn update(&mut self, term: &Term, message: Message) -> Task<Message> {
        let own = match message {
            Message::Own(own) => own,
            Message::Input(input) => return self.input(term, input),
            Message::Host(host) => return Task::done(Message::Host(host)),
        };
        match own {
            Own::Run(command) => self.run(term, command),
            Own::Clipboard { text, selection } => self.paste(term, text, selection),
            // for a program that was allowed to read it while it runs
            Own::Offered(0, Offered(offer)) => {
                let text = match offer {
                    Offer::Text(text) => Some(text),
                    _ => None,
                };
                let secret = text.is_none();
                term.answer_clipboard(text);
                if secret {
                    return self.say("CLIP", "nothing of the clipboard was handed over", false);
                }
                Task::none()
            }
            Own::Offered(id, Offered(offer)) => self.got_offer(term, id, offer),
            Own::Shown(id) => self.shown(id),
            Own::Tick(id) => {
                let up = self.asks.front().is_some_and(|a| a.id == id)
                    || self.links.as_ref().is_some_and(|l| l.id == id);
                if up && !self.arm.waited() {
                    return after(TICK, Own::Tick(id));
                }
                Task::none()
            }
            Own::Quiet(id) => {
                self.said.take_if(|s| s.id == id);
                Task::none()
            }
            Own::Pull(id) => self.pull(term, id),
            // a button: a held enter doesn't press it
            Own::Answer(id, answer) if answer == Answered::Safe || self.arm.ready() => {
                self.answer(term, id, answer)
            }
            Own::Answer(..) => Task::none(),
            Own::Page(id, by) => {
                if let Some(ask) = self.asks.front_mut().filter(|a| a.id == id) {
                    ask.preview.page(by > 0);
                    ask.preview.seen();
                }
                Task::none()
            }
            Own::Links(id, Labels(links)) => {
                if self.links.as_ref().is_some_and(|l| l.id == id && !l.ready) {
                    return self.got_links(term, links);
                }
                Task::none()
            }
            Own::Under(id, Labels(links)) => self.got_under(term, id, links),
            Own::Follow(id, open) => self.follow(term, id, open),
            Own::Menu(id, at) => self.choose(term, id, at),
            Own::CloseMenu => {
                self.menu = None;
                Task::none()
            }
            Own::Track(to) => {
                if !self.asks() && self.mode != Mode::Links {
                    self.scroll(term);
                    self.tell(term, move |r, core| r.track(core, to));
                }
                Task::none()
            }
            Own::Failed(why) => self.say("SEANCE", why, true),
        }
    }
}

/// A place that the foot covers is past the edge, unless the grid went up for it.
fn under_foot(spot: Spot, frame: &widget::Frame, mode: Mode) -> Spot {
    let seen = frame.size.rows.saturating_sub(view::cover(mode, frame.size.zoom));
    if spot.beyond != 0 || spot.row < seen || frame.scroll.at_bottom() {
        return spot;
    }
    Spot {
        beyond: i32::from(spot.row - seen) + 1,
        ..spot
    }
}

/// Programs that others talk through, so the one that asks isn't known.
fn through(name: &str) -> bool {
    const THROUGH: [&str; 16] = [
        "ssh",
        "mosh-client",
        "mosh",
        "et",
        "telnet",
        "tmux: client",
        "tmux",
        "screen",
        "zellij",
        "docker",
        "podman",
        "machinectl",
        "nsenter",
        "script",
        "picocom",
        "sudo",
    ];
    THROUGH.contains(&name)
}

/// When a program started, in the kernel's own count.
fn started(pid: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // its name is in brackets and can have any of them in it
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{} {what}s", view::thousands(n as u64))
    }
}
