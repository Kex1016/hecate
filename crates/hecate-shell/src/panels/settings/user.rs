//! Settings › you: avatar, display name, password, fingerprint. Empty until it is built (see [`super::slot`]).

use super::model::{Body, CONFIG_NOTE, Group, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

pub mod fingers;
pub mod parts;
pub mod passwd;
pub mod picture;

section! {
    /// The shell's own settings for this page (`user`).
    pub struct User {}
}

pub const PAGE: Page = Page {
    id: "you",
    group: Group::Shell,
    keywords: "user account avatar password fingerprint",
    note: CONFIG_NOTE,
    body: Body::Slot(SlotId::User),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
