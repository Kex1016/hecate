//! The ringing window: a gold window above the notices on the screen in use.
//!
//! It takes pointer clicks and nothing else (`KeyboardInteractivity::None`): an alarm that
//! starts while a password is being typed must not swallow a letter of it. The keyboard and
//! the pad answer it in the quick panel's alarm tab.

use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::pixel::{Glyph, glyph_in};
use haiiro_iced::tokens::{CH, TOAST_WIDTH};
use haiiro_iced::{Frame, Ink, InkButton, Role, seg, text};
use iced::widget::{column, row};
use iced::{Element, Length, Subscription, Task};

use super::engine::Ring;
use super::{Command, Config, Schedule, State, face};
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::panels::pad as pp;
use crate::panels::widgets::time::{Ms, now_ms};
use crate::services::{self, Handle};

const HEIGHT: u32 = 136;
/// Between it and the first notice.
const GAP: u32 = 16;
/// What it pushes the notices down by.
pub(super) const TAKES: u32 = HEIGHT + GAP;

/// The window itself, for a ringing alarm. `more` others ring behind it.
pub fn ringing_window<'a, M: Clone + 'a>(
    ring: &Ring,
    more: usize,
    now: Ms,
    cfg: &Config,
    snooze: M,
    stop: M,
) -> Element<'a, M> {
    let seconds = ((now - ring.at) / 1000).max(0);
    let ringing = if seconds < 60 {
        format!("ringing for {seconds} s")
    } else {
        format!("ringing for {} min", seconds / 60)
    };
    let mut under = format!(
        "{ringing} · it stops by itself after {} min",
        cfg.ring_minutes.clamp(1, 60)
    );
    if more > 0 {
        under = format!("{ringing} · {more} more after this");
    }
    let name = if ring.label.is_empty() {
        "alarm".to_owned()
    } else {
        ring.label.clone()
    };
    let head = row![
        glyph_in(Glyph::Bell, 4.0, Ink::Gold.color()),
        column![
            text(Role::Nav, name),
            text(Role::Caption, under).ink(Ink::InkMuted),
        ]
        .spacing(2.)
        .width(Length::Fill),
    ]
    .spacing(14.)
    .align_y(iced::Alignment::Center);
    let buttons = row![
        InkButton::new(format!("snooze {} min", cfg.alarm_snooze.clamp(1, 120)))
            .gold()
            .on_press(snooze),
        InkButton::new("stop").muted().on_press(stop),
    ]
    .spacing(CH);
    Frame::new()
        .label_segs([seg("alarm: ", Ink::Text), seg(ring.time(), Ink::Gold)])
        .gold()
        .width(Length::Fill)
        .push(column![head, buttons].spacing(10.))
        .into()
}

/// Holds the service while switched on, so it runs whether or not anything shows it, and draws
/// the ringing window.
#[derive(Default)]
pub struct Target {
    hold: Option<Handle<Schedule>>,
    state: Arc<State>,
    now: Ms,
    /// The last thing told to the service.
    fullscreen: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    State(Arc<State>),
    Tick,
    /// The quick panel opened or closed: the surfaces are asked for again.
    Panel,
    Snooze(u64),
    Stop(u64),
}

impl Target {
    fn send(&self, command: Command) {
        if let Some(s) = &self.hold {
            s.send(command);
        }
    }

    fn look_for_fullscreen(&mut self, ctx: &Ctx) {
        let on =
            crate::panels::notify::fullscreen_on(&ctx.compositor, ctx.compositor.focused_output.as_deref());
        if on != self.fullscreen {
            self.fullscreen = on;
            self.send(Command::Fullscreen(on));
        }
    }
}

impl Panel for Target {
    type Message = Message;

    fn name(&self) -> &'static str {
        "schedule"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        // the quick panel shows the alarm itself, but a fullscreen window covers the panel and
        // not this one
        let in_the_panel = face::face().panel && !self.fullscreen;
        if ctx.locked || in_the_panel || self.state.loud().next().is_none() {
            return Vec::new();
        }
        let bar = pp::bar_height(ctx) as i32;
        vec![Surface::layer(
            "ringing",
            On::Focused,
            LayerSpec {
                layer: Layer::Overlay,
                anchor: Anchor::Top | Anchor::Right,
                size: LayerSize::px(TOAST_WIDTH as u32, HEIGHT),
                exclusive_zone: Some(0),
                margin: Some(Margin {
                    top: bar + 32 - 8,
                    right: 24,
                    bottom: 0,
                    left: 0,
                }),
                keyboard: KeyboardInteractivity::None,
                ..Default::default()
            },
        )]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let mut loud = self.state.loud();
        let Some(ring) = loud.next() else {
            return iced::widget::Space::new().into();
        };
        let window = ringing_window(
            ring,
            loud.count(),
            self.now,
            &ctx.config.schedule,
            Message::Snooze(ring.id),
            Message::Stop(ring.id),
        );
        // the label hangs above the frame
        iced::widget::container(window)
            .padding(iced::Padding::ZERO.top(8.))
            .into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {
            Message::State(s) => {
                self.state = s;
                self.now = now_ms();
            }
            Message::Tick => self.now = now_ms(),
            Message::Panel => {}
            Message::Snooze(id) => self.send(Command::Snooze(id)),
            Message::Stop(id) => self.send(Command::Stop(id)),
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(on) => {
                self.hold = on.then(Handle::get);
                if *on {
                    self.fullscreen = false;
                    self.look_for_fullscreen(ctx);
                } else {
                    self.state = Arc::default();
                    face::publish(|f| *f = Default::default());
                }
            }
            Event::Compositor(_) | Event::Outputs => self.look_for_fullscreen(ctx),
            Event::Config => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if self.hold.is_none() {
            return Subscription::none();
        }
        let state = services::watch::<Schedule>(ctx).map(Message::State);
        if self.state.loud().next().is_none() {
            return state;
        }
        Subscription::batch([
            state,
            face::watch().map(|_| Message::Panel),
            iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick),
        ])
    }
}
