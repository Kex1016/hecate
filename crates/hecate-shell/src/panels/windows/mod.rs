//! `windowList`: the windows in the bar. Empty until it is built: it has no surface, so nothing shows.

use iced::widget::Space;
use iced::{Element, Task};

use crate::config::schema::section;
use crate::core::panel::{Ctx, Panel};
use crate::core::surfaces::SurfaceKey;

section! {
    /// The window list (`windowList`).
    pub struct Config {}
}

#[derive(Default)]
pub struct Windows {}

#[derive(Debug, Clone)]
pub enum Message {}

impl Panel for Windows {
    type Message = Message;

    fn name(&self) -> &'static str {
        "windowList"
    }

    fn view<'a>(&'a self, _surface: &SurfaceKey, _ctx: &'a Ctx) -> Element<'a, Message> {
        Space::new().into()
    }

    fn update(&mut self, message: Message, _ctx: &Ctx) -> Task<Message> {
        match message {}
    }
}
