//! Settings › keyboard: layouts, repeat, Caps and Compose, numlock. Empty until it is built (see [`super::slot`]).

use super::model::{Body, Group, HECATE_NOTE, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for this page (`keyboard`).
    pub struct Keyboard {}
}

pub const PAGE: Page = Page {
    id: "keyboard",
    group: Group::Hecate,
    keywords: "layout variant repeat delay caps compose numlock",
    note: HECATE_NOTE,
    body: Body::Slot(SlotId::Keyboard),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
