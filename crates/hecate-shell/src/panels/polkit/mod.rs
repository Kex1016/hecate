//! `polkit`: the polkit agent's dialog, the QML shell's `Polkit` + `PolkitContent`. A gold
//! window over the heavy veil on the focused output while the [`Polkit`] service has a
//! request: the password line, allow and deny. Enter allows, Esc denies, a click on the veil
//! does nothing (it does not answer for you).
//!
//! The panel holds the service while it is switched on, so this is the session's polkit agent
//! (polkitd takes one per session).

use std::sync::Arc;

use haiiro_iced::iced;
use haiiro_iced::{Frame, Ink, InkButton, Pixelate, TextInput, hint};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::widget::{column, container, row, stack};
use iced::{Element, Length, Subscription, Task, event};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::services::Handle;
use crate::services::polkit::{Command, Polkit as Agent, Request, State};
use haiiro_iced::tokens::BAR_HEIGHT;

pub const FIELD: &str = "polkit-field";

#[derive(Debug, Clone)]
pub enum Message {
    State(Arc<State>),
    Input(String),
    Allow,
    Deny,
    Key(Key, Modifiers, bool),
    Closed,
}

#[derive(Default)]
pub struct Polkit {
    pub state: Arc<State>,
    /// The request being drawn; kept while the window pixelates out.
    shown: Option<Request>,
    mapped: bool,
    pub typed: String,
    /// The last answer was refused, until the next keystroke.
    pub refused: bool,
}

impl Polkit {
    fn active(&self) -> bool {
        self.state.request.is_some()
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::State(s) => self.set_state(s),
            Message::Input(t) => {
                self.typed = t;
                self.refused = false;
                Task::none()
            }
            Message::Allow => self.allow(),
            Message::Deny => self.deny(),
            Message::Key(key, mods, captured) => match key {
                // the field leaves Esc alone
                Key::Named(Named::Escape) => self.deny(),
                // The field missed its focus (its surface came up late): it takes the key that
                // slipped past it, and the focus (N16 bug 2).
                _ if !captured && self.ready() => match common::stray_text(&key, mods) {
                    Some(text) => {
                        self.typed.push_str(&text);
                        self.refused = false;
                        common::focus(FIELD)
                    }
                    None => Task::none(),
                },
                _ => Task::none(),
            },
            Message::Closed => {
                if !self.active() {
                    self.mapped = false;
                    self.shown = None;
                }
                Task::none()
            }
        }
    }

    /// The helper waits for an answer (`interactionAvailable`).
    fn ready(&self) -> bool {
        self.state.request.as_ref().is_some_and(|r| r.prompt.is_some())
    }

    fn set_state(&mut self, state: Arc<State>) -> Task<Message> {
        let old = std::mem::replace(&mut self.state, state);
        let Some(new) = self.state.request.clone() else {
            return Task::none();
        };
        let before = old.request.as_ref().filter(|r| r.serial == new.serial);
        let mut focus = false;
        match before {
            None => {
                // a new request
                self.typed.clear();
                self.refused = false;
                self.mapped = true;
                focus = true;
            }
            Some(b) => {
                if new.failures > b.failures {
                    self.refused = true;
                }
                if new.prompt.is_some() && b.prompt.is_none() {
                    self.typed.clear();
                    focus = true;
                }
            }
        }
        self.shown = Some(new);
        if focus { common::focus(FIELD) } else { Task::none() }
    }

    fn allow(&mut self) -> Task<Message> {
        if !self.ready() || self.typed.is_empty() {
            return Task::none();
        }
        self.refused = false;
        let answer = std::mem::take(&mut self.typed);
        Handle::<Agent>::get().send(Command::Submit(answer));
        Task::none()
    }

    fn deny(&mut self) -> Task<Message> {
        if self.active() {
            Handle::<Agent>::get().send(Command::Cancel);
        }
        Task::none()
    }
}

/// `PolkitService.cleanPrompt`, lower case: PAM's prompt without its colon, else what it
/// asks for.
pub fn prompt_label(request: &Request) -> String {
    let (text, echo) = match &request.prompt {
        Some(p) => (p.text.trim(), p.echo),
        None => ("", false),
    };
    let text = text.strip_suffix(':').unwrap_or(text).trim();
    let text = if !text.is_empty() {
        text
    } else if echo {
        "input"
    } else {
        "password"
    };
    text.to_lowercase()
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            Some(Message::Key(key, modifiers, status == event::Status::Captured))
        }
        _ => None,
    }
}

impl Panel for Polkit {
    type Message = Message;

    fn name(&self) -> &'static str {
        "polkit"
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
        if !self.mapped {
            return vec![];
        }
        let keyboard = if self.active() {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        };
        vec![Surface::layer(
            "main",
            On::Focused,
            common::fullscreen(Layer::Overlay, keyboard, BAR_HEIGHT as i32),
        )]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let Some(req) = &self.shown else {
            return iced::widget::Space::new().into();
        };
        let window = dialog(self, req);
        stack([
            common::veil(true, None),
            container(
                Pixelate::new(window, self.active())
                    .reduced_motion(common::reduced_motion(ctx))
                    .on_closed(Message::Closed),
            )
            .center(Length::Fill)
            .into(),
        ])
        .into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        let task = self.handle(message);
        // the pad drives nothing behind the dialog (N18 #2)
        crate::services::gamepad::block("polkit", self.active());
        task
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.mapped = false;
            self.shown = None;
            self.state = Arc::default();
            self.typed.clear();
            crate::services::gamepad::block("polkit", false);
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        crate::services::watch::<Agent>(ctx).map(Message::State)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.active() {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &[]
    }

    fn ipc(&mut self, _: &Checked, _: &Ctx) -> Answer<Message> {
        Answer::Pass
    }
}

fn dialog<'a>(p: &'a Polkit, req: &'a Request) -> Element<'a, Message> {
    let ready = p.ready();
    let user = req
        .users
        .get(req.user)
        .map_or_else(common::user, |u| u.name.clone());
    let message = req.clean_message();
    let mut body = column![
        haiiro_iced::body("Something asks for more than you usually give it.")
            .ink(Ink::Rose)
            .wrap()
            .width(Length::Fill),
    ]
    .spacing(12.);
    if !message.is_empty() {
        body = body.push(
            haiiro_iced::body(format!("{message}."))
                .ink(Ink::Iris)
                .wrap()
                .width(Length::Fill),
        );
    }
    if !req.action_id.is_empty() {
        body = body.push(haiiro_iced::label(req.action_id.as_str()).ink(Ink::Muted));
    }
    let mut field = TextInput::new(&p.typed)
        .id(FIELD)
        .prompt(user, prompt_label(req))
        .disabled(!ready)
        .bad(p.refused)
        .on_input(Message::Input)
        .on_submit(Message::Allow);
    if !req.prompt.as_ref().is_some_and(|pr| pr.echo) {
        field = field.secret();
    }
    body = body.push(field);
    if let Some(info) = &req.info {
        body = body.push(
            haiiro_iced::body(info.as_str())
                .ink(Ink::Muted)
                .wrap()
                .width(Length::Fill),
        );
    }
    if p.refused {
        body = body.push(haiiro_iced::body("Wrong password. Try again.").ink(Ink::Love));
    }
    body = body.push(
        row![
            InkButton::new("allow")
                .gold()
                .disabled(!ready || p.typed.is_empty())
                .on_press(Message::Allow),
            InkButton::new("deny").love().on_press(Message::Deny),
        ]
        .spacing(8.),
    );
    Frame::new()
        .label("polkit: authenticate")
        .gold()
        .width(520.)
        .push(body)
        .foot(hint("enter", "allow"))
        .foot(hint("esc", "deny"))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::services::polkit::{Prompt, User};

    fn ctx() -> Ctx {
        Ctx::new(Arc::new(Config::default()))
    }

    fn request(serial: u64, prompt: bool, failures: u32) -> Request {
        Request {
            serial,
            action_id: "org.freedesktop.systemd1.manage-units".into(),
            message: "Authentication is required to restart 'sshd.service'.".into(),
            icon_name: String::new(),
            details: Default::default(),
            users: vec![User {
                uid: 1000,
                name: "kex".into(),
            }],
            user: 0,
            prompt: prompt.then(|| Prompt {
                text: "Password: ".into(),
                echo: false,
            }),
            info: None,
            error: None,
            failures,
        }
    }

    fn state(r: Option<Request>) -> Message {
        Message::State(Arc::new(State {
            request: r,
            ..State::default()
        }))
    }

    #[test]
    fn maps_with_a_request_and_unmaps_after_closing() {
        let mut p = Polkit::default();
        assert!(p.surfaces(&ctx()).is_empty());
        let _ = p.update(state(Some(request(1, true, 0))), &ctx());
        assert_eq!(p.surfaces(&ctx()).len(), 1);
        let _ = p.update(Message::Input("hunter2".into()), &ctx());
        let _ = p.update(state(None), &ctx());
        // still drawn while it pixelates out
        assert_eq!(p.surfaces(&ctx()).len(), 1);
        let _ = p.update(Message::Closed, &ctx());
        assert!(p.surfaces(&ctx()).is_empty());
    }

    #[test]
    fn a_refused_answer_says_so_until_the_next_keystroke() {
        let mut p = Polkit::default();
        let _ = p.update(state(Some(request(1, true, 0))), &ctx());
        let _ = p.update(state(Some(request(1, false, 0))), &ctx());
        let _ = p.update(state(Some(request(1, true, 1))), &ctx());
        assert!(p.refused);
        let _ = p.update(Message::Input("x".into()), &ctx());
        assert!(!p.refused);
        // a new request starts clean
        let _ = p.update(state(Some(request(2, true, 0))), &ctx());
        assert!(!p.refused && p.typed.is_empty());
    }

    #[test]
    fn prompt_labels() {
        let mut r = request(1, true, 0);
        assert_eq!(prompt_label(&r), "password");
        r.prompt = Some(Prompt {
            text: "PIN: ".into(),
            echo: false,
        });
        assert_eq!(prompt_label(&r), "pin");
        r.prompt = Some(Prompt {
            text: "".into(),
            echo: true,
        });
        assert_eq!(prompt_label(&r), "input");
        r.prompt = None;
        assert_eq!(prompt_label(&r), "password");
    }
}
