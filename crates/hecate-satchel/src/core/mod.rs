//! Satchel's engine and model. Nothing in here draws or blocks a UI thread: listings, file
//! operations and sniffing run on their own threads and report through callbacks.
//!
//! - [`vfs`]: locations, entries, the backend trait (local, trash, archives), streaming
//!   listing, watching, mounts and GVfs, natural sort.
//! - [`ops`]: the file operations themselves (copy with reflink, move, link, delete, chmod),
//!   conflict naming and the fault points the tests use.
//! - [`tasks`]: the scheduler that runs operations as tasks with progress, pause, cancel and
//!   conflict questions.
//! - [`trash`]: the freedesktop trash, home and per mount.
//! - [`undo`]: the session undo log.
//! - [`clipboard`]: the file clipboard formats other apps read and write.
//! - [`mime`]: what type an entry is, on top of the shared mime database.
//! - [`archive`]: the archive explorer (F1c): archives as folders, extract, compress, change.

pub mod archive;
pub mod clipboard;
pub mod mime;
pub mod ops;
pub mod tasks;
pub mod trash;
pub mod undo;
pub mod vfs;
// F1b, the model.
pub mod config;
pub mod git;
pub mod keys;
pub mod meta;
pub mod open;
pub mod places;
pub mod plugin;
pub mod search;
pub mod state;
