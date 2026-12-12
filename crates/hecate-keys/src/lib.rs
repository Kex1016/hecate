//! yazi's `keymap.toml` format as a library: keys, chords, sections, matching and the help
//! list. Shared by `hecate-satchel`, the editor, the viewer and the process monitor, so one
//! file of keys serves all of them and a user's yazi keys carry over.
//!
//! The crate knows no command names: each app passes a [`CommandSet`] saying which commands it
//! has, and the rest are listed in the help instead of failing the file.

pub mod action;
pub mod key;
pub mod keymap;

pub use action::{Action, ActionError};
pub use key::{Key, KeyCode, KeyError, Mods, parse_sequence};
pub use keymap::{
    AnyCommand, Candidate, Chord, CommandSet, Diagnostic, HelpEntry, HelpState, Inactive, Keymap, Loader,
    Outcome, Support, section_name,
};
