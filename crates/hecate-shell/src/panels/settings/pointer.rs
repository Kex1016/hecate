//! Settings › mouse (and touchpad), and Settings › tablet and touchscreen.

use super::model::{
    Body, Fb, Group, HECATE_NOTE, Item, Num, Page, hchoice, hnumber, htoggle, section as heading,
};
use super::slot::{Slot, SlotId};
use crate::config::schema::section;

section! {
    /// The shell's own settings for these pages (`pointer`).
    pub struct Pointer {}
}

pub const PAGE: Page = Page {
    id: "mouse",
    group: Group::Hecate,
    keywords: "pointer touchpad acceleration scroll",
    note: HECATE_NOTE,
    body: Body::Columns(MOUSE),
    hidden: false,
};

pub const TABLET: Page = Page {
    id: "tablet",
    group: Group::Hecate,
    keywords: "tablet touchscreen stylus pen mapping calibration",
    note: HECATE_NOTE,
    body: Body::Slot(SlotId::Tablet),
    hidden: true,
};

const MOUSE: [&[Item]; 2] = [
    &[
        heading("pointer"),
        hchoice(
            "acceleration",
            "input.type:pointer.accel_profile",
            "adaptive",
            &["flat", "adaptive"],
        ),
        hnumber(
            "speed",
            "input.type:pointer.pointer_speed",
            Fb::Int(0),
            Num::new(-1.0, 1.0).step(0.1),
        )
        .desc("-1 is slowest, 1 fastest."),
    ],
    &[
        heading("scrolling"),
        htoggle("natural scrolling", "input.type:pointer.natural_scroll", false)
            .desc("Content follows your fingers, as on a phone."),
    ],
];

/// The mouse page's own state, for when its rows are made from the devices (`Body::Slot`).
#[derive(Default)]
pub struct State {}

#[derive(Debug, Clone)]
pub enum Msg {}

impl Slot for State {
    type Msg = Msg;
}

#[derive(Default)]
pub struct Tablet {}

#[derive(Debug, Clone)]
pub enum TabletMsg {}

impl Slot for Tablet {
    type Msg = TabletMsg;
}
