//! `restart`: "the update is installed, restart now?", over whatever is on screen. An updater that
//! only installs for the next start opens it when it is done (`hecate-shell msg restart ask`);
//! `hecate-steam` does after an update from Steam's own settings.
//!
//! It is answered with the keyboard, the mouse or a pad. Steam reads the pads itself, so the
//! dialog takes them ([`evdev::grab`], as the shell menu over a game does) once nothing is down on
//! them, and only then listens to them. The grab doesn't cover a pad that Steam reads through its
//! hidraw node. It keeps them while it is up; the reader still gives them back by itself should the
//! shell stop. On the pad a restart takes a held A; B is later.
//!
//! A yes waits until the question has been on screen for a moment ([`Arm`]), its end was shown
//! ([`common::asking`]) and nothing was typed for a second: it can come up while somebody writes, and
//! the Enter of their line is no answer. Apps that keep the session (Crossroads) are listed and asked about once
//! more. Behind the lock nothing is drawn, the pads are the lock's, and the question comes back
//! with the unlock. "Later" loses nothing: the update starts with the next restart anyway.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use haiiro_iced::iced;
use haiiro_iced::{Frame, Ink, InkButton, Pixelate};
use iced::keyboard::{self, Key, Modifiers, key::Named, key::Physical};
use iced::widget::{Column, Space, container, row, stack};
use iced::{Element, Length, Subscription, Task, event};

use crate::core::arm::Arm;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::gamepad::menu::{self, HOLD_A, button::Button, evdev};
#[cfg(not(test))]
use crate::panels::session;
use crate::panels::session::{blockers, blockers::Blocker};
use haiiro_iced::tokens::BAR_HEIGHT;

/// The question's words, which scroll at larger text.
const MIDDLE: &str = "restart-middle";
/// How often the grab's deadline is pushed on.
const RENEW: Duration = Duration::from_secs(1);
/// No key answers until none has been pressed for this long.
const QUIET: Duration = Duration::from_secs(1);
/// The most one tick adds to a held A: after a stall the release may still be waiting to be heard.
/// Where every frame is slow the hold takes longer, but it gets there.
const STEP: Duration = Duration::from_millis(50);
/// A pad with something down for longer than this (a stick that drifts) is taken all the same, or
/// it could never answer.
const STUCK: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub enum Message {
    Pad(evdev::Input),
    Tick,
    /// A key went down: key, modifiers, captured, physical key, repeat.
    Key(Key, Modifiers, bool, Physical, bool),
    KeyUp(Physical),
    /// The buttons of question `asked`.
    Yes(u64),
    Later(u64),
    /// Question `asked` is on screen.
    Drawn(u64),
    /// The end of the words is on screen, or left it.
    Seen(bool),
    /// What keeps the session, for question `asked`.
    Queried(u64, Kept),
    Closed,
}

/// What [`keeping`] found.
#[derive(Debug, Clone, Default)]
pub struct Kept {
    blocking: Vec<Blocker>,
    /// Crossroads is there and didn't answer, so nobody knows about the apps.
    unknown: bool,
}

#[derive(Default)]
pub struct Restart {
    pub open: bool,
    mapped: bool,
    /// Counts the questions, so an answer to one never answers the next.
    pub asked: u64,
    arm: Arm,
    seen: bool,
    /// The apps are being asked.
    querying: bool,
    /// They were, so they are owed `EndSession` or `CancelEnd`.
    queried: bool,
    /// What keeps the session: the question is then whether to restart anyway.
    pub blocking: Vec<Blocker>,
    /// The apps couldn't be asked: the same question then.
    unknown: bool,
    /// How long A has been held, counted by the ticks, and the last of them.
    hold: Option<(Duration, Instant)>,
    /// Somebody types: no key answers before this.
    quiet: Option<Instant>,
    /// Since when it is on screen.
    drawn: Option<Instant>,
    /// The hints are the pad's.
    pad: bool,
    /// The pads are taken, and when that was last renewed.
    grabbed: Option<Instant>,
    /// Restarts done, for the tests.
    #[cfg(test)]
    pub restarts: usize,
}

impl Restart {
    /// The dialog is there to be answered (not under the lock).
    fn up(&self, ctx: &Ctx) -> bool {
        self.open && !ctx.locking && !ctx.compositor.session_locked
    }

    /// Something speaks against a restart, or might.
    fn warns(&self) -> bool {
        self.unknown || !self.blocking.is_empty()
    }

    /// A fresh question: nothing answers it until it has been read.
    fn question(&mut self) {
        self.asked += 1;
        self.seen = false;
        self.hold = None;
        self.arm.start();
        self.drawn = None;
    }

    fn ask(&mut self) {
        if self.open {
            return;
        }
        self.open = true;
        self.mapped = true;
        self.blocking.clear();
        self.unknown = false;
        self.pad = !evdev::nodes().is_empty();
        self.question();
    }

    fn close(&mut self) {
        self.open = false;
        self.hold = None;
        self.querying = false;
        if std::mem::take(&mut self.queried) {
            blockers::cancel_end();
        }
    }

    fn yes(&mut self, ctx: &Ctx) -> Task<Message> {
        self.hold = None;
        if !self.open || self.querying {
            return Task::none();
        }
        // what wasn't shown is not said yes to: the words scroll on instead
        if !self.seen {
            return common::more(MIDDLE);
        }
        if !self.warns() && !self.queried {
            self.querying = true;
            let asked = self.asked;
            return Task::perform(keeping(), move |kept| Message::Queried(asked, kept));
        }
        self.go(ctx);
        Task::none()
    }

    fn go(&mut self, ctx: &Ctx) {
        if std::mem::take(&mut self.queried) {
            blockers::end_session();
        }
        self.close();
        #[cfg(test)]
        {
            let _ = ctx;
            self.restarts += 1;
        }
        #[cfg(not(test))]
        session::run(session::Choice::Reboot, ctx);
    }

    fn pad(&mut self, input: evdev::Input, ctx: &Ctx) -> Task<Message> {
        let ev = match input {
            evdev::Input::Event(ev) => ev,
            // unplugged with A down
            evdev::Input::Pads(pads) => {
                self.hold = None;
                self.pad = !pads.is_empty();
                return Task::none();
            }
            evdev::Input::Grabbed(false) => {
                self.grabbed = None;
                return Task::none();
            }
            _ => return Task::none(),
        };
        self.pad = true;
        match (ev.button, ev.pressed) {
            (Button::A, false) => self.hold = None,
            // Both wait: until the question is up a press was meant for Steam.
            (_, true) if !self.arm.ready() || self.grabbed.is_none() => {}
            (Button::A, true) if !self.seen => return self.yes(ctx),
            (Button::A, true) => self.hold = Some((Duration::ZERO, Instant::now())),
            (Button::B, true) => self.close(),
            (_, true) => self.hold = None,
            _ => {}
        }
        Task::none()
    }

    fn tick(&mut self, now: Instant, ctx: &Ctx) -> Task<Message> {
        if let Some((held, last)) = &mut self.hold {
            let since = now.saturating_duration_since(*last);
            *last = now;
            *held += since.min(STEP);
            if *held >= HOLD_A {
                return self.yes(ctx);
            }
        }
        Task::none()
    }

    fn key(&mut self, key: Key, mods: Modifiers, captured: bool, armed: bool, ctx: &Ctx) -> Task<Message> {
        self.pad = false;
        let armed = armed && self.quiet();
        match key.as_ref() {
            // Typing on must not lose the question either. An Escape too early isn't typing.
            Key::Named(Named::Escape) if armed => self.close(),
            Key::Named(Named::Escape) => {}
            // a focused button takes its own Enter, and Tab goes to it
            _ if captured => {}
            Key::Named(Named::Tab | Named::Shift) => {}
            Key::Character("n") if armed && mods.is_empty() => self.close(),
            Key::Character("y") if armed && mods.is_empty() => return self.yes(ctx),
            Key::Named(Named::Enter) if armed => return self.yes(ctx),
            _ => self.quiet = Some(Instant::now() + QUIET),
        }
        Task::none()
    }

    /// Nobody has typed for a while.
    fn quiet(&self) -> bool {
        self.quiet.is_none_or(|t| Instant::now() >= t)
    }

    /// After everything: who has the pads, and what the lock does to the question.
    fn sync(&mut self, now: Instant, ctx: &Ctx) {
        let up = self.up(ctx);
        if self.open && !up {
            self.arm.start();
            self.hold = None;
        }
        if !self.open && ctx.locking {
            // no window left to pixelate out
            self.mapped = false;
        }
        crate::services::gamepad::block("restart", up);
        let asking = up && ctx.config.gamepad.enable;
        let was = menu::ASKING.swap(asking, Ordering::Relaxed);
        if !asking {
            if was {
                evdev::grab(None);
            }
            self.grabbed = None;
        } else if match self.grabbed {
            Some(t) => now >= t + RENEW,
            // Steam sees the release of what it saw pressed
            None => !evdev::any_down() || self.drawn.is_some_and(|t| now >= t + STUCK),
        } {
            self.grabbed = Some(now);
            evdev::grab(Some(now + evdev::GRAB_FOR));
        }
    }

    fn hints(&self) -> Vec<(String, String)> {
        let hint = |k: &str, does: &str| (k.to_owned(), does.to_owned());
        if !self.pad {
            return vec![hint("y", "restart"), hint("n", "later")];
        }
        let label = |b| {
            evdev::nodes().first().map_or_else(
                || format!("{b:?}"),
                |n| evdev::map_of(n).glyphs.label(b).to_owned(),
            )
        };
        let progress = self
            .hold
            .map_or(0., |(held, _)| held.as_secs_f32() / HOLD_A.as_secs_f32());
        vec![
            (
                label(Button::A),
                format!("hold to restart {}", menu::ring(progress)),
            ),
            (label(Button::B), "later".into()),
        ]
    }
}

/// What keeps the session, and a game in Steam that was started since the question came up.
async fn keeping() -> Kept {
    let said = blockers::ask_end_if_running(blockers::LOGOUT).await;
    let unknown = said.is_none();
    let mut blocking = said.unwrap_or_default();
    let game = crate::services::hub::runtime()
        .spawn_blocking(|| game_runs(std::path::Path::new("/proc")))
        .await;
    if game.unwrap_or(false) {
        blocking.push(Blocker {
            app_id: "Steam".into(),
            flags: blockers::LOGOUT,
            reason: "a game is running, what it hasn't saved is lost".into(),
        });
    }
    Kept { blocking, unknown }
}

/// Steam runs each game under `reaper SteamLaunch AppId=<n>`.
fn game_runs(proc: &std::path::Path) -> bool {
    std::fs::read_dir(proc).into_iter().flatten().flatten().any(|e| {
        let line = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
        let mut args = line.split(|b| *b == 0);
        args.next().is_some_and(|a| a.ends_with(b"reaper"))
            && args.next() == Some(b"SteamLaunch".as_slice())
            && args.next().is_some_and(|a| a.starts_with(b"AppId="))
    })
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

impl Panel for Restart {
    type Message = Message;

    fn name(&self) -> &'static str {
        "restart"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        if !self.mapped || ctx.locking {
            return vec![];
        }
        let keyboard = if self.open {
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
        stack([
            common::veil(true, None),
            container(
                Pixelate::new(
                    common::drawn(dialog(self), self.asked, Message::Drawn(self.asked)),
                    self.open,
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
        let now = Instant::now();
        let task = match message {
            Message::KeyUp(physical) => {
                self.arm.release(&physical);
                Task::none()
            }
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
                Task::none()
            }
            Message::Queried(asked, kept) => {
                if asked != self.asked || !self.querying || !self.up(ctx) {
                    // closed, or locked, while the apps were asked
                    self.querying = false;
                    blockers::cancel_end();
                    Task::none()
                } else {
                    self.querying = false;
                    self.queried = true;
                    self.blocking = kept.blocking;
                    self.unknown = kept.unknown;
                    self.blocking.retain(|b| b.flags & blockers::LOGOUT != 0);
                    if !self.warns() {
                        self.go(ctx);
                    } else {
                        self.question();
                    }
                    Task::none()
                }
            }
            // every key goes through the arm, so keys held from before are known
            Message::Key(key, mods, captured, physical, repeat) => {
                let armed = self.arm.press(&physical, repeat);
                if self.up(ctx) {
                    self.key(key, mods, captured, armed, ctx)
                } else {
                    Task::none()
                }
            }
            _ if !self.up(ctx) => Task::none(),
            Message::Pad(input) => self.pad(input, ctx),
            Message::Tick => self.tick(now, ctx),
            Message::Yes(asked) if asked == self.asked && self.arm.may_click() && self.quiet() => {
                self.yes(ctx)
            }
            Message::Later(asked) if asked == self.asked => {
                self.close();
                Task::none()
            }
            Message::Yes(_) | Message::Later(_) => Task::none(),
            Message::Drawn(asked) => {
                // said once for each window it comes up in, so it was not in sight before
                if asked == self.asked {
                    self.arm.start();
                    self.arm.drawn();
                    self.quiet = Some(now + QUIET);
                    self.drawn = Some(now);
                }
                Task::none()
            }
            Message::Seen(seen) => {
                self.seen = seen;
                Task::none()
            }
        };
        self.sync(now, ctx);
        task
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.close();
            self.mapped = false;
        }
        self.sync(Instant::now(), ctx);
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if !self.open {
            return Subscription::none();
        }
        // also under the lock, so it gets its pads at once
        let every = Duration::from_millis(if self.hold.is_some() { 20 } else { 100 });
        let tick = iced::time::every(every).map(|_| Message::Tick);
        if self.up(ctx) && ctx.config.gamepad.enable {
            Subscription::batch([tick, Subscription::run(menu::pads).map(Message::Pad)])
        } else {
            tick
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
        &["restart"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        match call.function() {
            "ask" => self.ask(),
            "close" => self.close(),
            _ => return Answer::Pass,
        }
        self.sync(Instant::now(), ctx);
        Answer::ok(Task::none())
    }
}

const UNKNOWN: &str = "Couldn't ask the apps whether something would be lost.";

fn dialog(r: &Restart) -> Element<'_, Message> {
    let say = |words: String, ink| haiiro_iced::body(words).ink(ink).wrap().width(Length::Fill);
    let mut body = Column::new().spacing(8.).width(Length::Fill);
    if !r.warns() {
        body = body
            .push(say("The update is installed.".into(), Ink::Rose))
            .push(say(
                "It starts with the next restart. Until then nothing changes.".into(),
                Ink::Subtle,
            ));
    } else {
        for b in &r.blocking {
            body = body.push(say(b.words(false), Ink::Rose));
        }
        if r.unknown {
            body = body.push(say(UNKNOWN.into(), Ink::Rose));
        }
    }
    if evdev::leaking() {
        body = body.push(say("Steam still sees the pad.".into(), Ink::Gold));
    }
    let yes = if !r.warns() {
        "restart now"
    } else {
        "restart anyway"
    };
    let answers = row![
        InkButton::new(yes)
            .gold()
            .disabled(r.querying)
            .on_press(Message::Yes(r.asked)),
        InkButton::new("later").on_press(Message::Later(r.asked)),
        Space::new().width(Length::Fill),
    ]
    .spacing(8.);
    Frame::new()
        .label("restart")
        .gold()
        .width(480.)
        .padding(0.)
        .push(common::asking(
            body,
            answers,
            r.hints(),
            MIDDLE,
            r.asked,
            r.seen,
            Message::Seen,
        ))
        .into()
}

#[cfg(test)]
mod tests;
