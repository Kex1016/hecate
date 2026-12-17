//! Where Satchel keeps things, and `hecate-satchel.toml`.
//!
//! The file is read tolerantly: a section that doesn't parse falls back to its defaults and an
//! unknown key is ignored, each with a warning in [`Loaded::warnings`] for the status line or
//! the help page, never a refusal to start.

mod dirs;
mod file;

pub use dirs::Dirs;
pub use file::{
    ActionMode, ActionRule, Config, Linemode, Loaded, MgrConfig, PreviewConfig, SessionConfig, SortBy,
    UiConfig, UserAction,
};
