//! The terminal as a part of a window: a program on a pseudo terminal, and its screen on the cell grid.
//!
//! ```no_run
//! use hecate_seance::widget::{self, Event, Input, Options, Term};
//! # use haiiro_iced::iced::{Element, Task};
//! # #[derive(Clone, Debug)]
//! enum Message { Term(Event), Input(Input) }
//! struct App { term: Term }
//!
//! # impl App {
//! fn new() -> (App, Task<Message>) {
//!     let (term, events) = Term::open(Options::default()).expect("a shell");
//!     (App { term }, Task::run(events, Message::Term))
//! }
//! fn update(&mut self, message: Message) {
//!     match message {
//!         // Every key comes here first: what isn't a shortcut of the window goes on to the program.
//!         Message::Input(Input::Key(key)) => self.term.key(key),
//!         Message::Input(Input::Text(text)) => self.term.text(text),
//!         Message::Input(Input::Mouse(_)) => {}
//!         Message::Term(Event::Exit(_)) => { /* close the tab */ }
//!         // `Event::Frame` needs nothing: that the message came is enough to draw again.
//!         Message::Term(_) => {}
//!     }
//! }
//! fn view(&self) -> Element<'_, Message> { widget::view(&self.term, Message::Input).into() }
//! # }
//! ```
//!
//! # Two sides
//!
//! The terminal core can't leave the thread it was made on, and what a program prints is worked
//! through there, never on the window's. So there are two halves:
//!
//! - [`Term`] is the window's: a handle that sends (keys, text, a new size) and has the last
//!   [`Frame`]. Nothing on it waits for the thread. Dropping it closes the terminal.
//! - [`Core`] is the thread's: the terminal itself with everything [`crate::vt`] can do. Reach it with
//!   [`Term::with`], or keep something beside it that sees output and paints into frames: a [`Guest`].
//!
//! The thread draws a new frame only once the last one was on the screen. A tab that isn't drawn
//! makes none, a program that floods is read at full speed in between, and nothing wakes up while
//! nothing happens.
//!
//! # Where things are
//!
//! The grid's geometry is [`Grid`]: which cell is under a point and where a range of cells is, for
//! what others lay over the terminal. Rows are counted in two ways: rows *in view* from the top of
//! the window, and rows of the *whole screen* from the oldest line kept, as in
//! [`vt::point::Point::Screen`](crate::vt::point::Point). [`Scroll`] has the difference.

mod engine;
mod fallback;
mod frame;
mod glyphs;
mod heard;
mod keys;
mod marks;
mod painter;
mod pictures;
mod pty;
mod sprites;
mod term;
#[cfg(test)]
mod tests;
mod view;

pub use engine::{Core, Guest, Paste};
pub use frame::{
    Colors, Cursor, CursorShape, Frame, Grid, Line, Picture, PictureLayer, Rgb, Scroll, Size, Zoom,
};
pub use keys::{Action, KeyPress};
pub use marks::{Command, CommandState};
pub use painter::{Over, Paint};
pub use pty::{Front, fresh_start};
pub use term::{
    Clipboard, Event, Events, Exit, Folder, Limits, Notice, Options, Program, Progress, StartError, Term,
    Writer,
};
pub use view::{Input, Mouse, MouseAct, Pointer, Spot, View, view};

type VtResult<T> = Result<T, crate::vt::Error>;

/// Characters nobody sees in a text: controls, marks for the direction, joiners, fillers and the like. Two
/// texts that look the same are the same without them.
pub fn is_unseen(c: char) -> bool {
    // Unicode's Default_Ignorable_Code_Point, the separators and the marks around annotations
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// Text of a program, fit for a window: one line without the characters [nobody sees](is_unseen), every
/// kind of blank as a plain one, and no longer than `max` characters.
pub fn plain(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut chars = text.chars().filter_map(|c| match c {
        '\t' | '\n' => Some(' '),
        // the last one is braille without dots
        c if !c.is_control() && c.is_whitespace() || c == '\u{2800}' => Some(' '),
        c => (!is_unseen(c)).then_some(c),
    });
    for _ in 0..max {
        match chars.next() {
            Some(c) => out.push(c),
            None => return out,
        }
    }
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}
