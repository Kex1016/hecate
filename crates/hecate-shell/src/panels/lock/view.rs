//! The lock surface, `LockSurface.qml`: the clock, one login window, the wrong-password window,
//! and a strip along the bottom (media, keyboard layout, battery, unread count, sleep, reboot,
//! shutdown). The surface is clear: hecate's blobs show through a checker veil.
//!
//! [`view`] draws from [`Shown`] alone (plain strings and flags), so hecate-greetd's greeter
//! ([`super::greeter`]) fills one from greetd's conversation and draws the same screen. The
//! marks in the corner are the lock's alone ([`Shown::senses`]). The greeter's parts are empty or
//! off on the lock: the user and session chips ([`Shown::users`], [`Shown::sessions`]), the
//! accessibility list ([`Shown::access`]) and the way out at login ([`Shown::leaving`],
//! [`Shown::unveiled`]).
//!
//! What the person has their hands on ([`Entry`]) changes the layout: with a pad the window is
//! larger and its parts are marked as the D-pad reaches them, and by pad or touch the two-stick
//! keyboard takes the bottom of the screen. [`Arrange`] makes room for it all.

use haiiro_iced::draw::Renderer;
use haiiro_iced::iced;
use haiiro_iced::pad::Kind;
use haiiro_iced::pad::keyboard::{self, Keyboard};
use haiiro_iced::pixel::{Glyph, glyph_in};
use haiiro_iced::text::{Seg, rich_role, seg};
use haiiro_iced::tokens::{Ink, Role};
use haiiro_iced::{Dith, Frame, InkButton, ListRow, Pixelate, deco, dith, draw};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::keyboard::key::Physical;
use iced::keyboard::{Key, Modifiers, key};
use iced::widget::image::{self, Handle};
use iced::widget::{Space, column, container, mouse_area, responsive, row, stack};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse, touch, window};

use super::Message;
use super::arrange::Arrange;
use super::auth::Target;
use super::entry::{Entry, Spot, Way};
use super::greeter::access;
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

    /// Does this key do anything here? An arrow or a modifier alone types nothing and moves nothing.
    /// Steam's desktop layout can make arrows of the stick that aims the keyboard on the screen.
    pub fn does_something(&self) -> bool {
        use key::Named;
        match self.key {
            Key::Named(Named::Escape | Named::Backspace | Named::Enter | Named::Tab) => true,
            _ => self.text.as_ref().is_some_and(|t| !t.is_empty()),
        }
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
    /// The name in the window: what the user calls themselves, else [`Shown::user`].
    pub who: String,
    /// Nobody the screen knows: the name of a user is still to be typed.
    pub stranger: bool,
    pub portrait: Option<Portrait>,
    /// "locked 4 minutes ago" (nothing on the greeter).
    pub locked: String,
    /// The prompt's label, without the colon ("password").
    pub prompt: String,
    /// What the field shows: asterisks for a secret prompt.
    pub typed: String,
    pub secret: bool,
    /// The question answered just before this one, which belongs with it ("new password").
    pub before: Option<String>,
    /// The question that comes next ("again").
    pub after: Option<String>,
    /// It wants something other than the password: a new one, a code.
    pub asks: bool,
    /// Caps Lock is on, and what is typed can't be seen.
    pub caps_lock: bool,
    /// The authenticator is working: no caret.
    pub busy: bool,
    pub hint: String,
    /// The authenticator's last info or error line.
    pub info: Option<String>,
    pub failed: bool,
    /// The failure window's words; `None`: "That's not it. Try again."
    pub failure: Option<String>,
    /// What to do about it, after those words.
    pub advice: Option<String>,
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
    /// The accessibility list (the login screen's; a user has their own settings on the lock).
    pub access: Option<access::List>,
}

/// Somebody's picture, dithered for its place in the window and for a user tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Portrait {
    pub small: Handle,
    pub large: Handle,
}

/// How large the two are on the screen.
pub const PORTRAIT: u32 = 48;
pub const PORTRAIT_LARGE: u32 = 64;

impl Portrait {
    /// From the directory that holds `.face`. Reads and dithers the file: off the UI thread.
    pub fn load(home: &std::path::Path) -> Option<Portrait> {
        use crate::panels::settings::user::picture;
        Some(Portrait {
            small: picture::portrait(home, PORTRAIT)?,
            large: picture::portrait(home, PORTRAIT_LARGE)?,
        })
    }
}

impl std::hash::Hash for Portrait {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.small.id().hash(h);
    }
}

/// One chip of a choice (a user, a session).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Pick {
    /// What the click sends ([`Message::PickUser`], [`Message::PickSession`]).
    pub id: String,
    pub label: String,
    pub on: bool,
    pub portrait: Option<Portrait>,
}

const WINDOW_WIDTH: f32 = 520.;
/// The login window's width with a pad in hand.
const PAD_WIDTH: f32 = 1000.;
const ACCESS_WIDTH: f32 = 400.;
/// About how tall the accessibility list is, with the button under it.
const ACCESS_ROOM: f32 = 350.;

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

pub fn view<'a>(s: Shown, entry: &Entry) -> Element<'a, Message> {
    let entry = (entry.way, entry.spot, entry.keyboard().clone(), entry.kind());
    KeyTrap::new(responsive(move |size| {
        let (way, spot, keyboard, kind) = &entry;
        let hands = Hands {
            way: *way,
            spot: *spot,
            keyboard,
            kind: *kind,
        };
        screen(&s, hands, size)
    }))
    .into()
}

/// [`Entry`], as the view needs it.
#[derive(Clone, Copy)]
struct Hands<'k> {
    way: Way,
    spot: Spot,
    keyboard: &'k Keyboard,
    kind: Kind,
}

impl Hands<'_> {
    /// The pad is on `spot`.
    fn on(&self, spot: Spot) -> bool {
        self.way == Way::Pad && self.spot == spot
    }
}

/// The clock, in the size it has room for.
fn clock<'a>(s: &Shown, size: f32) -> Element<'a, Message> {
    let mut col = column![
        haiiro_iced::display(s.time.clone(), size).title_shadow(),
        // QML's display line is taller than iced's: the date sits 22px lower there.
        Space::new().height(10.),
        haiiro_iced::text(Role::Nav, s.date.clone()),
    ]
    .spacing(12.)
    .align_x(iced::Alignment::Center);
    if !s.status.is_empty() {
        col = col.push(haiiro_iced::body(s.status.clone()).ink(Ink::Rose));
    }
    col.into()
}

/// A picture, or the ground there is without one.
fn face<'a>(portrait: Option<&Handle>, side: u32, none: Dith) -> Element<'a, Message> {
    let side = side as f32;
    match portrait {
        Some(h) => image::Image::new(h.clone())
            .width(side)
            .height(side)
            .filter_method(image::FilterMethod::Nearest)
            .into(),
        None => dith(none).size(side, side).into(),
    }
}

/// `@ cakes » password: ****` and the caret. Dim: another line is being typed.
fn prompt<'a>(s: &Shown, role: Role, words: Vec<Seg>, caret: bool, dim: bool) -> Element<'a, Message> {
    let ink = |i: Ink| if dim { Ink::Muted } else { i };
    let mut segs = vec![
        seg("@", ink(Ink::Love)),
        seg(" ", Ink::Text),
        seg(
            if s.stranger {
                "login".to_owned()
            } else {
                s.user.clone()
            },
            ink(Ink::Foam),
        ),
        seg(" ", Ink::Text),
        seg("»", ink(Ink::Rose)),
        seg(" ", Ink::Text),
    ];
    segs.extend(words);
    let line = rich_role(role, segs);
    if !caret {
        return line;
    }
    let caret = container(Space::new().width(role.ch()).height(role.size()))
        .style(|_| container::Style::default().background(Ink::Text.color()));
    row![line, caret].align_y(iced::Alignment::Center).into()
}

/// The questions: the one being answered, and the one before or after it when they belong
/// together.
fn questions<'a>(s: &Shown, role: Role) -> Element<'a, Message> {
    let other = |words: String| prompt(s, role, vec![seg(words, Ink::Muted)], false, true);
    let now = vec![
        seg(format!("{}:", s.prompt), Ink::Gold),
        seg(" ", Ink::Text),
        seg(s.typed.clone(), Ink::Iris),
    ];
    let mut col = column![].spacing(8.);
    if let Some(before) = &s.before {
        col = col.push(other(format!("{before} ✓")));
    }
    col = col.push(prompt(s, role, now, !s.busy, false));
    if let Some(after) = &s.after {
        col = col.push(other(format!("{after}:")));
    }
    if s.caps_lock {
        col = col.push(haiiro_iced::text(role, "⇪ caps lock is on").ink(Ink::Gold));
    }
    // A finger on it opens the keyboard; a click changes nothing (see `Message::Field`).
    mouse_area(col.width(Length::Fill))
        .on_press(Message::Field)
        .into()
}

fn frame<'a>(s: &Shown, width: f32) -> Frame<'a, Message> {
    let gold = s.target != Target::Unlock || s.asks;
    Frame::new()
        .label(format!("login: {}", s.host))
        .tone(if gold { Ink::Gold } else { Ink::Pine })
        .width(width)
}

/// What the lock says when the authenticator gives no reason.
const NOT_IT: &str = "That's not it.";

/// The login window.
fn login<'a>(s: &Shown, width: f32) -> Element<'a, Message> {
    let (name, ground) = if s.stranger {
        (Ink::Muted, Dith::Low)
    } else {
        (Ink::Pine, Dith::Pine)
    };
    let mut names = column![haiiro_iced::text(Role::ValueLg, s.who.clone()).ink(name)];
    if !s.locked.is_empty() {
        names = names.push(haiiro_iced::caption(s.locked.clone()).ink(Ink::Muted));
    }
    let who = row![
        face(s.portrait.as_ref().map(|p| &p.small), PORTRAIT, ground),
        names,
    ]
    .spacing(12.)
    .align_y(iced::Alignment::Center);

    let mut login = frame(s, width).gap(8.).push(who);
    if !s.users.is_empty() {
        login = login.push(picks(None, &s.users, Message::PickUser));
    }
    if let Some(info) = info(s) {
        login = login.push(info);
    }
    login = login.push(questions(s, Role::Body));
    if !s.sessions.is_empty() {
        login = login.push(picks(Some("session"), &s.sessions, Message::PickSession));
    }
    let power = s.target != Target::Unlock;
    login
        .push(haiiro_iced::caption(s.hint.clone()).ink(if power { Ink::Gold } else { Ink::Muted }))
        .into()
}

/// The authenticator's last words.
fn info<'a>(s: &Shown) -> Option<Element<'a, Message>> {
    let words = s.info.clone()?;
    Some(if s.asks {
        haiiro_iced::body(words).ink(Ink::Gold).into()
    } else {
        haiiro_iced::caption(words).ink(Ink::Rose).into()
    })
}

/// Marks what the pad is on: rose, two pixels.
fn marked<'a>(
    content: impl Into<Element<'a, Message>>,
    width: Length,
    on: bool,
    rest: Rest,
) -> Element<'a, Message> {
    deco(content)
        .width(width)
        .padding([10., 14.])
        .under(move |r, b| match (on, rest) {
            (true, _) => draw::outline(r, b, 2., Ink::Rose),
            (false, Rest::Picked) => draw::outline(r, b, 1., Ink::Text),
            (false, Rest::Dashed) => draw::dashed(r, b, 1., 2., Ink::InkMuted.color()),
            (false, Rest::Nothing) => {}
        })
        .into()
}

/// How a part looks while the pad is elsewhere.
#[derive(Clone, Copy)]
enum Rest {
    Picked,
    Dashed,
    Nothing,
}

/// The login window with a pad in hand: one row each for the users, the password and the session.
fn pad_login<'a>(s: &Shown, hands: Hands<'_>, width: f32) -> Element<'a, Message> {
    let mut login = frame(s, width).gap(20.);
    let tile = |who: &str, portrait: Option<&Portrait>, ink: Ink, ground: Dith| {
        row![
            face(portrait.map(|p| &p.large), PORTRAIT_LARGE, ground),
            haiiro_iced::text(Role::Nav, who.to_owned()).ink(ink),
        ]
        .spacing(14.)
        .align_y(iced::Alignment::Center)
    };
    if s.users.is_empty() {
        login = login.push(tile(&s.who, s.portrait.as_ref(), Ink::Pine, Dith::Pine));
    } else {
        let tiles = s.users.iter().enumerate().map(|(i, p)| {
            let (ink, ground, rest) = if p.on {
                (Ink::Pine, Dith::Pine, Rest::Picked)
            } else {
                (Ink::Muted, Dith::Low, Rest::Dashed)
            };
            let t = tile(&p.label, p.portrait.as_ref(), ink, ground);
            mouse_area(marked(t, Length::Shrink, hands.on(Spot::User(i)), rest))
                .on_press(Message::PickUser(p.id.clone()))
                .into()
        });
        login = login.push(row(tiles).spacing(20.).wrap());
    }
    if let Some(info) = info(s) {
        login = login.push(info);
    }
    login = login.push(marked(
        questions(s, Role::Nav),
        Length::Fill,
        hands.on(Spot::Password),
        Rest::Picked,
    ));
    if !s.sessions.is_empty() {
        let word = |w: &str| haiiro_iced::text(Role::Body, w.to_owned()).size(24.);
        let mut r = row![word("session").ink(Ink::Muted)]
            .spacing(8.)
            .align_y(iced::Alignment::Center);
        for p in &s.sessions {
            let on = p.on;
            let w = deco(word(&p.label).ink(if on { Ink::Text } else { Ink::Subtle }))
                .padding([2., 12.])
                .under(move |r, b| {
                    if on {
                        draw::rect(r, b, Ink::Pine);
                    }
                });
            r = r.push(mouse_area(w).on_press(Message::PickSession(p.id.clone())));
        }
        login = login.push(marked(
            r.wrap(),
            Length::Shrink,
            hands.on(Spot::Session),
            Rest::Nothing,
        ));
    }
    // the words by the keys say nothing to a pad, "checking…" does
    if s.busy {
        login = login.push(haiiro_iced::caption(s.hint.clone()).ink(Ink::Muted));
    }
    login.into()
}

/// The login window where nothing else fits: the password line, and what went wrong as its title.
fn small_login<'a>(s: &Shown, width: f32) -> Element<'a, Message> {
    let window = if s.failed {
        let what = s.failure.clone().unwrap_or_else(|| NOT_IT.to_owned());
        Frame::new().label(what).love().width(width)
    } else {
        frame(s, width)
    };
    window.push(questions(s, Role::Body)).into()
}

/// What went wrong, under the login window.
fn failure<'a>(s: &Shown, width: f32) -> Element<'a, Message> {
    let (what, advice) = match &s.failure {
        Some(w) => (w.clone(), s.advice.clone().unwrap_or_default()),
        None => (NOT_IT.to_owned(), "Try again.".to_owned()),
    };
    let words = vec![seg(what, Ink::Love), seg(" ", Ink::Text), seg(advice, Ink::Muted)];
    Frame::new()
        .label(format!("login: {}", s.host))
        .love()
        .width(width)
        .push(prompt(s, Role::Body, words, false, false))
        .into()
}

fn screen<'a>(s: &Shown, hands: Hands<'_>, size: Size) -> Element<'a, Message> {
    let typing = hands.keyboard.is_open();
    let pad = hands.way == Way::Pad;
    let part = |top: f32| (size.height * top / 1080.).round();
    // Clock at 120/900 of the height, the login window at 470/900, as in QML. The pad's window is
    // larger and the keyboard takes the bottom: the boards have both higher up then.
    let (clock_top, login_top, clock_size) = match (pad, typing) {
        (true, _) => (part(36.), part(262.), 120.),
        (false, true) => (part(96.), part(420.), 150.),
        (false, false) => (part(144.), part(564.), 150.),
    };
    let shown = !s.leaving;
    let still = s.reduced_motion;
    let width = if pad { PAD_WIDTH } else { WINDOW_WIDTH }.min(size.width - 32.);
    let leaves = |e: Element<'a, Message>| -> Element<'a, Message> {
        Pixelate::new(e, shown)
            .index(1)
            .initial(false)
            .reduced_motion(still)
            .into()
    };
    let window = if pad {
        pad_login(s, hands, width)
    } else {
        login(s, width)
    };
    let windows = column![
        Pixelate::new(window, shown).reduced_motion(still),
        Space::new().height(20.),
        Pixelate::new(failure(s, width), s.failed && shown).reduced_motion(still),
    ];
    let small = Pixelate::new(small_login(s, width), shown)
        .reduced_motion(still)
        .into();
    let ringing = match &s.alarm {
        Some(a) => Pixelate::new(alarm(a), shown).reduced_motion(still).into(),
        None => Space::new().into(),
    };
    let strip: Element<'a, Message> = match (typing, pad) {
        (false, _) => container(bottom(s, hands, size))
            .padding(iced::Padding {
                top: 0.,
                right: 24.,
                bottom: 20.,
                left: 24.,
            })
            .into(),
        (true, true) => keyboard::view(hands.keyboard, hands.kind),
        (true, false) => keyboard::touch_view(hands.keyboard, Message::Tap),
    };
    let strip = Pixelate::new(strip, shown)
        .index(2)
        .initial(false)
        .reduced_motion(still);
    let parts = Arrange::new(
        [leaves(clock(s, clock_size)), leaves(clock(s, 72.))],
        ringing,
        [windows.into(), small],
        strip.into(),
    )
    .at(clock_top, login_top);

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
    let list: Element<'a, Message> = match &s.access {
        Some(list) if list.open.is_some() && shown => container(access_list(list))
            .align_bottom(Length::Fill)
            .padding(iced::Padding {
                top: 0.,
                right: 0.,
                // over its button, unless the screen is too small for both
                bottom: (size.height - ACCESS_ROOM).clamp(8., 64.),
                left: 24.,
            })
            .into(),
        _ => Space::new().into(),
    };
    stack([veil, parts.into(), marks, list])
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The accessibility list's window.
fn access_list<'a>(list: &access::List) -> Element<'a, Message> {
    let mut rows = column![].width(Length::Fill);
    for (i, row) in access::Row::ALL.into_iter().enumerate() {
        if row.starts_group() {
            rows = rows.push(container(haiiro_iced::hr()).padding([5., 0.]));
        }
        let (on, words) = list.now.state(row);
        let mut line = ListRow::new(row.name())
            .selected(list.open == Some(i))
            .tab_stop(false)
            .on_press(Message::Access(i));
        if row == access::Row::Zoom {
            line = line.push(haiiro_iced::keycap("Mod+Alt+8"));
        }
        line = if row == access::Row::Colour {
            line.push(haiiro_iced::body(format!("‹ {words} ›")))
        } else {
            line.push(haiiro_iced::chip(words, on))
        };
        rows = rows.push(
            // `ListRow` hears the mouse only
            mouse_area(line).on_press(Message::Access(i)),
        );
    }
    Frame::new()
        .label("accessibility")
        .width(ACCESS_WIDTH)
        .push(rows)
        .foot(
            row![
                haiiro_iced::hint("↑↓", "move"),
                haiiro_iced::hint("space", "change"),
                haiiro_iced::hint("esc", "close"),
            ]
            .spacing(12.),
        )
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
fn bottom<'a>(s: &Shown, hands: Hands<'_>, size: Size) -> Element<'a, Message> {
    let mut strip = row![].spacing(24.).align_y(iced::Alignment::Center);
    if let Some(logo) = s.distro_mark.then(distro_logo::distro).flatten() {
        // about a line of text tall: whole multiples only
        strip = strip.push(distro_logo::view(logo, distro_logo::scale_for(logo, 32., 2)));
    }
    if let Some(list) = &s.access {
        strip = strip.push(tappable(
            InkButton::new("accessibility")
                .flat()
                .on(list.open.is_some())
                .show_focus(list.button)
                .on_press(Message::OpenAccess),
            Message::OpenAccess,
        ));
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
    let button = |i: usize, name: &'static str, ink: Ink, message: Message| {
        tappable(
            InkButton::new(name)
                .ink(ink)
                .show_focus(hands.on(Spot::Power(i)))
                .on_press(message.clone()),
            message,
        )
    };
    strip = strip
        .push(button(0, "sleep", Ink::Muted, Message::Suspend))
        .push(button(
            1,
            "reboot",
            armed(Target::Reboot, Ink::Gold),
            Message::Arm(Target::Reboot),
        ))
        .push(button(
            2,
            "shutdown",
            armed(Target::Poweroff, Ink::Love),
            Message::Arm(Target::Poweroff),
        ));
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

/// The kit's buttons hear the mouse only: this lets a finger press them too. A click never gets
/// here, the button takes it.
fn tappable<'a>(button: impl Into<Element<'a, Message>>, message: Message) -> Element<'a, Message> {
    mouse_area(button).on_press(message).into()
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
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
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
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(m)) => {
                shell.publish(Message::Modifiers(*m));
                shell.capture_event();
            }
            Event::Keyboard(iced::keyboard::Event::KeyReleased { physical_key, .. }) => {
                shell.publish(Message::KeyUp(*physical_key));
                shell.capture_event();
            }
            _ => {
                if let Event::Touch(touch::Event::FingerPressed { .. }) = event {
                    shell.publish(Message::Touch(true));
                }
                self.content
                    .as_widget_mut()
                    .update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
                // after what it was on: a button answers as the finger is lifted
                if let Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }) =
                    event
                {
                    shell.publish(Message::Touch(false));
                }
            }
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
