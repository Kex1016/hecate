//! The editor widget: Scribe's text area, embeddable in any iced app.
//!
//! - [`Editor`] holds a [`Document`] (a rope, its undo history and how it was decoded), the
//!   cursor, the mode, the search and the highlighting. A host owns it.
//! - [`view`] draws it and publishes [`Input`]s; the host passes each to [`Editor::update`] and
//!   acts on the [`Event`]s that come back (app commands such as `write`, "open the find
//!   prompt") and runs the returned clipboard task.
//!
//! Two uses: **edit mode**, modal by default with the file manager's keys (`[editor]` and
//! `[editor-insert]` in Satchel's keymap.toml), and **read-only mode** for previews
//! ([`Editor::preview`]): scroll, find, select and copy, the same highlighting, no edits and no
//! save. A read-only document refuses every change at [`Document::apply`], and nothing in this
//! module writes a file; saving is the app's ([`Document::to_bytes`]).
//!
//! ```ignore
//! struct App { editor: Editor }
//! enum Msg { Scribe(Input) }
//!
//! fn view(app: &App) -> Element<'_, Msg> {
//!     hecate_scribe::widget::view(&app.editor, Msg::Scribe).into()
//! }
//!
//! fn update(app: &mut App, msg: Msg) -> Task<Msg> {
//!     match msg {
//!         Msg::Scribe(input) => {
//!             let up = app.editor.update(input);
//!             for event in up.events { /* Event::Command(write) and so on */ }
//!             up.task.map(Msg::Scribe)
//!         }
//!     }
//! }
//! ```

pub mod document;
pub mod editor;
pub mod find;
pub mod highlight;
pub mod indent;
pub mod keys;
pub mod layout;
pub mod motion;
mod view;

#[cfg(test)]
mod tests;

pub use document::{Document, Encoding, LineEnding, OpenError, OpenMode, ReadOnly};
pub use editor::{Editor, Event, Input, Keys, Mark, MarkKind, Mode, Status, Update};
pub use find::{Preview, Query};
pub use keys::{Settings, Whitespace};
pub use view::{CELL, ROW, Scribe, view};
