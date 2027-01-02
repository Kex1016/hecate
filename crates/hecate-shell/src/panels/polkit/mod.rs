//! `polkit`: the polkit agent's dialog, the QML shell's `Polkit` + `PolkitContent`. A gold
//! window over the heavy veil on the focused output while the [`Polkit`] service has a
//! request: the password line, allow and deny. Enter allows, Esc denies, a click on the veil
//! does nothing (it does not answer for you).
//!
//! The panel holds the service while it is switched on, so this is the session's polkit agent
//! (polkitd takes one per session).

use std::sync::Arc;

use haiiro_iced::iced;
use haiiro_iced::{Frame, Ink, InkButton, Pixelate, Role, TextInput};
use iced::advanced::text::{LineHeight, Shaping, Wrapping};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::widget::{column, container, row, stack, text};
use iced::{Element, Length, Subscription, Task, event};
use zeroize::Zeroizing;

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::lock::secret::Secret;
use crate::services::Handle;
use crate::services::polkit::{Command, Polkit as Agent, Request, State};
use crate::services::updates::text::plain;
use haiiro_iced::tokens::BAR_HEIGHT;

pub const FIELD: &str = "polkit-field";
/// The dialog's scrolling words.
const MIDDLE: &str = "polkit-middle";

/// What the field holds after a keystroke: zeroed when dropped, never printed.
#[derive(Clone)]
pub struct Typed(Zeroizing<String>);

impl From<String> for Typed {
    fn from(text: String) -> Typed {
        Typed(Zeroizing::new(text))
    }
}

impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Typed(..)")
    }
}

#[derive(Clone)]
pub enum Message {
    State(Arc<State>),
    Input(Typed),
    Allow,
    Deny,
    Key(Key, Modifiers, bool),
    /// The end of the dialog's words came on screen, or left it.
    Seen(bool),
    Closed,
}

impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Message::State(s) => f.debug_tuple("State").field(s).finish(),
            Message::Input(t) => f.debug_tuple("Input").field(t).finish(),
            Message::Allow => f.write_str("Allow"),
            Message::Deny => f.write_str("Deny"),
            Message::Seen(seen) => write!(f, "Seen({seen})"),
            // A key may be a letter of the password.
            Message::Key(_, m, captured) => write!(f, "Key(…, {m:?}, {captured})"),
            Message::Closed => f.write_str("Closed"),
        }
    }
}

#[derive(Default)]
pub struct Polkit {
    pub state: Arc<State>,
    /// The request being drawn; kept while the window pixelates out.
    shown: Option<Request>,
    mapped: bool,
    pub typed: Secret,
    /// The last answer was refused, until the next keystroke.
    pub refused: bool,
    /// The end of the dialog's words is on screen; until it is, nothing is allowed.
    pub seen: bool,
}

impl Polkit {
    fn active(&self) -> bool {
        self.state.request.is_some()
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::State(s) => self.set_state(s),
            Message::Input(t) => {
                // Longer than a password gets: the field stays as it was.
                let mut typed = Secret::new();
                if typed.push_str(&t.0) {
                    self.typed = typed;
                }
                self.refused = false;
                Task::none()
            }
            Message::Allow => self.allow(),
            Message::Deny => self.deny(),
            Message::Seen(seen) => {
                self.seen = seen;
                Task::none()
            }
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
                self.seen = false;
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
        // what wasn't shown is not agreed to: the dialog scrolls on instead
        if !self.seen {
            return common::more(MIDDLE);
        }
        self.refused = false;
        let answer = self.typed.take();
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
    plain(text, 60).to_lowercase()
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

/// The most of what somebody else wrote that is drawn, in characters.
const SAID: usize = 400;

/// The most of what is asked for that is drawn. Satchel's helper names up to this much (`SHOWN` in
/// its `message.rs`) and refuses more, as a cut would hide what the password is for.
const ASKED: usize = 2000;

/// What the password is for.
fn asked(req: &Request) -> String {
    plain(req.clean_message(), ASKED)
}

fn dialog<'a>(p: &'a Polkit, req: &'a Request) -> Element<'a, Message> {
    let ready = p.ready();
    let user = req
        .users
        .get(req.user)
        .map_or_else(common::user, |u| u.name.clone());
    // the program that asks, its policy file and PAM's modules write these
    let message = asked(req);
    let mut body = column![
        haiiro_iced::body("Something asks for more than you usually give it.")
            .ink(Ink::Rose)
            .wrap()
            .width(Length::Fill),
    ]
    .spacing(12.);
    // above the message: whoever wrote a long one could push it out of sight
    if !req.action_id.is_empty() {
        body = body.push(haiiro_iced::label(plain(&req.action_id, 120)).ink(Ink::Muted));
    }
    if !message.is_empty() {
        // inside a word too: a long name would run past the edge, and the line above it with it
        body = body.push(
            text(format!("{message}."))
                .font(haiiro_iced::fonts::MONO)
                .size(Role::Body.size())
                .line_height(LineHeight::Absolute(iced::Pixels(Role::Body.line_box())))
                .shaping(Shaping::Advanced)
                .wrapping(Wrapping::WordOrGlyph)
                .color(Ink::Iris.color())
                .width(Length::Fill),
        );
    }
    let mut field = TextInput::new(p.typed.as_str())
        .id(FIELD)
        .prompt(user, prompt_label(req))
        .disabled(!ready)
        .bad(p.refused)
        .on_input(|t| Message::Input(t.into()))
        .on_submit(Message::Allow);
    if !req.prompt.as_ref().is_some_and(|pr| pr.echo) {
        field = field.secret();
    }
    if let Some(info) = &req.info {
        body = body.push(
            haiiro_iced::body(plain(info, SAID))
                .ink(Ink::Muted)
                .wrap()
                .width(Length::Fill),
        );
    }
    // the line, what it was refused for, and the buttons never scroll away
    let mut answers = column![field].spacing(12.);
    if p.refused {
        answers = answers.push(haiiro_iced::body("Wrong password. Try again.").ink(Ink::Love));
    } else if !ready && let Some(why) = &req.error {
        let why = haiiro_iced::body(plain(why, SAID));
        answers = answers.push(why.ink(Ink::Love).wrap().width(Length::Fill));
    }
    answers = answers.push(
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
        .padding(0.)
        .push(common::asking(
            body,
            answers,
            vec![("enter".into(), "allow".into()), ("esc".into(), "deny".into())],
            MIDDLE,
            req.serial,
            p.seen,
            Message::Seen,
        ))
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
        let _ = p.update(typed("hunter2"), &ctx());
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
        let _ = p.update(typed("x"), &ctx());
        assert!(!p.refused);
        // a new request starts clean
        let _ = p.update(state(Some(request(2, true, 0))), &ctx());
        assert!(!p.refused && p.typed.is_empty());
    }

    fn typed(text: &str) -> Message {
        Message::Input(text.to_owned().into())
    }

    #[test]
    fn what_was_typed_is_never_printed_and_never_moves() {
        let shown = format!("{:?}", typed("hunter2"));
        assert!(!shown.contains("hunter2"), "{shown}");
        let key = Message::Key(Key::Character("h".into()), Modifiers::empty(), false);
        assert!(!format!("{key:?}").contains("\"h\""), "{key:?}");
        let mut p = Polkit::default();
        let _ = p.update(state(Some(request(1, true, 0))), &ctx());
        let _ = p.update(typed("hunter2"), &ctx());
        assert_eq!(p.typed.as_str(), "hunter2");
        // the type that holds it is the lock's: one buffer, zeroed when cleared or dropped
        assert_eq!(format!("{:?}", p.typed), "Secret(..)");
        let _ = p.update(typed(&"x".repeat(4096)), &ctx());
        assert_eq!(p.typed.as_str(), "hunter2", "past the buffer, nothing changes");
        // answered: the pad, blocked for the whole process, is free again
        let _ = p.update(state(None), &ctx());
    }

    #[test]
    fn nothing_is_allowed_before_the_words_were_shown() {
        let mut p = Polkit::default();
        let _ = p.update(state(Some(request(1, true, 0))), &ctx());
        let _ = p.update(typed("hunter2"), &ctx());
        let _ = p.update(Message::Allow, &ctx());
        assert_eq!(p.typed.as_str(), "hunter2", "not sent");
        let _ = p.update(Message::Seen(true), &ctx());
        let _ = p.update(Message::Allow, &ctx());
        assert!(p.typed.is_empty(), "sent");
        // the next request starts unseen
        let _ = p.update(state(Some(request(2, true, 0))), &ctx());
        assert!(!p.seen);
        let _ = p.update(state(None), &ctx());
    }

    /// The box before anything is scrolled. `SHOTS=<folder>` keeps the pictures.
    fn first_sight(action: &str, message: &str, (w, h): (u32, u32)) -> Vec<u8> {
        use haiiro_iced::iced::Size;
        use haiiro_iced::testing::{Ui, redraw};
        let mut c = Config::default();
        c.motion.reduced = true;
        let ctx = Ctx::new(Arc::new(c));
        let mut p = Polkit::default();
        let mut r = request(1, true, 0);
        r.action_id = action.into();
        r.message = message.into();
        let _ = p.update(state(Some(r)), &ctx);
        let key = SurfaceKey {
            panel: "polkit",
            key: "main".into(),
            output: None,
        };
        let mut ui = Ui::sized(p.view(&key, &ctx), Size::new(w as f32, h as f32));
        let _ = ui.send(&[redraw()]);
        let pixels = ui.draw();
        if let Ok(dir) = std::env::var("SHOTS") {
            let to = format!("{dir}/{action}-{w}x{h}.png");
            image::save_buffer(to, &pixels, w, h, image::ColorType::Rgba8).unwrap();
        }
        pixels
    }

    /// Whoever writes a long message can't push the action below the edge with it.
    #[test]
    fn the_action_is_in_sight_above_a_long_message() {
        haiiro_iced::fonts::load();
        let names: Vec<_> = (10..30)
            .map(|n| format!("“{n}-{}.jpg”", "n".repeat(80)))
            .collect();
        let message = format!(
            "Delete 20 things in “/var/lib/photos” for good as root, folders with everything in them. \
             They are: {}.",
            names.join(", ")
        );
        for size in [(1366, 768), (800, 480), (640, 480)] {
            let [a, b] = ["org.hecate.satchel.delete", "org.freedesktop.pkexec.ex"]
                .map(|action| first_sight(action, &message, size));
            assert!(a != b, "the action is out of sight at {size:?}");
        }
    }

    /// A name without a space in it is broken at the edge, not drawn past it.
    #[test]
    fn the_end_of_a_long_name_is_drawn() {
        haiiro_iced::fonts::load();
        let [a, b] = ["photos", "backup"].map(|end| {
            let message = format!("Delete “/srv/{}{end}” for good as root", "n".repeat(90));
            first_sight("org.hecate.satchel.delete", &message, (800, 480))
        });
        assert!(a != b, "the end of the name is cut off");
    }

    /// Satchel's helper names every file, at most this long. A cut would hide some.
    #[test]
    fn a_long_list_of_files_is_shown_whole() {
        let mut r = request(1, true, 0);
        let names: Vec<_> = (10..30)
            .map(|n| format!("“{n}-{}.jpg”", "n".repeat(70)))
            .collect();
        r.message = format!("Write 20 things as root. They are: {}.", names.join(", "));
        assert!(r.message.chars().count() > 1600);
        assert_eq!(format!("{}.", asked(&r)), r.message);
    }

    #[test]
    fn prompt_labels() {
        let mut odd = request(1, true, 0);
        odd.prompt.as_mut().unwrap().text = format!("Pass\u{202e}word\n\u{200b}{}", "x".repeat(500));
        let label = prompt_label(&odd);
        assert!(
            label.starts_with("password x") && label.chars().count() == 60,
            "{label}"
        );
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
