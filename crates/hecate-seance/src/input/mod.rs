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
mod ask;
mod command;
mod desk;
mod find;
mod follow;
mod line;
mod links;
mod mouse;
mod pointed;
mod preview;
mod reader;
mod rows;
mod stage;
mod suggest;
#[cfg(test)]
mod tests;
mod view;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use haiiro_iced::iced::keyboard::Key;
use haiiro_iced::iced::keyboard::key::{Named, Physical};
use haiiro_iced::iced::mouse::Button;
use haiiro_iced::iced::{Task, clipboard};
use haiiro_iced::pad;

use crate::suggest::{self as suggestions, Act, Listener};
use crate::widget::{
    self, Action, Clipboard, Event, Folder, Guest, Input, KeyPress, Mouse, MouseAct, Spot, Term, Zoom,
};
pub use arm::{Arm, DELAY};
use ask::{Ask, Grant, through};
pub use command::{Chip, Command, NAMES, Wrong};
use desk::Offer;
use find::Query;
use line::{Line, edits};
use links::{Link, Opens, Target};
use preview::{Clean, Part, Preview};
pub use reader::{Along, Kind, Step};
use reader::{Reader, Seen, Told};
pub use suggest::{Around, Env, Shown};
use suggest::{Owner, Suggest};

/// How long the foot says what happened.
const SAID: Duration = Duration::from_secs(3);
/// The bar under a sleeping yes is drawn this often.
const TICK: Duration = Duration::from_millis(40);
/// A drag past the edge scrolls this often.
const PULL: Duration = Duration::from_millis(50);
/// After a no a program isn't asked about for this long, counted from the last time it tried. One that
/// asks over and over would have the keyboard for itself.
const NO: Duration = Duration::from_secs(10);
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
    /// The grid ends this far above the bottom, where the window has a line of its own. What is laid over
    /// the last rows covers that first.
    pub foot: f32,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            zoom: Zoom::One,
            scale: 1.,
            focused: true,
            pad: None,
            held: 0.,
            foot: 0.,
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
    Shown(u64, Part),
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
    #[doc(hidden)]
    Suggest(Act),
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

struct Links_ {
    id: u64,
    links: Vec<Link>,
    labels: Vec<String>,
    /// Looked up already.
    ready: bool,
    typed: String,
    picked: Option<usize>,
    /// How often one was picked. The same one can be picked again, and is drawn again then.
    picks: usize,
    /// Came from scroll mode.
    scroll: bool,
}

struct Menu {
    id: u64,
    spot: Spot,
    on: usize,
    /// What is still looked up for its entries. Until that is there it isn't drawn: one that comes in
    /// between would move those a click is on its way to.
    waits: u8,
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
    /// Another tab is in front, something lies over it, or the window hasn't the keys.
    hidden: bool,
    /// The question whose wait is being drawn.
    ticks: Option<u64>,
    /// The key that went past [`Hand::takes`] and if it was up before.
    fresh: Option<(Physical, bool)>,
    /// The keys that went down at the prompt, and those of the find line and of the suggestions: only there
    /// they repeat, and the program hears of its own when they come up. A key that answered a question and
    /// is still held must not go on in the program.
    down: Vec<(Physical, Owner)>,
    suggest: Option<Suggest>,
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
    /// Where the link went that was shown as the button went down on it.
    aim: Option<Target>,
    /// The number of what the pointer is on, and whether it was on the screen that it goes there.
    aimed: (u64, bool),
    said: Option<Said>,
    folder: Option<Folder>,
    grant: Option<Grant>,
    /// Who got a no, how long it counts for whatever it asks next, and if that was said.
    refused: Option<(i32, Instant, bool)>,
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
            hidden: false,
            ticks: None,
            fresh: None,
            down: Vec::new(),
            suggest: None,
            asks: VecDeque::new(),
            pastes: HashMap::new(),
            line: Line::default(),
            query: Query::default(),
            from_scroll: false,
            links: None,
            menu: None,
            hover: None,
            under: None,
            aim: None,
            aimed: (0, false),
            said: None,
            folder: None,
            grant: None,
            refused: None,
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

    /// Suggestions for a shell that tells its line to what this returns. `env` is what it was started with.
    pub fn suggest(&mut self, term: &Term, settings: suggestions::Settings, env: Env) -> Arc<dyn Listener> {
        let suggest = Suggest::new(term.writer(), settings, env);
        self.suggest.insert(suggest).listener()
    }

    /// The settings of the suggestions changed. A terminal without any stays without.
    pub fn set_suggestions(&mut self, settings: suggestions::Settings) {
        if let Some(suggest) = &mut self.suggest {
            suggest.set(settings);
        }
    }

    /// Whether the terminal was opened with suggestions.
    pub fn suggests(&self) -> bool {
        self.suggest.is_some()
    }

    /// The suggestions as they are drawn.
    pub fn suggested(&self) -> Option<&Shown> {
        self.suggest.as_ref()?.shown()
    }

    /// Nothing but the program has the keys.
    fn free(&self) -> bool {
        !self.hidden && self.mode == Mode::Prompt && !self.asks() && self.menu.is_none()
    }

    /// Call this after everything that happened, before the next key: the suggestions go where something
    /// else came up.
    pub fn settles(&mut self, term: &Term) {
        let free = self.free();
        if let Some(suggest) = &mut self.suggest {
            suggest.look(&term.frame(), free);
        }
    }

    /// The window has another size: what was typed is somewhere else in a moment.
    pub fn resized(&mut self) {
        if let Some(suggest) = &mut self.suggest {
            suggest.hide();
        }
    }

    /// Something is asked. In a tab that isn't in front it waits until that is.
    pub fn asks(&self) -> bool {
        !self.asks.is_empty()
    }

    /// The terminal goes out of sight, or something is drawn over it: nothing it asks counts as seen until
    /// [`Hand::comes_back`].
    pub fn hides(&mut self) {
        self.hidden = true;
        if let Some(suggest) = &mut self.suggest {
            suggest.hide();
        }
        self.hover = None;
        self.aimed = (0, false);
        self.ask_anew();
    }

    /// The terminal is in sight and has the keys. A question that was there before is a new one now: its wait
    /// begins again, and is longer when a key went down in the window just before (`typed`).
    pub fn comes_back(&mut self, typed: Option<Instant>) {
        self.hidden = false;
        self.arm.typed(typed);
        self.ask_anew();
    }

    fn ask_anew(&mut self) {
        // an answer to what was there before isn't one to this, and it has to be drawn again
        let id = self.id();
        if let Some(ask) = self.asks.front_mut() {
            ask.id = id;
        }
        if let Some(links) = &mut self.links {
            links.picks += 1;
        }
        self.arm.asked();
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
        let chord = (key.mods.control() || key.mods.alt() || key.mods.logo()) && !key.is_modifier();
        if self.asks() {
            // the window's own go on: a program that asks can't keep anybody in its tab
            return !chord;
        }
        if self.menu.is_some() {
            if !chord {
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
                _ if self.asks() => {
                    let id = self.asks[0].id;
                    self.no_answer(id)
                }
                _ if self.menu.is_some() => Task::none(),
                Mode::Prompt => {
                    self.typed(term);
                    match &mut self.suggest {
                        Some(suggest) => suggest.other(term, || term.text(text)),
                        None => term.text(text),
                    }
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
            if let Some(at) = self.down.iter().position(|(k, _)| *k == key.physical)
                && self.down.swap_remove(at).1 == Owner::Program
            {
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
        if ctrl && !std::mem::replace(&mut self.ctrl, true) {
            self.hover(term);
        }
        let mut held = None;
        if matches!(self.mode, Mode::Prompt | Mode::Find) {
            let at = self.down.iter().position(|(k, _)| *k == key.physical);
            held = at.map(|at| self.down[at].1).filter(|_| !fresh);
            let here = match held {
                Some(Owner::Line) => self.mode == Mode::Find,
                Some(Owner::Program | Owner::List) => self.mode == Mode::Prompt,
                None => fresh,
            };
            if !here {
                return Task::none();
            }
            self.down.retain(|(k, _)| *k != key.physical);
            let first = if self.mode == Mode::Find {
                Owner::Line
            } else {
                Owner::Program
            };
            self.down.push((key.physical, held.unwrap_or(first)));
        }
        match self.mode {
            Mode::Prompt => {
                if key.is_modifier() {
                    term.key(key);
                    return Task::none();
                }
                self.typed(term);
                let free = self.free();
                let Some(suggest) = &mut self.suggest else {
                    term.key(key);
                    return Task::none();
                };
                let physical = key.physical;
                let owner = suggest.key(term, free, key, held);
                if let Some(down) = self.down.iter_mut().find(|(k, _)| *k == physical) {
                    down.1 = owner;
                }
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
        self.under.take_if(|(_, why)| *why == Why::Hover);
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
            Event::Command(command) => {
                if let Some(suggest) = &mut self.suggest {
                    suggest.command(command);
                }
                Task::none()
            }
            Event::Exit(_) => {
                self.suggest = None;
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
        let out = self.framed(term);
        self.settles(term);
        out
    }

    fn framed(&mut self, term: &Term) -> Task<Message> {
        let frame = term.frame();
        for ask in &mut self.asks {
            view::fit(&frame, ask);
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
                    menu.waits -= 1;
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
                    Offer::Text(text) if self.granted(&self.who(term)) => Some(Clean::new(&text).text),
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
            Own::Shown(id, part) => self.shown(id, part),
            Own::Tick(id) => {
                let up = self.asks.front().is_some_and(|a| a.id == id)
                    || self.links.as_ref().is_some_and(|l| l.id == id);
                self.ticks.take_if(|ticks| *ticks == id);
                if up { self.tick(id) } else { Task::none() }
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
                    if by > 0 {
                        ask.preview.next();
                    } else {
                        ask.preview.page(false);
                    }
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
            Own::Suggest(act) => {
                let free = self.free();
                if let Some(suggest) = &mut self.suggest
                    && suggest.act(term, free, act)
                {
                    self.typed(term);
                }
                Task::none()
            }
        }
    }
}

fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{} {what}s", view::thousands(n as u64))
    }
}
