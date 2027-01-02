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
//! The dialog never answers for the user: a click on the veil does nothing, a yes waits until the
//! question has been on screen for a moment and nobody types ([`Arm`]), and each button names the
//! question it was drawn for, so a press on one question never answers the next. Behind the lock
//! screen nothing is drawn, and the wait starts at the unlock. The panel holds the service while it is switched
//! on, which keeps the agent registered for the whole session.

use std::sync::Arc;

use haiiro_iced::iced;
use haiiro_iced::{Frame, Ink, InkButton, Pixelate, TextInput, Toggle, seg};
use iced::keyboard::{self, Key, Modifiers, key::Named, key::Physical};
use iced::widget::{column, container, row, stack};
use iced::{Element, Length, Subscription, Task, event};

use crate::core::arm::{Arm, May};
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::portal::question::cut;
use crate::services::Handle;
use crate::services::bluetooth::agent::passkey_text;
use crate::services::bluetooth::{Ask, Bluetooth, Command, Pairing as Question, Reply, State};
use haiiro_iced::tokens::BAR_HEIGHT;

pub const FIELD: &str = "pairing-field";
/// The question's words, which scroll where the screen is too low for them.
const MIDDLE: &str = "pairing-middle";

#[derive(Debug, Clone)]
pub enum Message {
    State(Arc<State>),
    Input(String),
    /// "Trust this device", on question `serial`.
    Trust(u64, bool),
    /// The gold button, or Enter in the field, on question `serial`.
    Yes(u64),
    /// The love button, or cancel.
    No(u64),
    /// A key went down: key, modifiers, captured, physical key, repeat.
    Key(Key, Modifiers, bool, Physical, bool),
    /// A key went up.
    KeyUp(Physical),
    /// The question is on screen.
    Drawn(u64),
    /// The end of the question's words came on screen, or left it.
    Seen(bool),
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
    /// Yes waits until the person can have read the question.
    arm: Arm,
    /// The end of the question's words is on screen; until it is, nothing says yes.
    seen: bool,
    /// Answers given, for the tests.
    #[cfg(test)]
    pub sent: Vec<(u64, Reply)>,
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

    /// `serial` is the question that waits for an answer.
    fn asks(&self, serial: u64) -> bool {
        self.state.pairing.as_ref().is_some_and(|q| q.serial == serial)
    }

    /// The gold button may answer. A code was typed for this question, so Enter in its field counts
    /// although it is down.
    fn may_click(&self) -> bool {
        match self.state.pairing.as_ref().map(|q| shape(&q.ask)) {
            Some(Shape::Code) => self.arm.ready(),
            _ => self.arm.may_click(),
        }
    }

    /// Nothing is drawn under the lock: a question that was up waits again once it is back, and one
    /// that is over has no window left to pixelate out.
    fn under_the_lock(&mut self, ctx: &Ctx) {
        if ctx.locking || ctx.compositor.session_locked {
            self.arm.start();
            self.seen = false;
            if !self.active() {
                self.mapped = false;
                self.shown = None;
            }
        }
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
            Message::Trust(serial, on) => {
                if self.asks(serial) {
                    self.trust = on;
                }
                Task::none()
            }
            Message::Drawn(serial) => {
                // said once for each window it comes up in, so it was not in sight before
                if self.asks(serial) {
                    self.arm.start();
                    self.arm.drawn();
                    if self.shown.as_ref().is_some_and(|q| shape(&q.ask) == Shape::Code) {
                        return common::focus(FIELD);
                    }
                }
                Task::none()
            }
            Message::Seen(seen) => {
                self.seen = seen;
                Task::none()
            }
            Message::Yes(serial) if self.asks(serial) && self.may_click() => self.yes(),
            Message::No(serial) if self.asks(serial) => self.no(),
            Message::Yes(_) | Message::No(_) => Task::none(),
            Message::KeyUp(physical) => {
                self.arm.release(&physical);
                Task::none()
            }
            Message::Key(key, mods, captured, physical, repeat) => {
                // every key goes through the arm, so keys held from before are known
                let shape = self.state.pairing.as_ref().map(|q| shape(&q.ask));
                let may = if shape == Some(Shape::YesNo) && !captured {
                    let answers = match key.as_ref() {
                        Key::Named(Named::Enter) => true,
                        Key::Character("y" | "n") => mods.is_empty(),
                        _ => false,
                    };
                    self.arm.answer_without_arrows(&key, &physical, repeat, answers)
                } else {
                    // what is typed here is the code
                    self.arm.press(&physical, repeat);
                    May {
                        yes: false,
                        no: false,
                    }
                };
                let (Some(q), Some(shape)) = (&self.state.pairing, shape) else {
                    return Task::none();
                };
                match (shape, key.as_ref()) {
                    (_, Key::Named(Named::Escape)) => self.no(),
                    // Enter or Space on a button or the toggle: that is what it does
                    (Shape::YesNo, _) if captured => Task::none(),
                    (Shape::YesNo, Key::Named(Named::Enter)) if may.yes => self.yes(),
                    (Shape::YesNo, Key::Character("y")) if may.yes && mods.is_empty() => self.yes(),
                    (Shape::YesNo, Key::Character("n")) if may.no && mods.is_empty() => self.no(),
                    (Shape::YesNo, Key::Character("t"))
                        if may.yes && mods.is_empty() && matches!(q.ask, Ask::Service { .. }) =>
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
            self.seen = false;
            self.arm.start();
            if shape(&new.ask) == Shape::Code {
                common::focus(FIELD)
            } else {
                Task::none()
            }
        };
        self.shown = Some(new);
        task
    }

    fn reply(&mut self, reply: Reply) {
        if let Some(q) = &self.state.pairing {
            #[cfg(test)]
            self.sent.push((q.serial, reply.clone()));
            #[cfg(not(test))]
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
        // what wasn't shown is not said yes to: the words scroll on instead
        if !self.seen {
            return common::more(MIDDLE);
        }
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
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            physical_key,
            repeat,
            ..
        }) => Some(Message::Key(
            key,
            modifiers,
            status == event::Status::Captured,
            physical_key,
            repeat,
        )),
        iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyUp(physical_key))
        }
        _ => None,
    }
}

impl Panel for Pairing {
    type Message = Message;

    fn name(&self) -> &'static str {
        "pairing"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        if !self.mapped || ctx.locking {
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
                Pixelate::new(
                    common::drawn(dialog(self, q), q.serial, Message::Drawn(q.serial)),
                    self.active(),
                )
                .reduced_motion(common::reduced_motion(ctx))
                .on_closed(Message::Closed),
            )
            .center(Length::Fill)
            .into(),
        ])
        .into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        let task = self.handle(message);
        self.under_the_lock(ctx);
        // the pad drives nothing behind the dialog
        crate::services::gamepad::block("pairing", self.active());
        task
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        self.under_the_lock(ctx);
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

/// The name the other device gave itself: its own words, so cleaned and kept to one short line.
fn name(q: &Question) -> String {
    match cut(&q.name, 32) {
        n if n.is_empty() => "a device".into(),
        n => n,
    }
}

/// The dialog's title.
pub fn title(q: &Question) -> String {
    match q.ask {
        Ask::Service { .. } => format!("bluetooth: {} asks", name(q)),
        _ => format!("bluetooth: pair {}", name(q)),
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
    let serial = q.serial;
    let name = name(q);
    let mut body = column![].spacing(12.);
    let yes_no = |yes, no| {
        row![
            InkButton::new(yes).gold().on_press(Message::Yes(serial)),
            InkButton::new(no).love().on_press(Message::No(serial)),
        ]
        .spacing(8.)
    };
    let cancel = || row![InkButton::new("cancel").on_press(Message::No(serial))];
    let (answers, hints): (_, &[(&str, &str)]) = match &q.ask {
        Ask::Confirm { passkey } => {
            body = body
                .push(say("Do both show the same number?", Ink::Rose))
                .push(big(grouped(&passkey_text(*passkey))));
            (yes_no("they match", "no"), &[("y", "they match"), ("n", "no")])
        }
        Ask::Authorize => {
            body = body
                .push(say(format!("{name} wants to pair with this pc."), Ink::Rose))
                .push(say(
                    "Allow it only if you started pairing on that device.",
                    Ink::Subtle,
                ));
            (yes_no("allow", "deny"), &[("y", "allow"), ("n", "deny")])
        }
        Ask::Service { name: service, .. } => {
            body = body
                .push(haiiro_iced::rich([
                    seg(name, Ink::Iris),
                    seg(" wants to ", Ink::Text),
                    seg(cut(service, 40), Ink::Gold),
                    seg(".", Ink::Text),
                ]))
                .push(
                    row![
                        haiiro_iced::label("trust this device").ink(Ink::Muted),
                        Toggle::new(p.trust).on_toggle(move |on| Message::Trust(serial, on)),
                    ]
                    .spacing(12.),
                )
                .push(say("Trusted devices connect without asking.", Ink::Subtle));
            (
                yes_no("allow", "deny"),
                &[("y", "allow"), ("t", "trust"), ("n", "deny")],
            )
        }
        Ask::Pin | Ask::Passkey => {
            let (ask, label) = if q.ask == Ask::Passkey {
                (format!("Type the six digits {name} shows."), "passkey")
            } else {
                (
                    format!("Type the PIN {name} shows, or the one in its manual."),
                    "pin",
                )
            };
            body = body.push(say(ask, Ink::Rose)).push(
                TextInput::new(&p.typed)
                    .id(FIELD)
                    .prompt(common::user(), label)
                    .on_input(Message::Input)
                    .on_submit(Message::Yes(serial)),
            );
            if q.ask == Ask::Pin {
                body = body.push(say("Headsets without a screen often use 0000.", Ink::Subtle));
            }
            let answers = row![
                InkButton::new("pair")
                    .gold()
                    .disabled(!p.ready())
                    .on_press(Message::Yes(serial)),
                InkButton::new("cancel").love().on_press(Message::No(serial)),
            ]
            .spacing(8.);
            (answers, &[("enter", "pair"), ("esc", "cancel")])
        }
        Ask::ShowPin { pin } => {
            body = body
                .push(say(format!("Type this on {name}, then Enter."), Ink::Rose))
                .push(big(grouped(pin)));
            (cancel(), &[("esc", "cancel")])
        }
        Ask::ShowPasskey { passkey, entered } => {
            let code = passkey_text(*passkey);
            let typed = (*entered as usize).min(code.len());
            body = body
                .push(say(format!("Type this on {name}, then Enter."), Ink::Rose))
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
                );
            (cancel(), &[("esc", "cancel")])
        }
    };
    if p.state.pairing_queued > 0 {
        body = body.push(haiiro_iced::caption(format!(
            "{} more waiting",
            p.state.pairing_queued
        )));
    }
    let hints = hints
        .iter()
        .map(|(k, does)| ((*k).to_owned(), (*does).to_owned()))
        .collect();
    Frame::new()
        .label(title(q))
        .gold()
        .width(420.)
        .padding(0.)
        .push(common::asking(
            body,
            answers,
            hints,
            MIDDLE,
            serial,
            p.seen,
            Message::Seen,
        ))
        .into()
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
        let _ = p.update(Message::Trust(1, true), &ctx());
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

    use haiiro_iced::iced::Size;
    use haiiro_iced::iced::keyboard::key::Code;
    use haiiro_iced::testing::held;

    const ENTER: Physical = Physical::Code(Code::Enter);

    fn enter() -> Message {
        Message::Key(Key::Named(Named::Enter), Modifiers::empty(), false, ENTER, false)
    }

    fn ch(c: &str, code: Code) -> Message {
        Message::Key(
            Key::Character(c.into()),
            Modifiers::empty(),
            false,
            Physical::Code(code),
            false,
        )
    }

    fn service() -> Ask {
        Ask::Service {
            uuid: "x".into(),
            name: "send files".into(),
        }
    }

    /// `ask` is up and has been for a while.
    fn asked(p: &mut Pairing, serial: u64, ask: Ask) {
        let _ = p.update(state(Some(question(serial, ask))), &ctx());
        let _ = p.update(Message::Seen(true), &ctx());
        p.arm.backdate();
    }

    #[test]
    fn a_key_typed_as_the_question_comes_up_answers_nothing() {
        for (key, up) in [
            (enter(), ENTER),
            (ch("y", Code::KeyY), Physical::Code(Code::KeyY)),
        ] {
            let mut p = Pairing::default();
            let _ = p.update(state(Some(question(1, Ask::Authorize))), &ctx());
            let _ = p.update(key.clone(), &ctx());
            assert!(p.sent.is_empty(), "not even on screen yet");
            let _ = p.update(Message::Drawn(1), &ctx());
            let _ = p.update(Message::Seen(true), &ctx());
            let _ = p.update(Message::KeyUp(up), &ctx());
            let _ = p.update(key.clone(), &ctx());
            assert!(p.sent.is_empty(), "just drawn");
            p.arm.backdate();
            let _ = p.update(key.clone(), &ctx());
            assert!(p.sent.is_empty(), "still the press from before");
            let _ = p.update(Message::KeyUp(up), &ctx());
            p.arm.age(std::time::Duration::from_millis(1100));
            let _ = p.update(key, &ctx());
            assert_eq!(p.sent, [(1, Reply::Accept)]);
        }
    }

    #[test]
    fn no_is_never_held_back() {
        for key in [
            Message::Key(
                Key::Named(Named::Escape),
                Modifiers::empty(),
                false,
                Physical::Code(Code::Escape),
                false,
            ),
            ch("n", Code::KeyN),
        ] {
            let mut p = Pairing::default();
            let _ = p.update(state(Some(question(1, Ask::Authorize))), &ctx());
            let _ = p.update(key, &ctx());
            assert_eq!(p.sent, [(1, Reply::Reject)]);
        }
    }

    #[test]
    fn a_held_key_answers_one_question_only() {
        let mut p = Pairing::default();
        asked(&mut p, 1, Ask::Authorize);
        let _ = p.update(enter(), &ctx());
        asked(&mut p, 2, Ask::Authorize);
        let _ = p.update(enter(), &ctx());
        assert_eq!(p.sent, [(1, Reply::Accept)], "the same press");
        let _ = p.update(Message::KeyUp(ENTER), &ctx());
        p.arm.age(std::time::Duration::from_millis(1100));
        let _ = p.update(enter(), &ctx());
        assert_eq!(p.sent.len(), 2);
    }

    /// Enter on a focused button or on the toggle is theirs.
    #[test]
    fn a_key_a_button_took_says_nothing_else() {
        let mut p = Pairing::default();
        asked(&mut p, 1, service());
        let _ = p.update(
            Message::Key(Key::Named(Named::Enter), Modifiers::empty(), true, ENTER, false),
            &ctx(),
        );
        assert!(p.sent.is_empty());
    }

    #[test]
    fn a_double_click_answers_one_question() {
        let mut p = Pairing::default();
        asked(&mut p, 1, Ask::Authorize);
        let _ = p.update(Message::Yes(1), &ctx());
        let _ = p.update(state(Some(question(2, Ask::Authorize))), &ctx());
        let _ = p.update(Message::Drawn(2), &ctx());
        let _ = p.update(Message::Seen(true), &ctx());
        let _ = p.update(Message::Yes(2), &ctx());
        assert_eq!(p.sent, [(1, Reply::Accept)]);
        p.arm.backdate();
        let _ = p.update(Message::Yes(1), &ctx());
        assert_eq!(p.sent.len(), 1, "a click on the question before");
        let _ = p.update(Message::Yes(2), &ctx());
        assert_eq!(p.sent.len(), 2);
    }

    /// Whatever is pressed on one device's question does nothing to the next one's.
    #[test]
    fn a_press_answers_only_the_question_it_went_down_on() {
        let kinds = [
            Ask::Confirm { passkey: 482_913 },
            Ask::Authorize,
            service(),
            Ask::ShowPin { pin: "1".into() },
        ];
        let c = ctx();
        for a in &kinds {
            for b in &kinds {
                let (mut one, mut two) = (Pairing::default(), Pairing::default());
                asked(&mut one, 1, a.clone());
                asked(&mut two, 2, b.clone());
                let (qa, qb) = (question(1, a.clone()), question(2, b.clone()));
                let mut pressed = 0;
                let said = held(Size::new(440., 400.), || dialog(&one, &qa), || dialog(&two, &qb));
                for (_, got) in said {
                    pressed += 1;
                    let mut p = Pairing::default();
                    asked(&mut p, 2, b.clone());
                    for m in got {
                        let _ = p.update(m, &c);
                    }
                    assert!(p.sent.is_empty() && !p.trust, "{a:?}, then {b:?}: {:?}", p.sent);
                }
                assert!(pressed > 0, "nothing to press on {a:?}");
            }
        }
    }

    /// Behind the lock screen it isn't seen, so its wait starts at the unlock.
    #[test]
    fn a_question_behind_the_lock_waits_to_be_seen() {
        let mut locked = ctx();
        locked.locking = true;
        let mut p = Pairing::default();
        let _ = p.update(state(Some(question(1, Ask::Authorize))), &locked);
        assert!(p.surfaces(&locked).is_empty());
        assert_eq!(p.surfaces(&ctx()).len(), 1, "unlocked");

        // locked with the question already up, and unlocked with Enter still on its way
        p.arm.backdate();
        let _ = p.event(&Event::Outputs, &locked);
        let _ = p.update(enter(), &ctx());
        assert!(p.sent.is_empty(), "it isn't back on screen yet");
        let _ = p.update(Message::KeyUp(ENTER), &ctx());
        let _ = p.update(Message::Drawn(1), &ctx());
        let _ = p.update(Message::Seen(true), &ctx());
        let _ = p.update(enter(), &ctx());
        assert!(p.sent.is_empty(), "it has only just come back");

        // answered elsewhere, or given up on, under the lock: nothing left to draw
        let _ = p.update(state(None), &locked);
        assert!(p.surfaces(&ctx()).is_empty());
    }

    /// A device can ask in the middle of a sentence. Nothing in the line answers it.
    #[test]
    fn typing_on_answers_nothing() {
        use std::time::Duration;
        for ask in [Ask::Confirm { passkey: 482_913 }, Ask::Authorize, service()] {
            let mut p = Pairing::default();
            let _ = p.update(state(Some(question(1, ask))), &ctx());
            let _ = p.update(Message::Drawn(1), &ctx());
            let _ = p.update(Message::Seen(true), &ctx());
            for (key, code) in crate::core::arm::line() {
                p.arm.age(Duration::from_millis(200));
                let what = format!("{key:?}");
                let _ = p.update(Message::Key(key, Modifiers::empty(), false, code, false), &ctx());
                let _ = p.update(Message::KeyUp(code), &ctx());
                assert!(p.sent.is_empty() && !p.trust, "{what} answered");
            }
            let _ = p.update(Message::Yes(1), &ctx());
            assert!(p.sent.is_empty(), "the button right after the line");
            // a pause, and the same key is an answer
            p.arm.age(Duration::from_millis(1100));
            let _ = p.update(enter(), &ctx());
            assert_eq!(p.sent, [(1, Reply::Accept)]);
        }
    }

    /// A code is typed here, and its Enter sends it at once.
    #[test]
    fn a_typed_code_is_sent_without_a_pause() {
        let mut p = Pairing::default();
        asked(&mut p, 1, Ask::Pin);
        // the first key slipped past the field, the others are the field's
        let _ = p.update(ch("0", Code::Digit0), &ctx());
        let _ = p.update(Message::Input("0000".into()), &ctx());
        let _ = p.update(Message::Yes(1), &ctx());
        assert_eq!(p.sent, [(1, Reply::Code("0000".into()))]);
    }

    /// The other device picks its name: it stays one short line.
    #[test]
    fn a_device_name_is_one_short_line() {
        let mut q = question(1, Ask::Authorize);
        q.name = format!("\u{202e}Update{}ready. Press Y", "\n".repeat(200));
        for t in [title(&q), name(&q)] {
            assert!(!t.contains(['\n', '\u{202e}']) && t.chars().count() < 60, "{t:?}");
        }
        q.name = "\n\u{200b} ".into();
        assert_eq!(title(&q), "bluetooth: pair a device");
    }

    /// What is below the fold isn't said yes to.
    #[test]
    fn a_question_cut_off_by_the_screen_is_read_first() {
        let mut p = Pairing::default();
        asked(&mut p, 1, Ask::Authorize);
        let _ = p.update(Message::Seen(false), &ctx());
        let _ = p.update(Message::Yes(1), &ctx());
        assert!(p.sent.is_empty());
        let _ = p.update(Message::Seen(true), &ctx());
        let _ = p.update(Message::Yes(1), &ctx());
        assert_eq!(p.sent, [(1, Reply::Accept)]);
        // and the next question is read on its own
        let _ = p.update(state(Some(question(2, Ask::Authorize))), &ctx());
        assert!(!p.seen);
    }

    /// Up, Up, Enter was meant for a terminal. The arrows do nothing here, so they always count.
    #[test]
    fn recalling_a_command_answers_nothing() {
        for late in [0, 2000] {
            let mut p = Pairing::default();
            let _ = p.update(state(Some(question(1, Ask::Authorize))), &ctx());
            let _ = p.update(Message::Drawn(1), &ctx());
            let _ = p.update(Message::Seen(true), &ctx());
            p.arm.age(std::time::Duration::from_millis(late));
            for (wait, key, code) in crate::core::arm::recall() {
                p.arm.age(wait);
                let _ = p.update(Message::Key(key, Modifiers::empty(), false, code, false), &ctx());
                let _ = p.update(Message::KeyUp(code), &ctx());
            }
            let _ = p.update(enter(), &ctx());
            assert!(p.sent.is_empty(), "{late} ms after the first frame");
        }
    }
}
