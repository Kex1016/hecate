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
//! - **Switching user** cancels the conversation in flight and asks the supervisor for that
//!   user's keyboard and monitors.

pub mod link;

use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced;
use iced::keyboard::{Key, key::Named};
use iced::{Element, Subscription, Task};

use super::auth::{self, Auth, Effect, Outcome, Target};
use super::view::{self, KeyPress, Pick};
use super::{CLEAR_AFTER, Message as LockMessage, hostname};
use crate::core::panel::{Ctx, Event, LockEvent, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::panels::bar::fmt::{Now, qt_format};
use crate::panels::common;
use crate::services::upower;
use link::{Choices, Down, Link, Up};

/// The panel's name (only `hecate-shell greeter` runs it).
pub const NAME: &str = "greeter";

/// Set by `hecate-greetd preview`: the greeter runs in a session, so it doesn't lock.
pub const PREVIEW_ENV: &str = "HECATE_GREETD_PREVIEW";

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
    clear_generation: u64,
    now: Now,
    power: Option<Arc<upower::State>>,
    layouts: Option<hecate_ipc::KeyboardLayouts>,
    host: String,
    /// Exit when the supervisor goes (not in tests).
    exit_on_close: bool,
    /// Cut instead of pixelating (`motion.reduced`).
    reduced: bool,
    /// The last key pressed, until it is let go: pressed again before that, it is a repeat.
    /// `iced_exwlshell` marks its own repeats as fresh presses, and a compositor that stalls
    /// (applying a user's monitors, say) can let the client repeat a tapped key, which would
    /// skip a user or double a letter of the password. Only Backspace repeats.
    down: Option<Key>,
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
            clear_generation: 0,
            now: Now::local(),
            power: None,
            layouts: None,
            host: hostname(),
            exit_on_close: true,
            reduced: false,
            down: None,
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
        if self.auth.failures > failed_before {
            tracing::info!("greeter: authentication failed ({} so far)", self.auth.failures);
        }
        task
    }

    fn choices(&mut self, choices: Choices) {
        let known = |n: &str| choices.users.iter().any(|u| u.name == n);
        self.user = choices
            .user
            .clone()
            .filter(|u| known(u))
            .or_else(|| choices.users.first().map(|u| u.name.clone()))
            .unwrap_or_default();
        self.choices = choices;
        self.session = self.session_for(&self.user, self.choices.session.clone());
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
        if name == self.user || self.leave != Leave::No || !self.choices.users.iter().any(|u| u.name == name)
        {
            return;
        }
        self.cancel();
        self.auth.typed.clear();
        self.auth.failed = false;
        self.auth.failure = None;
        tracing::info!("greeter: {name} selected");
        self.user = name.to_owned();
        self.session = self.session_for(name, Some(self.session.clone()));
        if let Some(link) = &self.link {
            link.send(Up::Select {
                user: name.to_owned(),
            });
        }
    }

    fn cycle_user(&mut self, step: isize) {
        let users = &self.choices.users;
        if users.len() < 2 {
            return;
        }
        let n = users.len() as isize;
        let i = users.iter().position(|u| u.name == self.user).unwrap_or(0) as isize;
        let next = users[((i + step).rem_euclid(n)) as usize].name.clone();
        self.select(&next);
    }

    fn cycle_session(&mut self, step: isize) {
        let sessions = &self.choices.sessions;
        if sessions.len() < 2 || self.leave != Leave::No {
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

    fn key(&mut self, press: KeyPress) -> Task<Message> {
        if self.leave != Leave::No {
            return Task::none();
        }
        let m = press.modifiers;
        let repeat = press.repeat || self.down.as_ref() == Some(&press.key);
        if repeat && press.key != Key::Named(Named::Backspace) {
            return Task::none();
        }
        self.down = Some(press.key.clone());
        let effect = match press.key.as_ref() {
            Key::Named(Named::Tab) => {
                self.cycle_user(if m.shift() { -1 } else { 1 });
                Effect::None
            }
            Key::Named(Named::Escape) if self.preview => {
                tracing::info!("greeter: preview closed");
                std::process::exit(0);
            }
            Key::Named(Named::Escape) => {
                self.auth.clear();
                Effect::None
            }
            Key::Named(Named::Backspace) => {
                self.auth.backspace();
                Effect::None
            }
            Key::Named(Named::Enter) if !self.user.is_empty() => self.auth.submit(false),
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
                    self.auth.type_text(t);
                }
                Effect::None
            }
        };
        let timer = self.restart_clear_timer();
        Task::batch([timer, self.apply(effect)])
    }

    fn restart_clear_timer(&mut self) -> Task<Message> {
        self.clear_generation += 1;
        let generation = self.clear_generation;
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
                self.choices(c);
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

    /// Everything the screen shows.
    pub fn shown(&self, ctx: &Ctx) -> view::Shown {
        let (prompt, secret) = self.auth.prompt();
        let typed = if secret {
            "*".repeat(self.auth.typed.chars())
        } else {
            self.auth.typed.as_str().to_owned()
        };
        let users = &self.choices.users;
        let sessions = &self.choices.sessions;
        let display = users
            .iter()
            .find(|u| u.name == self.user)
            .map(|u| u.display_name.clone())
            .filter(|d| !d.is_empty() && *d != self.user)
            .unwrap_or_default();
        let hint = if self.leave != Leave::No {
            "logging in…".to_owned()
        } else if self.auth.busy() {
            "checking…".to_owned()
        } else {
            let mut keys = vec!["enter to log in"];
            if users.len() > 1 {
                keys.push("tab: user");
            }
            if sessions.len() > 1 {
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
            time: qt_format(&self.now, &ctx.config.time.format),
            date: qt_format(&self.now, "dddd, d MMMM").to_lowercase(),
            status: if users.is_empty() {
                "The computer hums. Nobody here can log in.".into()
            } else {
                "The computer hums. Who is there?".into()
            },
            user: self.user.clone(),
            host: self.host.clone(),
            locked: display,
            prompt,
            typed,
            secret,
            busy: self.auth.busy() || self.leave != Leave::No,
            hint,
            info: self.auth.info.clone(),
            failed: self.auth.failed,
            failure: self.auth.failure.clone(),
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
            reduced_motion: common::reduced_motion(ctx),
            users: if users.len() > 1 {
                users
                    .iter()
                    .map(|u| Pick {
                        id: u.name.clone(),
                        label: u.name.clone(),
                        on: u.name == self.user,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            sessions: if sessions.len() > 1 {
                sessions
                    .iter()
                    .map(|s| Pick {
                        id: s.id.clone(),
                        label: s.name.to_lowercase(),
                        on: s.id == self.session,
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
        match m {
            LockMessage::Key(press) => self.key(press),
            LockMessage::KeyUp(key) => {
                if self.down.as_ref() == Some(&key) {
                    self.down = None;
                }
                Task::none()
            }
            LockMessage::PickUser(name) => {
                self.select(&name);
                Task::none()
            }
            LockMessage::PickSession(id) => {
                if self.leave == Leave::No && self.choices.sessions.iter().any(|s| s.id == id) {
                    self.session = id;
                }
                Task::none()
            }
            LockMessage::Arm(target) => self.power(target),
            LockMessage::Suspend => {
                if self.leave == Leave::No {
                    crate::panels::launcher::apps::sh("systemctl suspend || loginctl suspend");
                }
                Task::none()
            }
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
        view::view(self.shown(ctx)).map(Message::View)
    }

    fn stamp(&self, _: &SurfaceKey, ctx: &Ctx) -> Option<u64> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.shown(ctx).hash(&mut h);
        Some(h.finish())
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        self.reduced = common::reduced_motion(ctx);
        match message {
            Message::View(m) => self.view_message(m),
            Message::Link(down) => self.link_message(down),
            Message::Expire(generation) => {
                if generation == self.clear_generation {
                    self.auth.expire();
                }
                Task::none()
            }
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
        Subscription::batch([
            Subscription::run(inbox).map(Message::Link),
            iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick),
            crate::services::watch::<upower::UPower>(ctx).map(Message::Power),
        ])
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
