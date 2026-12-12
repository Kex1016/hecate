//! Satchel, hecate's file manager. The library is everything behind the window: the engine
//! (VFS, tasks, undo, trash, clipboard) and the model (keys, config, openers, places, search,
//! tags, git, state). The UI lives in the binary's own modules.

pub mod core;
