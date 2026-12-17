//! `pairing`: the Bluetooth pairing agent's dialog (Ley, plan part 10c). A gold window over the
//! veil on the focused output while the [`Bluetooth`] service has a pairing question, whether
//! or not Settings is open:
//!
//! - compare a number (`y` / Enter: they match, `n` / Esc: no);
//! - allow a pairing the device started, or a service a paired device wants (with "trust this
//!   device" for the latter);
//! - type a PIN or a passkey the device shows;
//! - show a PIN or passkey to type on the device (Esc cancels the pairing).
//!
//! The dialog never answers for the user: a click on the veil does nothing, and each answer
//! names the question it answers, so a key pressed as a new question appears answers nothing
//! twice. The panel holds the service while it is switched on, which keeps the agent
//! registered for the whole session.

use std::sync::Arc;

use haiiro_iced::iced;
use haiiro_iced::{Frame, Ink, InkButton, Pixelate, TextInput, Toggle, hint, seg};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::widget::{column, container, row, stack};
use iced::{Element, Length, Subscription, Task, event};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::services::Handle;
use crate::services::bluetooth::agent::passkey_text;
use crate::services::bluetooth::{Ask, Bluetooth, Command, Pairing as Question, Reply, State};
use haiiro_iced::tokens::BAR_HEIGHT;

pub const FIELD: &str = "pairing-field";

#[derive(Debug, Clone)]
pub enum Message {
    State(Arc<State>),
    Input(String),
    Trust(bool),
    Yes,
    No,
    Key(Key, Modifiers, bool),
    Closed,
}

#[derive(Default)]
pub struct Pairing {
    pub state: Arc<State>,
    /// The question being drawn; kept while the window pixelates out.
    shown: Option<Question>,
    mapped: bool,
    pub typed: String,
    /// "Trust this device" on a service question.
    pub trust: bool,
}

/// What a question shows and asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Two buttons: yes and no.
    YesNo,
    /// A field and a button.
    Code,
    /// A code to type on the device, and cancel.
    Show,
}

pub fn shape(ask: &Ask) -> Shape {
    match ask {
        Ask::Confirm { .. } | Ask::Authorize | Ask::Service { .. } => Shape::YesNo,
        Ask::Pin | Ask::Passkey => Shape::Code,
        Ask::ShowPin { .. } | Ask::ShowPasskey { .. } => Shape::Show,
    }
}

impl Pairing {
    fn active(&self) -> bool {
        self.state.pairing.is_some()
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::State(s) => self.set_state(s),
            Message::Input(t) => {
                // A passkey is six digits; a PIN up to 16 characters.
                let passkey = self.state.pairing.as_ref().is_some_and(|q| q.ask == Ask::Passkey);
                self.typed = if passkey {
                    t.chars().filter(char::is_ascii_digit).take(6).collect()
                } else {
                    t.chars().filter(|c| c.is_ascii_graphic()).take(16).collect()
                };
                Task::none()
            }
            Message::Trust(on) => {
                self.trust = on;
                Task::none()
            }
            Message::Yes => self.yes(),
            Message::No => self.no(),
            Message::Key(key, mods, captured) => {
                let Some(q) = &self.state.pairing else {
                    return Task::none();
                };
                match (shape(&q.ask), key.as_ref()) {
                    (_, Key::Named(Named::Escape)) => self.no(),
                    (Shape::YesNo, Key::Named(Named::Enter)) => self.yes(),
                    (Shape::YesNo, Key::Character("y")) if mods.is_empty() => self.yes(),
                    (Shape::YesNo, Key::Character("n")) if mods.is_empty() => self.no(),
                    (Shape::YesNo, Key::Character("t"))
                        if mods.is_empty() && matches!(q.ask, Ask::Service { .. }) =>
                    {
                        self.trust = !self.trust;
                        Task::none()
                    }
                    // The field missed its focus: it takes the key that slipped past it.
                    (Shape::Code, _) if !captured => match common::stray_text(&key, mods) {
                        Some(text) => {
                            let t = format!("{}{text}", self.typed);
                            let _ = self.handle(Message::Input(t));
                            common::focus(FIELD)
                        }
                        None => Task::none(),
                    },
                    _ => Task::none(),
                }
            }
            Message::Closed => {
                if !self.active() {
                    self.mapped = false;
                    self.shown = None;
                }
                Task::none()
            }
        }
    }

    fn set_state(&mut self, state: Arc<State>) -> Task<Message> {
        let old = std::mem::replace(&mut self.state, state);
        let Some(new) = self.state.pairing.clone() else {
            return Task::none();
        };
        let same = old.pairing.as_ref().is_some_and(|o| o.serial == new.serial);
        let task = if same {
            Task::none()
        } else {
            self.typed.clear();
            self.trust = false;
            self.mapped = true;
            if shape(&new.ask) == Shape::Code {
                common::focus(FIELD)
            } else {
                Task::none()
            }
        };
        self.shown = Some(new);
        task
    }

    fn reply(&self, reply: Reply) {
        if let Some(q) = &self.state.pairing {
            Handle::<Bluetooth>::get().send(Command::PairingReply {
                serial: q.serial,
                reply,
            });
        }
    }

    fn yes(&mut self) -> Task<Message> {
        let Some(q) = self.state.pairing.clone() else {
            return Task::none();
        };
        match shape(&q.ask) {
            Shape::YesNo => {
                self.reply(Reply::Accept);
                if self.trust && matches!(q.ask, Ask::Service { .. }) {
                    Handle::<Bluetooth>::get().send(Command::SetTrusted(q.device.clone(), true));
                }
            }
            Shape::Code if self.ready() => {
                let code = std::mem::take(&mut self.typed);
                self.reply(Reply::Code(code));
            }
            _ => {}
        }
        Task::none()
    }

    fn no(&mut self) -> Task<Message> {
        if self.active() {
            self.typed.clear();
            self.reply(Reply::Reject);
        }
        Task::none()
    }

    /// The typed code fits what is asked.
    pub fn ready(&self) -> bool {
        match self.state.pairing.as_ref().map(|q| &q.ask) {
            Some(Ask::Passkey) => !self.typed.is_empty() && self.typed.len() <= 6,
            Some(Ask::Pin) => crate::services::bluetooth::agent::valid_pin(&self.typed),
            _ => false,
        }
    }
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            Some(Message::Key(key, modifiers, status == event::Status::Captured))
        }
        _ => None,
    }
}

impl Panel for Pairing {
    type Message = Message;

    fn name(&self) -> &'static str {
        "pairing"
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
        let Some(q) = &self.shown else {
            return iced::widget::Space::new().into();
        };
        stack([
            common::veil(true, None),
            container(
                Pixelate::new(dialog(self, q), self.active())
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
        // the pad drives nothing behind the dialog
        crate::services::gamepad::block("pairing", self.active());
        task
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.mapped = false;
            self.shown = None;
            self.state = Arc::default();
            self.typed.clear();
            crate::services::gamepad::block("pairing", false);
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        crate::services::watch::<Bluetooth>(ctx).map(Message::State)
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

/// `482913` as `482 913`, the way the board and most devices show it.
pub fn grouped(code: &str) -> String {
    if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
        format!("{} {}", &code[..3], &code[3..])
    } else {
        code.to_owned()
    }
}

/// The dialog's title.
pub fn title(q: &Question) -> String {
    match q.ask {
        Ask::Service { .. } => format!("bluetooth: {} asks", q.name),
        _ => format!("bluetooth: pair {}", q.name),
    }
}

fn big<'a>(words: impl Into<String>) -> Element<'a, Message> {
    haiiro_iced::body(words)
        .size(32.)
        .ink(Ink::Gold)
        .center()
        .width(Length::Fill)
        .into()
}

fn say<'a>(words: impl Into<String>, ink: Ink) -> Element<'a, Message> {
    haiiro_iced::body(words)
        .ink(ink)
        .wrap()
        .width(Length::Fill)
        .into()
}

fn dialog<'a>(p: &'a Pairing, q: &'a Question) -> Element<'a, Message> {
    let mut body = column![].spacing(12.);
    let mut frame = Frame::new().label(title(q)).gold().width(420.);
    match &q.ask {
        Ask::Confirm { passkey } => {
            body = body
                .push(say("Do both show the same number?", Ink::Rose))
                .push(big(grouped(&passkey_text(*passkey))))
                .push(
                    row![
                        InkButton::new("they match").gold().on_press(Message::Yes),
                        InkButton::new("no").love().on_press(Message::No),
                    ]
                    .spacing(8.),
                );
            frame = frame.foot(hint("y", "they match")).foot(hint("n", "no"));
        }
        Ask::Authorize => {
            body = body
                .push(say(format!("{} wants to pair with this pc.", q.name), Ink::Rose))
                .push(say(
                    "Allow it only if you started pairing on that device.",
                    Ink::Subtle,
                ))
                .push(
                    row![
                        InkButton::new("allow").gold().on_press(Message::Yes),
                        InkButton::new("deny").love().on_press(Message::No),
                    ]
                    .spacing(8.),
                );
            frame = frame.foot(hint("y", "allow")).foot(hint("n", "deny"));
        }
        Ask::Service { name, .. } => {
            body = body
                .push(haiiro_iced::rich([
                    seg(q.name.clone(), Ink::Iris),
                    seg(" wants to ", Ink::Text),
                    seg(name.clone(), Ink::Gold),
                    seg(".", Ink::Text),
                ]))
                .push(
                    row![
                        haiiro_iced::label("trust this device").ink(Ink::Muted),
                        Toggle::new(p.trust).on_toggle(Message::Trust),
                    ]
                    .spacing(12.),
                )
                .push(say("Trusted devices connect without asking.", Ink::Subtle))
                .push(
                    row![
                        InkButton::new("allow").gold().on_press(Message::Yes),
                        InkButton::new("deny").love().on_press(Message::No),
                    ]
                    .spacing(8.),
                );
            frame = frame
                .foot(hint("y", "allow"))
                .foot(hint("t", "trust"))
                .foot(hint("n", "deny"));
        }
        Ask::Pin | Ask::Passkey => {
            let (ask, label) = if q.ask == Ask::Passkey {
                (format!("Type the six digits {} shows.", q.name), "passkey")
            } else {
                (
                    format!("Type the PIN {} shows, or the one in its manual.", q.name),
                    "pin",
                )
            };
            body = body.push(say(ask, Ink::Rose)).push(
                TextInput::new(&p.typed)
                    .id(FIELD)
                    .prompt(common::user(), label)
                    .on_input(Message::Input)
                    .on_submit(Message::Yes),
            );
            if q.ask == Ask::Pin {
                body = body.push(say("Headsets without a screen often use 0000.", Ink::Subtle));
            }
            body = body.push(
                row![
                    InkButton::new("pair")
                        .gold()
                        .disabled(!p.ready())
                        .on_press(Message::Yes),
                    InkButton::new("cancel").love().on_press(Message::No),
                ]
                .spacing(8.),
            );
            frame = frame.foot(hint("enter", "pair")).foot(hint("esc", "cancel"));
        }
        Ask::ShowPin { pin } => {
            body = body
                .push(say(format!("Type this on {}, then Enter.", q.name), Ink::Rose))
                .push(big(grouped(pin)))
                .push(InkButton::new("cancel").on_press(Message::No));
            frame = frame.foot(hint("esc", "cancel"));
        }
        Ask::ShowPasskey { passkey, entered } => {
            let code = passkey_text(*passkey);
            let typed = (*entered as usize).min(code.len());
            body = body
                .push(say(format!("Type this on {}, then Enter.", q.name), Ink::Rose))
                .push(
                    container(haiiro_iced::rich_role(
                        haiiro_iced::Role::Body,
                        [
                            seg(code[..typed].to_owned(), Ink::Foam),
                            seg(code[typed..].to_owned(), Ink::Gold),
                        ],
                    ))
                    .center_x(Length::Fill),
                )
                .push(
                    haiiro_iced::caption(format!("{typed} of {} typed", code.len()))
                        .center()
                        .width(Length::Fill),
                )
                .push(InkButton::new("cancel").on_press(Message::No));
            frame = frame.foot(hint("esc", "cancel"));
        }
    }
    if p.state.pairing_queued > 0 {
        body = body.push(haiiro_iced::caption(format!(
            "{} more waiting",
            p.state.pairing_queued
        )));
    }
    frame.push(body).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn ctx() -> Ctx {
        Ctx::new(Arc::new(Config::default()))
    }

    fn question(serial: u64, ask: Ask) -> Question {
        Question {
            serial,
            device: "/org/bluez/hci0/dev_A".into(),
            name: "DualSense".into(),
            icon: "input-gaming".into(),
            ask,
            ours: true,
        }
    }

    fn state(q: Option<Question>) -> Message {
        Message::State(Arc::new(State {
            pairing: q,
            ..State::default()
        }))
    }

    #[test]
    fn maps_with_a_question_and_unmaps_after_closing() {
        let mut p = Pairing::default();
        assert!(p.surfaces(&ctx()).is_empty());
        let _ = p.update(
            state(Some(question(1, Ask::Confirm { passkey: 482_913 }))),
            &ctx(),
        );
        assert_eq!(p.surfaces(&ctx()).len(), 1);
        let _ = p.update(state(None), &ctx());
        assert_eq!(p.surfaces(&ctx()).len(), 1, "drawn while it pixelates out");
        let _ = p.update(Message::Closed, &ctx());
        assert!(p.surfaces(&ctx()).is_empty());
    }

    #[test]
    fn a_new_question_starts_clean() {
        let mut p = Pairing::default();
        let _ = p.update(state(Some(question(1, Ask::Passkey))), &ctx());
        let _ = p.update(Message::Input("12a3456789".into()), &ctx());
        assert_eq!(p.typed, "123456", "digits only, six at most");
        assert!(p.ready());
        let _ = p.update(Message::Trust(true), &ctx());
        let _ = p.update(state(Some(question(2, Ask::Pin))), &ctx());
        assert!(p.typed.is_empty() && !p.trust && !p.ready());
        let _ = p.update(Message::Input("0000".into()), &ctx());
        assert!(p.ready());
    }

    #[test]
    fn words() {
        assert_eq!(grouped("482913"), "482 913");
        assert_eq!(grouped("0000"), "0000");
        assert_eq!(title(&question(1, Ask::Authorize)), "bluetooth: pair DualSense");
        let q = question(
            1,
            Ask::Service {
                uuid: "x".into(),
                name: "send files".into(),
            },
        );
        assert_eq!(title(&q), "bluetooth: DualSense asks");
        assert_eq!(shape(&Ask::ShowPin { pin: "1".into() }), Shape::Show);
    }
}
