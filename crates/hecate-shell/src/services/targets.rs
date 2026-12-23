//! The IPC targets the services answer, as panels with no surfaces: `mpris`, `brightness` (with
//! its `brightnessIncrease`/`brightnessDecrease` shortcuts) and `audio` (the volume keys).
//!
//! Each holds a handle to its service while switched on, so the service already knows the
//! players and monitors when a call comes.

use iced::{Element, Task};

use super::audio::{self, Audio};
use super::brightness::{self, Brightness};
use super::hub::Handle;
use super::mpris::{self, Mpris};
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::ipc::Checked;

#[derive(Debug, Clone)]
pub enum Message {}

/// `MprisController.qml`'s `mpris` target.
#[derive(Default)]
pub struct MprisTarget(Option<Handle<Mpris>>);

impl Panel for MprisTarget {
    type Message = Message;

    fn name(&self) -> &'static str {
        "mpris"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::text("").into()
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

    fn targets(&self) -> &'static [&'static str] {
        &["mpris"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        let command = match call.function() {
            "pauseAll" => mpris::Command::PauseAll,
            "playPause" => mpris::Command::PlayPause(None),
            "previous" => mpris::Command::Previous(None),
            "next" => mpris::Command::Next(None),
            _ => return Answer::Pass,
        };
        self.0.get_or_insert_with(Handle::get).send(command);
        Answer::ok(Task::none())
    }
}

/// `Brightness.qml`'s `brightness` target and shortcuts: 5 % steps on the focused output.
///
/// Not ported: the QML version steps Hyprsunset's gamma below 0 % and back; gamma belongs to
/// the night-light service (N5).
#[derive(Default)]
pub struct BrightnessTarget(Option<Handle<Brightness>>);

impl BrightnessTarget {
    fn step(&mut self, up: bool, ctx: &Ctx) {
        let output = ctx.compositor.focused_output.clone();
        self.0
            .get_or_insert_with(Handle::get)
            .send(brightness::Command::Step { output, up });
    }
}

impl Panel for BrightnessTarget {
    type Message = Message;

    fn name(&self) -> &'static str {
        "brightness"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::text("").into()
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

    fn targets(&self) -> &'static [&'static str] {
        &["brightness"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        match call.function() {
            "increment" => self.step(true, ctx),
            "decrement" => self.step(false, ctx),
            _ => return Answer::Pass,
        }
        Answer::ok(Task::none())
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["brightnessIncrease", "brightnessDecrease"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if pressed {
            self.step(name == "brightnessIncrease", ctx);
        }
        Task::none()
    }
}

/// The volume keys (`nix/shell-binds.nix`), which go through the shell so that they move the
/// volume by what Settings › sound says. With no output to turn it answers with an error, and
/// the bind asks `wpctl` instead.
#[derive(Default)]
pub struct AudioTarget(Option<Handle<Audio>>);

impl Panel for AudioTarget {
    type Message = Message;

    fn name(&self) -> &'static str {
        "audio"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::text("").into()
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

    fn targets(&self) -> &'static [&'static str] {
        &["audio"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        let up = match call.function() {
            "increment" => true,
            "decrement" => false,
            _ => return Answer::Pass,
        };
        let audio = self.0.get_or_insert_with(Handle::get);
        let state = audio.state();
        if !state.status.is_ready() || state.sink().is_none() {
            return Answer::Done(Err("no output to turn up or down".into()), Task::none());
        }
        audio.send(audio::Command::Key { up });
        Answer::ok(Task::none())
    }
}

/// `GreeterSync.qml`: no target, only the service that runs `hecate-greetd sync` (see
/// [`super::greeter_sync`]), held while the panel is on.
#[derive(Default)]
pub struct GreeterSyncTarget(Option<Handle<super::greeter_sync::GreeterSync>>);

impl Panel for GreeterSyncTarget {
    type Message = Message;

    fn name(&self) -> &'static str {
        "greeterSync"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::text("").into()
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
