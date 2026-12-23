//! Settings › sound: devices, volume per app, profiles. Empty until it is built (see [`super::slot`]).

use super::model::{Body, Group, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for this page (`sound`).
    pub struct Sound {
        /// How loud the shell's own sounds are, in %.
        own: i64 = 50,
    }
}

pub const PAGE: Page = Page {
    id: "sound",
    group: Group::Shell,
    keywords: "audio output input volume microphone mixer",
    note: "kept by WirePlumber",
    body: Body::Slot(SlotId::Sound),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
