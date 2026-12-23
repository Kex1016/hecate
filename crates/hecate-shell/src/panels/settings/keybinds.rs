//! Settings › keybinds: every bind, its conflicts, and the editor. Empty until it is built (see [`super::slot`]).

use super::model::{Body, Group, HECATE_NOTE, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for this page (`keybinds`).
    pub struct Keybinds {}
}

pub const PAGE: Page = Page {
    id: "keybinds",
    group: Group::Hecate,
    keywords: "binds keys chords cheat sheet conflicts",
    note: HECATE_NOTE,
    body: Body::Slot(SlotId::Keybinds),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
