//! The lock surface, `LockSurface.qml`: the clock, one login window, the wrong-password window,
//! and a strip along the bottom (media, keyboard layout, battery, unread count, sleep, reboot,
//! shutdown). The surface is clear: hecate's blobs show through a checker veil.
//!
//! [`view`] draws from [`Shown`] alone (plain strings and flags), so hecate-greetd's greeter
//! ([`super::greeter`]) fills one from greetd's conversation and draws the same screen. The
//! marks in the corner are the lock's alone ([`Shown::senses`]). The greeter's parts are empty or
//! off on the lock: the user and session chips ([`Shown::users`], [`Shown::sessions`]) and the way
//! out at login ([`Shown::leaving`], [`Shown::unveiled`]).

use haiiro_iced::draw::Renderer;
use haiiro_iced::iced;
use haiiro_iced::pixel::{Glyph, glyph_in};
use haiiro_iced::text::seg;
use haiiro_iced::tokens::{Ink, Role};
use haiiro_iced::{Dith, Frame, InkButton, Pixelate, dith, rich};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::keyboard::key::Physical;
use iced::keyboard::{self, Key, Modifiers, key};
use iced::widget::{Space, column, container, mouse_area, responsive, row, stack};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse, window};

use super::Message;
use super::auth::Target;
use crate::core::arm::Held;
use crate::panels::bar::senses;
use crate::panels::distro_logo;
use crate::services::mpris;

/// A key pressed on a lock surface. Its text never shows in logs.
#[derive(Clone, PartialEq)]
pub struct KeyPress {
    pub key: Key,
    pub physical: Physical,
    pub text: Option<iced::advanced::graphics::core::SmolStr>,
    pub modifiers: Modifiers,
    /// Sent by key repeat (a held key), as far as the toolkit says ([`Held`]).
    pub repeat: bool,
}

impl KeyPress {
    /// Does this press count? A shell that stalls (applying a user's monitors, waking the screens)
    /// can repeat a tapped key, which would double a letter of the password: only Backspace repeats.
    pub fn counts(&self, held: &mut Held) -> bool {
        held.press(&self.physical, self.repeat) || self.key == Key::Named(key::Named::Backspace)
    }
}

/// Tests: where `key` would be on a keyboard, one place for each.
#[cfg(test)]
pub fn physical(key: &Key) -> Physical {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    Physical::Unidentified(key::NativeCode::Xkb(h.finish() as u32))
}

impl std::fmt::Debug for KeyPress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Named keys are fine to show; characters are what is typed.
        let key = match &self.key {
            Key::Named(n) => format!("{n:?}"),
            _ => "…".into(),
        };
        write!(f, "KeyPress({key}, {:?}, repeat {})", self.modifiers, self.repeat)
    }
}

/// The now-playing strip.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Media {
    pub words: String,
    pub playing: bool,
    pub can_previous: bool,
    pub can_toggle: bool,
    pub can_next: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Battery {
    pub charging: bool,
    pub percent: i64,
    pub low: bool,
}

/// An alarm ringing while the screen is locked: it can be snoozed here, not stopped.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Alarm {
    pub time: String,
    pub label: String,
    pub snooze_minutes: i64,
}

/// What the lock screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Shown {
    pub time: String,
    pub date: String,
    /// The line under the date.
    pub status: String,
    pub user: String,
    pub host: String,
    /// "locked 4 minutes ago" (the greeter puts its own line here).
    pub locked: String,
    /// The prompt's label, without the colon ("password").
    pub prompt: String,
    /// What the field shows: asterisks for a secret prompt.
    pub typed: String,
    pub secret: bool,
    /// The authenticator is working: no caret.
    pub busy: bool,
    pub hint: String,
    /// The authenticator's last info or error line.
    pub info: Option<String>,
    pub failed: bool,
    /// The failure window's words; `None`: "That's not it. Try again."
    pub failure: Option<String>,
    pub target: Target,
    pub require_password_to_power: bool,
    pub media: Option<Media>,
    pub layout: String,
    pub battery: Option<Battery>,
    /// How many notifications there are that `recent` does not name.
    pub unread: u32,
    /// What the notifications' rules let the lock say: an app and how many, or a title and its
    /// text.
    pub recent: Vec<(String, String)>,
    /// Who uses the microphone or the camera (empty at login).
    pub senses: Vec<senses::Entry>,
    /// Some of it can be muted from here.
    pub can_mute: bool,
    pub reduced_motion: bool,
    /// The greeter's accounts, when it offers more than one (empty on the lock).
    pub users: Vec<Pick>,
    /// The greeter's sessions, when there is more than one (empty on the lock).
    pub sessions: Vec<Pick>,
    /// Logging in: every part pixelates out.
    pub leaving: bool,
    /// The veil is lifted too: nothing but the blobs, the frame the session carries on from.
    pub unveiled: bool,
    /// The login screen: the distribution's logo bottom left, when the system gives one
    /// ([`crate::panels::distro_logo`]). Off on the lock, which has no mark.
    pub distro_mark: bool,
    /// The ringing alarm (the lock's; the login screen has none).
    pub alarm: Option<Alarm>,
}

/// One chip of a choice (a user, a session).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Pick {
    /// What the click sends ([`Message::PickUser`], [`Message::PickSession`]).
    pub id: String,
    pub label: String,
    pub on: bool,
}

const WINDOW_WIDTH: f32 = 520.;
/// The alarm's window, the room between it and the login window, and what the clock takes.
const ALARM_HEIGHT: f32 = 76.;
const ALARM_GAP: f32 = 20.;
const CLOCK_ROOM: f32 = 250.;

fn alarm<'a>(a: &Alarm) -> Element<'a, Message> {
    let name = if a.label.is_empty() {
        "alarm".to_owned()
    } else {
        a.label.clone()
    };
    Frame::new()
        .label_segs([seg("alarm: ", Ink::Text), seg(a.time.clone(), Ink::Gold)])
        .gold()
        .width(WINDOW_WIDTH)
        .push(
            row![
                glyph_in(Glyph::Bell, 3.0, Ink::Gold.color()),
                haiiro_iced::text(Role::Nav, name).truncate().width(Length::Fill),
                InkButton::new(format!("snooze {} min  esc", a.snooze_minutes))
                    .gold()
                    .on_press(Message::SnoozeAlarm),
            ]
            .spacing(14.)
            .align_y(iced::Alignment::Center),
        )
        .into()
}

pub fn view<'a>(s: Shown) -> Element<'a, Message> {
    KeyTrap::new(responsive(move |size| screen(&s, size))).into()
}

fn screen<'a>(s: &Shown, size: Size) -> Element<'a, Message> {
    let power = s.target != Target::Unlock;
    // Clock at 120/900 of the height, the login window at 470/900, as in QML.
    let clock_top = (size.height * 120. / 900.).round();
    let login_top = (size.height * 470. / 900.).round();
    let clock = column![
        haiiro_iced::display(s.time.clone(), 150.).title_shadow(),
        // QML's display line is taller than iced's: the date sits 22px lower there.
        Space::new().height(10.),
        haiiro_iced::text(Role::Nav, s.date.clone()),
        haiiro_iced::body(s.status.clone()).ink(Ink::Rose),
    ]
    .spacing(12.)
    .align_x(iced::Alignment::Center);

    let who = row![
        dith(Dith::Pine).size(48., 48.),
        column![
            haiiro_iced::text(Role::ValueLg, s.user.clone()).ink(Ink::Pine),
            haiiro_iced::caption(s.locked.clone()).ink(Ink::Muted),
        ],
    ]
    .spacing(12.)
    .align_y(iced::Alignment::Center);

    let caret: Element<'a, Message> = if s.busy {
        Space::new().into()
    } else {
        container(Space::new().width(Role::Body.ch()).height(Role::Body.size()))
            .style(|_| container::Style::default().background(Ink::Text.color()))
            .into()
    };
    let prompt = row![
        rich([
            seg("@", Ink::Love),
            seg(" ", Ink::Text),
            seg(s.user.clone(), Ink::Foam),
            seg(" ", Ink::Text),
            seg("»", Ink::Rose),
            seg(" ", Ink::Text),
            seg(format!("{}:", s.prompt), Ink::Gold),
            seg(" ", Ink::Text),
            seg(s.typed.clone(), Ink::Iris),
        ]),
        caret,
    ]
    .align_y(iced::Alignment::Center);

    let mut login = Frame::new()
        .label(format!("login: {}", s.host))
        .tone(if power { Ink::Gold } else { Ink::Pine })
        .width(WINDOW_WIDTH)
        .push(who);
    if !s.users.is_empty() {
        login = login.push(picks(None, &s.users, Message::PickUser));
    }
    login = login.push(prompt);
    if !s.sessions.is_empty() {
        login = login.push(picks(Some("session"), &s.sessions, Message::PickSession));
    }
    login = login.push(haiiro_iced::caption(s.hint.clone()).ink(if power { Ink::Gold } else { Ink::Muted }));
    if let Some(info) = &s.info {
        login = login.push(haiiro_iced::caption(info.clone()).ink(Ink::Rose));
    }
    let fail_words = s.failure.clone();
    let fail = Frame::new()
        .label(format!("login: {}", s.host))
        .love()
        .width(WINDOW_WIDTH)
        .push(match fail_words {
            Some(w) => rich([
                seg("@", Ink::Love),
                seg(" ", Ink::Text),
                seg(s.user.clone(), Ink::Foam),
                seg(" ", Ink::Text),
                seg("»", Ink::Rose),
                seg(" ", Ink::Text),
                seg(w, Ink::Love),
            ]),
            None => rich([
                seg("@", Ink::Love),
                seg(" ", Ink::Text),
                seg(s.user.clone(), Ink::Foam),
                seg(" ", Ink::Text),
                seg("»", Ink::Rose),
                seg(" ", Ink::Text),
                seg("That's not it.", Ink::Love),
                seg(" ", Ink::Text),
                seg("Try again.", Ink::Muted),
            ]),
        });

    let shown = !s.leaving;
    let mut windows = column![].align_x(iced::Alignment::Center);
    if let Some(a) = &s.alarm {
        windows = windows
            .push(Pixelate::new(alarm(a), shown).reduced_motion(s.reduced_motion))
            .push(Space::new().height(ALARM_GAP));
    }
    let windows = windows.extend([
        Pixelate::new(login, shown)
            .reduced_motion(s.reduced_motion)
            .into(),
        Space::new().height(20.).into(),
        Pixelate::new(fail, s.failed && shown)
            .reduced_motion(s.reduced_motion)
            .into(),
    ]);

    let middle = column![
        Space::new().height(clock_top),
        container(
            Pixelate::new(clock, shown)
                .index(1)
                .initial(false)
                .reduced_motion(s.reduced_motion)
        )
        .center_x(Length::Fill)
    ];
    // The alarm takes the room between the clock and the login window, which stays where it
    // was when there is enough.
    let above = match s.alarm {
        Some(_) => (login_top - clock_top - CLOCK_ROOM).clamp(0., ALARM_HEIGHT + ALARM_GAP),
        None => 0.,
    };
    let upper = column![
        Space::new().height(login_top - above),
        container(windows).center_x(Length::Fill),
    ];

    let veil: Element<'a, Message> = if s.unveiled {
        Space::new().width(Length::Fill).height(Length::Fill).into()
    } else {
        haiiro_iced::veil(false)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };
    let marks: Element<'a, Message> = if s.senses.is_empty() || s.leaving {
        Space::new().into()
    } else {
        container(sense_tag(s)).align_right(Length::Fill).into()
    };
    stack([
        veil,
        middle.width(Length::Fill).height(Length::Fill).into(),
        upper.width(Length::Fill).height(Length::Fill).into(),
        container(
            Pixelate::new(bottom(s, size), shown)
                .index(2)
                .initial(false)
                .reduced_motion(s.reduced_motion),
        )
        .align_bottom(Length::Fill)
        .padding(iced::Padding {
            top: 0.,
            right: 24.,
            bottom: 20.,
            left: 24.,
        })
        .into(),
        marks,
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Who hears or sees you, in the corner, with the way to mute it.
fn sense_tag<'a>(s: &Shown) -> Element<'a, Message> {
    let scale = senses::Scale::BAR;
    let mut line = senses::strip(&s.senses, scale);
    if s.can_mute {
        line = line.push(
            mouse_area(
                row![haiiro_iced::keycap("alt m"), haiiro_iced::caption("mute")]
                    .spacing(6.)
                    .align_y(iced::Alignment::Center),
            )
            .on_press(Message::MuteMicrophones)
            .interaction(mouse::Interaction::Pointer),
        );
    }
    senses::tag(line, scale)
}

/// The strip along the bottom, and the last notifications above it.
fn bottom<'a>(s: &Shown, size: Size) -> Element<'a, Message> {
    let mut strip = row![].spacing(24.).align_y(iced::Alignment::Center);
    if let Some(logo) = s.distro_mark.then(distro_logo::distro).flatten() {
        // about a line of text tall: whole multiples only
        strip = strip.push(distro_logo::view(logo, distro_logo::scale_for(logo, 32., 2)));
    }
    if let Some(m) = &s.media {
        strip = strip.push(
            row![
                haiiro_iced::body(m.words.clone())
                    .ink(Ink::Iris)
                    .truncate()
                    .width(Length::Fixed((size.width * 0.5 - 140.).clamp(60., 420.))),
                haiiro_iced::transport(
                    m.playing,
                    m.can_previous
                        .then_some(Message::Media(mpris::Command::Previous(None))),
                    m.can_toggle
                        .then_some(Message::Media(mpris::Command::PlayPause(None))),
                    m.can_next.then_some(Message::Media(mpris::Command::Next(None))),
                    true,
                ),
            ]
            .spacing(24.)
            .align_y(iced::Alignment::Center),
        );
    }
    strip = strip.push(Space::new().width(Length::Fill));
    if !s.layout.is_empty() {
        strip = strip.push(haiiro_iced::body(s.layout.clone()));
    }
    if let Some(b) = &s.battery {
        strip = strip.push(
            row![
                haiiro_iced::body(if b.charging { "chg" } else { "bat" }),
                haiiro_iced::body(format!("{}%", b.percent)).ink(if b.low { Ink::Love } else { Ink::Foam }),
            ]
            .spacing(Role::Body.ch()),
        );
    }
    let armed = |t: Target, idle: Ink| if s.target == t { Ink::Text } else { idle };
    strip = strip
        .push(InkButton::new("sleep").ink(Ink::Muted).on_press(Message::Suspend))
        .push(
            InkButton::new("reboot")
                .ink(armed(Target::Reboot, Ink::Gold))
                .on_press(Message::Arm(Target::Reboot)),
        )
        .push(
            InkButton::new("shutdown")
                .ink(armed(Target::Poweroff, Ink::Love))
                .on_press(Message::Arm(Target::Poweroff)),
        );
    let mut col = column![].spacing(0.);
    let more = match (s.unread, s.recent.is_empty()) {
        (0, _) => None,
        (1, true) => Some("1 notification".to_owned()),
        (n, true) => Some(format!("{n} notifications")),
        (n, false) => Some(format!("and {n} more")),
    };
    for (name, words) in &s.recent {
        let line = row![
            haiiro_iced::body(name.clone()).ink(Ink::Pine),
            haiiro_iced::body(words.clone()).truncate().width(Length::Fill),
        ]
        .spacing(Role::Body.ch());
        col = col.push(container(line).width(Length::Fixed((size.width * 0.5).max(100.))));
    }
    if let Some(words) = &more {
        col = col.push(haiiro_iced::body(words.clone()));
    }
    column![
        col,
        Space::new().height(if s.recent.is_empty() && more.is_none() {
            0.
        } else {
            12.
        }),
        strip
    ]
    .width(Length::Fill)
    .into()
}

/// A row of chips, the one in use checked; a click on another sends `pick` with its id.
fn picks<'a>(label: Option<&str>, items: &[Pick], pick: fn(String) -> Message) -> Element<'a, Message> {
    let mut r = row![].spacing(8.).align_y(iced::Alignment::Center);
    if let Some(l) = label {
        r = r.push(haiiro_iced::caption(l.to_owned()).ink(Ink::Muted));
    }
    for p in items {
        let chip = haiiro_iced::chip(p.label.clone(), p.on);
        r = r.push(if p.on {
            chip
        } else {
            mouse_area(chip)
                .on_press(pick(p.id.clone()))
                .interaction(mouse::Interaction::Pointer)
                .into()
        });
    }
    r.wrap().into()
}

/// Takes every key pressed on its surface and marks it captured: the lock's field needs no
/// focus, and other panels' key listeners see the keys as taken.
pub struct KeyTrap<'a> {
    content: Element<'a, Message>,
}

impl<'a> KeyTrap<'a> {
    pub fn new(content: impl Into<Element<'a, Message>>) -> Self {
        KeyTrap {
            content: content.into(),
        }
    }
}

impl<'a> Widget<Message, iced::Theme, Renderer> for KeyTrap<'a> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::Focused | window::Event::Unfocused) = event {
            shell.publish(Message::KeyboardMoved);
        }
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                text,
                modifiers,
                repeat,
                physical_key,
                ..
            }) => {
                shell.publish(Message::Key(KeyPress {
                    key: key.clone(),
                    physical: *physical_key,
                    text: text.clone(),
                    modifiers: *modifiers,
                    repeat: *repeat,
                }));
                shell.capture_event();
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => {
                shell.publish(Message::Modifiers(*m));
                shell.capture_event();
            }
            Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
                shell.publish(Message::KeyUp(*physical_key));
                shell.capture_event();
            }
            _ => self
                .content
                .as_widget_mut()
                .update(tree, event, layout, cursor, renderer, clipboard, shell, viewport),
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a> From<KeyTrap<'a>> for Element<'a, Message> {
    fn from(t: KeyTrap<'a>) -> Self {
        Element::new(t)
    }
}
