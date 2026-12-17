//! `osd`: the on-screen display (`modules/ii/onScreenDisplay/`). One 360px window at the
//! bottom centre of the focused output: volume, mic, brightness and keyboard-layout changes
//! bring it up, it sits for `osd.timeout` and pixelates out. Pointing at it hides it.
//!
//! IPC: the `osdVolume` target (`trigger`, `hide`, `toggle`) and the `osdVolumeTrigger` and
//! `osdVolumeHide` shortcuts.
//!
//! Not ported: the gamma indicator (it follows Hyprsunset's gamma, which has no native service).

use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::{Osd, Pixelate, shell as kit};
use iced::widget::{container, mouse_area};
use iced::{Element, Length, Subscription, Task};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{Anchor, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::services::{self, audio, brightness};

/// Room around the window for the pixelate margin and the frame label.
const PAD: u32 = 12;
/// The window: 360px wide; the frame's chrome (40px) and one 18px line.
const WIDTH: u32 = haiiro_iced::tokens::OSD_WIDTH as u32;
const HEIGHT: u32 = 40 + 18;

/// What the window shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Indicator {
    Volume,
    Mic,
    Brightness,
    Keyboard,
    /// The volume protection put the level back: its reason.
    Protection(String),
}

#[derive(Debug, Clone)]
pub enum Message {
    Audio(Arc<audio::State>),
    Brightness(Arc<brightness::State>),
    Timeout(u64),
    Hover,
    Closed,
}

#[derive(Default)]
pub struct OsdPanel {
    indicator: Option<Indicator>,
    /// Shown (false while it pixelates out).
    shown: bool,
    /// Mapped: true until the close frames have played.
    mapped: bool,
    serial: u64,
    audio: Option<Arc<audio::State>>,
    brightness: Option<Arc<brightness::State>>,
    layouts: Option<hecate_ipc::KeyboardLayouts>,
    previous_layout: String,
}

/// What changed between two audio states, as the OSD sees it: the default output's volume or
/// mute (or the protection firing) first, then the default input's.
pub fn audio_change(old: &audio::State, new: &audio::State) -> Option<Indicator> {
    if new.protection.is_some() && new.protection != old.protection {
        return new
            .protection
            .as_ref()
            .map(|(_, why)| Indicator::Protection(why.clone()));
    }
    let same_sink = old.default_sink == new.default_sink;
    let level = |n: Option<&audio::Node>| n.map(|n| ((n.volume * 1000.).round() as i64, n.mute));
    if same_sink && level(old.sink()) != level(new.sink()) && new.sink().is_some() && old.sink().is_some() {
        return Some(Indicator::Volume);
    }
    let same_source = old.default_source == new.default_source;
    if same_source
        && level(old.source()) != level(new.source())
        && new.source().is_some()
        && old.source().is_some()
    {
        return Some(Indicator::Mic);
    }
    None
}

/// Whether the brightness of `output` (or of any monitor, without one) changed.
pub fn brightness_changed(old: &brightness::State, new: &brightness::State, output: Option<&str>) -> bool {
    let of = |s: &brightness::State| -> Vec<(String, i64)> {
        s.monitors
            .iter()
            .filter(|m| output.is_none_or(|o| m.is(o)))
            .map(|m| (m.output.clone(), (m.brightness * 1000.).round() as i64))
            .collect()
    };
    let (a, b) = (of(old), of(new));
    // a monitor appearing is not a change the user made
    a.len() == b.len() && !a.is_empty() && a != b
}

impl OsdPanel {
    fn trigger(&mut self, indicator: Option<Indicator>, ctx: &Ctx) -> Task<Message> {
        if let Some(i) = indicator {
            self.indicator = Some(i);
        }
        if self.indicator.is_none() {
            self.indicator = Some(Indicator::Volume);
        }
        self.shown = true;
        self.mapped = true;
        self.serial += 1;
        let g = self.serial;
        let ms = ctx.config.osd.timeout.max(0) as u64;
        Task::perform(
            async move { tokio::time::sleep(Duration::from_millis(ms)).await },
            move |_| Message::Timeout(g),
        )
    }

    fn hide(&mut self, ctx: &Ctx) {
        self.shown = false;
        if ctx.config.motion.reduced {
            self.mapped = false;
        }
    }

    /// What the window draws now.
    pub fn content(&self, ctx: &Ctx) -> Osd {
        let level = |n: Option<&audio::Node>| n.map(|n| (n.volume * 100.) as f32).unwrap_or(0.);
        let audio = self.audio.as_deref();
        match self.indicator.clone().unwrap_or(Indicator::Volume) {
            Indicator::Volume => match audio.and_then(|a| a.sink()) {
                Some(n) if n.mute => Osd::State("vol".into(), "muted".into(), true),
                n => Osd::Level("vol".into(), level(n)),
            },
            Indicator::Mic => match audio.and_then(|a| a.source()) {
                Some(n) if n.mute => Osd::State("mic".into(), "muted".into(), true),
                n => Osd::Level("mic".into(), level(n)),
            },
            Indicator::Brightness => {
                let focused = ctx.compositor.focused_output.as_deref();
                let v = self
                    .brightness
                    .as_deref()
                    .and_then(|b| focused.and_then(|o| b.monitor(o)).or_else(|| b.monitors.first()))
                    .map(|m| m.brightness)
                    .unwrap_or(0.5);
                Osd::Level("brightness".into(), (v * 100.) as f32)
            }
            Indicator::Keyboard => {
                let current = self
                    .layouts
                    .as_ref()
                    .and_then(|l| l.names.get(l.current_idx as usize).cloned())
                    .map(|n: String| crate::panels::bar::layout_code(&n))
                    .unwrap_or_default();
                Osd::Layout(self.previous_layout.clone(), current)
            }
            Indicator::Protection(why) => Osd::State("vol".into(), why, true),
        }
    }
}

impl Panel for OsdPanel {
    type Message = Message;

    fn name(&self) -> &'static str {
        "osd"
    }

    fn surfaces(&self, _ctx: &Ctx) -> Vec<Surface> {
        if !self.mapped {
            return vec![];
        }
        vec![
            Surface::layer(
                "main",
                On::Focused,
                LayerSpec {
                    layer: Layer::Overlay,
                    anchor: Anchor::Bottom,
                    size: LayerSize::px(WIDTH + 2 * PAD, HEIGHT + 2 * PAD),
                    exclusive_zone: Some(0),
                    margin: Some(Margin {
                        top: 0,
                        right: 0,
                        bottom: 80 - PAD as i32,
                        left: 0,
                    }),
                    ..Default::default()
                },
            )
            .namespace("onScreenDisplay"),
        ]
    }

    fn view<'a>(&'a self, _surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let window = Pixelate::new(kit::osd(self.content(ctx)), self.shown)
            .reduced_motion(ctx.config.motion.reduced)
            .on_closed(Message::Closed);
        mouse_area(
            container(window)
                .padding(PAD as f32)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_bottom(Length::Fill),
        )
        .on_enter(Message::Hover)
        .into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Audio(new) => {
                let change = self.audio.as_deref().and_then(|old| audio_change(old, &new));
                let ready = new.status.is_ready();
                self.audio = Some(new);
                if ready && let Some(i) = change {
                    return self.trigger(Some(i), ctx);
                }
            }
            Message::Brightness(new) => {
                let focused = ctx.compositor.focused_output.as_deref();
                let changed = self
                    .brightness
                    .as_deref()
                    .is_some_and(|old| brightness_changed(old, &new, focused));
                self.brightness = Some(new);
                if changed {
                    return self.trigger(Some(Indicator::Brightness), ctx);
                }
            }
            Message::Timeout(g) => {
                if g == self.serial {
                    self.hide(ctx);
                }
            }
            Message::Hover => self.hide(ctx),
            Message::Closed => {
                if !self.shown {
                    self.mapped = false;
                }
            }
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(false) => {
                self.shown = false;
                self.mapped = false;
            }
            Event::Compositor(e) => {
                let switched = match &**e {
                    hecate_ipc::Event::KeyboardLayoutsChanged { keyboard_layouts } => {
                        let old = self.layouts.replace(keyboard_layouts.clone());
                        old.filter(|o| {
                            o.names == keyboard_layouts.names && o.current_idx != keyboard_layouts.current_idx
                        })
                    }
                    hecate_ipc::Event::KeyboardLayoutSwitched { idx } => match &mut self.layouts {
                        Some(l) if l.current_idx != *idx => {
                            let old = l.clone();
                            l.current_idx = *idx;
                            Some(old)
                        }
                        _ => None,
                    },
                    _ => None,
                };
                // the first value after start-up is not a change
                if let Some(old) = switched {
                    self.previous_layout = old
                        .names
                        .get(old.current_idx as usize)
                        .map(|n| crate::panels::bar::layout_code(n))
                        .unwrap_or_default();
                    return self.trigger(Some(Indicator::Keyboard), ctx);
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        Subscription::batch([
            services::watch::<audio::Audio>(ctx).map(Message::Audio),
            services::watch::<brightness::Brightness>(ctx).map(Message::Brightness),
        ])
    }

    fn targets(&self) -> &'static [&'static str] {
        &["osdVolume"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        match call.function() {
            "trigger" => return Answer::ok(self.trigger(None, ctx)),
            "hide" => self.hide(ctx),
            "toggle" => {
                if self.shown {
                    self.hide(ctx)
                } else {
                    return Answer::ok(self.trigger(None, ctx));
                }
            }
            _ => return Answer::Pass,
        }
        Answer::ok(Task::none())
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["osdVolumeTrigger", "osdVolumeHide"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        match name {
            "osdVolumeTrigger" => self.trigger(None, ctx),
            _ => {
                self.hide(ctx);
                Task::none()
            }
        }
    }
}

#[cfg(test)]
mod tests;
