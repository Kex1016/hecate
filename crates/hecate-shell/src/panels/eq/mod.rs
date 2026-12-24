//! `eq`: the equalizer (`modules/ii/equalizer/`), the window `hecate: ~/media/eq` that sits to
//! the right of the media panel: preset chips, ten bars, the preamp, and the save rail. It
//! drives EasyEffects through `scripts/eq/equalizer.sh`. Auto (follow the genre of what plays)
//! lives here too and keeps running while the window is closed.

pub mod auto;
pub mod backend;
pub mod bands;

use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced;
use haiiro_iced::tokens::{BAR_HEIGHT, PANEL_WIDTH};
use haiiro_iced::{
    Frame, Ink, InkButton, Pixelate, Slider, TextInput, Toggle, caption, hint, hr, slider_row,
};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Row, Space};
use iced::{Alignment, Element, Length, Subscription, Task, event};

use self::backend::Snapshot;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::quick::support;
use crate::services;
use crate::services::mpris::{self, Mpris};

const PAD: f32 = 12.;
const WIDTH: f32 = 560.;
/// 80 px right of the media panel, which sits 80 px from the left edge.
const LEFT: i32 = 80 + PANEL_WIDTH as i32 + 80;
const TOP: i32 = BAR_HEIGHT as i32 + 40;
const PROMPT_FIELD: &str = "eq-prompt";

/// The eight built-in curves, as `equalizer.sh` saves them.
pub const PRESETS: &[(&str, [f32; 10])] = &[
    ("Flat", [0., 0., 0., 0., 0., 0., 0., 0., 0., 0.]),
    ("Bass", [5., 7., 5., 2., 1., 0., 0., 0., 1., 2.]),
    ("Treble", [-2., -1., 0., 1., 2., 3., 4., 5., 6., 6.]),
    ("Vocal", [-2., -1., 1., 3., 5., 5., 4., 2., 1., 0.]),
    ("Pop", [2., 4., 2., 0., 1., 2., 4., 2., 1., 2.]),
    ("Rock", [5., 4., 2., -1., -2., -1., 2., 4., 5., 6.]),
    ("Jazz", [3., 3., 1., 1., 1., 1., 2., 1., 2., 3.]),
    ("Classic", [0., 1., 2., 2., 2., 2., 1., 2., 3., 4.]),
];

const LABELS: [&str; 10] = ["32", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k"];

pub fn built_in(name: &str) -> Option<[f32; 10]> {
    PRESETS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prompt {
    /// The last.fm key Auto needs.
    Key,
    /// A name to save the curve under.
    Save,
}

#[derive(Debug, Clone)]
pub enum Message {
    Nop,
    Snapshot(Option<Snapshot>),
    LastfmKey(Option<String>),
    Custom(Option<String>),
    NeedsSave(Option<String>),
    ActivePreset(Option<String>),
    Available(Option<String>),
    AutoState(Option<String>),
    Band(usize, f32),
    Preamp(f32),
    Preset(String),
    Save,
    SaveAs,
    Auto,
    CycleActive,
    DeleteCustom,
    KeyPrompt,
    PromptInput(String),
    PromptSubmit,
    Preview(u64),
    Recheck(u64),
    Mpris(Arc<mpris::State>),
    Tags(String, Vec<String>, Vec<String>),
    Key(Key, keyboard::Modifiers, bool),
    Focus(bool),
    Close,
    Closed,
}

#[derive(Default)]
pub struct Eq {
    open: bool,
    mapped: bool,
    enabled: bool,
    focused: bool,
    bands: [f32; 10],
    preset: String,
    /// The saved curve being edited, so "delete" knows which one.
    editing: String,
    pending: bool,
    preamp: f32,
    needs_manual_save: bool,
    custom: Vec<(String, [f32; 10])>,
    last_key: String,
    active_preset: String,
    available: Vec<String>,
    auto: bool,
    prompt: Option<Prompt>,
    prompt_text: String,
    /// Counts the changes, so a preview that waited its 120 ms only runs if nothing came after.
    serial: u64,
    recheck: u64,
    /// What Auto last looked up, so a title badge ticking over doesn't repeat it.
    lookup: String,
    track: Option<(String, String)>,
}

impl Eq {
    fn set_open(&mut self, open: bool) -> Task<Message> {
        if open == self.open {
            return Task::none();
        }
        self.open = open;
        if open {
            self.mapped = true;
            self.focused = false;
            return self.refresh();
        }
        // closing without Save drops what was only previewed
        if self.pending {
            self.serial += 1;
            backend::write(&["revert_preview"]);
        }
        self.prompt = None;
        Task::none()
    }

    fn refresh(&self) -> Task<Message> {
        Task::batch([
            Task::perform(backend::read(&["get"]), |t| {
                Message::Snapshot(t.and_then(|t| backend::parse_snapshot(&t)))
            }),
            Task::perform(backend::read(&["get_lastfm_key"]), Message::LastfmKey),
            Task::perform(backend::read(&["get_custom"]), Message::Custom),
            Task::perform(backend::read(&["get_needs_save"]), Message::NeedsSave),
            Task::perform(backend::read(&["get_active_preset"]), Message::ActivePreset),
            Task::perform(backend::read(&["list_presets"]), Message::Available),
            Task::perform(backend::read(&["get_auto"]), Message::AutoState),
        ])
    }

    /// Ask again in a moment whether the script left a preset unsaved in EasyEffects.
    fn recheck_soon(&mut self) -> Task<Message> {
        self.recheck += 1;
        let n = self.recheck;
        Task::perform(common::sleep(Duration::from_millis(350)), move |_| {
            Message::Recheck(n)
        })
    }

    /// Hear the change after the bars go quiet for 120 ms.
    fn preview_soon(&mut self) -> Task<Message> {
        self.serial += 1;
        let n = self.serial;
        Task::perform(common::sleep(Duration::from_millis(120)), move |_| {
            Message::Preview(n)
        })
    }

    /// A bar moved: the curve is now a custom one, and unsaved. False when nothing changed.
    fn set_band(&mut self, i: usize, gain: f32) -> bool {
        let g = gain.round().clamp(-bands::RANGE, bands::RANGE);
        if i >= 10 || self.bands[i] == g {
            return false;
        }
        self.bands[i] = g;
        self.preset = "Custom".into();
        self.editing.clear();
        self.pending = true;
        backend::write_owned(vec![
            "set_band".into(),
            (i + 1).to_string(),
            format!("{}", g as i32),
        ]);
        true
    }

    fn apply_built_in(&mut self, name: &str, bands: [f32; 10]) -> Task<Message> {
        self.bands = bands;
        self.preset = name.to_owned();
        self.editing.clear();
        self.pending = false;
        backend::write(&["preset", name]);
        self.recheck_soon()
    }

    fn apply_custom(&mut self, name: &str) -> Task<Message> {
        if let Some((_, b)) = self.custom.iter().find(|(n, _)| n == name) {
            self.bands = *b;
        }
        self.preset = name.to_owned();
        self.editing = name.to_owned();
        self.pending = false;
        backend::write(&["preset", name]);
        self.recheck_soon()
    }

    fn save_custom(&mut self, name: &str) -> Task<Message> {
        let name = name.trim();
        if name.is_empty() {
            return Task::none();
        }
        let mut args = vec!["save_custom".to_owned(), name.to_owned()];
        args.extend(self.bands.iter().map(|b| format!("{}", b.round() as i32)));
        backend::write_owned(args);
        match self.custom.iter_mut().find(|(n, _)| n == name) {
            Some((_, b)) => *b = self.bands,
            None => self.custom.push((name.to_owned(), self.bands)),
        }
        self.preset = name.to_owned();
        self.editing = name.to_owned();
        self.pending = false;
        self.prompt = None;
        self.recheck_soon()
    }

    fn open_prompt(&mut self, prompt: Prompt) -> Task<Message> {
        self.prompt = if self.prompt == Some(prompt) {
            None
        } else {
            Some(prompt)
        };
        self.prompt_text.clear();
        if self.prompt.is_some() {
            return common::focus(PROMPT_FIELD);
        }
        Task::none()
    }

    fn submit_prompt(&mut self) -> Task<Message> {
        let text = std::mem::take(&mut self.prompt_text);
        match self.prompt.take() {
            Some(Prompt::Key) => {
                let key = text.trim().to_owned();
                self.last_key = key.clone();
                backend::write_owned(vec!["set_lastfm_key".into(), key]);
                // a key just arrived: look the song up again now
                self.lookup.clear();
                self.lookup_task()
            }
            Some(Prompt::Save) => {
                self.prompt_text = text.clone();
                let t = self.save_custom(&text);
                self.prompt_text.clear();
                t
            }
            None => Task::none(),
        }
    }

    fn toggle_auto(&mut self) -> Task<Message> {
        self.auto = !self.auto;
        backend::write(&["set_auto", if self.auto { "true" } else { "false" }]);
        self.lookup.clear();
        if self.auto {
            if self.last_key.is_empty() {
                // no key, no genres: ask for it right away
                self.prompt = Some(Prompt::Key);
                self.prompt_text.clear();
                return common::focus(PROMPT_FIELD);
            }
            return self.lookup_task();
        }
        Task::none()
    }

    fn cycle_active(&mut self) -> Task<Message> {
        if self.available.len() < 2 {
            return Task::none();
        }
        let i = self
            .available
            .iter()
            .position(|a| *a == self.active_preset)
            .unwrap_or(0);
        let next = self.available[(i + 1) % self.available.len()].clone();
        self.active_preset = next.clone();
        backend::write_owned(vec!["set_active_preset".into(), next]);
        self.recheck_soon()
    }

    /// Look up the genre of the track Auto last saw, once per track.
    fn lookup_task(&mut self) -> Task<Message> {
        if !self.auto || self.last_key.is_empty() {
            return Task::none();
        }
        let Some((artist, title)) = self.track.clone() else {
            return Task::none();
        };
        let key = format!("{artist}\u{241F}{title}");
        if key == self.lookup {
            return Task::none();
        }
        self.lookup = key.clone();
        Task::perform(
            async move {
                let a = backend::read(&["genre_tags", &artist]).await;
                let t = if title.is_empty() {
                    None
                } else {
                    backend::read(&["track_genre_tags", &artist, &title]).await
                };
                (
                    a.map(|a| backend::parse_list(&a)).unwrap_or_default(),
                    t.map(|t| backend::parse_list(&t)).unwrap_or_default(),
                )
            },
            move |(a, t)| Message::Tags(key.clone(), a, t),
        )
    }

    /// What Auto sees playing: eligible player, artist and title (a YouTube tab title when the
    /// player gives no artist).
    fn watch_track(&mut self, state: &mpris::State) -> Task<Message> {
        self.track = state.active().and_then(|p| {
            if !auto::eligible(&p.identity, &p.track.url) {
                return None;
            }
            let (artist, title) = (p.track.artist.trim(), p.track.title.trim());
            if artist.is_empty() {
                if title.is_empty() {
                    return None;
                }
                return auto::derive_youtube_artist_track(title);
            }
            Some((artist.to_owned(), title.to_owned()))
        });
        self.lookup_task()
    }

    fn key(&mut self, key: Key, modifiers: keyboard::Modifiers) -> Task<Message> {
        if !self.open || modifiers.control() || modifiers.alt() || modifiers.logo() {
            return Task::none();
        }
        if let Key::Named(Named::Escape) = key.as_ref() {
            if self.prompt.is_some() {
                self.prompt = None;
                return Task::none();
            }
            return self.set_open(false);
        }
        Task::none()
    }
}

pub fn height(prompt: bool, warning: bool) -> f32 {
    465. + if prompt { 40. } else { 0. } + if warning { 40. } else { 0. }
}

/// Left and top margins and the surface's height on a `screen` (in the panel's units): the
/// board's place, moved in as far as it takes to stay on screen (larger text, small screens).
fn place(screen: Option<(f32, f32)>, height: f32) -> (i32, i32, u32) {
    let (w, h) = (WIDTH + 2. * PAD, height + 2. * PAD);
    let (mut left, mut top, mut tall) = (LEFT as f32 - PAD, TOP as f32 - PAD, h);
    if let Some((screen_w, screen_h)) = screen {
        let highest = BAR_HEIGHT - PAD;
        left = left.min(screen_w - w).max(0.);
        top = top.min(screen_h - h).max(highest);
        tall = h.min(screen_h - top);
    }
    (left as i32, top as i32, tall as u32)
}

fn keys(event: iced::Event, status: event::Status, id: iced::window::Id) -> Option<Message> {
    support::keys(event, status, id).map(|(k, m, _)| Message::Key(k, m, false))
}

/// The window's focus, apart from [`keys`]: it closes when something else takes it.
fn focus(event: iced::Event, _: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Window(iced::window::Event::Focused) => Some(Message::Focus(true)),
        iced::Event::Window(iced::window::Event::Unfocused) => Some(Message::Focus(false)),
        _ => None,
    }
}

impl Panel for Eq {
    type Message = Message;

    fn name(&self) -> &'static str {
        "eq"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        if !self.mapped {
            return vec![];
        }
        let screen = ctx
            .compositor
            .focused_output
            .as_ref()
            .and_then(|o| ctx.compositor.outputs.get(o))
            .and_then(|o| o.logical.as_ref())
            .map(|g| {
                use haiiro_iced::access::px;
                (px(g.width as f32), px(g.height as f32))
            });
        let (left, top, tall) = place(screen, height(self.prompt.is_some(), self.needs_manual_save));
        vec![
            Surface::layer(
                "main",
                On::Focused,
                LayerSpec {
                    layer: Layer::Top,
                    anchor: Anchor::Top | Anchor::Left,
                    size: LayerSize::px((WIDTH + 2. * PAD) as u32, tall),
                    // the bar's zone doesn't push it down: the margin counts from the screen's edge
                    exclusive_zone: Some(-1),
                    margin: Some(Margin {
                        top,
                        left,
                        right: 0,
                        bottom: 0,
                    }),
                    // the preset name and the last.fm key are typed in here
                    keyboard: KeyboardInteractivity::OnDemand,
                    events_transparent: false,
                },
            )
            .namespace("equalizer"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let window = Pixelate::new(self.window(), self.open)
            .reduced_motion(ctx.config.motion.reduced)
            .on_closed(Message::Closed);
        haiiro_iced::focus::walk(
            iced::widget::container(haiiro_iced::scroll(window).height(Length::Shrink))
                .padding(PAD)
                .align_y(Alignment::Start),
        )
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {
            Message::Nop => {}
            Message::Snapshot(Some(s)) => {
                self.bands = s.bands;
                self.preset = s.preset;
                self.preamp = s.preamp;
                self.pending = s.pending;
                self.editing = if self.custom.iter().any(|(n, _)| *n == self.preset) {
                    self.preset.clone()
                } else {
                    String::new()
                };
            }
            Message::Snapshot(None) => {}
            Message::LastfmKey(k) => self.last_key = k.map(|k| k.trim().to_owned()).unwrap_or_default(),
            Message::Custom(c) => {
                if let Some(c) = c {
                    self.custom = backend::parse_custom(&c);
                    if self.custom.iter().any(|(n, _)| *n == self.preset) {
                        self.editing = self.preset.clone();
                    }
                }
            }
            Message::NeedsSave(t) => self.needs_manual_save = t.is_some_and(|t| backend::truthy(&t)),
            Message::ActivePreset(t) => {
                let t = t.map(|t| t.trim().to_owned()).unwrap_or_default();
                self.active_preset = if t.is_empty() { "output".into() } else { t };
            }
            Message::Available(t) => self.available = t.map(|t| backend::parse_list(&t)).unwrap_or_default(),
            Message::AutoState(t) => {
                let on = t.is_some_and(|t| backend::truthy(&t));
                if on != self.auto {
                    self.auto = on;
                    self.lookup.clear();
                }
            }
            Message::Band(i, g) => {
                if self.set_band(i, g) {
                    return self.preview_soon();
                }
            }
            Message::Preamp(p) => {
                let p = p.round().clamp(-12., 12.);
                if p != self.preamp {
                    self.preamp = p;
                    self.pending = true;
                    backend::write_owned(vec!["set_preamp".into(), format!("{}", p as i32)]);
                    return self.preview_soon();
                }
            }
            Message::Preset(name) => {
                return match built_in(&name) {
                    Some(b) => self.apply_built_in(&name, b),
                    None => self.apply_custom(&name),
                };
            }
            Message::Save => {
                backend::write(&["save"]);
                self.pending = false;
                return self.recheck_soon();
            }
            Message::SaveAs => return self.open_prompt(Prompt::Save),
            Message::KeyPrompt => return self.open_prompt(Prompt::Key),
            Message::Auto => return self.toggle_auto(),
            Message::CycleActive => return self.cycle_active(),
            Message::DeleteCustom => {
                let name = std::mem::take(&mut self.editing);
                if !name.is_empty() {
                    backend::write_owned(vec!["delete_custom".into(), name.clone()]);
                    self.custom.retain(|(n, _)| *n != name);
                    if self.preset == name {
                        self.preset = "Custom".into();
                    }
                }
            }
            Message::PromptInput(t) => self.prompt_text = t,
            Message::PromptSubmit => return self.submit_prompt(),
            Message::Preview(n) => {
                if n == self.serial && self.pending {
                    backend::write(&["preview"]);
                }
            }
            Message::Recheck(n) => {
                if n == self.recheck {
                    return Task::perform(backend::read(&["get_needs_save"]), Message::NeedsSave);
                }
            }
            Message::Mpris(state) => return self.watch_track(&state),
            Message::Tags(key, artist, track) => {
                if key != self.lookup || !self.auto {
                    return Task::none();
                }
                if let Some(preset) = auto::preset_for_tags(&artist, &track)
                    && preset != self.preset
                    && let Some(b) = built_in(&preset)
                {
                    return self.apply_built_in(&preset, b);
                }
            }
            Message::Key(k, m, _) => return self.key(k, m),
            Message::Focus(f) => {
                if !f && self.focused && self.open {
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
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(on) = event {
            self.enabled = *on;
            if !on {
                self.open = false;
                self.mapped = false;
                return Task::none();
            }
            // Auto follows the music with the window closed too: learn its state now
            return Task::batch([
                Task::perform(backend::read(&["get_auto"]), Message::AutoState),
                Task::perform(backend::read(&["get_lastfm_key"]), Message::LastfmKey),
                Task::perform(backend::read(&["get"]), |t| {
                    Message::Snapshot(t.and_then(|t| backend::parse_snapshot(&t)))
                }),
            ]);
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = Vec::new();
        if self.enabled && self.auto {
            subs.push(services::watch::<Mpris>(ctx).map(Message::Mpris));
        }
        if self.mapped {
            subs.push(event::listen_with(focus));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.mapped {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["equalizer"]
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
}

impl Eq {
    fn window<'a>(&'a self) -> Element<'a, Message> {
        let mut f = Frame::new().label("hecate: ~/media/eq").width(WIDTH).gap(10.);

        // the curves of the script, then your saved ones
        let mut chips = Row::new().spacing(8).align_y(Alignment::Center);
        for name in PRESETS
            .iter()
            .map(|(n, _)| *n)
            .chain(self.custom.iter().map(|(n, _)| n.as_str()))
        {
            let n = name.to_owned();
            chips = chips.push(
                Toggle::new(self.preset == name)
                    .words(name.to_lowercase(), name.to_lowercase())
                    .on_toggle(move |_| Message::Preset(n.clone())),
            );
        }
        if self.preset == "Custom" {
            chips = chips.push(haiiro_iced::chip("custom", true));
        }
        f = f.push(chips.wrap());

        f = f.push(bands::Bands::new(self.bands, Message::Band));
        let mut labels = Row::new().spacing(10);
        for l in LABELS {
            labels = labels.push(caption(l).ink(Ink::Muted).center().width(Length::Fill));
        }
        f = f.push(labels);
        f = f.push(slider_row(
            "preamp",
            Slider::new(-12.0..=12.0, self.preamp, Message::Preamp).step(1.),
        ));
        f = f.push(hr());

        let mut rail = Row::new().spacing(8).align_y(Alignment::Center);
        rail = rail.push(
            Toggle::new(self.auto)
                .words("auto", "auto")
                .on_toggle(|_| Message::Auto),
        );
        let active = format!("preset: {}", self.active_preset);
        rail = rail.push(
            Toggle::new(false)
                .words(active.clone(), active)
                .disabled(self.available.len() < 2)
                .on_toggle(|_| Message::CycleActive),
        );
        rail = rail.push(Space::new().width(Length::Fill));
        if !self.editing.is_empty() {
            rail = rail.push(
                InkButton::new("delete")
                    .ink(Ink::Love)
                    .flat()
                    .on_press(Message::DeleteCustom),
            );
        }
        if self.auto {
            rail = rail.push(InkButton::new("last.fm key").flat().on_press(Message::KeyPrompt));
        }
        rail = rail.push(InkButton::new("save as").flat().on_press(Message::SaveAs));
        if self.pending {
            rail = rail.push(InkButton::new("save").ink(Ink::Gold).on_press(Message::Save));
        }
        f = f.push(rail);

        if let Some(p) = self.prompt {
            let (path, name) = match p {
                Prompt::Key => ("~/media/eq/lastfm-key", "key"),
                Prompt::Save => ("~/media/eq/presets", "name"),
            };
            f = f.push(
                TextInput::new(&self.prompt_text)
                    .id(PROMPT_FIELD)
                    .prompt(path, name)
                    .on_input(Message::PromptInput)
                    .on_submit(Message::PromptSubmit),
            );
        }

        let status = format!(
            "easyeffects · preset: {} · auto {}{}",
            self.active_preset,
            if self.auto { "on" } else { "off" },
            if self.pending { " · unsaved" } else { "" }
        );
        f = f.push(
            caption(status)
                .ink(if self.pending { Ink::Gold } else { Ink::Muted })
                .truncate()
                .width(Length::Fill),
        );
        if self.needs_manual_save {
            f = f.push(
                caption(format!(
                    "easyeffects has not saved \"{}\" yet; save it there first, or pick another preset.",
                    self.active_preset
                ))
                .ink(Ink::Love)
                .wrap()
                .width(Length::Fill),
            );
        }
        f.foot(hint("drag", "set a band"))
            .foot(hint("esc", "close"))
            .into()
    }
}

#[cfg(test)]
mod tests;
