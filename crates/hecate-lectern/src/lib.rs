//! Lectern, the PDF viewer, as a part other apps embed: a [`viewer::Viewer`] holds one open PDF and
//! draws it. The file is read by [`engine`], in a process that can reach nothing else.
//!
//! `src/main.rs` is the app around it.

pub mod art;
mod dark;
pub mod geometry;
mod stage;
pub mod viewer;

pub use hecate_lectern_engine as engine;
pub use viewer::{Event, Fit, Look, Message, Options, Spot, Viewer};
