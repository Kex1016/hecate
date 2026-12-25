//! The terminal's thread: it reads what the program prints, writes what is typed, and makes frames.

use std::any::Any;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

use super::frame::{Colors, CursorShape, Size, vt_rgb};
use super::heard::{self, Heard, MOST_ANSWERS};
use super::keys::{Action, KeyPress};
use super::marks::{Command, Marks};
use super::painter::{Paint, Painter};
use super::pictures;
use super::pty::{self, Pty};
use super::term::{Clipboard, Event, Exit, Folder, Letter, Limits, Options, Shared};
use crate::vt::{
    self, Terminal, color, focus, key, mode::Mode, point::Point, screen::Screen, sys, terminal::Boundary,
    terminal::CursorStyle, terminal::ScrollViewport,
};

/// Output is drawn once the program is quiet for this long, so half a screen is rarely shown...
const QUIET: Duration = Duration::from_micros(500);
/// ...and this long after it began when it isn't.
const LONGEST: Duration = Duration::from_millis(8);
/// A program that asks to wait with drawing and forgets to end that is waited for this long.
const HOLD: Duration = Duration::from_secs(1);
/// Titles, folders, bells and progress are told this often at most.
const CALM: Duration = Duration::from_millis(50);
/// Read before the window's letters are looked at again: this much, or for this long when the output is
/// hard work.
const GULP: usize = 256 * 1024;
const GULP_TIME: Duration = Duration::from_millis(4);
/// Output still read after the program has ended, when others keep printing.
const LAST_WORDS: Duration = Duration::from_millis(200);

/// Something that lives beside the terminal, on its thread: it sees when there was output, and puts its
/// own marks into every frame. Search, scroll mode and link hints are made of it.
pub trait Guest: Any {
    /// Output was taken in.
    fn output(&mut self, core: &mut Core) {
        let _ = core;
    }

    /// A frame is about to be made.
    fn paint(&mut self, core: &mut Core, paint: &mut Paint) {
        let _ = (core, paint);
    }

    /// Does a small piece of work, a few milliseconds of it at most, and says if there is more. Called
    /// between output and keys as long as it says so, and again after [`Core::redraw`].
    fn step(&mut self, core: &mut Core) -> bool {
        let _ = core;
        false
    }
}

/// What became of a paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paste {
    Sent,
    /// It wasn't sent: it would run something as it lands.
    WouldRun,
    /// There was nothing to send, or no program to send it to.
    Nothing,
}

/// The terminal, on its thread.
pub struct Core {
    pub(super) marks: Marks,
    pub(super) term: Terminal<'static>,
    keys: key::Encoder<'static>,
    shared: Arc<Shared>,
    master: Option<Arc<OwnedFd>>,
    /// For the program, and how much of it went out.
    out: Vec<u8>,
    sent: usize,
    pub(super) size: Size,
    /// How many pixels of the screen a pixel of the text gets, where that is no whole number: rounded up.
    pub(super) density: u16,
    pub(super) colors: Colors,
    pub(super) focused: bool,
    asked: bool,
    dirty: bool,
    held: Option<Instant>,
    calm: Calm,
    calm_at: Option<Instant>,
}

#[derive(Default)]
struct Calm {
    title: bool,
    folder: bool,
    bell: bool,
    progress: Option<super::term::Progress>,
}

impl Calm {
    fn any(&self) -> bool {
        self.title || self.folder || self.bell || self.progress.is_some()
    }
}

impl Core {
    fn new(shared: &Arc<Shared>, master: Arc<OwnedFd>, options: &Options) -> super::VtResult<Core> {
        static DECODER: Once = Once::new();
        DECODER.call_once(|| {
            if let Err(error) = sys::PNG_DECODER.install(&pictures::Decoder) {
                tracing::warn!("no PNG pictures: {error}");
            }
        });
        let size = options.size;
        let mut term = Terminal::new(size.cols, size.rows)?;
        term.set_terminfo_name(options.term.as_bytes())?;
        heard::register(&mut term, size)?;
        let mut core = Core {
            marks: Marks::default(),
            term,
            keys: key::Encoder::new()?,
            shared: shared.clone(),
            master: Some(master),
            out: Vec::new(),
            sent: 0,
            size,
            density: 1,
            colors: options.colors,
            focused: false,
            asked: false,
            dirty: true,
            held: None,
            calm: Calm::default(),
            calm_at: None,
        };
        core.set_limits(options.limits)?;
        core.set_colors(options.colors)?;
        core.set_cursor(options.cursor)?;
        let (w, h) = size.cell();
        core.term.resize(size.cols, size.rows, w.into(), h.into())?;
        Ok(core)
    }

    /// The terminal core, to read.
    pub fn vt(&self) -> &Terminal<'static> {
        &self.term
    }

    /// The terminal core, to change. Its effects are Seance's own: registering others breaks it. For a
    /// new size use [`Term::resize`](super::Term::resize), which the program has to hear of as well.
    pub fn vt_mut(&mut self) -> &mut Terminal<'static> {
        self.dirty = true;
        &mut self.term
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn colors(&self) -> &Colors {
        &self.colors
    }

    pub fn set_colors(&mut self, colors: Colors) -> super::VtResult<()> {
        let mut palette = color::Palette::default();
        for (n, c) in colors.palette.into_iter().enumerate() {
            palette.0[n] = vt_rgb(c);
        }
        self.term
            .set_default_fg_color(Some(vt_rgb(colors.foreground)))?
            .set_default_bg_color(Some(vt_rgb(colors.background)))?
            .set_default_cursor_color(colors.cursor.map(vt_rgb))?
            .set_default_color_palette(Some(palette))?;
        self.colors = colors;
        self.dirty = true;
        Ok(())
    }

    /// How the cursor looks while no program asks for another shape. The hollow one is the widget's, for
    /// a window without the keys, and counts as a block.
    pub fn set_cursor(&mut self, shape: CursorShape) -> super::VtResult<()> {
        let style = match shape {
            CursorShape::Block | CursorShape::Hollow => CursorStyle::Block,
            CursorShape::Bar => CursorStyle::Bar,
            CursorShape::Underline => CursorStyle::Underline,
        };
        self.term.set_default_cursor_style(Some(style))?;
        self.dirty = true;
        Ok(())
    }

    /// What is over a lower limit goes at once: the oldest lines, and pictures.
    pub fn set_limits(&mut self, limits: Limits) -> super::VtResult<()> {
        self.term
            .set_scrollback_max_lines(Some(limits.scrollback))?
            .set_scrollback_max_bytes(Some(limits.scrollback_bytes))?
            .set_kitty_image_storage_limit(Some(limits.pictures))?
            // pictures come in pieces, so one piece needn't be large
            .set_apc_max_bytes_kitty(Some(limits.pictures as usize))?
            .set_clipboard_write_max_bytes(Some(limits.copy))?;
        self.dirty = true;
        Ok(())
    }

    /// Whether the terminal has the keys.
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// Has a new frame made even if nothing was printed.
    pub fn redraw(&mut self) {
        self.dirty = true;
    }

    /// Tells the window something: it gets [`Event::Guest`]. This always arrives, also at a window that is slow
    /// to take it, so say what was asked for, and nothing for every bit of what a program prints.
    pub fn say(&self, what: impl Any + Send + Sync) {
        self.shared.tell(Event::Guest(Arc::new(what)));
    }

    /// Bytes for the program.
    pub fn send(&mut self, bytes: &[u8]) {
        if self.master.is_some() {
            self.out.extend_from_slice(bytes);
        }
    }

    /// A key for the program.
    pub fn key(&mut self, press: &KeyPress) {
        let mut out = Vec::new();
        let written = press.event().and_then(|event| {
            self.keys
                .set_options_from_terminal(&self.term)
                .encode_to_vec(&event, &mut out)
        });
        if let Err(error) = written {
            tracing::warn!("a key was lost: {error}");
        }
        if out.is_empty() {
            return;
        }
        if press.action != Action::Release && !press.is_modifier() {
            self.scroll(ScrollViewport::Bottom);
        }
        self.send(&out);
    }

    /// Text for the program, without the control characters in it.
    pub fn text(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.scroll(ScrollViewport::Bottom);
        self.send(text.as_bytes());
    }

    /// Pastes `text`: marked as a paste for a program that knows such marks, and without control
    /// characters. [`Paste::WouldRun`] means that nothing was sent, because a line of it would run as it
    /// lands; ask, and come back with `anyway`.
    pub fn paste(&mut self, text: &str, anyway: bool) -> Paste {
        use crate::vt::{effect::ClipboardMime, paste};
        let options = paste::Options::new().with_allow_unsafe(anyway);
        let kinds = [ClipboardMime::new(b"text/plain")];
        if let Some(heard) = self.heard() {
            heard.pasting = true;
        }
        let sent = self.term.paste(options, &kinds, |_, out| {
            std::io::Write::write_all(out, text.as_bytes())
        });
        let Some(heard) = self.heard() else {
            return Paste::Nothing;
        };
        heard.pasting = false;
        let out = std::mem::take(&mut heard.out);
        match sent {
            Ok(true) => {
                self.scroll(ScrollViewport::Bottom);
                self.send(&out);
                Paste::Sent
            }
            Ok(false) => Paste::Nothing,
            Err(vt::Error::Rejected) => Paste::WouldRun,
            Err(error) => {
                tracing::warn!("a paste was lost: {error}");
                Paste::Nothing
            }
        }
    }

    pub fn scroll(&mut self, to: ScrollViewport) {
        if to == ScrollViewport::Bottom && self.term.viewport_active().unwrap_or(false) {
            return;
        }
        if let Err(error) = self.term.scroll_viewport(to) {
            tracing::warn!("can't scroll: {error}");
        }
        self.dirty = true;
    }

    /// The commands whose rows are still kept, oldest first, each with its row of the whole screen.
    /// Empty when the shell doesn't mark them.
    pub fn commands(&self) -> impl DoubleEndedIterator<Item = (u64, Command)> + '_ {
        self.marks.all(Instant::now())
    }

    /// Answers the program that asked for the clipboard: with what is in it, or `None` for no.
    pub fn answer_clipboard(&mut self, text: Option<&str>) {
        let Some(heard) = self.heard() else { return };
        let Some(Clipboard::Read { primary }) = heard.asked.take() else {
            return;
        };
        self.asked = false;
        let mut answer = format!("\x1b]52;{};", if primary { 'p' } else { 'c' });
        base64(text.unwrap_or_default().as_bytes(), &mut answer);
        answer.push_str("\x1b\\");
        self.send(answer.as_bytes());
    }

    fn heard(&mut self) -> Option<&mut Heard> {
        self.term.effect_handler_mut::<Heard>().ok()
    }

    /// Works through what the program printed.
    fn take_in(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            // Where a command begins is where the cursor is when the shell says so.
            match self.term.vt_write_until(bytes, Boundary::OSC_END) {
                Ok(Some(stop)) if stop.consumed > 0 => {
                    bytes = bytes.get(stop.consumed..).unwrap_or_default();
                    self.take_marks();
                }
                Ok(_) => break,
                Err(error) => {
                    tracing::warn!("output was lost: {error}");
                    break;
                }
            }
        }
        self.dirty = true;
        self.collect();
    }

    fn take_marks(&mut self) {
        let Some(heard) = self.heard() else { return };
        if heard.marks.is_empty() {
            return;
        }
        let now = Instant::now();
        for mark in std::mem::take(&mut heard.marks) {
            if let Some(command) = self.marks.mark(&self.term, mark, now) {
                self.shared.tell(Event::Command(command));
            }
        }
    }

    /// Takes what the terminal core called back with.
    fn collect(&mut self) {
        self.take_marks();
        let waiting = self.out.len() - self.sent;
        let Some(heard) = self.heard() else { return };
        let answers = std::mem::take(&mut heard.out);
        let notices = std::mem::take(&mut heard.notices);
        let copied = heard.copied.take();
        let question = heard.asked.clone();
        let held = heard.held;
        let reset = std::mem::take(&mut heard.reset);
        let title = std::mem::take(&mut heard.title);
        let folder = std::mem::take(&mut heard.folder);
        let bell = std::mem::take(&mut heard.bell);
        let progress = heard.progress.take();

        if waiting + answers.len() <= MOST_ANSWERS {
            self.send(&answers);
        }
        for notice in notices {
            self.shared.tell(Event::Notice(notice));
        }
        if let Some(copied) = copied {
            self.shared.tell(Event::Clipboard(copied));
        }
        if let Some(question) = question.filter(|_| !self.asked) {
            self.asked = true;
            self.shared.tell(Event::Clipboard(question));
        }
        self.held = held.then(|| self.held.unwrap_or_else(Instant::now));
        if reset {
            self.marks.clear();
        }
        self.calm.title |= title || reset;
        self.calm.folder |= folder;
        self.calm.bell |= bell;
        self.calm.progress = progress
            .or(self.calm.progress)
            .or(reset.then_some(super::term::Progress::None));
    }

    fn tell_calmly(&mut self, now: Instant) {
        if !self.calm.any() || self.calm_at.is_some_and(|at| now < at) {
            return;
        }
        self.calm_at = Some(now + CALM);
        let calm = std::mem::take(&mut self.calm);
        if calm.title {
            let title = self.term.title().map(String::from_utf8_lossy).unwrap_or_default();
            self.shared.tell(Event::Title(super::plain(&title, 256)));
        }
        if calm.folder
            && let Some(folder) = self.term.pwd().ok().and_then(folder)
        {
            self.shared.tell(Event::Folder(folder));
        }
        if calm.bell {
            self.shared.tell(Event::Bell);
        }
        if let Some(progress) = calm.progress {
            self.shared.tell(Event::Progress(progress));
        }
    }

    fn resize(&mut self, size: Size) {
        if size == self.size {
            return;
        }
        self.size = size;
        if let Some(heard) = self.heard() {
            heard.size = size;
        }
        let (w, h) = size.cell();
        if let Err(error) = self.term.resize(size.cols, size.rows, w.into(), h.into()) {
            tracing::warn!("can't have {} by {} cells: {error}", size.cols, size.rows);
        }
        if let Some(master) = &self.master {
            let _ = pty::resize(master.as_fd(), size);
        }
        self.dirty = true;
    }

    fn focus(&mut self, focused: bool) {
        self.focused = focused;
        self.dirty = true;
        if self.term.mode(Mode::FOCUS_EVENT).unwrap_or(false) {
            let event = if focused {
                focus::Event::Gained
            } else {
                focus::Event::Lost
            };
            let mut out = [0; 8];
            if let Ok(n) = event.encode(&mut out) {
                self.send(&out[..n]);
            }
        }
    }

    fn reset(&mut self) {
        // A reset leaves a sequence open that a program didn't end; CAN ends it.
        self.term.vt_write(b"\x18");
        self.term.reset();
        self.marks.clear();
        let _ = self.set_colors(self.colors);
        self.calm.title = true;
        self.calm.progress = Some(super::term::Progress::None);
        self.dirty = true;
    }

    /// A password is being typed at a plain prompt: lines go through whole, and nothing is shown.
    pub(super) fn secret(&self) -> bool {
        use rustix::termios::{LocalModes, tcgetattr};
        self.master
            .as_ref()
            .and_then(|m| tcgetattr(m).ok())
            .is_some_and(|t| {
                t.local_modes.contains(LocalModes::ICANON) && !t.local_modes.contains(LocalModes::ECHO)
            })
    }

    pub(super) fn alternate(&self) -> bool {
        matches!(self.term.active_screen(), Ok(Screen::Alternate))
    }

    /// The link of a cell in view, if it has one.
    pub fn link(&self, point: Point) -> Option<String> {
        let at = self.term.grid_ref(point).ok()?;
        let mut uri = vec![0; 256];
        loop {
            match at.hyperlink_uri(&mut uri) {
                Ok(0) => return None,
                Ok(n) => {
                    uri.truncate(n);
                    return String::from_utf8(uri).ok();
                }
                Err(vt::Error::OutOfSpace { required }) if required > uri.len() && required <= 1 << 16 => {
                    uri.resize(required, 0);
                }
                Err(_) => return None,
            }
        }
    }
}

/// The folder in a `file://machine/path` a shell sent.
fn folder(url: &[u8]) -> Option<Folder> {
    use std::os::unix::ffi::OsStringExt;
    let rest = url
        .strip_prefix(b"file://")
        .or(url.strip_prefix(b"kitty-shell-cwd://"))?;
    let slash = rest.iter().position(|b| *b == b'/')?;
    let (host, path) = rest.split_at(slash);
    let mut out = Vec::with_capacity(path.len());
    let mut bytes = path.iter().copied();
    while let Some(b) = bytes.next() {
        let hex = |b: Option<u8>| char::from(b?).to_digit(16);
        match b {
            b'%' => out.push((hex(bytes.next())? * 16 + hex(bytes.next())?) as u8),
            b => out.push(b),
        }
    }
    if out.contains(&0) {
        return None;
    }
    let host = String::from_utf8_lossy(host);
    let here = rustix::system::uname();
    let ours = host.is_empty() || host == "localhost" || here.nodename().to_bytes() == host.as_bytes();
    Some(Folder {
        path: std::ffi::OsString::from_vec(out).into(),
        host: (!ours).then(|| super::plain(&host, 64)),
    })
}

fn base64(bytes: &[u8], out: &mut String) {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for three in bytes.chunks(3) {
        let at = |n: usize| u32::from(three.get(n).copied().unwrap_or(0));
        let all = at(0) << 16 | at(1) << 8 | at(2);
        for n in 0..4 {
            out.push(if n <= three.len() {
                char::from(DIGITS[(all >> (18 - 6 * n) & 63) as usize])
            } else {
                '='
            });
        }
    }
}

/// Says that the program is lost if the thread ends in a way nobody planned.
struct Goodbye<'a> {
    shared: &'a Shared,
    said: bool,
}

impl Drop for Goodbye<'_> {
    fn drop(&mut self) {
        if !self.said {
            self.shared.tell(Event::Exit(Exit::Lost));
        }
    }
}

pub(super) fn run(
    shared: &Arc<Shared>,
    pty: Pty,
    options: &Options,
    guest: Option<Box<dyn FnOnce() -> Box<dyn Guest> + Send>>,
) {
    let mut goodbye = Goodbye { shared, said: false };
    let start = Core::new(shared, pty.master.clone(), options).and_then(|core| Ok((core, Painter::new()?)));
    match start {
        Ok((core, painter)) => Engine {
            core,
            painter,
            guest: guest.map(|g| g()),
            pty: Some(pty),
            buffer: vec![0; 64 * 1024].into(),
            shown: 0,
            seen: 0,
            began: None,
            quiet: Instant::now(),
            ending: None,
            readable: true,
            wants_step: false,
            next_picture: None,
        }
        .run(&mut goodbye),
        Err(error) => {
            tracing::error!("no terminal: {error}");
            pty.close();
        }
    }
}

struct Engine {
    core: Core,
    painter: Painter,
    guest: Option<Box<dyn Guest>>,
    pty: Option<Pty>,
    buffer: Box<[u8]>,
    /// The last frame made, and the last one that was on the screen.
    shown: u64,
    seen: u64,
    /// When the first thing happened that no frame shows yet, and the last.
    began: Option<Instant>,
    quiet: Instant,
    /// The program has ended; until then others are listened to.
    ending: Option<Instant>,
    /// The other end is open.
    readable: bool,
    wants_step: bool,
    next_picture: Option<Instant>,
}

impl Engine {
    fn run(mut self, goodbye: &mut Goodbye<'_>) {
        self.wants_step = self.guest.is_some();
        loop {
            let now = Instant::now();
            if !self.write() {
                self.readable = false;
            }
            self.core.tell_calmly(now);
            self.finish(now, goodbye);
            self.note(now);
            if self.due().is_some_and(|at| at <= now) {
                self.draw(now);
            }
            if self.wants_step {
                self.wants_step = self.with_guest(|g, core| g.step(core)).unwrap_or(false);
                // what the step changed is drawn, though nothing else may ever happen
                self.note(Instant::now());
            }
            if !self.wait() {
                break;
            }
        }
        if let Some(pty) = self.pty.take() {
            self.core.master = None;
            pty.close();
        }
        goodbye.said = true;
    }

    /// Something changed that no frame shows, so one is due.
    fn note(&mut self, now: Instant) {
        if self.core.dirty {
            self.began.get_or_insert(now);
        }
    }

    fn with_guest<T>(&mut self, f: impl FnOnce(&mut dyn Guest, &mut Core) -> T) -> Option<T> {
        self.guest.as_deref_mut().map(|g| f(g, &mut self.core))
    }

    /// When the next frame should be made, `None` while there is nothing new or the last one wasn't on
    /// the screen yet.
    fn due(&self) -> Option<Instant> {
        if self.shown > self.seen {
            return None;
        }
        let new = self.began.map(|began| {
            let at = (self.quiet + QUIET).min(began + LONGEST);
            match self.core.held {
                Some(held) => at.max(held + HOLD),
                None => at,
            }
        });
        match (new, self.next_picture) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn draw(&mut self, now: Instant) {
        self.core.dirty = false;
        self.began = None;
        self.shown += 1;
        let guest = self.guest.as_deref_mut();
        match self.painter.frame(&mut self.core, guest, self.shown, now) {
            Ok((frame, next)) => {
                self.next_picture = next;
                self.core.shared.show(frame);
            }
            Err(error) => {
                tracing::warn!("a frame was lost: {error}");
                self.next_picture = None;
                self.seen = self.shown;
            }
        }
        // what painting changed is in the frame
        self.core.dirty = false;
    }

    /// Waits until there is something to do and does it. `false` when the terminal is to be closed.
    fn wait(&mut self) -> bool {
        let now = Instant::now();
        let until = [
            self.due(),
            self.core.calm.any().then_some(self.core.calm_at.unwrap_or(now)),
            self.ending,
            self.wants_step.then_some(now),
        ]
        .into_iter()
        .flatten()
        .min();
        let shared = self.core.shared.clone();
        let mut fds = vec![PollFd::new(&shared.bell, PollFlags::IN)];
        let mut asked = PollFlags::empty();
        if let Some(pty) = &self.pty {
            asked.set(PollFlags::IN, self.readable);
            asked.set(PollFlags::OUT, self.core.sent < self.core.out.len());
            // An end that hung up is always ready, so it isn't asked about when nothing is wanted.
            if !asked.is_empty() {
                fds.push(PollFd::new(&pty.master, asked));
            }
            if self.ending.is_none() {
                fds.push(PollFd::new(&pty.ended, PollFlags::IN));
            }
        }
        let timeout = until.map(|at| {
            let left = at.saturating_duration_since(now);
            Timespec {
                tv_sec: left.as_secs() as i64,
                tv_nsec: left.subsec_nanos().into(),
            }
        });
        if let Err(error) = poll(&mut fds, timeout.as_ref())
            && error != rustix::io::Errno::INTR
        {
            tracing::error!("can't wait for the program: {error}");
            return false;
        }
        let got: Vec<PollFlags> = fds.iter().map(PollFd::revents).collect();
        drop(fds);
        if got[0].contains(PollFlags::IN) && !self.letters(&shared) {
            return false;
        }
        let mut rest = got[1..].iter();
        if self.pty.is_some() {
            if !asked.is_empty()
                && let Some(master) = rest.next()
                && !master.is_empty()
                && asked.contains(PollFlags::IN)
            {
                self.read();
            }
            if rest.next().is_some_and(|ended| !ended.is_empty()) {
                self.ending = Some(Instant::now() + LAST_WORDS);
            }
        }
        true
    }

    fn letters(&mut self, shared: &Shared) -> bool {
        let mut rung = [0; 8];
        let _ = rustix::io::read(&shared.bell, &mut rung);
        let mut size = None;
        for letter in shared.letters() {
            match letter {
                Letter::Key(key) => self.core.key(&key),
                Letter::Text(text) => self.core.text(&text),
                Letter::Send(bytes) => self.core.send(&bytes),
                // a window being pulled larger sends many, and only the last counts
                Letter::Size(to) => {
                    size = Some(to);
                    continue;
                }
                Letter::Density(density) => {
                    self.core.density = density;
                    self.core.dirty = true;
                }
                Letter::Focus(focused) => self.core.focus(focused),
                Letter::Drawn(seq) => self.seen = self.seen.max(seq),
                Letter::Reset => self.core.reset(),
                Letter::Clipboard(text) => self.core.answer_clipboard(text.as_deref()),
                Letter::Do(f) => {
                    if let Some(size) = size.take() {
                        self.core.resize(size);
                    }
                    f(&mut self.core);
                }
                Letter::Guest(f) => {
                    if let Some(size) = size.take() {
                        self.core.resize(size);
                    }
                    self.with_guest(f);
                }
                Letter::Close => return false,
            }
            self.core.collect();
        }
        if let Some(size) = size {
            self.core.resize(size);
            self.core.collect();
        }
        // what was typed is drawn at once if it changed something by itself
        self.wants_step |= self.guest.is_some() && self.core.dirty;
        true
    }

    fn read(&mut self) {
        let Some(pty) = &self.pty else { return };
        let mut all = 0;
        let began = Instant::now();
        while all < GULP && began.elapsed() < GULP_TIME {
            match pty::read(pty.master.as_fd(), &mut self.buffer) {
                Ok(0) => break,
                Ok(n) => {
                    self.core.take_in(&self.buffer[..n]);
                    all += n;
                }
                Err(_) => {
                    self.readable = false;
                    break;
                }
            }
        }
        if all > 0 {
            self.quiet = Instant::now();
            self.began.get_or_insert(self.quiet);
            self.with_guest(|g, core| g.output(core));
            self.wants_step = self.guest.is_some();
        }
    }

    /// Writes what the program takes now. `false` when it takes nothing ever again.
    fn write(&mut self) -> bool {
        let core = &mut self.core;
        let Some(pty) = &self.pty else { return true };
        while core.sent < core.out.len() {
            match pty::write(pty.master.as_fd(), &core.out[core.sent..]) {
                Ok(0) => {
                    // what went out isn't kept for as long as the rest waits
                    if core.sent > 64 * 1024 {
                        core.out.drain(..core.sent);
                        core.sent = 0;
                    }
                    return true;
                }
                Ok(n) => core.sent += n,
                Err(_) => {
                    core.out = Vec::new();
                    core.sent = 0;
                    return false;
                }
            }
        }
        core.out.clear();
        core.out.shrink_to(64 * 1024);
        core.sent = 0;
        true
    }

    /// The program has ended and what it printed was read: says so.
    fn finish(&mut self, now: Instant, goodbye: &mut Goodbye<'_>) {
        let Some(until) = self.ending else { return };
        if self.readable && now < until {
            // whatever it printed last is in the pipe already
            let Some(pty) = &self.pty else { return };
            let mut fds = [PollFd::new(&pty.master, PollFlags::IN)];
            let none = Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            if poll(&mut fds, Some(&none)).is_ok_and(|n| n > 0) {
                return;
            }
        }
        self.ending = None;
        let Some(mut pty) = self.pty.take() else { return };
        self.core.master = None;
        self.core.out = Vec::new();
        self.core.sent = 0;
        let exit = match pty.child.wait() {
            Ok(status) => match (status.code(), status.signal()) {
                (Some(code), _) => Exit::Code(code),
                (_, Some(signal)) => Exit::Signal(signal),
                _ => Exit::Lost,
            },
            Err(_) => Exit::Lost,
        };
        // what it left running loses the terminal with it
        drop(pty);
        self.core.dirty = true;
        self.core.calm_at = None;
        self.core.tell_calmly(now);
        self.core.shared.tell(Event::Exit(exit));
        goodbye.said = true;
    }
}
