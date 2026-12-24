//! `greeter`: hecate-greetd's login screen, the lock screen's look and [`auth::Auth`] on greetd.
//!
//! `hecate-shell greeter` runs only this panel. hecate-greetd's supervisor (`hecate-greetd ui`)
//! starts it inside the greeter's hecate and holds greetd's socket; the two talk over a socket
//! pair ([`link`]). The screen is [`view::view`] with the greeter's parts filled in: the users
//! and sessions as chips (Tab and Ctrl+S cycle them), no media, no notifications, and power
//! buttons that need no password (nobody is logged in).
//!
//! - **Surfaces**: the session lock ([`Panel::session_lock`]), so every output has a surface,
//!   outputs plugged in later too, and the keyboard always reaches it. hecate draws its blobs
//!   behind a lock screen whose background is clear. If hecate refuses the lock, and always in
//!   `hecate-greetd preview` (inside a session, where locking would lock its owner out) or
//!   without hecate-greetd (nothing could log in, so nothing could unlock), it is one overlay
//!   layer surface on the focused output instead, which Esc closes in the last two cases.
//! - **Login**: Enter opens a conversation for the selected user with what was typed, as the
//!   lock does, so an account without a password logs in only on Enter, never by being
//!   selected. On success every part pixelates out, the veil lifts, and with only the blobs on
//!   screen the greeter asks the supervisor to start the session. It never quits: the
//!   supervisor tells hecate to exit, and this goes with it, the last frame still up.
//! - **Other users**: "other…", after the last one, takes a typed name, and so does a screen that
//!   lists nobody. The screen never says whether a typed name exists; PAM turns it down.
//! - **Expired passwords**: greetd passes on what PAM asks ([`words`]). Esc at a question ends the
//!   conversation, so a change nobody finished opens no session.
//! - **Without a keyboard**: touch and pad as on the lock ([`super::entry`]).
//! - **Accessibility**: the list in the bottom left corner ([`access`]); the supervisor carries it
//!   out and keeps it.
//! - **Screens off**: after the idle time hecate-greetd puts in the config. The key, touch or
//!   press that wakes them does nothing else, and a name somebody left there is gone.
//! - **Switching user** cancels the conversation in flight and asks the supervisor for that
//!   user's keyboard and monitors.

pub mod access;
pub mod link;

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::iced;
use iced::keyboard::{Key, key::Named};
use iced::{Element, Subscription, Task};

use super::auth::{self, Auth, Effect, Outcome, Target};
use super::clear::{self, ClearTimer, RanOut};
use super::entry::{Do, Entry, Reach, Way};
use super::view::{self, KeyPress, Pick, Portrait};
use super::{CLEAR_AFTER, Message as LockMessage, hostname, pad_kind, portrait, words};
use crate::core::arm::Held;
use crate::core::panel::{Ctx, Event, LockEvent, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::panels::bar::fmt::{Now, qt_format};
use crate::panels::common;
use crate::services::gamepad;
use crate::services::idle::{self, Idle, Idled};
use crate::services::upower;
use access::List;
use link::{Choices, Down, Link, Up};

/// The panel's name (only `hecate-shell greeter` runs it).
pub const NAME: &str = "greeter";

/// Set by `hecate-greetd preview`: the greeter runs in a session, so it doesn't lock.
pub const PREVIEW_ENV: &str = "HECATE_GREETD_PREVIEW";

/// The chip for a name that isn't on the list: an account can't be called this.
const OTHER: &str = "";
/// More than any account's name.
const NAME_MOST: usize = 256;
/// hecate says the idling ended about when the input that ended it arrives: input this soon
/// after is that input.
const WAKE: Duration = Duration::from_millis(300);

/// After the leave animation's last part (`PIXELATE_MS` plus two staggers), the veil lifts.
const LEAVE: Duration =
    Duration::from_millis(haiiro_iced::tokens::PIXELATE_MS + 2 * haiiro_iced::tokens::PIXELATE_STAGGER_MS);
/// A few frames of the blobs alone, so they are what hecate has on screen when it goes.
const BARE: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub enum Message {
    /// From the lock's view: keys, chips, power buttons.
    View(LockMessage),
    /// From the supervisor.
    Link(Down),
    Expire(u64),
    Tick,
    /// The parts are gone: lift the veil (leave generation).
    Bare(u64),
    /// Only the blobs are on screen: start the session (leave generation).
    Launch(u64),
    Power(Arc<upower::State>),
    Idle(Arc<idle::State>),
    /// A listed user's picture.
    Portrait(String, Option<Portrait>),
}

/// Where a login is on its way out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Leave {
    #[default]
    No,
    /// The parts pixelate out.
    Leaving,
    /// The veil is lifted.
    Bare,
    /// `launch` is with the supervisor.
    Launching,
}

pub struct Greeter {
    started: bool,
    preview: bool,
    /// hecate refused the session lock: an overlay instead.
    overlay: bool,
    link: Option<Arc<Link>>,
    pub auth: Auth,
    /// The conversation in flight (or authenticated, until launched): its link id and the
    /// machine's serial for it.
    conversation: Option<Conversation>,
    pub choices: Choices,
    pub user: String,
    pub session: String,
    pub leave: Leave,
    leave_generation: u64,
    clear: ClearTimer,
    now: Now,
    power: Option<Arc<upower::State>>,
    layouts: Option<hecate_ipc::KeyboardLayouts>,
    host: String,
    /// Exit when the supervisor goes (not in tests).
    exit_on_close: bool,
    /// Cut instead of pixelating (`motion.reduced`).
    reduced: bool,
    down: Held,
    /// "other…" is picked: `user` is a typed name.
    pub stranger: bool,
    /// The field takes that name, not a password.
    pub naming: bool,
    entry: Entry,
    touching: bool,
    portraits: BTreeMap<String, Portrait>,
    pub access: List,
    idled: Idled,
    /// The screens went off, and nothing has woken them yet.
    asleep: bool,
    /// When the idling ended, while `asleep`.
    resumed: Option<Instant>,
    /// The finger that woke the screens is still down.
    waking_finger: bool,
}

/// A conversation with greetd, through the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Conversation {
    /// The link's id.
    id: u64,
    /// The machine's serial.
    serial: u64,
}

impl Default for Greeter {
    fn default() -> Self {
        Greeter {
            started: false,
            preview: false,
            overlay: false,
            link: None,
            auth: Auth::default(),
            conversation: None,
            choices: Choices::default(),
            user: String::new(),
            session: String::new(),
            leave: Leave::No,
            leave_generation: 0,
            clear: ClearTimer::default(),
            now: Now::local(),
            power: None,
            layouts: None,
            host: hostname(),
            exit_on_close: true,
            reduced: false,
            down: Held::until_released(),
            stranger: false,
            naming: false,
            entry: Entry::default(),
            touching: false,
            portraits: BTreeMap::new(),
            access: List::default(),
            idled: Idled::default(),
            asleep: false,
            resumed: None,
            waking_finger: false,
        }
    }
}

impl Greeter {
    /// A greeter on `link`, started (tests).
    pub fn on_link(link: Arc<Link>, preview: bool) -> Greeter {
        Greeter {
            started: true,
            preview,
            link: Some(link),
            exit_on_close: false,
            ..Greeter::default()
        }
    }

    /// Take the supervisor's link. Without one this can log nobody in, so it is only a preview:
    /// it must never lock the session it was started in.
    fn connect(&mut self, link: Option<Arc<Link>>) {
        if link.is_none() {
            tracing::warn!(
                "greeter: not started by hecate-greetd ({} is not set), showing a preview",
                link::FD_ENV
            );
            self.preview = true;
        }
        self.link = link;
    }

    /// The conversation in flight, if any: its link id.
    pub fn conversation(&self) -> Option<u64> {
        self.conversation.as_ref().map(|c| c.id)
    }

    /// Forget the conversation; the supervisor cancels it unless it was launched.
    fn drop_conversation(&mut self) {
        if let Some(c) = self.conversation.take()
            && let Some(link) = &self.link
        {
            link.send(Up::Cancel { id: c.id });
        }
    }

    /// An event of conversation `id`, for the machine.
    fn conversation_event(&mut self, id: u64, event: auth::Event) -> Task<Message> {
        let Some(serial) = self
            .conversation
            .as_ref()
            .filter(|c| c.id == id)
            .map(|c| c.serial)
        else {
            tracing::debug!("greeter: an event of conversation {id}, which isn't in flight");
            return Task::none();
        };
        let failed_before = self.auth.failures;
        let effect = self.auth.event(serial, event);
        let task = self.apply(effect);
        if self.auth.phase == auth::Phase::Idle && self.leave == Leave::No {
            // Over without a login (greetd closed it after a failure).
            self.conversation = None;
        }
        let failed = self.auth.failures > failed_before;
        if failed || matches!(self.auth.phase, auth::Phase::Asked { .. }) {
            self.entry.again();
        }
        if failed {
            tracing::info!("greeter: authentication failed ({} so far)", self.auth.failures);
        }
        task
    }

    fn choices(&mut self, mut choices: Choices) -> Task<Message> {
        if !choices.list_users {
            choices.users.clear();
        }
        let known = |n: &str| choices.users.iter().any(|u| u.name == n);
        self.user = choices
            .user
            .clone()
            .filter(|u| known(u))
            .or_else(|| choices.users.first().map(|u| u.name.clone()))
            .unwrap_or_default();
        self.choices = choices;
        self.session = self.session_for(&self.user, self.choices.session.clone());
        self.access.now = self.choices.access;
        self.stranger = self.user.is_empty();
        self.naming = self.stranger;
        self.portraits.clear();
        Task::batch(self.choices.users.iter().filter_map(|u| {
            let name = u.name.clone();
            Some(portrait(u.picture.clone()?.into()).map(move |p| Message::Portrait(name.clone(), p)))
        }))
    }

    /// What `user` logs into: their last session, else `fallback`, else the first one.
    fn session_for(&self, user: &str, fallback: Option<String>) -> String {
        let known = |id: &str| self.choices.sessions.iter().any(|s| s.id == id);
        self.choices
            .last_sessions
            .get(user)
            .cloned()
            .filter(|s| known(s))
            .or(fallback.filter(|s| known(s)))
            .or_else(|| self.choices.sessions.first().map(|s| s.id.clone()))
            .unwrap_or_default()
    }

    /// Another user: the conversation in flight ends, and the supervisor gives hecate their
    /// keyboard and monitors.
    fn select(&mut self, name: &str) {
        if self.leave != Leave::No || !self.can_pick() {
            return;
        }
        if name == OTHER {
            if !self.stranger {
                tracing::info!("greeter: another user, by name");
                self.start_over();
                self.name_anew();
            }
            return;
        }
        if (name == self.user && !self.stranger) || !self.choices.users.iter().any(|u| u.name == name) {
            return;
        }
        self.start_over();
        tracing::info!("greeter: {name} selected");
        self.stranger = false;
        self.naming = false;
        self.user = name.to_owned();
        self.session = self.session_for(name, Some(self.session.clone()));
        if let Some(link) = &self.link {
            link.send(Up::Select {
                user: name.to_owned(),
            });
        }
    }

    /// An empty field, no conversation and nothing that failed.
    fn start_over(&mut self) {
        self.cancel();
        self.auth.typed.clear();
        self.auth.failed = false;
        self.auth.failure = None;
    }

    fn name_anew(&mut self) {
        self.stranger = true;
        self.naming = true;
        self.user.clear();
    }

    /// Back to where the screen starts: the first pick of the list, or an empty name.
    fn first(&mut self) {
        let users = &self.choices.users;
        let first = self
            .choices
            .user
            .clone()
            .filter(|n| users.iter().any(|u| u.name == *n));
        match first.or_else(|| users.first().map(|u| u.name.clone())) {
            Some(name) => self.select(&name),
            None => {
                self.start_over();
                self.name_anew();
            }
        }
    }

    /// The typed name is done. One that is on the list is that user, with all of theirs; what
    /// else it may be, nobody says.
    fn named(&mut self) {
        let name = self.user.trim().to_owned();
        if name.is_empty() {
            return;
        }
        if self.choices.users.iter().any(|u| u.name == name) {
            self.select(&name);
        } else {
            self.user = name;
            self.naming = false;
        }
        self.auth.failed = false;
        self.entry.again();
    }

    /// Whether there is another user or session to pick. A question belongs to the login it
    /// interrupts, so not while one is asked. What is drawn, the keys and the pad all go by this.
    fn can_pick(&self) -> bool {
        self.auth.ask.is_none()
    }

    /// A name is typed, and Enter would go on to the password.
    fn has_name(&self) -> bool {
        self.naming && !self.user.trim().is_empty()
    }

    /// Tab is on to the next field where there is one, or the password after it would be typed
    /// into this one, in the clear if it is a name. Otherwise it is on to the next user.
    fn tab(&mut self, back: bool) -> Effect {
        if !self.can_pick() {
            self.access.button = false;
            if back || self.auth.typed.is_empty() {
                return Effect::None;
            }
            return self.submit();
        }
        if self.has_name() && !back && !self.access.button {
            return self.submit();
        }
        self.cycle(if back { -1 } else { 1 });
        Effect::None
    }

    /// What Tab goes through: the users, "other…", and the accessibility button.
    fn cycle(&mut self, step: isize) {
        let users = &self.choices.users;
        let button = users.len() + 1;
        let at = if self.access.button { button } else { self.at() };
        let next = (at as isize + step).rem_euclid(button as isize + 1) as usize;
        self.access.button = next == button;
        if next < button {
            let name = users.get(next).map_or(OTHER.to_owned(), |u| u.name.clone());
            self.select(&name);
        }
    }

    /// The picked chip: a user's, or the last one, "other…".
    fn at(&self) -> usize {
        let users = &self.choices.users;
        let known = users.iter().position(|u| u.name == self.user);
        known.filter(|_| !self.stranger).unwrap_or(users.len())
    }

    fn cycle_session(&mut self, step: isize) {
        let sessions = &self.choices.sessions;
        if sessions.len() < 2 || self.leave != Leave::No || !self.can_pick() {
            return;
        }
        let n = sessions.len() as isize;
        let i = sessions.iter().position(|s| s.id == self.session).unwrap_or(0) as isize;
        self.session = sessions[((i + step).rem_euclid(n)) as usize].id.clone();
    }

    /// End the conversation in flight, if any.
    fn cancel(&mut self) {
        let _ = self.auth.cancel();
        self.drop_conversation();
    }

    /// Whether this input is the one that woke the screens: it does nothing else.
    fn wakes(&mut self) -> bool {
        std::mem::take(&mut self.asleep) && self.resumed.is_none_or(|t| t.elapsed() < WAKE)
    }

    fn idle(&mut self, now: Idled) -> Task<Message> {
        let off = |i: Idled| i.screen_off || i.locked_screen_off;
        let (before, now) = (off(std::mem::replace(&mut self.idled, now)), off(now));
        if before && !now {
            self.resumed = Some(Instant::now());
        }
        if before || !now || self.leave != Leave::No {
            return Task::none();
        }
        tracing::info!("greeter: screens off");
        self.asleep = true;
        self.resumed = None;
        self.access.open = None;
        self.access.button = false;
        self.entry.away();
        self.cancel();
        self.auth.clear();
        if self.stranger {
            self.first();
        }
        Task::future(async {
            if let Err(e) = crate::ipc::compositor::action(serde_json::json!("power_off_outputs")).await {
                tracing::warn!("greeter: the screens stay on: {e}");
            }
        })
        .discard()
    }

    /// The accessibility list has the keys while it is open.
    fn list_key(&mut self, key: Key<&str>) {
        match key {
            Key::Named(Named::ArrowUp) => self.access.go(-1),
            Key::Named(Named::ArrowDown) => self.access.go(1),
            Key::Named(Named::ArrowLeft) => self.change(-1),
            Key::Named(Named::ArrowRight | Named::Space | Named::Enter) => self.change(1),
            Key::Named(Named::Escape | Named::Tab) => {
                self.access.open = None;
                self.access.button = false;
            }
            _ => {}
        }
    }

    fn change(&mut self, by: isize) {
        if let (Some(now), Some(link)) = (self.access.change(by), &self.link) {
            link.send(Up::Access(now));
        }
    }

    fn key(&mut self, press: KeyPress) -> Task<Message> {
        let counts = press.counts(&mut self.down);
        let echo = self.entry.echoes_key(&press.physical);
        if self.leave != Leave::No || !counts || echo || self.wakes() {
            return Task::none();
        }
        let m = press.modifiers;
        if press.does_something() || self.access.open.is_some() {
            self.entry.typed();
        }
        if self.access.open.is_some() {
            self.list_key(press.key.as_ref());
            return Task::none();
        }
        if self.access.button {
            match press.key.as_ref() {
                Key::Named(Named::Enter | Named::Space) => {
                    self.access.open = Some(0);
                    return Task::none();
                }
                Key::Named(Named::Escape) => {
                    self.access.button = false;
                    return Task::none();
                }
                Key::Named(Named::Tab | Named::Shift) => {}
                // typing goes on where it was
                _ => self.access.button = false,
            }
        }
        let effect = match press.key.as_ref() {
            Key::Named(Named::Tab) => self.tab(m.shift()),
            Key::Named(Named::Escape) if self.preview => {
                tracing::info!("greeter: preview closed");
                std::process::exit(0);
            }
            Key::Named(Named::Escape) => self.back(),
            Key::Named(Named::Backspace) => {
                self.backspace();
                Effect::None
            }
            Key::Named(Named::Enter) => self.submit(),
            Key::Character(c) if m.control() && c.eq_ignore_ascii_case("s") => {
                self.cycle_session(if m.shift() { -1 } else { 1 });
                Effect::None
            }
            _ => {
                if let Some(t) = press.text.as_deref()
                    && !m.control()
                    && !m.alt()
                    && !m.logo()
                {
                    self.type_text(t);
                }
                Effect::None
            }
        };
        self.then(effect)
    }

    fn then(&mut self, effect: Effect) -> Task<Message> {
        let timer = self.restart_clear_timer();
        Task::batch([timer, self.apply(effect)])
    }

    fn type_text(&mut self, text: &str) {
        if !self.naming {
            self.auth.type_text(text);
        } else if !text.chars().any(char::is_control) && self.user.len() + text.len() <= NAME_MOST {
            self.user.push_str(text);
            self.auth.failed = false;
        }
    }

    fn backspace(&mut self) {
        if self.naming {
            self.user.pop();
        } else {
            self.auth.backspace();
        }
    }

    fn submit(&mut self) -> Effect {
        if self.naming {
            self.named();
            return Effect::None;
        }
        self.auth.submit(false)
    }

    /// Esc, one step at a time: out of a question, an empty field, back to the name, back to the
    /// list.
    fn back(&mut self) -> Effect {
        if let auth::Phase::Asked { .. } = self.auth.phase {
            return self.auth.cancel();
        }
        if self.naming {
            if self.user.is_empty() {
                self.first();
            } else {
                self.user.clear();
            }
        } else if self.stranger && self.auth.typed.is_empty() && !self.auth.busy() {
            self.auth.failed = false;
            self.naming = true;
        } else {
            self.auth.clear();
        }
        Effect::None
    }

    /// What a finger or a pad meant: the same as the key or the button it stands for.
    fn act(&mut self, what: Do) -> Task<Message> {
        if self.leave != Leave::No {
            return Task::none();
        }
        let effect = match what {
            Do::Type(t) => {
                self.type_text(&t);
                Effect::None
            }
            Do::Backspace => {
                self.backspace();
                Effect::None
            }
            Do::Submit => self.submit(),
            Do::Back => self.back(),
            Do::User(i) => {
                let name = self
                    .choices
                    .users
                    .get(i)
                    .map_or(OTHER.to_owned(), |u| u.name.clone());
                self.select(&name);
                Effect::None
            }
            Do::Session(step) => {
                self.cycle_session(step);
                Effect::None
            }
            Do::Power(0) => return self.suspend(),
            Do::Power(1) => return self.power(Target::Reboot),
            Do::Power(_) => return self.power(Target::Poweroff),
        };
        self.then(effect)
    }

    fn pad(&mut self, ev: gamepad::PadEvent) -> Task<Message> {
        let input = crate::panels::pad::kit_input(ev.input);
        self.entry.hears(input, ev.at);
        // a stick at rest wakes nothing
        let press = matches!(input, haiiro_iced::pad::Input::Pressed(_));
        if self.leave != Leave::No || (press && self.wakes()) {
            return Task::none();
        }
        self.entry.set_kind(pad_kind(ev.pad));
        let users = self.choices.users.len();
        let reach = if !self.can_pick() {
            Reach::default()
        } else {
            Reach {
                users: if users > 0 { users + 1 } else { 0 },
                user: self.at(),
                sessions: self.choices.sessions.len() > 1,
            }
        };
        let meant = self.entry.pad(input, ev.at, reach);
        Task::batch(meant.into_iter().map(|what| self.act(what)).collect::<Vec<_>>())
    }

    fn restart_clear_timer(&mut self) -> Task<Message> {
        let generation = self.clear.restart();
        Task::perform(common::sleep(CLEAR_AFTER), move |_| Message::Expire(generation))
    }

    fn apply(&mut self, effect: Effect) -> Task<Message> {
        match effect {
            Effect::None => Task::none(),
            Effect::Start(serial) => {
                let Some(link) = self.link.clone() else {
                    tracing::warn!("greeter: no supervisor to ask greetd");
                    let effect = self.auth.event(
                        serial,
                        auth::Event::Done(Outcome::Failure("greetd can't be reached".into())),
                    );
                    return self.apply(effect);
                };
                // The supervisor cancels any session still open before it opens this one.
                self.drop_conversation();
                let id = link.start(&self.user);
                self.conversation = Some(Conversation { id, serial });
                Task::none()
            }
            Effect::Answer(secret) => {
                if let (Some(c), Some(link)) = (&self.conversation, &self.link) {
                    link.answer(c.id, &secret);
                }
                Task::none()
            }
            Effect::Cancel => {
                self.drop_conversation();
                Task::none()
            }
            // greetd will start a session for the user.
            Effect::Unlocked { .. } => self.authenticated(),
        }
    }

    fn authenticated(&mut self) -> Task<Message> {
        if !self.choices.sessions.iter().any(|s| s.id == self.session) {
            self.drop_conversation();
            self.auth.failed = true;
            self.auth.failure = Some("There is no session to start.".into());
            return Task::none();
        }
        tracing::info!("greeter: {} authenticated, leaving", self.user);
        self.leave = Leave::Leaving;
        self.leave_generation += 1;
        let generation = self.leave_generation;
        let wait = if self.reduced { Duration::ZERO } else { LEAVE };
        Task::perform(common::sleep(wait), move |_| Message::Bare(generation))
    }

    /// Back on screen after a launch greetd refused.
    fn come_back(&mut self, why: String) {
        self.leave = Leave::No;
        self.leave_generation += 1;
        // The supervisor has cancelled it.
        self.conversation = None;
        self.auth.reset();
        self.auth.failed = true;
        self.auth.failures += 1;
        self.auth.failure = Some(why).filter(|w| !w.is_empty());
    }

    fn link_message(&mut self, down: Down) -> Task<Message> {
        match down {
            Down::Choices(c) => {
                // A new list (the UI restarted): whatever was in flight is gone.
                self.cancel();
                self.choices(c)
            }
            Down::Access(now) => {
                self.access.now = now;
                Task::none()
            }
            Down::LaunchFailed { id, text } => {
                if self.conversation() == Some(id) && self.leave != Leave::No {
                    tracing::warn!("greeter: greetd didn't start the session: {text}");
                    self.come_back(text);
                }
                Task::none()
            }
            Down::Closed => {
                if self.exit_on_close {
                    tracing::info!("greeter: the supervisor is gone");
                    std::process::exit(0);
                }
                self.link = None;
                Task::none()
            }
            Down::Prompt { id, text, secret } => {
                self.conversation_event(id, auth::Event::Prompt { text, secret })
            }
            Down::Info { id, text } => self.conversation_event(id, auth::Event::Info(text)),
            Down::Error { id, text } => self.conversation_event(id, auth::Event::Error(text)),
            Down::Success { id } => self.conversation_event(id, auth::Event::Done(Outcome::Success)),
            Down::Failure { id, text } => {
                self.conversation_event(id, auth::Event::Done(Outcome::Failure(text)))
            }
        }
    }

    fn power(&mut self, target: Target) -> Task<Message> {
        if self.preview || self.leave != Leave::No {
            return Task::none();
        }
        match target {
            Target::Poweroff => crate::panels::launcher::apps::sh("systemctl poweroff || loginctl poweroff"),
            Target::Reboot => crate::panels::launcher::apps::sh("systemctl reboot || loginctl reboot"),
            Target::Unlock => {}
        }
        Task::none()
    }

    fn suspend(&self) -> Task<Message> {
        if self.leave == Leave::No {
            let _ = super::suspend();
        }
        Task::none()
    }

    /// Everything the screen shows.
    pub fn shown(&self, ctx: &Ctx) -> view::Shown {
        let words = words::of(&self.auth);
        let users = &self.choices.users;
        let sessions = &self.choices.sessions;
        let who = users
            .iter()
            .find(|u| u.name == self.user && !self.stranger)
            .map(|u| u.display_name.as_str())
            .filter(|d| !d.is_empty())
            .unwrap_or(&self.user);
        let touch = self.entry.way == Way::Touch;
        let hint = if self.leave != Leave::No && self.auth.renewed {
            "password changed · logging in…".to_owned()
        } else if self.leave != Leave::No {
            "logging in…".to_owned()
        } else if self.auth.busy() {
            "checking…".to_owned()
        } else if words.asks {
            "enter: next · esc: back to the login".to_owned()
        } else if touch && users.is_empty() {
            "tap the line to type".to_owned()
        } else if touch {
            "tap a name to change the user · tap the line under it to type".to_owned()
        } else {
            let mut keys = vec![if self.naming {
                "enter: on to the password"
            } else {
                "enter to log in"
            }];
            if !users.is_empty() && !self.has_name() {
                keys.push("tab: user");
            }
            if sessions.len() > 1 && !self.naming {
                keys.push("ctrl s: session");
            }
            keys.push(if self.preview {
                "esc closes the preview"
            } else {
                "esc to clear"
            });
            keys.join(" · ")
        };
        let battery = self
            .power
            .as_ref()
            .and_then(|p| p.battery().cloned())
            .map(|b| view::Battery {
                charging: b.state == upower::Charge::Charging,
                percent: b.percentage.round() as i64,
                low: b.state != upower::Charge::Charging && b.percentage <= ctx.config.battery.low as f64,
            });
        view::Shown {
            alarm: None,
            time: qt_format(&self.now, &ctx.config.time.format),
            date: qt_format(&self.now, "dddd, d MMMM").to_lowercase(),
            status: if !words.status.is_empty() {
                words.status
            } else if self.stranger && !users.is_empty() {
                "Someone the list does not know.".into()
            } else {
                "The computer hums. Who is there?".into()
            },
            user: self.user.clone(),
            host: self.host.clone(),
            who: if self.naming { "someone else" } else { who }.into(),
            stranger: self.stranger,
            portrait: self.portraits.get(&self.user).filter(|_| !self.stranger).cloned(),
            locked: if self.naming || who == self.user {
                String::new()
            } else {
                self.user.clone()
            },
            prompt: if self.naming { "user".into() } else { words.prompt },
            typed: if self.naming {
                self.user.clone()
            } else {
                words.typed
            },
            secret: words.secret && !self.naming,
            before: words.before,
            after: words.after,
            asks: words.asks,
            // With the keyboard on the screen the keys say what they type.
            caps_lock: ctx.compositor.caps_lock
                && words.secret
                && !self.naming
                && self.entry.way == Way::Keys,
            busy: self.auth.busy() || self.leave != Leave::No,
            hint,
            info: words.info,
            failed: words.failed,
            failure: words.failure,
            advice: words.advice,
            access: Some(self.access),
            target: Target::Unlock,
            require_password_to_power: false,
            media: None,
            layout: self
                .layouts
                .as_ref()
                .and_then(|l| l.names.get(l.current_idx as usize))
                .map(|n| crate::panels::bar::layout_code(n))
                .unwrap_or_default(),
            battery,
            unread: 0,
            recent: Vec::new(),
            senses: Vec::new(),
            can_mute: false,
            reduced_motion: common::reduced_motion(ctx),
            users: if users.is_empty() || !self.can_pick() {
                Vec::new()
            } else {
                let other = Pick {
                    id: OTHER.into(),
                    label: "other…".into(),
                    on: self.stranger,
                    portrait: None,
                };
                users
                    .iter()
                    .map(|u| Pick {
                        id: u.name.clone(),
                        label: u.name.clone(),
                        on: u.name == self.user && !self.stranger,
                        portrait: self.portraits.get(&u.name).cloned(),
                    })
                    .chain([other])
                    .collect()
            },
            sessions: if sessions.len() > 1 && self.can_pick() {
                sessions
                    .iter()
                    .map(|s| Pick {
                        id: s.id.clone(),
                        label: s.name.to_lowercase(),
                        on: s.id == self.session,
                        portrait: None,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            leaving: self.leave != Leave::No,
            unveiled: matches!(self.leave, Leave::Bare | Leave::Launching),
            distro_mark: true,
        }
    }

    fn view_message(&mut self, m: LockMessage) -> Task<Message> {
        if m.is_press() && !self.touching && self.entry.echoes() {
            return Task::none();
        }
        match &m {
            LockMessage::Key(_) | LockMessage::KeyUp(_) | LockMessage::KeyboardMoved => {}
            LockMessage::Touch(on) => {
                self.touching = *on;
                self.waking_finger = *on && self.wakes();
            }
            LockMessage::Modifiers(_) => return Task::none(),
            // what the finger that woke the screens landed on, or a click nobody could aim
            _ if self.waking_finger || self.wakes() => return Task::none(),
            _ => {}
        }
        match m {
            LockMessage::Key(press) => self.key(press),
            LockMessage::KeyboardMoved => {
                self.down.clear();
                self.entry.keys_left();
                Task::none()
            }
            LockMessage::KeyUp(key) => {
                self.down.release(&key);
                self.entry.key_up(&key);
                Task::none()
            }
            LockMessage::Field => {
                if self.touching && self.leave == Leave::No {
                    self.entry.touched();
                }
                Task::none()
            }
            LockMessage::Tap(tap) => match self.entry.tap(tap) {
                Some(what) => self.act(what),
                None => Task::none(),
            },
            LockMessage::OpenAccess => {
                self.access.button = false;
                self.access.open = match self.access.open {
                    None if self.leave == Leave::No => Some(0),
                    _ => None,
                };
                Task::none()
            }
            LockMessage::Access(row) => {
                if self.access.open.is_some() {
                    self.access.open = Some(row);
                    self.change(1);
                }
                Task::none()
            }
            LockMessage::PickUser(name) => {
                self.select(&name);
                Task::none()
            }
            LockMessage::PickSession(id) => {
                let free = self.leave == Leave::No && self.can_pick();
                if free && self.choices.sessions.iter().any(|s| s.id == id) {
                    self.session = id;
                }
                Task::none()
            }
            LockMessage::Arm(target) => self.power(target),
            LockMessage::Suspend => self.suspend(),
            _ => Task::none(),
        }
    }
}

impl Panel for Greeter {
    type Message = Message;

    fn name(&self) -> &'static str {
        NAME
    }

    fn session_lock(&self) -> bool {
        self.started && !self.preview && !self.overlay
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
        if !self.started || !(self.preview || self.overlay) {
            return Vec::new();
        }
        vec![
            Surface::layer(
                "main",
                On::Focused,
                common::fullscreen(Layer::Overlay, KeyboardInteractivity::Exclusive, 0),
            )
            .namespace(NAME),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        view::view(self.shown(ctx), &self.entry).map(Message::View)
    }

    fn stamp(&self, _: &SurfaceKey, ctx: &Ctx) -> Option<u64> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.shown(ctx).hash(&mut h);
        self.entry.drawn().hash(&mut h);
        Some(h.finish())
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        self.reduced = common::reduced_motion(ctx);
        match message {
            Message::View(LockMessage::Pad(ev)) => self.pad(ev),
            Message::View(m) => self.view_message(m),
            Message::Link(down) => self.link_message(down),
            Message::Expire(generation) => match self.clear.ran_out(generation) {
                RanOut::Before => Task::none(),
                RanOut::Look => {
                    let look = common::sleep(clear::LOOK);
                    Task::perform(look, move |_| Message::Expire(generation))
                }
                RanOut::Now => {
                    self.auth.expire();
                    Task::none()
                }
            },
            Message::Tick => {
                self.now = Now::local();
                Task::none()
            }
            Message::Bare(generation) => {
                if generation != self.leave_generation || self.leave != Leave::Leaving {
                    return Task::none();
                }
                self.leave = Leave::Bare;
                Task::perform(common::sleep(BARE), move |_| Message::Launch(generation))
            }
            Message::Launch(generation) => {
                if generation != self.leave_generation || self.leave != Leave::Bare {
                    return Task::none();
                }
                let Some(id) = self.conversation() else {
                    self.come_back(String::new());
                    return Task::none();
                };
                self.leave = Leave::Launching;
                tracing::info!("greeter: starting {} for {}", self.session, self.user);
                match &self.link {
                    Some(link) => link.send(Up::Launch {
                        id,
                        session: self.session.clone(),
                    }),
                    None => self.come_back("greetd can't be reached".into()),
                }
                Task::none()
            }
            Message::Power(s) => {
                self.power = Some(s);
                Task::none()
            }
            Message::Idle(s) => self.idle(s.idled),
            Message::Portrait(user, p) => {
                if let Some(p) = p {
                    self.portraits.insert(user, p);
                }
                Task::none()
            }
        }
    }

    fn lock_event(&mut self, event: LockEvent, _: &Ctx) -> Task<Message> {
        match event {
            LockEvent::Locked => tracing::info!("greeter: the session lock is up on every output"),
            LockEvent::Denied | LockEvent::Finished => {
                tracing::warn!("greeter: the compositor {event:?} the session lock; an overlay instead");
                self.overlay = true;
            }
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(true) if !self.started => {
                self.started = true;
                self.preview = std::env::var_os(PREVIEW_ENV).is_some_and(|v| v == "1");
                self.connect(link::global());
                Task::none()
            }
            Event::Compositor(e) => {
                match &**e {
                    hecate_ipc::Event::KeyboardLayoutsChanged { keyboard_layouts } => {
                        self.layouts = Some(keyboard_layouts.clone());
                    }
                    hecate_ipc::Event::KeyboardLayoutSwitched { idx } => {
                        if let Some(l) = &mut self.layouts {
                            l.current_idx = *idx;
                        }
                    }
                    _ => {}
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if !self.started {
            return Subscription::none();
        }
        let mut subs = vec![
            Subscription::run(inbox).map(Message::Link),
            iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick),
            crate::services::watch::<upower::UPower>(ctx).map(Message::Power),
        ];
        // A preview is in somebody's session, which has its own.
        if !self.preview {
            subs.push(crate::services::watch::<Idle>(ctx).map(Message::Idle));
        }
        if ctx.config.gamepad.enable {
            // Locked, the pad comes on the lock's own stream; the overlay has the usual one.
            let pad = if self.session_lock() {
                gamepad::lock_events()
            } else {
                gamepad::events()
            };
            subs.push(pad.map(|ev| Message::View(LockMessage::Pad(ev))));
        }
        Subscription::batch(subs)
    }
}

/// The supervisor's messages that aren't a conversation's.
fn inbox() -> impl futures::Stream<Item = Down> {
    iced::stream::channel(8, async move |mut out| {
        use futures::{SinkExt, StreamExt};
        let Some(mut rx) = link::global().and_then(|l| l.take_inbox()) else {
            return;
        };
        while let Some(d) = rx.next().await {
            if out.send(d).await.is_err() {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests;
