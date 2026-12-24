//! Lectern's PDF engine.
//!
//! PDF files are untrusted input and PDFium, which reads them, is a large C++ library with
//! regular memory bugs. So this crate never touches a file's contents itself: it starts
//! `hecate-lectern-helper` (`../helper`), a process that can read the one opened file and the
//! system's fonts and nothing else, and talks to it over a socket ([`proto`]). When a page
//! crashes that process or takes too long, that page fails and the next one gets a new process.
//!
//! ```no_run
//! # fn main() -> Result<(), hecate_lectern_engine::Error> {
//! use hecate_lectern_engine::{Document, Options, Priority, RenderRequest, Rotation, Source};
//!
//! let doc = Document::open(Source::Path("paper.pdf".into()), Options::default()).wait()?;
//! let page = &doc.sizes(0..1).wait()?[0];
//! let image = doc.render(RenderRequest::new(0, page.pixels(2.0, Rotation::None)), Priority::Now).wait()?;
//! let text = doc.text(0, Priority::Now).wait()?;
//! let word = text.char_at(100.0, 200.0).and_then(|i| text.word_at(i));
//! # Ok(()) }
//! ```
//!
//! Every request gives a [`Reply`]: a future for the app, `wait()` for a thread. Dropping it
//! cancels the request, so a page scrolled out of sight costs nothing more.

mod document;
mod fields;
mod fonts;
mod model;
mod process;
pub mod proto;
mod reply;
mod search;
mod text;

use std::time::Duration;

pub use document::{Document, Options, Priority, Search, Source};
pub use fields::*;
pub use model::*;
pub use reply::Reply;
pub use search::{MAX_MATCHES, SearchOptions};
pub use text::{MAX_CHARS, PageText, RawChar, RawText};

/// What one document may cost. A file can ask for any amount of all of these.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// Address space of each helper, in bytes.
    pub memory: u64,
    /// Time to open the file.
    pub open: Duration,
    /// Time for one request about a page.
    pub page: Duration,
    /// The largest picture, in pixels. For more, ask for parts ([`RenderRequest::area`]).
    pub max_pixels: u32,
    /// Helpers at work at the same time. With two, a search or a row of thumbnails never keeps
    /// the page on screen waiting; the second one starts when it is needed and goes when it isn't.
    pub processes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            memory: 1536 << 20,
            open: Duration::from_secs(20),
            page: Duration::from_secs(10),
            max_pixels: 40_000_000,
            processes: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("{message}")]
    Io {
        kind: std::io::ErrorKind,
        message: String,
    },
    #[error("not a file")]
    NotAFile,
    #[error("not a PDF, or too damaged to read")]
    NotPdf,
    /// Ask for a password and open again with it.
    #[error("{}", if *.wrong { "wrong password" } else { "locked with a password" })]
    Password { wrong: bool },
    #[error("locked in a way that isn't supported")]
    UnknownLock,
    #[error("no such page")]
    NoSuchPage,
    #[error("the page can't be read")]
    BrokenPage,
    #[error("too large to do in one piece")]
    TooLarge,
    /// The file stopped the reader. Only this request is lost.
    #[error("{0}")]
    Stopped(Stop),
    /// The reader can't be started, or can't lock itself down. Nothing was opened.
    #[error("the PDF reader can't run: {0}")]
    Helper(String),
    #[error("the field doesn't take that")]
    NotAField,
    /// A copy would be without something that was filled in, so there is none: the file was changed
    /// in its place meanwhile, or can't be written in a way that every program shows.
    #[error("“{0}” can't be put into a copy of this file")]
    NotInCopy(String),
    #[error("cancelled")]
    Cancelled,
    /// The document was closed before the answer came.
    #[error("closed")]
    Closed,
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io {
            kind: e.kind(),
            message: e.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Stop {
    #[error("the file crashed the reader")]
    Crashed,
    #[error("the file took the reader too long")]
    TooSlow,
}
