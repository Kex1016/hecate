//! `probe`: a small label on every output, naming the output and what the core knows. It
//! checks the core end to end (surfaces per output, hotplug, config reload, IPC, compositor
//! events) before any real panel exists, and stays as a debugging aid.
//!
//! Listed in `nativeShell.panels` (or `HECATE_SHELL_PANELS=probe`), it answers the `shortcut` name
//! `probeToggle` and hides or shows its labels.

use iced::widget::{column, container, text};
use iced::{Color, Element, Length, Task};

use super::panel::{Ctx, Event, Panel};
use super::surfaces::{Anchor, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey};

#[derive(Debug, Default)]
pub struct Probe {
    hidden: bool,
    events: u64,
    last_signal: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {}

const BASE: Color = Color::from_rgb8(0x19, 0x17, 0x24);
const TEXT: Color = Color::from_rgb8(0xe0, 0xde, 0xf4);
const GOLD: Color = Color::from_rgb8(0xf6, 0xc1, 0x77);

impl Panel for Probe {
    type Message = Message;

    fn name(&self) -> &'static str {
        "probe"
    }

    fn surfaces(&self, _ctx: &Ctx) -> Vec<Surface> {
        if self.hidden {
            return vec![];
        }
        vec![Surface::layer(
            "label",
            On::Each,
            LayerSpec {
                layer: iced_exwlshell::reexport::Layer::Overlay,
                anchor: Anchor::Bottom | Anchor::Right,
                size: LayerSize::px(360, 120),
                margin: Some(Margin {
                    top: 0,
                    right: 16,
                    bottom: 16,
                    left: 0,
                }),
                ..Default::default()
            },
        )]
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let output = surface.output.as_deref().unwrap_or("(compositor's choice)");
        let hecate = if ctx.compositor.connected {
            format!(
                "hecate: {} outputs, {} windows",
                ctx.compositor.outputs.len(),
                ctx.compositor.windows.len()
            )
        } else {
            "hecate: not connected".to_owned()
        };
        let native = format!("native: {}", ctx.config.native_shell.panels.join(" "));
        let signal = format!(
            "events {} · last signal {}",
            self.events,
            self.last_signal.as_deref().unwrap_or("-")
        );
        container(
            column![
                text(output.to_owned()).color(GOLD),
                text(hecate).color(TEXT),
                text(native).color(TEXT),
                text(signal).color(TEXT),
            ]
            .spacing(4),
        )
        .padding(12)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(BASE.into()),
            border: iced::Border {
                color: GOLD,
                width: 2.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .into()
    }

    fn update(&mut self, message: Message, _ctx: &Ctx) -> Task<Message> {
        match message {}
    }

    fn event(&mut self, event: &Event, _ctx: &Ctx) -> Task<Message> {
        if let Event::Compositor(e) = event {
            self.events += 1;
            if let hecate_ipc::Event::Signal { name } = &**e {
                self.last_signal = Some(name.clone());
            }
        }
        Task::none()
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["probeToggle"]
    }

    fn shortcut(&mut self, _name: &str, pressed: bool, _ctx: &Ctx) -> Task<Message> {
        if pressed {
            self.hidden = !self.hidden;
        }
        Task::none()
    }
}
