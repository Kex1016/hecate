//! `media`: the media panel (`modules/ii/mediaControls/`), Mod+M. The window `hecate: ~/media`
//! under the bar, 80 px from the left edge: the dithered art, the track, the seek bar, the
//! transport strip with shuffle and repeat, and one chip per open player. It shows the player
//! the MPRIS service ranks first (Spotify or Cider, then a browser or mpv), and a chip picks
//! another by hand. `e` opens the equalizer beside it. Under the track, cava's bars move with
//! the sound while the player plays (see [`Media::cava_on`]).

pub mod art;
pub mod pad;

use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced;
use haiiro_iced::tokens::{BAR_HEIGHT, PANEL_WIDTH, Role};
use haiiro_iced::{Frame, Ink, Pixelate, Slider, Toggle, body, caption, hint, hr, label, text, transport};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Column, Row, Space, image, row};
use iced::{Alignment, Element, Length, Subscription, Task, event};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::panels::quick::support;
use crate::services::cava;
use crate::services::mpris::{self, Command, Loop, Mpris, Player};
use crate::services::{self, Handle};
use haiiro_iced::pad as kit;
use std::time::Instant;

/// Room around the window for the notch label and the pixelate cells.
const PAD: f32 = 12.;
/// Where the window sits on the Media board: 80 px from the left, a bar and 40 px down.
const LEFT: i32 = 80;
const TOP: i32 = BAR_HEIGHT as i32 + 40;
/// The visualiser's bars in the window: 8 px each, across the frame's 600 px.
pub const BARS: usize = 75;

#[derive(Debug, Clone)]
pub enum Message {
    Nop,
    State(Arc<mpris::State>),
    Art(String, Option<image::Handle>),
    Tick,
    Key(Key, keyboard::Modifiers, bool),
    Focus(bool),
    Close,
    Closed,
    PlayPause,
    Previous,
    Next,
    Shuffle(bool),
    Loop(Loop),
    Pick(String),
    /// The seek slider moves (seconds).
    Seek(f32),
    SeekEnd,
    // pad mode (plan part 5)
    /// LT/RT on the seek bar: this many seconds.
    PadSeek(i64),
    Pad(kit::Input),
    PadTick(Instant),
    PadEvent(kit::Event),
    Gamepad(Arc<crate::services::gamepad::State>),
    /// A frame of the visualiser.
    Bars(cava::Frame),
}

#[derive(Default)]
pub struct Media {
    open: bool,
    mapped: bool,
    focused: bool,
    state: Arc<mpris::State>,
    now_ms: i64,
    /// The art url on show and its picture; the last one stays until the new one is ready.
    art: Option<(String, image::Handle)>,
    art_wanted: String,
    seeking: Option<f32>,
    /// cava's last frame (empty until the first one).
    bars: cava::Frame,
    pub(crate) pad: kit::Pad,
}

impl Media {
    fn set_open(&mut self, open: bool) -> Task<Message> {
        if open == self.open {
            return Task::none();
        }
        self.open = open;
        self.seeking = None;
        if open {
            self.mapped = true;
            self.focused = false;
            self.bars = Default::default();
            self.now_ms = support::now_ms();
            // Notifications.timeoutAll(): the toasts get out of the way
            if Handle::<services::notifications::Notifications>::is_running() {
                Handle::<services::notifications::Notifications>::get()
                    .send(services::notifications::Command::TimeoutAll);
            }
            self.pad.release_all();
            // the surface has no widget tree yet for a focus operation: start on play/pause
            self.pad.set_focus(Some(pad::PLAY.into()));
            return Task::batch([self.want_art(), self.send(Command::RefreshPositions)]);
        }
        Task::none()
    }

    fn send(&self, c: Command) -> Task<Message> {
        Handle::<Mpris>::get().send(c);
        Task::none()
    }

    /// Start loading the art of the shown player when it changed.
    fn want_art(&mut self) -> Task<Message> {
        let url = self
            .state
            .active()
            .map(|p| p.track.art_url.clone())
            .unwrap_or_default();
        if url == self.art_wanted {
            return Task::none();
        }
        self.art_wanted = url.clone();
        if url.is_empty() {
            self.art = None;
            return Task::none();
        }
        Task::perform(art::load(url.clone()), move |h| Message::Art(url.clone(), h))
    }

    fn active(&self) -> Option<&Player> {
        self.state.active()
    }

    /// Whether cava runs: only while the window is open and its player plays, and not with
    /// reduced motion or in Game Mode (the bars are motion, and a game wants the CPU).
    pub(crate) fn cava_on(&self, ctx: &Ctx) -> bool {
        self.open && self.active().is_some_and(Player::is_playing) && !common::reduced_motion(ctx)
    }

    /// The bars to draw, `n` of them: cava's last frame while it runs, else a flat row.
    pub(crate) fn bars(&self, ctx: &Ctx, n: usize) -> Vec<f32> {
        if self.cava_on(ctx) && self.bars.len() == n {
            self.bars.to_vec()
        } else {
            vec![0.; n]
        }
    }

    fn seek_by(&self, seconds: i64) -> Task<Message> {
        match self.active() {
            Some(p) if p.can_seek && p.track.length > 0 => {
                let to = p
                    .position_at(self.now_ms)
                    .saturating_add(seconds * 1_000_000)
                    .clamp(0, p.track.length);
                self.send(Command::SetPosition(None, to))
            }
            _ => Task::none(),
        }
    }

    fn next_player(&self) -> Task<Message> {
        let players = &self.state.players;
        if players.len() < 2 {
            return Task::none();
        }
        let current = self.active().map(|p| p.bus_name.clone());
        let i = players
            .iter()
            .position(|p| Some(&p.bus_name) == current.as_ref())
            .unwrap_or(0);
        self.send(Command::Pick(Some(
            players[(i + 1) % players.len()].bus_name.clone(),
        )))
    }

    /// The pad's commands: LB/RB switch players, B closes.
    fn pad_cmds(&self, cmds: Vec<kit::Cmd>) -> Task<Message> {
        let mut tasks = Vec::new();
        let mut rest = Vec::new();
        for cmd in cmds {
            match cmd {
                kit::Cmd::Tab(_) => tasks.push(self.next_player()),
                kit::Cmd::B => tasks.push(Task::done(Message::Close)),
                c => rest.push(c),
            }
        }
        tasks.push(pp::handle(&self.pad, rest, Message::PadEvent, |_| None));
        Task::batch(tasks)
    }

    fn key(&mut self, key: Key, modifiers: keyboard::Modifiers, captured: bool) -> Task<Message> {
        if !self.open || modifiers.control() || modifiers.alt() || modifiers.logo() {
            return Task::none();
        }
        let has = self.active().is_some();
        match key.as_ref() {
            Key::Named(Named::Escape) => return self.set_open(false),
            Key::Named(Named::Tab) if has => return self.next_player(),
            Key::Named(Named::ArrowLeft) if has && !captured => return self.seek_by(-5),
            Key::Named(Named::ArrowRight) if has && !captured => return self.seek_by(5),
            Key::Named(Named::Space) | Key::Character(" ") if has && !captured => {
                return self.send(Command::PlayPause(None));
            }
            Key::Character("e") if has && !captured => {
                return Task::perform(support::shell_msg("equalizer", "toggle"), |_| Message::Nop);
            }
            _ => {}
        }
        Task::none()
    }
}

/// `1:05`, `1:02:03`.
pub fn clock(seconds: i64) -> String {
    let s = seconds.max(0);
    let (h, m, r) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{r:02}")
    } else {
        format!("{m}:{r:02}")
    }
}

/// How tall the window is, so the layer is just big enough.
pub fn height(has_player: bool) -> f32 {
    // the visualiser and its gap: 40 + 10
    if has_player { 435. } else { 150. }
}

fn keys(event: iced::Event, status: event::Status, id: iced::window::Id) -> Option<Message> {
    support::keys(event, status, id).map(|(k, m, c)| Message::Key(k, m, c))
}

/// The window's focus, apart from [`keys`]: it closes when something else takes it.
fn focus(event: iced::Event, _: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Window(iced::window::Event::Focused) => Some(Message::Focus(true)),
        iced::Event::Window(iced::window::Event::Unfocused) => Some(Message::Focus(false)),
        _ => None,
    }
}

impl Panel for Media {
    type Message = Message;

    fn name(&self) -> &'static str {
        "media"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        // pad mode bookkeeping (the core asks for surfaces after every message): the pad
        // bar's crumb
        pp::set_open("media", kit::Icon::Media, self.open);
        if !self.mapped {
            return vec![];
        }
        if pp::on(ctx) {
            let keyboard = if self.open {
                KeyboardInteractivity::Exclusive
            } else {
                KeyboardInteractivity::None
            };
            return vec![
                Surface::layer(
                    "main",
                    On::Focused,
                    crate::panels::common::fullscreen(Layer::Top, keyboard, pp::bar_height(ctx) as i32),
                )
                .namespace("mediaControls"),
            ];
        }
        vec![
            Surface::layer(
                "main",
                On::Focused,
                LayerSpec {
                    layer: Layer::Top,
                    anchor: Anchor::Top | Anchor::Left,
                    size: LayerSize::px(
                        (PANEL_WIDTH + 2. * PAD) as u32,
                        (height(self.active().is_some()) + 2. * PAD) as u32,
                    ),
                    // the bar's zone doesn't push it down: the margin counts from the screen's edge
                    exclusive_zone: Some(-1),
                    margin: Some(Margin {
                        top: TOP - PAD as i32,
                        left: LEFT - PAD as i32,
                        right: 0,
                        bottom: 0,
                    }),
                    // the keys on the footer (space, arrows, tab, e) need the keyboard
                    keyboard: KeyboardInteractivity::OnDemand,
                    events_transparent: false,
                },
            )
            .namespace("mediaControls"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        if pp::on(ctx) {
            return pad::view(self, ctx);
        }
        let window = Pixelate::new(self.window(ctx), self.open)
            .reduced_motion(ctx.config.motion.reduced)
            .on_closed(Message::Closed);
        iced::widget::container(window)
            .padding(PAD)
            .align_y(Alignment::Start)
            .into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Nop => {}
            Message::Bars(f) => self.bars = f,
            Message::PadSeek(s) => return self.seek_by(s),
            Message::Pad(input) => {
                if !self.open {
                    return Task::none();
                }
                let cmds = self.pad.input(input, Instant::now());
                return self.pad_cmds(cmds);
            }
            Message::PadTick(now) => {
                let cmds = self.pad.tick(now);
                return self.pad_cmds(cmds);
            }
            Message::PadEvent(e) => self.pad.apply(e, Instant::now()),
            Message::Gamepad(_) => {
                if self.open && pp::on(ctx) {
                    return kit::ensure_focus(&self.pad, Message::PadEvent);
                }
                self.pad.release_all();
            }
            Message::State(s) => {
                self.state = s;
                self.now_ms = support::now_ms();
                return self.want_art();
            }
            Message::Art(url, handle) => {
                if url == self.art_wanted {
                    self.art = handle.map(|h| (url, h));
                }
            }
            Message::Tick => {
                self.now_ms = support::now_ms();
                // MPRIS doesn't push the position: ask for it now and then
                if self.now_ms / 1000 % 5 == 0 {
                    return self.send(Command::RefreshPositions);
                }
            }
            Message::Key(k, m, c) => return self.key(k, m, c),
            Message::Focus(f) => {
                if !f && self.focused && self.open {
                    // a click elsewhere takes the focus away: the window goes with it
                    return self.set_open(false);
                }
                self.focused = f || self.focused;
            }
            Message::Close => return self.set_open(false),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
            }
            Message::PlayPause => return self.send(Command::PlayPause(None)),
            Message::Previous => return self.send(Command::Previous(None)),
            Message::Next => return self.send(Command::Next(None)),
            Message::Shuffle(on) => return self.send(Command::SetShuffle(None, on)),
            Message::Loop(l) => return self.send(Command::SetLoop(None, l)),
            Message::Pick(bus) => return self.send(Command::Pick(Some(bus))),
            Message::Seek(s) => self.seeking = Some(s),
            Message::SeekEnd => {
                if let Some(s) = self.seeking.take() {
                    return self.send(Command::SetPosition(None, (s as f64 * 1e6) as i64));
                }
            }
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.open = false;
            self.mapped = false;
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let gamepad = Subscription::batch([
            pp::watch(ctx).map(Message::Gamepad),
            pp::input(ctx, self.open).map(Message::Pad),
        ]);
        if !self.mapped {
            return gamepad;
        }
        let mut subs = vec![services::watch::<Mpris>(ctx).map(Message::State), gamepad];
        if self.open {
            subs.push(self.pad.subscription().map(Message::PadTick));
        }
        if self.open {
            subs.push(event::listen_with(focus));
            if self.active().is_some_and(Player::is_playing) {
                subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick));
            }
        }
        if self.cava_on(ctx) {
            let n = if pp::on(ctx) { pad::BARS } else { BARS };
            subs.push(cava::frames(n).map(Message::Bars));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.mapped && self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["mediaControls"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        let open = match call.function() {
            "toggle" => !self.open,
            "open" => true,
            "close" => false,
            _ => return Answer::Pass,
        };
        Answer::ok(self.set_open(open))
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["mediaControlsToggle", "mediaControlsOpen", "mediaControlsClose"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, _: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        match name {
            "mediaControlsToggle" => self.set_open(!self.open),
            "mediaControlsOpen" => self.set_open(true),
            "mediaControlsClose" => self.set_open(false),
            _ => Task::none(),
        }
    }
}

impl Media {
    fn window<'a>(&'a self, ctx: &Ctx) -> Element<'a, Message> {
        let mut f = Frame::new().label("hecate: ~/media").width(PANEL_WIDTH).gap(10.);
        let Some(p) = self.active() else {
            return f
                .push(text(Role::Nav, "Nothing is playing."))
                .push(
                    body("Open spotify or cider and it shows up here; a browser or mpv does too, when neither of those is open.")
                        .ink(Ink::Muted)
                        .wrap()
                        .width(Length::Fill),
                )
                .foot(hint("esc", "close"))
                .into();
        };
        let length_s = p.track.length / 1_000_000;
        let position_s = p.position_at(self.now_ms) / 1_000_000;
        let can_seek = p.can_seek && length_s > 0;
        let shown = self.seeking.unwrap_or(position_s as f32);
        let title = if p.track.title.is_empty() {
            "unknown title"
        } else {
            &p.track.title
        };
        let artist = if p.track.artist.is_empty() {
            "unknown artist"
        } else {
            &p.track.artist
        };

        let art: Element<'a, Message> = match &self.art {
            Some((_, h)) => image(h.clone())
                .width(192)
                .height(192)
                .filter_method(image::FilterMethod::Nearest)
                .into(),
            None => haiiro_iced::dith(haiiro_iced::dither::Dith::Muted)
                .size(192., 192.)
                .into(),
        };
        let mut info = Column::new().spacing(6).width(Length::Fill).height(192);
        info = info
            .push(label(p.short_name.clone()))
            .push(text(Role::Nav, title.to_owned()).truncate().width(Length::Fill))
            .push(
                body(artist.to_owned())
                    .ink(Ink::Foam)
                    .truncate()
                    .width(Length::Fill),
            );
        if !p.track.album.is_empty() {
            info = info.push(
                body(p.track.album.clone())
                    .ink(Ink::Muted)
                    .truncate()
                    .width(Length::Fill),
            );
        }
        info = info
            .push(Space::new().height(Length::Fill))
            .push(row![
                caption(if length_s > 0 {
                    clock(shown as i64)
                } else {
                    "-:--".into()
                })
                .ink(Ink::InkMuted),
                Space::new().width(Length::Fill),
                caption(if length_s > 0 {
                    clock(length_s)
                } else {
                    "-:--".into()
                })
                .ink(Ink::InkMuted),
            ])
            .push(
                Slider::new(0.0..=(length_s.max(1) as f32), shown, Message::Seek)
                    .step(1.)
                    .disabled(!can_seek)
                    .on_release(Message::SeekEnd),
            );
        f = f.push(row![art, info].spacing(16));
        f = f.push(
            iced::widget::container(haiiro_iced::pixel::spark(self.bars(ctx, BARS), true))
                .center_x(Length::Fill),
        );

        let shuffle = p.shuffle.unwrap_or(false);
        let loop_state = p.loop_status.unwrap_or(Loop::None);
        let next_loop = match loop_state {
            Loop::None => Loop::Playlist,
            Loop::Playlist => Loop::Track,
            Loop::Track => Loop::None,
        };
        f = f.push(
            row![
                Toggle::new(shuffle)
                    .words("shuffle", "shuffle")
                    .disabled(p.shuffle.is_none() || !p.can_control)
                    .on_toggle(Message::Shuffle),
                Space::new().width(Length::Fill),
                transport(
                    p.is_playing(),
                    p.can_go_previous.then_some(Message::Previous),
                    p.can_toggle().then_some(Message::PlayPause),
                    p.can_go_next.then_some(Message::Next),
                    false,
                ),
                Space::new().width(Length::Fill),
                Toggle::new(loop_state != Loop::None)
                    .words(
                        if loop_state == Loop::Track {
                            "repeat one"
                        } else {
                            "repeat"
                        },
                        if loop_state == Loop::Track {
                            "repeat one"
                        } else {
                            "repeat"
                        },
                    )
                    .disabled(p.loop_status.is_none() || !p.can_control)
                    .on_toggle(move |_| Message::Loop(next_loop)),
            ]
            .align_y(Alignment::Center),
        );
        f = f.push(hr());
        let mut players = Row::new().spacing(8).align_y(Alignment::Center);
        players = players.push(label("players"));
        let current = &p.bus_name;
        for other in &self.state.players {
            let bus = other.bus_name.clone();
            players = players.push(
                Toggle::new(&other.bus_name == current)
                    .words(other.short_name.clone(), other.short_name.clone())
                    .on_toggle(move |_| Message::Pick(bus.clone())),
            );
        }
        f = f.push(players.wrap());
        f = f.push(
            caption("Order: spotify and cider first, whichever played last; a browser or mpv only when neither is open.")
                .ink(Ink::Muted)
                .wrap()
                .width(Length::Fill),
        );
        f.foot(hint("space", "play/pause"))
            .foot(hint("←→", "seek"))
            .foot(hint("tab", "player"))
            .foot(hint("e", "equalizer"))
            .into()
    }
}

#[cfg(test)]
mod tests;
