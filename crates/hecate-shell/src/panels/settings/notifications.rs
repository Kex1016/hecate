//! Settings › notifications: per-app rules and the do-not-disturb schedule. The page is empty
//! until it is built (see [`super::slot`]); the section is the shell's `notifications` config.

use super::model::{Body, CONFIG_NOTE, Group, Page};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    pub struct Notifications {
        /// Milliseconds.
        timeout: i64 = 5000,
        silent_in_fullscreen: bool = true,
        sounds: bool = false,
    }
}

pub const PAGE: Page = Page {
    id: "notifications",
    group: Group::Shell,
    keywords: "popups toasts sound lock screen mute do not disturb schedule",
    note: CONFIG_NOTE,
    body: Body::Slot(SlotId::Notifications),
    hidden: true,
};

#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}
