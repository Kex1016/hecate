//! `idle`: what happens after the idle times in `hyprland.idle` (seconds, 0 = never), the QML
//! shell's `HecateIdle`. The idle service ([`crate::services::idle`]) says when each time has
//! passed (inhibitors, keep-awake included, hold them off); this panel acts on the moment one
//! passes:
//! - `lock`: lock the screen;
//! - `screenOff`: `hecate msg action power_off_outputs` (any input turns them back on);
//! - `suspend`: lock first unless locking is off (`lock` = 0), then `systemctl suspend`.
//!
//! Locking goes through `lock activate` as `hecate-shell msg` sends it, so it reaches the native
//! lock when `lock` is listed and the QML one otherwise.

use std::sync::Arc;

use haiiro_iced::iced;
use iced::{Element, Subscription, Task};

use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::services::idle::{Idle, Idled, State};

#[derive(Debug, Clone)]
pub enum Message {
    State(Arc<State>),
}

/// What to do when the idle flags move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Actions {
    pub lock: bool,
    pub screen_off: bool,
    pub suspend: bool,
}

/// The rising edges between two idle states, with `HecateIdle`'s rule that suspending locks
/// first when locking is on.
pub fn actions(before: Idled, now: Idled, lock_seconds: u32) -> Actions {
    let suspend = now.suspend && !before.suspend;
    Actions {
        lock: (now.lock && !before.lock) || (suspend && lock_seconds > 0),
        screen_off: now.screen_off && !before.screen_off,
        suspend,
    }
}

#[derive(Default)]
pub struct IdlePanel {
    idled: Idled,
}

impl IdlePanel {
    fn run(actions: Actions) {
        let runtime = crate::services::hub::runtime();
        if actions.lock {
            tracing::info!("idle: locking");
            runtime.spawn_blocking(|| {
                crate::ipc::client::msg(crate::ipc::Call::new("lock", "activate", &[]));
            });
        }
        if actions.screen_off {
            tracing::info!("idle: screens off");
            crate::panels::launcher::apps::sh("hecate msg action power_off_outputs");
        }
        if actions.suspend {
            tracing::info!("idle: suspending");
            crate::panels::launcher::apps::sh("systemctl suspend || loginctl suspend");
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

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        let Message::State(state) = message;
        let todo = actions(self.idled, state.idled, state.times.lock);
        self.idled = state.idled;
        Self::run(todo);
        Task::none()
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.idled = Idled::default();
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        crate::services::watch::<Idle>(ctx).map(Message::State)
    }
}
