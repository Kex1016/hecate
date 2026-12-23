//! `keys`: the keybind cheat sheet. Empty until it is built: it has no surface, so nothing shows.

pub mod binds;
pub mod look;
pub mod names;
#[cfg(test)]
pub mod tests;

use iced::widget::Space;
use iced::{Element, Task};

use crate::config::schema::section;
use crate::core::panel::{Ctx, Panel};
use crate::core::surfaces::SurfaceKey;

section! {
    /// The cheat sheet (`keys`).
    pub struct Config {}
}

#[derive(Default)]
pub struct Keys {}

#[derive(Debug, Clone)]
pub enum Message {}

impl Panel for Keys {
    type Message = Message;

    fn name(&self) -> &'static str {
        "keys"
    }

    fn view<'a>(&'a self, _surface: &SurfaceKey, _ctx: &'a Ctx) -> Element<'a, Message> {
        Space::new().into()
    }

    fn update(&mut self, message: Message, _ctx: &Ctx) -> Task<Message> {
        match message {}
    }
}
