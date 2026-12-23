//! Settings › region and look: time zone, locale, fonts, cursor size. Empty until it is built (see [`super::slot`]).

use super::model::{Body, CONFIG_NOTE, Group, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for this page (`region`).
    pub struct Region {}
}

pub const PAGE: Page = Page {
    id: "region and look",
    group: Group::Shell,
    keywords: "time zone locale language fonts cursor",
    note: CONFIG_NOTE,
    body: Body::Slot(SlotId::Region),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
