//! Settings › power: profile, power button, dimming, lid and charge limit. Empty until it is built (see [`super::slot`]).

use super::model::{Body, CONFIG_NOTE, Group, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for this page (`power`).
    pub struct Power {}
}

pub const PAGE: Page = Page {
    id: "power",
    group: Group::Shell,
    keywords: "battery profile button lid dim charge",
    note: CONFIG_NOTE,
    body: Body::Slot(SlotId::Power),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
