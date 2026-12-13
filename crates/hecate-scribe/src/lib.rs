//! Scribe, hecate's text editor.
//!
//! The library is the **editor widget** ([`widget`]): any iced app can place it, editable with
//! the file manager's modal keys or read-only as a preview (Satchel's text preview, the file
//! chooser's). The `hecate-scribe` app wraps it with tabs, the prompt line and saving.

pub mod app;
pub mod helper;
pub mod widget;

pub use widget::{Editor, Event, Input, Keys, Mode, Query, ReadOnly, view};
