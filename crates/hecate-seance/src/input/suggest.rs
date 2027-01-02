//! The suggestions of a terminal: which keys are the list's, and when it may be seen.
//!
//! The [`Model`] knows what the shell said. Here is what it can't know: whether what it knows is what is
//! on the screen, and what else has the screen or the keys.
//!
//! - **Nothing overtakes a key.** What the model has to type comes on the socket's thread, and keys come on
//!   the window's. Both are done under one lock (`Order`) until they are on their way to the program, so
//!   they arrive in the order in which the model counted them.
//! - **A key belongs to who got it first.** A key that went down for the list is the list's until it comes
//!   up: one that took a row and is still held never runs the line.
//! - **Only what is seen takes keys.** The arrows, Enter and Escape are the program's unless the list is
//!   drawn, and that it is only while the line it is for stands before the cursor.
//! - **Another list of nushell's comes first.** After a chord that may have opened one, or an editor for
//!   the line, this one stays away until that is over ([`Aside`]).

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use haiiro_iced::iced::keyboard::Key;
use haiiro_iced::iced::keyboard::key::{Named, Physical};

use super::reader::{Before, Seen};
use crate::suggest::model::{self, Did, Event, Lookup, Model};
use crate::suggest::{Act, Hello, List, Listener, Look, Popover, Reply, Settings, Told, quiet};
use crate::widget::{Frame, KeyPress, Size, Term, Writer};

/// A key that was sent this long ago is not on its way any more.
const ON_WAY: Duration = Duration::from_secs(1);
/// When Seance was slow to answer, nushell tells a line once more from beside, for a second. What comes
/// sooner after an editor was asked for may be from before it.
const AGAIN: Duration = Duration::from_millis(1500);
/// Lines that are kept to know the screen by, when it is a few letters behind.
const KEPT: usize = 8;

/// The environment of the shell.
pub type Env = Arc<Vec<(OsString, OsString)>>;

/// What goes down with a key is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Owner {
    Program,
    /// The find line.
    Line,
    List,
}

/// Why the list stays away although the shell told a line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Aside {
    #[default]
    No,
    /// Something of nushell's own may be open and have the keys, until Enter or Escape.
    Menu,
    /// An editor has the line since then. nushell tells nobody, but it does tell the line once it is
    /// over. First come as many lines as keys were still on their way to it.
    Editor(Instant, u32),
}

#[derive(Default)]
struct Order {
    aside: Aside,
    /// Keys that went to the shell since it told a line, and when the last one did.
    sent: u32,
    last: Option<Instant>,
    /// The lines that were told since the last one ran, up to the cursor, the newest last.
    lines: VecDeque<String>,
    /// A command runs, by the marks around its output.
    runs: bool,
}

impl Order {
    /// How many keys it took to this line: what was typed before the prompt was there comes as one.
    fn keys(&self, told: &Told) -> u32 {
        let before = self.lines.back().map_or(0, |line| line.chars().count());
        let now = end_of(told.before()).chars().count();
        now.abs_diff(before).max(1) as u32
    }
}

/// What the socket's thread has.
struct Ears {
    /// Held while the model works and until what came of it is sent, never while anything is looked up or
    /// drawn.
    order: Mutex<Order>,
    model: Model,
}

impl Ears {
    fn order(&self) -> MutexGuard<'_, Order> {
        self.order.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hide(&self) {
        let _order = self.order();
        if self.model.popover().is_some() {
            self.model.hide();
        }
    }

    /// A line ran, or is over. It may be one from before an editor was asked for.
    fn over(&self, order: &mut Order) {
        if order.aside == Aside::Menu {
            self.back(order);
        }
    }

    /// The list comes back, with the next change of the line.
    fn back(&self, order: &mut Order) {
        if order.aside != Aside::No {
            order.aside = Aside::No;
            self.model.hide();
        }
    }
}

impl Listener for Ears {
    fn hello(&self, hello: Hello) {
        self.model.hello(hello);
    }

    fn told(&self, told: Told) -> Reply {
        let mut order = self.order();
        match order.aside {
            Aside::Editor(since, 0) if since.elapsed() > AGAIN => self.back(&mut order),
            Aside::Editor(since, before) => {
                order.aside = Aside::Editor(since, before.saturating_sub(order.keys(&told)));
            }
            Aside::No | Aside::Menu => {}
        }
        // the first comes with the prompt and not for a key
        if !order.lines.is_empty() {
            order.sent = order.sent.saturating_sub(order.keys(&told));
        }
        if order.lines.len() == KEPT {
            order.lines.pop_front();
        }
        order.lines.push_back(end_of(told.before()).to_owned());
        let mut reply = self.model.told(told);
        if order.aside != Aside::No {
            reply.look = Look::No;
        }
        reply
    }

    fn list(&self, list: List) {
        let _order = self.order();
        self.model.list(list);
    }

    fn ran(&self, line: Option<String>) {
        let mut order = self.order();
        self.over(&mut order);
        // this was for Enter, and the rest is still on its way
        order.sent = order.sent.saturating_sub(1);
        order.lines.clear();
        self.model.ran(line);
    }
}

/// Looks up what can be known quietly, on a thread of its own.
fn look(ears: &Weak<Ears>, env: &Env, lookup: Lookup) {
    let (ears, env) = (ears.clone(), env.clone());
    let begun = std::thread::Builder::new()
        .name("seance-look".into())
        .spawn(move || {
            let Lookup {
                number,
                told,
                place,
                stop,
            } = lookup;
            let list = quiet::look(number, &told, &place, &env, &stop);
            if let Some(ears) = ears.upgrade() {
                ears.list(list);
            }
        });
    if let Err(e) = begun {
        tracing::warn!("no thread to look for suggestions on: {e}");
    }
}

/// The list as it is drawn.
#[derive(Clone, Debug)]
pub struct Shown {
    pub list: Arc<Popover>,
    /// The cell of the cursor, with the list's line before it.
    pub cursor: (u16, u16),
}

pub(super) struct Suggest {
    ears: Arc<Ears>,
    pub settings: Settings,
    shown: Option<Shown>,
    size: Option<Size>,
}

impl Suggest {
    pub fn new(writer: Writer, settings: Settings, env: Env) -> Suggest {
        let ears = Arc::new_cyclic(|ears: &Weak<Ears>| {
            let ears = ears.clone();
            let tell = move |event| match event {
                Event::Changed => writer.redraw(),
                Event::Type(keys) => writer.send(keys),
                Event::Look(lookup) => look(&ears, &env, lookup),
                // what is set says how they are at first, and this is only about the list that is open
                Event::Details(_) => {}
            };
            Ears {
                order: Mutex::default(),
                model: Model::new(settings, tell),
            }
        });
        Suggest {
            ears,
            settings,
            shown: None,
            size: None,
        }
    }

    pub fn listener(&self) -> Arc<dyn Listener> {
        self.ears.clone()
    }

    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    pub fn set(&mut self, settings: Settings) {
        self.settings = settings;
        let _order = self.ears.order();
        self.ears.model.set(settings);
    }

    /// A command began, or ended.
    pub fn command(&self, command: &crate::widget::Command) {
        let mut order = self.ears.order();
        match command.state {
            crate::widget::CommandState::Running => order.runs = true,
            crate::widget::CommandState::Ended(status) => {
                order.runs = false;
                self.ears.over(&mut order);
                self.ears.model.ended(command.took, status);
            }
        }
    }

    /// Something else has the keys or the screen: the list is closed until the line changes.
    pub fn hide(&mut self) {
        self.shown = None;
        self.ears.hide();
    }

    /// Sees what there is to draw. `free` is whether nothing but the program has the keys.
    pub fn look(&mut self, frame: &Frame, free: bool) {
        // where the line is now only the next frame shows
        if self
            .size
            .replace(frame.size)
            .is_some_and(|size| size != frame.size)
            || !clear(frame, free)
        {
            return self.hide();
        }
        let order = self.ears.order();
        let list = self.ears.model.popover().filter(|_| order.aside == Aside::No);
        let Some(list) = list else {
            self.shown = None;
            return;
        };
        let before = frame.guest::<Seen>().and_then(|seen| seen.before.as_ref());
        match (before, &frame.cursor) {
            // in the middle of writing its line
            (_, Some(cursor)) if cursor.hidden => {}
            (Some(before), Some(cursor)) if before.is(end_of(list.told.before())) => {
                let cursor = (cursor.col, cursor.row);
                self.shown = Some(Shown { list, cursor });
            }
            (Some(before), Some(_))
                if order
                    .lines
                    .iter()
                    // an empty one stands everywhere
                    .any(|line| !line.is_empty() && before.is(line)) =>
            {
                // The line is told before it is drawn. Until then what is there stays there.
                if let Some(shown) = &mut self.shown
                    && shown.list.told == list.told
                {
                    shown.list = list;
                }
            }
            _ => self.shown = None,
        }
    }

    /// A key that goes down at the prompt. `held` says whose it is when it was down before. Gives whose it
    /// is now.
    pub fn key(&mut self, term: &Term, free: bool, key: KeyPress, held: Option<Owner>) -> Owner {
        let ears = self.ears.clone();
        let model = &ears.model;
        let frame = term.frame();
        let clear = clear(&frame, free);
        let name = name(&key);
        let mut order = ears.order();
        let open = model.popover();
        let did = match held {
            Some(Owner::List) => {
                // the arrows go on in the list, and nothing that was for it reaches the program
                let goes_on = match name {
                    model::Key::Down => open.as_ref().is_some_and(|list| !list.rows.is_empty()),
                    model::Key::Up => open
                        .as_ref()
                        .is_some_and(|list| !list.rows.is_empty() && list.moved),
                    _ => false,
                };
                if goes_on && self.shown.is_some() && clear && order.aside == Aside::No {
                    model.key(name);
                }
                Did::Keep
            }
            _ if !clear || order.aside != Aside::No => {
                if open.is_some() {
                    model.hide();
                }
                model.key(model::Key::Other)
            }
            Some(_) => {
                // it began in the program, and a list that opened since doesn't get it
                if name != model::Key::Other && open.is_some() {
                    model.hide();
                }
                model.key(match name {
                    model::Key::Up | model::Key::Down => name,
                    _ => model::Key::Other,
                })
            }
            None => {
                let seen = self.shown.is_some() || matches!(name, model::Key::Tab | model::Key::Ask);
                if !seen && name != model::Key::Other && open.is_some() {
                    model.hide();
                }
                model.key(name)
            }
        };
        let owner = match did {
            Did::Pass => {
                let chord = chord(&key);
                term.key(key);
                self.passed(&mut order, &frame, chord);
                Owner::Program
            }
            Did::Type(keys) => {
                term.send(keys);
                Owner::List
            }
            Did::Keep => Owner::List,
        };
        drop(order);
        self.look(&frame, free);
        owner
    }

    /// What a key that the shell gets may do to what is open there.
    fn passed(&self, order: &mut Order, frame: &Frame, chord: Chord) {
        let on_way = order.last.is_some_and(|last| last.elapsed() < ON_WAY);
        let before = if on_way { order.sent } else { 0 };
        order.sent = before + 1;
        order.last = Some(Instant::now());
        match chord {
            Chord::Ends if order.aside == Aside::Menu => self.ears.back(order),
            // in a program it is something else
            Chord::Opens | Chord::Edits if frame.alternate => {}
            Chord::Opens if order.runs => {}
            Chord::Opens if order.aside == Aside::No => {
                order.aside = Aside::Menu;
                self.ears.model.hide();
            }
            Chord::Edits => {
                // One more, for what nushell tells by itself, as when the window gets another size. What is
                // typed while a command runs comes as one line, after the empty one of the new prompt.
                let before = if order.runs { 1 } else { before };
                order.aside = Aside::Editor(Instant::now(), before + 1);
                self.ears.model.hide();
            }
            _ => {}
        }
    }

    /// Something else that is typed: a paste, or a word of the input method. `send` has it on its way.
    pub fn other(&mut self, term: &Term, send: impl FnOnce()) {
        let mut order = self.ears.order();
        self.ears.model.key(model::Key::Other);
        send();
        self.passed(&mut order, &term.frame(), Chord::Plain);
    }

    /// The mouse or a finger did something in the list. Gives whether something is typed for it.
    pub fn act(&mut self, term: &Term, free: bool, act: Act) -> bool {
        let frame = term.frame();
        let order = self.ears.order();
        if self.shown.is_none() || !clear(&frame, free) || order.aside != Aside::No {
            return false;
        }
        let did = self.ears.model.act(act);
        let types = match did {
            Did::Type(keys) => {
                term.send(keys);
                true
            }
            Did::Keep | Did::Pass => false,
        };
        drop(order);
        self.look(&frame, free);
        types
    }
}

/// The program is at a plain screen with its newest line in view, and has the keys.
fn clear(frame: &Frame, free: bool) -> bool {
    free && !frame.alternate && !frame.secret && frame.scroll.at_bottom()
}

/// The part of the text before the cursor that is in the cursor's own line.
fn end_of(before: &str) -> &str {
    before.rsplit('\n').next().unwrap_or_default()
}

impl Before {
    /// Whether `line` stands there, as far as can be seen.
    fn is(&self, line: &str) -> bool {
        let ends = |line: &str| {
            let mut screen = self.text.chars().rev();
            for c in line.chars().rev() {
                // nobody knows how wide that is
                if c.is_control() {
                    return true;
                }
                match screen.next() {
                    Some(s) if s == c => {}
                    Some(_) => return false,
                    None => return !self.text.is_empty(),
                }
            }
            true
        };
        let mut less = line.chars();
        ends(line) || self.edge && less.next_back().is_some() && ends(less.as_str())
    }
}

/// What a key is to the list.
fn name(key: &KeyPress) -> model::Key {
    if key.mods.control() && !key.mods.shift() && !key.mods.alt() && !key.mods.logo() {
        return match key.key.as_ref() {
            Key::Named(Named::Space) | Key::Character(" ") => model::Key::Ask,
            _ => model::Key::Other,
        };
    }
    if !key.mods.is_empty() {
        return model::Key::Other;
    }
    match key.key {
        Key::Named(Named::Tab) => model::Key::Tab,
        Key::Named(Named::ArrowUp) => model::Key::Up,
        Key::Named(Named::ArrowDown) => model::Key::Down,
        Key::Named(Named::Enter) => model::Key::Enter,
        Key::Named(Named::Escape) => model::Key::Escape,
        _ => model::Key::Other,
    }
}

/// What a key can do to nushell's line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chord {
    /// It writes, deletes or moves.
    Plain,
    /// It closes what was open.
    Ends,
    /// It may open something that has the keys then: the history, the help.
    Opens,
    /// An editor for the line.
    Edits,
}

fn chord(key: &KeyPress) -> Chord {
    let mods = key.mods;
    match &key.key {
        Key::Named(Named::Enter | Named::Escape) => return Chord::Ends,
        Key::Named(
            Named::Tab
            | Named::Space
            | Named::Backspace
            | Named::Delete
            | Named::Insert
            | Named::Home
            | Named::End
            | Named::PageUp
            | Named::PageDown
            | Named::ArrowUp
            | Named::ArrowDown
            | Named::ArrowLeft
            | Named::ArrowRight,
        ) => return Chord::Plain,
        Key::Named(_) => return Chord::Opens,
        _ => {}
    }
    if !(mods.control() || mods.alt() || mods.logo()) {
        return Chord::Plain;
    }
    let letter = letter(key);
    match letter {
        Some('o') if mods.control() => Chord::Edits,
        Some('c' | 'j' | 'm') if mods.control() && !mods.alt() => Chord::Ends,
        Some(c) if "abdefghiklnpuwyz".contains(c) && mods.control() && !mods.alt() => Chord::Plain,
        Some(c) if "bcdflu".contains(c) && mods.alt() && !mods.control() => Chord::Plain,
        _ => Chord::Opens,
    }
}

/// The letter on a key, also where the layout has another than a Latin one there.
fn letter(key: &KeyPress) -> Option<char> {
    let of = match &key.key {
        Key::Character(text) => text.chars().next().filter(char::is_ascii),
        _ => None,
    };
    let there = || match key.physical {
        Physical::Code(code) => format!("{code:?}").strip_prefix("Key")?.chars().next(),
        Physical::Unidentified(_) => None,
    };
    Some(of.or_else(there)?.to_ascii_lowercase())
}

/// Where the list goes, and what is around it.
#[derive(Clone, Copy, Debug)]
pub struct Around<'a> {
    pub zoom: crate::widget::Zoom,
    /// How far the grid is moved up.
    pub lift: f32,
    /// What covers the bottom.
    pub covered: f32,
    pub pad: bool,
    /// The folder that is written `~`.
    pub home: &'a Path,
}

#[cfg(test)]
mod tests {
    use haiiro_iced::iced::keyboard::Modifiers;
    use haiiro_iced::iced::keyboard::key::Code;

    use super::*;
    use crate::widget::{Action, Colors};

    fn press(key: Key, mods: Modifiers, at: Code) -> KeyPress {
        KeyPress {
            action: Action::Press,
            modified: key.clone(),
            key,
            mods,
            physical: Physical::Code(at),
            location: haiiro_iced::iced::keyboard::Location::Standard,
            text: None,
        }
    }

    #[test]
    fn it_may_only_be_seen_at_a_plain_screen_that_has_its_end_in_view() {
        let with = |change: fn(&mut Frame)| {
            let mut frame = Frame::blank(Size::default(), &Colors::default());
            change(&mut frame);
            frame
        };
        assert!(clear(&with(|_| {}), true));
        assert!(!clear(&with(|_| {}), false));
        assert!(!clear(&with(|frame| frame.alternate = true), true));
        assert!(!clear(&with(|frame| frame.secret = true), true));
        assert!(!clear(&with(|frame| frame.scroll.total += 1), true));
    }

    #[test]
    fn the_line_has_to_stand_before_the_cursor() {
        let on = |text: &str, edge| Before {
            text: text.into(),
            edge,
        };
        assert!(on("> git st", false).is("git st"));
        assert!(!on("> git s", false).is("git st"));
        assert!(!on("> git sta", false).is("git st"));
        assert!(!on("", false).is("git st"));
        // only the end of a long one is known
        assert!(on("it st", false).is("git st"));
        // the last letter is under the cursor, where the row ends
        assert!(on("> git s", true).is("git st"));
        assert!(!on("> git ", true).is("git st"));
    }

    #[test]
    fn the_list_has_plain_keys_and_what_opens_something_else_is_known() {
        let named = |key, mods| press(Key::Named(key), mods, Code::Space);
        assert_eq!(name(&named(Named::Tab, Modifiers::empty())), model::Key::Tab);
        for mods in [Modifiers::SHIFT, Modifiers::ALT, Modifiers::CTRL] {
            assert_eq!(name(&named(Named::Tab, mods)), model::Key::Other);
            assert_eq!(name(&named(Named::Enter, mods)), model::Key::Other);
        }
        assert_eq!(name(&named(Named::Space, Modifiers::CTRL)), model::Key::Ask);
        let ctrl = |text: &str, at| press(Key::Character(text.into()), Modifiers::CTRL, at);
        assert_eq!(chord(&ctrl("o", Code::KeyO)), Chord::Edits);
        assert_eq!(chord(&ctrl("щ", Code::KeyO)), Chord::Edits);
        assert_eq!(chord(&ctrl("r", Code::KeyR)), Chord::Opens);
        assert_eq!(chord(&ctrl("w", Code::KeyW)), Chord::Plain);
        assert_eq!(chord(&ctrl("c", Code::KeyC)), Chord::Ends);
        assert_eq!(chord(&named(Named::F1, Modifiers::empty())), Chord::Opens);
    }
}
