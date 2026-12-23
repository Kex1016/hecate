//! Settings › notifications: per-app rules and the do-not-disturb schedule. The page is empty
//! until it is built (see [`super::slot`]); the section is the shell's `notifications` config.

use super::model::{Body, CONFIG_NOTE, Group, Page};
use super::slot::{Slot, SlotId};
use serde_json::{Map, Value};

use crate::config::schema::section;

section! {
    pub struct Notifications {
        /// Milliseconds a popup stays.
        timeout: i64 = 5000,
        /// Hold popups back while a window fills the focused screen.
        silent_in_fullscreen: bool = true,
        /// And while the screen is shared or recorded.
        silent_while_shared: bool = true,
        /// Do not disturb by the clock.
        quiet: Quiet = Quiet::default(),
        through: Through = Through::default(),
        /// What was held back: `wait` in the quick panel, or pop up `after`.
        held: String = "wait".to_owned(),
        /// `top-right`, `top-left`, `bottom-right` or `bottom-left`.
        corner: String = "top-right".to_owned(),
        /// The rule for any app.
        popups: bool = true,
        sound: Sound = Sound::default(),
        /// The apps that differ, by their names in small letters: `popups`, `sound`,
        /// `soundName`, `lock` (as `lock.notifications`), `through`, `reply` and `muted` (until
        /// then in milliseconds, 0 for good). What is left out follows the rule for any app.
        apps: Map<String, Value> = Map::new(),
    }
}

section! {
    pub struct Quiet {
        enable: bool = false,
        from: String = "22:00".to_owned(),
        to: String = "07:00".to_owned(),
        /// The days it starts on, 1 for Monday.
        days: Vec<i64> = (1..=7).collect(),
    }
}

section! {
    /// What comes through do not disturb.
    pub struct Through {
        urgent: bool = true,
        alarms: bool = true,
        calls: bool = false,
    }
}

section! {
    pub struct Sound {
        enable: bool = false,
        /// A name of the freedesktop sound theme.
        name: String = "message-new-instant".to_owned(),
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
