//! `idle`: what happens after the idle times in `hyprland.idle` (seconds, 0 = never), the QML
//! shell's `HecateIdle`, and the idle rules of plan part 3. The idle service
//! ([`crate::services::idle`]) says when each time has passed (inhibitors and holds hold them
//! off); this panel acts on the moment one passes:
//! - `lock`: lock the screen;
//! - `screenOff`, and `lockedScreenOff` while locked: `hecate msg action power_off_outputs`
//!   (any input, a pad's included, turns them back on);
//! - `suspend`: through [`sleep::suspend`], which locks first and waits for the lock unless
//!   the machine may sleep unlocked ([`sleep::lock_before_sleep`]).
//!
//! It also feeds the service what only the shell sees: the session lock and running captures
//! (hecate's IPC events), and a game holding a pad (the gamepad service's owner check). Game
//! Mode is the quick panel's.
//!
//! Locking goes through `lock activate` as `hecate-shell msg` sends it.

use std::sync::Arc;

use haiiro_iced::iced;
use iced::{Element, Subscription, Task};

use super::sleep;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::services::gamepad::{self, Gamepad, Owner};
use crate::services::idle::{self, Idle, Idled, Source, State};

#[derive(Debug, Clone)]
pub enum Message {
    State(Arc<State>),
    Gamepad(Arc<gamepad::State>),
}

/// What to do when the idle flags move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Actions {
    pub lock: bool,
    pub screen_off: bool,
    pub suspend: bool,
}

/// The rising edges between two idle states. Suspending locks first when `lock_first`
/// ([`sleep::lock_before_sleep`]); the screens go off for `screenOff`, and for
/// `lockedScreenOff` while locked.
pub fn actions(before: Idled, now: Idled, lock_first: bool) -> Actions {
    let rose = |b: bool, n: bool| n && !b;
    let suspend = rose(before.suspend, now.suspend);
    Actions {
        lock: rose(before.lock, now.lock) || (suspend && lock_first),
        screen_off: rose(before.screen_off, now.screen_off)
            || rose(before.locked_screen_off, now.locked_screen_off),
        suspend,
    }
}

/// Whether captures hold the screen on: any frame session (cursor-only sessions ride along
/// with one) of a client other than this shell (its own previews and screenshots don't).
///
/// `others` are left out too: Memento's replay buffer (`recorder::replay_pid`), which is armed
/// for hours and would otherwise keep the screen from ever locking. A recording is not left out.
pub fn capturing(sessions: &[hecate_ipc::CaptureSession], own_pid: i32, others: &[i32]) -> bool {
    sessions.iter().any(|s| {
        !s.cursor && s.client.pid != Some(own_pid) && !s.client.pid.is_some_and(|p| others.contains(&p))
    })
}

#[derive(Default)]
pub struct IdlePanel {
    idled: Idled,
}

impl IdlePanel {
    fn run(actions: Actions, lock_first: bool) {
        if actions.suspend {
            tracing::info!("idle: suspending");
            // Locks first (and waits for it) when it must.
            sleep::suspend(sleep::Verb::Suspend, lock_first);
        } else if actions.lock {
            tracing::info!("idle: locking");
            crate::services::hub::runtime().spawn_blocking(|| {
                crate::ipc::client::msg(crate::ipc::Call::new("lock", "activate", &[]));
            });
        }
        if actions.screen_off {
            tracing::info!("idle: screens off");
            crate::panels::launcher::apps::sh("hecate msg action power_off_outputs");
        }
    }
}

impl Panel for IdlePanel {
    type Message = Message;

    fn name(&self) -> &'static str {
        "idle"
    }

    fn view<'a>(&'a self, _: &SurfaceKey, _: &'a Ctx) -> Element<'a, Message> {
        iced::widget::Space::new().into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::State(state) => {
                let lock_first = sleep::lock_before_sleep(&ctx.config);
                let todo = actions(self.idled, state.idled, lock_first);
                self.idled = state.idled;
                Self::run(todo, lock_first);
            }
            Message::Gamepad(pad) => {
                idle::hold(Source::PadGame, matches!(pad.owner, Owner::Game { .. }));
            }
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(true) => idle::set_locked(ctx.compositor.session_locked),
            Event::Enabled(false) => {
                self.idled = Idled::default();
                idle::hold(Source::Capture, false);
                idle::hold(Source::PadGame, false);
            }
            Event::Compositor(e) => {
                crate::services::login::buttons::event(e);
                match &**e {
                    hecate_ipc::Event::LockChanged { .. } => {
                        idle::set_locked(ctx.compositor.session_locked);
                    }
                    hecate_ipc::Event::CaptureSessionsChanged { sessions } => {
                        let replay: Vec<i32> = crate::services::recorder::replay_pid().into_iter().collect();
                        idle::hold(
                            Source::Capture,
                            capturing(sessions, std::process::id() as i32, &replay),
                        );
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        Subscription::batch([
            crate::services::watch::<Idle>(ctx).map(Message::State),
            crate::services::watch::<Gamepad>(ctx).map(Message::Gamepad),
        ])
    }
}
