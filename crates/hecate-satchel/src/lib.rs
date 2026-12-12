//! Satchel, hecate's file manager (plan: cakeos `docs/plans/hecate-portal.md`, part 8).
//!
//! `core` is the engine and the model: everything that touches the filesystem or decides what a
//! key does, with no drawing. The iced app sits on top of it.
//! Satchel, hecate's file manager. The library is everything behind the window: the engine
//! (VFS, tasks, undo, trash, clipboard) and the model (keys, config, openers, places, search,
//! tags, git, state). The UI lives in the binary's own modules.

pub mod core;
