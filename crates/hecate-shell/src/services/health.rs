//! Notices for a nearly full disk, a failing drive, a crashed app and a Wi-Fi sign-in page.
//! Empty until it is built: it runs with the shell and does nothing.

use iced::{Element, Task};

use crate::config::schema::section;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::services::hub::{Handle, Io, Service};

section! {
    /// Notices (`health`).
    pub struct Config {}
}

pub struct Health;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {}

#[derive(Debug)]
pub enum Command {}

impl Service for Health {
    const NAME: &'static str = "health";
    type State = State;
    type Command = Command;

    async fn run(_: Io<Self>) {}
}

/// Holds the service while switched on, so it runs whether or not anything shows it.
#[derive(Default)]
pub struct Target(Option<Handle<Health>>);

#[derive(Debug, Clone)]
pub enum Message {}

impl Panel for Target {
    type Message = Message;

    fn name(&self) -> &'static str {
        "health"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::Space::new().into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {}
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(on) = event {
            self.0 = on.then(Handle::get);
        }
        Task::none()
    }
}
