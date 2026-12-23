//! Settings › accessibility: zoom, key filters, colour filters. Empty until it is built (see [`super::slot`]).

use super::model::{Body, Group, HECATE_NOTE, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for this page (`accessibility`).
    pub struct Accessibility {}
}

pub const PAGE: Page = Page {
    id: "accessibility",
    group: Group::Hecate,
    keywords: "zoom sticky slow bounce mouse keys colour blind",
    note: HECATE_NOTE,
    body: Body::Slot(SlotId::Accessibility),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
