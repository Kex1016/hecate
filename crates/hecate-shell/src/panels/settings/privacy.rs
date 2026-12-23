//! Settings › privacy: what apps may do, who listens, history. Empty until it is built (see [`super::slot`]).

use super::model::{Body, CONFIG_NOTE, Group, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for this page (`privacy`).
    pub struct Privacy {}
}

pub const PAGE: Page = Page {
    id: "privacy",
    group: Group::Shell,
    keywords: "permissions microphone camera clipboard recent",
    note: CONFIG_NOTE,
    body: Body::Slot(SlotId::Privacy),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
