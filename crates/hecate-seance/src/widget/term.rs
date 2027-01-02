//! The window's half: a handle that never waits for the terminal's thread.

use std::any::Any;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Waker};

use futures::Stream;
use rustix::event::{EventfdFlags, eventfd};

use super::engine::{self, Core, Guest};
use super::frame::{Colors, CursorShape, Frame, Size};
use super::keys::KeyPress;
use super::marks::Command;
use super::pty::{self, Front, Pty};

/// What to run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Program {
    /// The user's shell.
    #[default]
    Shell,
    Command {
        program: OsString,
        args: Vec<OsString>,
    },
}

/// How much a program may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Lines kept above the screen.
    pub scrollback: usize,
    /// Bytes they may take, whatever is in them.
    pub scrollback_bytes: usize,
    /// Bytes of pictures kept, unpacked; none at 0. One that says it is larger than this is refused outright, and
    /// one that only has too many pixels a side leaves a box.
    pub pictures: u64,
    /// Bytes of one text a program may copy.
    pub copy: usize,
}

impl Limits {
    /// Pictures drawn at a time, however often a program places them: the ones in front.
    pub const PLACEMENTS: usize = 1024;
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            scrollback: 10_000,
            scrollback_bytes: 256 << 20,
            pictures: 320 << 20,
            copy: 8 << 20,
        }
    }
}

/// How to open a terminal.
pub struct Options {
    pub program: Program,
    /// Where it starts. One that doesn't exist is passed over.
    pub folder: Option<PathBuf>,
    /// Set for the program on top of what Seance was started with.
    pub env: Vec<(OsString, OsString)>,
    /// `env` is all the program gets, and the terminal's own variables: for a window that was asked for
    /// from elsewhere, where Seance's own environment has no place.
    pub clean: bool,
    /// `$TERM`. The entry has to be on the machine, and on every one that is reached from it.
    pub term: String,
    /// Until the widget is laid out and knows better.
    pub size: Size,
    pub colors: Colors,
    /// The cursor while no program asks for another.
    pub cursor: CursorShape,
    pub limits: Limits,
    /// Made on the terminal's thread and kept there beside it.
    pub guest: Option<Box<dyn FnOnce() -> Box<dyn Guest> + Send>>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            program: Program::Shell,
            folder: None,
            env: Vec::new(),
            clean: false,
            term: "xterm-256color".into(),
            size: Size::default(),
            colors: Colors::default(),
            cursor: CursorShape::Block,
            limits: Limits::default(),
            guest: None,
        }
    }
}

/// The program didn't start.
#[derive(Debug, thiserror::Error)]
#[error("{program}: {error}")]
pub struct StartError {
    pub program: String,
    #[source]
    pub error: io::Error,
}

/// What a program says about how far it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    None,
    /// Percent.
    Part(u8),
    Busy,
    Paused(u8),
    Failed(u8),
}

/// A message a program wants shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// May be empty.
    pub title: String,
    pub body: String,
}

/// What a program wants with the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clipboard {
    /// It copies this.
    Write { text: String, primary: bool },
    /// It wants to know what is in it. Nothing is told until [`Term::answer_clipboard`]; while it
    /// waits, further questions are refused.
    Read { primary: bool },
}

/// Where the shell is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    /// The machine, when it isn't this one.
    pub host: Option<String>,
}

/// How the program ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal(i32),
    /// Seance lost it.
    Lost,
}

/// What happened in a terminal.
#[derive(Clone, Debug)]
pub enum Event {
    /// There is a new [`Frame`]. Nothing to do: the message itself has the window drawn again.
    Frame,
    /// What the program calls itself, empty when it took the title back. It can claim anything.
    Title(String),
    Folder(Folder),
    Bell,
    /// A command began, or ended.
    Command(Command),
    Notice(Notice),
    Progress(Progress),
    Clipboard(Clipboard),
    /// The [`Guest`] says something, with [`Core::say`].
    Guest(Arc<dyn Any + Send + Sync>),
    /// The program ended. The text stays, and can still be scrolled and searched, until the [`Term`]
    /// is dropped.
    Exit(Exit),
}

/// Events waiting for a window that is slow to take them. A program can make as many as it likes, so its
/// oldest go; what a guest says is an answer the window waits for, and always arrives.
const MOST_WAITING: usize = 256;

#[derive(Default)]
struct Waiting {
    events: VecDeque<Event>,
    waker: Option<Waker>,
    closed: bool,
}

/// What both halves have.
pub(super) struct Shared {
    mail: Mutex<Vec<Letter>>,
    /// Wakes the thread.
    pub bell: OwnedFd,
    frame: Mutex<Arc<Frame>>,
    waiting: Mutex<Waiting>,
}

type ForGuest = Box<dyn FnOnce(&mut dyn Guest, &mut Core) + Send>;

/// What the window tells the thread.
pub(super) enum Letter {
    Key(KeyPress),
    Text(String),
    Send(Vec<u8>),
    Size(Size),
    Density(u16),
    Focus(bool),
    /// The frame with this number was on the screen.
    Drawn(u64),
    Reset,
    Clipboard(Option<String>),
    Do(Box<dyn FnOnce(&mut Core) + Send>),
    Guest(ForGuest),
    Close,
}

/// A thread that panicked left whole data behind: every change under these locks is a single step.
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn letters(&self) -> Vec<Letter> {
        std::mem::take(&mut *lock(&self.mail))
    }

    fn post(&self, letter: Letter) {
        lock(&self.mail).push(letter);
        // Full means it was rung often enough already.
        let _ = rustix::io::write(&self.bell, &1u64.to_ne_bytes());
    }

    pub fn show(&self, frame: Frame) {
        *lock(&self.frame) = Arc::new(frame);
        self.tell(Event::Frame);
    }

    /// Queues an event. Those that only say how things are now replace the last of their kind, so a
    /// window that is busy, or a program that says something new all the time, can't fill the memory.
    pub fn tell(&self, event: Event) {
        let mut waiting = lock(&self.waiting);
        if waiting.closed {
            return;
        }
        let same = |e: &Event| std::mem::discriminant(e) == std::mem::discriminant(&event);
        match &event {
            Event::Frame | Event::Bell if waiting.events.iter().any(same) => return,
            Event::Title(_) | Event::Folder(_) | Event::Progress(_) => waiting.events.retain(|e| !same(e)),
            Event::Clipboard(Clipboard::Write { .. }) => waiting
                .events
                .retain(|e| !matches!(e, Event::Clipboard(Clipboard::Write { .. }))),
            _ => {}
        }
        if waiting.events.len() >= MOST_WAITING
            && let Some(at) = waiting
                .events
                .iter()
                .position(|e| matches!(e, Event::Command(_) | Event::Notice(_)))
        {
            waiting.events.remove(at);
        }
        waiting.events.push_back(event);
        let waker = waiting.waker.take();
        drop(waiting);
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    pub fn hang_up(&self) {
        let mut waiting = lock(&self.waiting);
        waiting.closed = true;
        let waker = waiting.waker.take();
        drop(waiting);
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// What happens in a terminal, as a stream. It ends when the [`Term`] is dropped.
pub struct Events(Arc<Shared>);

impl Stream for Events {
    type Item = Event;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        let mut waiting = lock(&self.0.waiting);
        if let Some(event) = waiting.events.pop_front() {
            return Poll::Ready(Some(event));
        }
        if waiting.closed {
            return Poll::Ready(None);
        }
        waiting.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl std::fmt::Debug for Events {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Events")
    }
}

/// A terminal with a program in it. Dropping it closes it: the program is told its terminal is gone.
pub struct Term {
    shared: Arc<Shared>,
    /// Gone once the terminal is closed, so asking about the program can't keep it open.
    master: Weak<OwnedFd>,
    pid: u32,
    size: AtomicU64,
    density: AtomicU16,
    drawn: AtomicU64,
    focus: AtomicBool,
}

impl Term {
    /// Starts the program on a terminal of its own. The events go to `Task::run` or a subscription.
    pub fn open(mut options: Options) -> Result<(Term, Events), StartError> {
        let pty = Pty::start(&options)?;
        let failed = |error: io::Error| StartError {
            program: "seance".into(),
            error,
        };
        let bell =
            eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).map_err(|e| failed(e.into()))?;
        let shared = Arc::new(Shared {
            mail: Mutex::default(),
            bell,
            frame: Mutex::new(Arc::new(Frame::blank(options.size, &options.colors))),
            waiting: Mutex::default(),
        });
        let term = Term {
            shared: shared.clone(),
            master: Arc::downgrade(&pty.master),
            pid: pty.child.id(),
            size: AtomicU64::new(options.size.pack()),
            density: AtomicU16::new(1),
            drawn: AtomicU64::new(0),
            focus: AtomicBool::new(false),
        };
        let events = Events(shared.clone());
        let guest = options.guest.take();
        std::thread::Builder::new()
            .name("seance-term".into())
            .spawn(move || engine::run(&shared, pty, &options, guest))
            .map_err(failed)?;
        Ok((term, events))
    }

    /// The last picture of it.
    pub fn frame(&self) -> Arc<Frame> {
        lock(&self.shared.frame).clone()
    }

    /// A key for the program, written the way it asked for. Typing brings the newest line in view.
    pub fn key(&self, key: KeyPress) {
        self.shared.post(Letter::Key(key));
    }

    /// Text for the program that isn't one key: what the input method made. A paste goes through
    /// [`Core::paste`], which marks it and finds what would run.
    pub fn text(&self, text: impl Into<String>) {
        self.shared.post(Letter::Text(text.into()));
    }

    /// Bytes for the program, as they are. The view stays where it is.
    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        self.shared.post(Letter::Send(bytes.into()));
    }

    /// To write to the terminal from another thread.
    pub fn writer(&self) -> Writer {
        Writer(Arc::downgrade(&self.shared))
    }

    /// The answer to [`Clipboard::Read`]: what is in it, or `None` for no.
    pub fn answer_clipboard(&self, text: Option<String>) {
        self.shared.post(Letter::Clipboard(text));
    }

    /// Runs `f` on the terminal's thread, with the terminal, soon. What it should give back goes
    /// through [`Core::say`] or a channel.
    pub fn with(&self, f: impl FnOnce(&mut Core) + Send + 'static) {
        self.shared.post(Letter::Do(Box::new(f)));
    }

    /// The same with the [`Guest`] the terminal was opened with, if it is a `G`.
    pub fn guest<G: Guest>(&self, f: impl FnOnce(&mut G, &mut Core) + Send + 'static) {
        self.shared.post(Letter::Guest(Box::new(move |guest, core| {
            if let Some(guest) = (guest as &mut dyn Any).downcast_mut::<G>() {
                f(guest, core);
            }
        })));
    }

    /// Clears everything, modes and scrollback too, as `reset` does: for a screen a program left broken.
    pub fn reset(&self) {
        self.shared.post(Letter::Reset);
    }

    /// The terminal has the keys or not. The widget says it by itself.
    pub fn focus(&self, focused: bool) {
        if self.focus.swap(focused, Ordering::Relaxed) != focused {
            self.shared.post(Letter::Focus(focused));
        }
    }

    /// How many cells there are. The widget says it by itself.
    pub fn resize(&self, size: Size) {
        let size = Size {
            cols: size.cols.clamp(1, Size::MOST.0),
            rows: size.rows.clamp(1, Size::MOST.1),
            zoom: size.zoom,
        };
        if self.size.swap(size.pack(), Ordering::Relaxed) != size.pack() {
            self.shared.post(Letter::Size(size));
        }
    }

    /// How large the pixels of the text are made before the screen's scale is applied. The widget says
    /// it by itself.
    pub(super) fn density(&self, density: u16) {
        let density = density.clamp(1, 4);
        if self.density.swap(density, Ordering::Relaxed) != density {
            self.shared.post(Letter::Density(density));
        }
    }

    /// This frame was on the screen, so the next may be made. The widget says it by itself.
    pub fn drawn(&self, frame: &Frame) {
        if self.drawn.fetch_max(frame.seq, Ordering::Relaxed) < frame.seq {
            self.shared.post(Letter::Drawn(frame.seq));
        }
    }

    /// The program the terminal was opened with.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The program that is in front now, `None` when the terminal is done.
    pub fn front(&self) -> Option<Front> {
        pty::front(self.master.upgrade()?.as_fd(), self.pid)
    }
}

/// Writes to a terminal from any thread, in line with what the window sends. It doesn't keep it open.
#[derive(Clone)]
pub struct Writer(Weak<Shared>);

impl Writer {
    /// As [`Term::send`].
    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        if let Some(shared) = self.0.upgrade() {
            shared.post(Letter::Send(bytes.into()));
        }
    }

    /// Has the window drawn again, as a new frame does, because something that lies over it changed.
    pub fn redraw(&self) {
        if let Some(shared) = self.0.upgrade() {
            shared.tell(Event::Frame);
        }
    }
}

impl std::fmt::Debug for Writer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Writer")
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        self.shared.post(Letter::Close);
        self.shared.hang_up();
    }
}

impl std::fmt::Debug for Term {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Term")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}
