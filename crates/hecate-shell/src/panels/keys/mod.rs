//! `keys`: the keybind cheat sheet, Mod+F1 or `hecate-shell msg keys toggle`. Every bind over
//! any app, from the same list as Settings › keybinds, so it is never out of date. Typing dims
//! what doesn't match, Tab asks for keys and says what they do, Enter opens the page that changes
//! them. It never changes a bind itself.
//!
//! The panel also says when a program other than the shell reads the keyboard (hecate's
//! `chord` request), so that nobody presses keys into something they can't see.

pub mod binds;
pub mod look;
pub mod names;
mod sheet;
#[cfg(test)]
pub mod tests;
mod view;

use std::sync::Arc;

use haiiro_iced::iced;
use hecate_ipc::Chord;
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::widget::{operation, scrollable::AbsoluteOffset};
use iced::{Element, Subscription, Task, event};

use self::binds::{Edits, Holder, Layers};
use self::names::Group;
use self::sheet::Line;
use crate::config::schema::section;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::settings::keybinds::ask;

section! {
    /// The cheat sheet (`keys`).
    pub struct Config {}
}

const FIELD: &str = "keys-field";
const SCROLL: &str = "keys-scroll";
/// How far an arrow and a page key scroll, on a screen too small for all of it.
const STEP: f32 = 66.;
const PAGE: f32 = 330.;

/// Find by key: waiting, or what is on the keys (or why none came).
type Find = Option<Result<(String, Vec<Holder>), String>>;

#[derive(Default)]
pub struct Keys {
    open: bool,
    /// Mapped from the open until the close frames have played.
    mapped: bool,
    query: String,
    layers: Option<Arc<Layers>>,
    sections: Vec<(Group, Vec<Line>)>,
    /// Why there is nothing to show.
    why: Option<String>,
    find: Option<Find>,
    waits: u64,
    /// The program that reads the keyboard, when it isn't the shell.
    reader: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Loaded(Result<Arc<Layers>, String>),
    Input(String),
    /// A key, and whether the field took it already.
    Key(Key, Modifiers, bool),
    Chord(u64, Result<Chord, String>),
    Settings,
    Find,
    Close,
    /// The close frames have played.
    Closed,
}

impl Keys {
    fn show(&mut self) -> Task<Message> {
        self.open = true;
        self.mapped = true;
        self.query.clear();
        self.find = None;
        let load = Task::perform(ask::there(ask::layers(None)), |r| {
            Message::Loaded(r.and_then(|r| r).map(Arc::new))
        });
        Task::batch([common::focus(FIELD), load])
    }

    fn close(&mut self) -> Task<Message> {
        self.open = false;
        self.find = None;
        Task::none()
    }

    fn toggle(&mut self) -> Task<Message> {
        if self.open { self.close() } else { self.show() }
    }

    fn hide_now(&mut self) {
        *self = Keys::default();
    }

    /// The keybinds page, where they can be changed.
    fn settings(&mut self) -> Task<Message> {
        crate::services::hub::runtime().spawn_blocking(|| {
            crate::ipc::client::msg(crate::ipc::Call::new("settings", "open", &["keybinds"]));
        });
        self.close()
    }

    fn find(&mut self) -> Task<Message> {
        self.waits += 1;
        self.find = Some(None);
        Task::none()
    }

    fn pressed(&mut self, answer: Result<Chord, String>) {
        let keys = match answer {
            Ok(Chord::Keys(keys)) => Ok(keys),
            Ok(Chord::Cancelled) => {
                self.find = None;
                return;
            }
            Ok(Chord::TimedOut) => Err("nothing was pressed".to_owned()),
            Ok(Chord::Interrupted) => Err("something else took the keyboard".to_owned()),
            Err(e) => Err(e),
        };
        let layers = self.layers.clone().unwrap_or_default();
        self.find = Some(Some(keys.map(|k| {
            let on = layers.holders(&Edits::new(), &k);
            (k, on)
        })));
    }

    fn input(&mut self, text: String) -> Task<Message> {
        self.query = text;
        self.find = None;
        // a match below the fold would light up unseen
        scroll_to(view::first_match(self))
    }

    fn key(&mut self, key: Key, mods: Modifiers, captured: bool) -> Task<Message> {
        if !self.open {
            return Task::none();
        }
        match key.as_ref() {
            _ if captured => Task::none(),
            Key::Named(Named::Escape) if self.find.is_some() => {
                self.find = None;
                Task::none()
            }
            Key::Named(Named::Escape) if !self.query.is_empty() => {
                self.query.clear();
                Task::none()
            }
            Key::Named(Named::Escape) => self.close(),
            Key::Named(Named::Tab) => self.find(),
            Key::Named(Named::ArrowDown) => scroll_by(STEP),
            Key::Named(Named::ArrowUp) => scroll_by(-STEP),
            Key::Named(Named::PageDown) => scroll_by(PAGE),
            Key::Named(Named::PageUp) => scroll_by(-PAGE),
            // the field missed its focus: it takes the key that slipped past it
            _ => match common::stray_text(&key, mods) {
                Some(c) => {
                    let text = format!("{}{c}", self.query);
                    Task::batch([self.input(text), common::focus(FIELD)])
                }
                None => Task::none(),
            },
        }
    }

    /// The program with this pid, unless it is the shell.
    fn reads(&mut self, waiting: bool, pid: Option<i32>) {
        let own = pid.is_some_and(|p| u32::try_from(p) == Ok(std::process::id()));
        self.reader = (waiting && !own).then(|| {
            pid.and_then(|p| std::fs::read_to_string(format!("/proc/{p}/comm")).ok())
                .map(|c| c.trim().to_owned())
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| "a program".into())
        });
    }

    fn count(&self) -> usize {
        self.sections.iter().map(|(_, l)| l.len()).sum()
    }

    fn matching(&self) -> usize {
        self.sections
            .iter()
            .flat_map(|(_, l)| l)
            .filter(|l| l.matches(&self.query))
            .count()
    }
}

fn scroll_to(y: f32) -> Task<Message> {
    let to = AbsoluteOffset { x: 0., y };
    operation::scroll_to(iced::widget::Id::new(SCROLL), to)
}

fn scroll_by(y: f32) -> Task<Message> {
    let by = AbsoluteOffset { x: 0., y };
    operation::scroll_by(iced::widget::Id::new(SCROLL), by)
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            Some(Message::Key(key, modifiers, status == event::Status::Captured))
        }
        _ => None,
    }
}

fn chord(wait: &u64) -> impl iced::futures::Stream<Item = Message> + use<> {
    use iced::futures::StreamExt;
    ask::chord(*wait).map(|(wait, answer)| Message::Chord(wait, answer))
}

impl Panel for Keys {
    type Message = Message;

    fn name(&self) -> &'static str {
        "keys"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        if ctx.locking {
            return vec![];
        }
        let mut out = Vec::new();
        if self.mapped {
            let keyboard = if self.open {
                KeyboardInteractivity::Exclusive
            } else {
                KeyboardInteractivity::None
            };
            out.push(Surface::layer(
                "main",
                On::Focused,
                common::fullscreen(Layer::Top, keyboard, 0),
            ));
        }
        if self.reader.is_some() {
            out.push(
                Surface::layer(
                    view::NOTE,
                    On::Focused,
                    LayerSpec {
                        layer: Layer::Overlay,
                        anchor: Anchor::Top,
                        size: LayerSize::px(view::NOTE_SIZE.0, view::NOTE_SIZE.1),
                        exclusive_zone: Some(0),
                        margin: Some(Margin {
                            top: 16,
                            ..Margin::default()
                        }),
                        keyboard: KeyboardInteractivity::None,
                        events_transparent: true,
                    },
                )
                .namespace("keysNote"),
            );
        }
        out
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        view::view(self, surface, ctx)
    }

    fn update(&mut self, message: Message, _ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Loaded(Ok(layers)) => {
                self.sections = sheet::sections(&layers);
                self.layers = Some(layers);
                self.why = None;
                Task::none()
            }
            Message::Loaded(Err(why)) => {
                self.why = Some(why);
                Task::none()
            }
            Message::Input(text) => self.input(text),
            Message::Key(key, mods, captured) => self.key(key, mods, captured),
            Message::Chord(wait, answer) => {
                if wait == self.waits && self.find == Some(None) {
                    self.pressed(answer);
                }
                Task::none()
            }
            Message::Settings => self.settings(),
            Message::Find => self.find(),
            Message::Close => self.close(),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        if let Event::Compositor(e) = event {
            match &**e {
                hecate_ipc::Event::ChordChanged { waiting, pid } => self.reads(*waiting, *pid),
                hecate_ipc::Event::ConfigReloaded { failed: false } if self.open => {
                    return Task::perform(ask::there(ask::layers(None)), |r| {
                        Message::Loaded(r.and_then(|r| r).map(Arc::new))
                    });
                }
                _ => {}
            }
        }
        if ctx.locking || matches!(event, Event::Enabled(false)) {
            self.hide_now();
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if self.open && !ctx.locking && self.find == Some(None) {
            Subscription::run_with(self.waits, chord)
        } else {
            Subscription::none()
        }
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["keys"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        if ctx.locking {
            return Answer::Done(Err("the session is locked".into()), Task::none());
        }
        let task = match call.function() {
            "toggle" => self.toggle(),
            "open" => self.show(),
            "close" => self.close(),
            _ => return Answer::Pass,
        };
        Answer::ok(task)
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["keysToggle"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if pressed && !ctx.locking && name == "keysToggle" {
            self.toggle()
        } else {
            Task::none()
        }
    }
}
