//! What Satchel remembers between runs, under `$XDG_STATE_HOME/hecate-satchel/`: per-folder
//! view settings and where the cursor was (`folders.json`), the open tabs (`session.json`) and
//! marks (`marks.json`). Never `.directory` files inside the user's folders.
//!
//! Every file is small JSON written atomically; a corrupt one is kept as `.bad` and replaced by
//! an empty state, a newer one is left alone ([`json::JsonFile`]).

mod atomic;
pub mod folders;
pub mod json;
pub mod marks;
pub mod session;

pub use atomic::write_atomic;
pub use folders::{FolderState, Folders, ViewSettings};
pub use marks::Marks;
pub use session::Session;
