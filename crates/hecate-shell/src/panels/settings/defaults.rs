//! Settings › default apps: one picker per role. Empty until it is built (see [`super::slot`]).

use super::model::{Body, Group, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for this page (`defaultApps`).
    pub struct DefaultApps {}
}

pub const PAGE: Page = Page {
    id: "default apps",
    group: Group::Shell,
    keywords: "mime open with browser file manager editor",
    note: "saved to ~/.config/hecate-mimeapps.list",
    body: Body::Slot(SlotId::Defaults),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
