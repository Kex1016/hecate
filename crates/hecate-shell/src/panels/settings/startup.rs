//! Settings › startup apps: what starts at login. Empty until it is built (see [`super::slot`]).

use super::model::{Body, Group, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for this page (`startupApps`).
    pub struct StartupApps {}
}

pub const PAGE: Page = Page {
    id: "startup apps",
    group: Group::Shell,
    keywords: "autostart login",
    note: "saved to ~/.config/autostart",
    body: Body::Slot(SlotId::Startup),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
