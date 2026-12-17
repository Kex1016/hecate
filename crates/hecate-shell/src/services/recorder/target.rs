//! The `recorder` IPC target (`hecate-shell msg recorder …`) and its shortcuts, as a panel with no
//! surfaces. It holds the recorder service for the whole session, so the replay buffer is armed
//! from login when Settings has it on, and a recording outlives every panel that started it.
//!
//! - `status`: the state as JSON (what records, for how long, the replay buffer, recent files);
//! - `toggle`: the record key (stop, else save a clip, else record the focused screen);
//! - `start` / `stop`: record the focused screen / stop;
//! - `pause`: pause or resume;
//! - `save`: save the replay buffer's last moments.

use std::time::Instant;

use iced::{Element, Task};

use super::{Command, Recorder, Request};
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::ipc::Checked;
use crate::services::hub::Handle;

#[derive(Debug, Clone)]
pub enum Message {}

#[derive(Default)]
pub struct RecorderTarget(Option<Handle<Recorder>>);

/// The focused screen, as a request.
pub fn focused(ctx: &Ctx) -> Option<Request> {
    let name = ctx
        .compositor
        .focused_output
        .clone()
        .or_else(|| ctx.compositor.outputs.keys().next().cloned())?;
    Some(Request::output(&name))
}

impl RecorderTarget {
    fn handle(&mut self) -> &Handle<Recorder> {
        self.0.get_or_insert_with(Handle::get)
    }

    fn run(&mut self, function: &str, ctx: &Ctx) -> Result<Option<String>, String> {
        let command = match function {
            "status" => {
                return Ok(Some(self.handle().state().json(Instant::now()).to_string()));
            }
            "toggle" => Command::Key(focused(ctx).ok_or("no screen")?),
            "start" => Command::Start(focused(ctx).ok_or("no screen")?),
            "stop" => Command::Stop,
            "pause" => Command::TogglePause,
            "save" => Command::SaveClip,
            _ => return Err(format!("unknown function {function}")),
        };
        self.handle().send(command);
        Ok(None)
    }
}

impl Panel for RecorderTarget {
    type Message = Message;

    fn name(&self) -> &'static str {
        "recorder"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::text("").into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {}
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(on) => {
                if *on {
                    // the service reads Settings from the config the panels see
                    crate::services::hub::configure(&ctx.config);
                }
                self.0 = on.then(Handle::get);
            }
            Event::Config => crate::services::hub::configure(&ctx.config),
            _ => {}
        }
        Task::none()
    }

    fn targets(&self) -> &'static [&'static str] {
        &["recorder"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        if !matches!(
            call.function(),
            "status" | "toggle" | "start" | "stop" | "pause" | "save"
        ) {
            return Answer::Pass;
        }
        Answer::Done(self.run(call.function(), ctx), Task::none())
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["recorderToggle", "recorderPause", "recorderSave"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if pressed {
            let function = match name {
                "recorderToggle" => "toggle",
                "recorderPause" => "pause",
                "recorderSave" => "save",
                _ => return Task::none(),
            };
            if let Err(e) = self.run(function, ctx) {
                tracing::warn!("recorder: {name}: {e}");
            }
        }
        Task::none()
    }
}
