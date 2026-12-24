//! Stand-in for the keyboard, mouse and clipboard side until `hecate_seance::input` is here.
use haiiro_iced::iced::{Element, Task};
use hecate_keys::Action;
use hecate_seance::widget::{self, Event, Input, KeyPress, Term, Zoom};

use super::keys::CommandError;

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Named(String),
}

const NAMES: [&str; 19] = [
    "copy", "paste", "scroll", "find", "links", "command", "forget", "move", "output", "edit", "match",
    "select", "back", "keep", "history", "start", "end", "word", "reset",
];

impl Command {
    pub fn parse(a: &Action) -> Result<Command, CommandError> {
        if NAMES.contains(&a.name.as_str()) {
            Ok(Command::Named(a.name.clone()))
        } else {
            Err(CommandError::Unknown)
        }
    }

    pub fn repeats(&self) -> bool {
        matches!(self, Command::Named(n) if n == "move" || n == "match" || n == "command")
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Input(Input),
    Host(Host),
}

/// What only the app can do.
#[derive(Debug, Clone)]
#[allow(unused)]
pub enum Host {
    Edit {
        path: std::path::PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Look {
    pub zoom: Zoom,
    pub scale: f32,
    pub focused: bool,
    /// Room at the bottom that the grid leaves free for a status line.
    pub foot: f32,
    pub pad: Option<haiiro_iced::pad::Kind>,
    /// How much of the hold on A is done.
    pub held: f32,
}

/// What the gamepad says to a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answered {
    Safe,
    Yes,
    Other(usize),
}

#[derive(Debug, Default)]
pub struct Hand;

pub struct Nobody;
impl hecate_seance::widget::Guest for Nobody {}

impl Hand {
    pub fn new(_: &crate::config::Config) -> Hand {
        Hand
    }

    pub fn guest() -> Box<dyn FnOnce() -> Box<dyn hecate_seance::widget::Guest> + Send> {
        Box::new(|| Box::new(Nobody))
    }

    pub fn set(&mut self, _: &crate::config::Config) {}

    pub fn section(&self) -> Option<&'static str> {
        None
    }

    pub fn takes(&mut self, _: &KeyPress) -> bool {
        false
    }

    pub fn asks(&self) -> bool {
        false
    }

    pub fn run(&mut self, _: &Term, _: Command) -> Task<Message> {
        Task::none()
    }

    pub fn input(&mut self, term: &Term, input: Input) -> Task<Message> {
        match input {
            Input::Key(key) => term.key(key),
            Input::Text(text) => term.text(text),
            Input::Mouse(_) => {}
        }
        Task::none()
    }

    pub fn pad(&mut self, _: &Term, _: Answered) -> Task<Message> {
        Task::none()
    }

    pub fn event(&mut self, _: &Term, _: &Event, _: bool) -> Task<Message> {
        Task::none()
    }

    pub fn update(&mut self, term: &Term, message: Message) -> Task<Message> {
        match message {
            Message::Input(input) => self.input(term, input),
            Message::Host(_) => Task::none(),
        }
    }

    pub fn view<'a>(&'a self, term: &'a Term, look: Look) -> Element<'a, Message> {
        let view = widget::view(term, Message::Input)
            .zoom(look.zoom)
            .scale(look.scale)
            .focused(look.focused);
        haiiro_iced::iced::widget::container(view)
            .padding(haiiro_iced::iced::padding::bottom(look.foot))
            .into()
    }
}
