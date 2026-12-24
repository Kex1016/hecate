//! The contract between the core and a panel (or a service that answers IPC).
//!
//! A panel is plain state with typed messages. The core owns the event loop, the surfaces,
//! the config and the compositor state; a panel gets them through [`Ctx`], says which
//! surfaces it wants ([`Panel::surfaces`]), draws each one ([`Panel::view`]) and answers its
//! IPC targets and shortcuts. [`Erased`] lets the core hold panels of different message types
//! in one list.

use std::any::Any;
use std::collections::BTreeSet;
use std::fmt::Debug;
use std::sync::Arc;

use iced::{Element, Subscription, Task};

use super::surfaces::{Surface, SurfaceKey};
use crate::config::Config;
use crate::ipc::Checked;
use crate::ipc::compositor;

/// What every panel can read.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub config: Arc<Config>,
    pub compositor: compositor::State,
    /// Every output's name, from Wayland (works on any compositor).
    pub outputs: BTreeSet<String>,
    /// The session is locked: the compositor confirmed the shell's ext-session-lock, and a lock
    /// surface covers every output (see [`Panel::session_lock`]).
    pub locked: bool,
    /// The session lock is asked for or held: from the shell's lock request until the unlock,
    /// so a step ahead of [`Ctx::locked`], and while hecate says the session is locked by any
    /// locker (`compositor.session_locked`: another locker, or a lock whose owner died). What
    /// must not show through the lock screen hides on this.
    pub locking: bool,
}

impl Ctx {
    pub fn new(config: Arc<Config>) -> Ctx {
        Ctx {
            config,
            compositor: compositor::State::default(),
            outputs: BTreeSet::new(),
            locked: false,
            locking: false,
        }
    }
}

/// Things that happen to every panel.
#[derive(Debug, Clone)]
pub enum Event {
    /// The config changed on disk (`Ctx::config` is already the new one).
    Config,
    /// The panel was switched on or off (see [`super::panels`]). Off is the last thing a
    /// panel hears until it is switched on again; its surfaces close after.
    Enabled(bool),
    /// A compositor event (`Ctx::compositor` already has it folded in).
    Compositor(Arc<hecate_ipc::Event>),
    /// Outputs came or went (`Ctx::outputs`).
    Outputs,
}

/// What happened to the session lock a panel asked for ([`Panel::session_lock`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockEvent {
    /// The compositor confirmed it: every output shows a lock surface now.
    Locked,
    /// The compositor refused it (another client holds the lock, or there is no
    /// ext-session-lock). Ask again by wanting it again after not wanting it.
    Denied,
    /// The compositor ended the lock on its own.
    Finished,
}

/// What a panel does with an IPC call.
pub enum Answer<M> {
    /// Not this panel's target or function.
    Pass,
    /// Done: the return value (`None` for void) and any work to run.
    Done(Result<Option<String>, String>, Task<M>),
    /// The return value comes later: the caller waits for it, the shell doesn't. For a caller
    /// that wants to hear of a change without asking again and again.
    Later(futures::future::BoxFuture<'static, Result<Option<String>, String>>),
}

impl<M> Answer<M> {
    pub fn ok(task: Task<M>) -> Answer<M> {
        Answer::Done(Ok(None), task)
    }

    pub fn value(v: impl ToString) -> Answer<M> {
        Answer::Done(Ok(Some(v.to_string())), Task::none())
    }
}

pub trait Panel: 'static {
    type Message: Clone + Debug + Send + 'static;

    /// The panel's name (see [`super::panels::PANELS`]).
    fn name(&self) -> &'static str;

    /// Which surfaces it wants now. Called after every update.
    fn surfaces(&self, _ctx: &Ctx) -> Vec<Surface> {
        Vec::new()
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Self::Message>;

    fn update(&mut self, message: Self::Message, ctx: &Ctx) -> Task<Self::Message>;

    /// A fingerprint of what [`Panel::view`] draws on `surface` now, read after every message
    /// the panel handles: the core redraws the surface only when it changed. Hash everything
    /// the view shows, from `ctx` too (a clock that draws minutes hashes the minute, not the
    /// second). `None`, the default, redraws the panel's surfaces after each of its messages.
    /// Another panel's messages never redraw this one's surfaces.
    fn stamp(&self, _surface: &SurfaceKey, _ctx: &Ctx) -> Option<u64> {
        None
    }

    fn event(&mut self, _event: &Event, _ctx: &Ctx) -> Task<Self::Message> {
        Task::none()
    }

    /// Whether it wants the session locked (ext-session-lock). While one does, the core locks
    /// the session and gives this panel a lock surface on every output, outputs plugged in
    /// later included, drawn by [`Panel::view`] with the key `lock`. The session unlocks only
    /// when the panel stops wanting it; switching the panel off doesn't unlock (the core keeps
    /// it on until it lets go).
    fn session_lock(&self) -> bool {
        false
    }

    /// The compositor's answer to [`Panel::session_lock`].
    fn lock_event(&mut self, _event: LockEvent, _ctx: &Ctx) -> Task<Self::Message> {
        Task::none()
    }

    /// Everything it listens to but the keyboard. Keyboard listeners go in [`Panel::keys`].
    fn subscription(&self, _ctx: &Ctx) -> Subscription<Self::Message> {
        Subscription::none()
    }

    /// Its keyboard listeners: `iced::event::listen_with` and `haiiro_iced::focus::listen`.
    /// They are kept apart from [`Panel::subscription`] because iced hands every window's keys
    /// to every listener, the lock surfaces' too. The core feeds them only the events of the
    /// panel's own windows (its surfaces, its popups, and the lock surfaces while it holds the
    /// lock), so a key typed into another panel never reaches it (R5 #1), and subscribes to them
    /// only while the panel may hear the keyboard. While the session is locked (from the request
    /// until the unlock), that is the lock's owner alone, so nothing typed on the lock screen
    /// reaches another panel (R4 #3, #5). Never listen to the keyboard in `subscription`.
    fn keys(&self, _ctx: &Ctx) -> Subscription<Self::Message> {
        Subscription::none()
    }

    /// The old IPC targets it answers, from [`crate::ipc::targets::TARGETS`].
    fn targets(&self) -> &'static [&'static str] {
        &[]
    }

    /// A call to one of its targets, already checked against the target's signature.
    fn ipc(&mut self, _call: &Checked, _ctx: &Ctx) -> Answer<Self::Message> {
        Answer::Pass
    }

    /// The `shortcut` target's names it answers (what the binds call, e.g. `barToggle`).
    fn shortcuts(&self) -> &'static [&'static str] {
        &[]
    }

    /// `shortcut press|release|trigger <name>` (trigger is a press then a release).
    fn shortcut(&mut self, _name: &str, _pressed: bool, _ctx: &Ctx) -> Task<Self::Message> {
        Task::none()
    }

    /// The kinds of portal question it draws (`portal ask`, see [`super::portal`]).
    fn portal_kinds(&self) -> &'static [&'static str] {
        &[]
    }

    /// A portal question to show now: its JSON (with `id` and `kind`). Answer it later with
    /// [`super::portal::answer`]. The core hands a panel one question at a time, never while
    /// the session is locked.
    fn portal_ask(&mut self, _id: &str, _question: &serde_json::Value, _ctx: &Ctx) -> Task<Self::Message> {
        Task::none()
    }

    /// The asker changed the question it holds (`portal update`): `changes` are the fields
    /// that changed.
    fn portal_update(&mut self, _id: &str, _changes: &serde_json::Value, _ctx: &Ctx) -> Task<Self::Message> {
        Task::none()
    }

    /// The question it holds is over without the person (the asker closed it, or left): drop
    /// the dialog, don't answer.
    fn portal_close(&mut self, _id: &str, _ctx: &Ctx) -> Task<Self::Message> {
        Task::none()
    }
}

/// A panel message with its type erased, so every panel shares the app's message type.
pub struct AnyMessage(Box<dyn DynMessage>);

trait DynMessage: Send {
    fn clone_box(&self) -> Box<dyn DynMessage>;
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
    fn debug(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result;
}

impl<T: Clone + Debug + Send + 'static> DynMessage for T {
    fn clone_box(&self) -> Box<dyn DynMessage> {
        Box::new(self.clone())
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }

    fn debug(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Debug::fmt(self, f)
    }
}

impl AnyMessage {
    pub fn new<T: Clone + Debug + Send + 'static>(m: T) -> AnyMessage {
        AnyMessage(Box::new(m))
    }

    fn downcast<T: 'static>(self) -> Option<T> {
        self.0.into_any().downcast::<T>().ok().map(|b| *b)
    }
}

impl Clone for AnyMessage {
    fn clone(&self) -> Self {
        AnyMessage(self.0.clone_box())
    }
}

impl Debug for AnyMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.debug(f)
    }
}

/// A panel as the core holds it.
pub trait Erased {
    fn name(&self) -> &'static str;
    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface>;
    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, AnyMessage>;
    fn update(&mut self, message: AnyMessage, ctx: &Ctx) -> Task<AnyMessage>;
    fn stamp(&self, surface: &SurfaceKey, ctx: &Ctx) -> Option<u64>;
    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<AnyMessage>;
    fn session_lock(&self) -> bool;
    fn lock_event(&mut self, event: LockEvent, ctx: &Ctx) -> Task<AnyMessage>;
    fn subscription(&self, ctx: &Ctx) -> Subscription<AnyMessage>;
    fn keys(&self, ctx: &Ctx) -> Subscription<AnyMessage>;
    fn targets(&self) -> &'static [&'static str];
    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<AnyMessage>;
    fn shortcuts(&self) -> &'static [&'static str];
    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<AnyMessage>;
    fn portal_kinds(&self) -> &'static [&'static str];
    fn portal_ask(&mut self, id: &str, question: &serde_json::Value, ctx: &Ctx) -> Task<AnyMessage>;
    fn portal_update(&mut self, id: &str, changes: &serde_json::Value, ctx: &Ctx) -> Task<AnyMessage>;
    fn portal_close(&mut self, id: &str, ctx: &Ctx) -> Task<AnyMessage>;
}

impl<P: Panel> Erased for P {
    fn name(&self) -> &'static str {
        Panel::name(self)
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        Panel::surfaces(self, ctx)
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, AnyMessage> {
        Panel::view(self, surface, ctx).map(AnyMessage::new)
    }

    fn update(&mut self, message: AnyMessage, ctx: &Ctx) -> Task<AnyMessage> {
        match message.downcast::<P::Message>() {
            Some(m) => crate::panels::common::as_panel(Panel::name(self), || Panel::update(self, m, ctx))
                .map(AnyMessage::new),
            None => {
                tracing::error!("{}: a message of another panel's type", Panel::name(self));
                Task::none()
            }
        }
    }

    fn stamp(&self, surface: &SurfaceKey, ctx: &Ctx) -> Option<u64> {
        Panel::stamp(self, surface, ctx)
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<AnyMessage> {
        crate::panels::common::as_panel(Panel::name(self), || Panel::event(self, event, ctx))
            .map(AnyMessage::new)
    }

    fn session_lock(&self) -> bool {
        Panel::session_lock(self)
    }

    fn lock_event(&mut self, event: LockEvent, ctx: &Ctx) -> Task<AnyMessage> {
        crate::panels::common::as_panel(Panel::name(self), || Panel::lock_event(self, event, ctx))
            .map(AnyMessage::new)
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<AnyMessage> {
        Panel::subscription(self, ctx).map(AnyMessage::new)
    }

    fn keys(&self, ctx: &Ctx) -> Subscription<AnyMessage> {
        Panel::keys(self, ctx).map(AnyMessage::new)
    }

    fn targets(&self) -> &'static [&'static str] {
        Panel::targets(self)
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<AnyMessage> {
        match crate::panels::common::as_panel(Panel::name(self), || Panel::ipc(self, call, ctx)) {
            Answer::Pass => Answer::Pass,
            Answer::Done(r, task) => Answer::Done(r, task.map(AnyMessage::new)),
            Answer::Later(answer) => Answer::Later(answer),
        }
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        Panel::shortcuts(self)
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<AnyMessage> {
        crate::panels::common::as_panel(Panel::name(self), || Panel::shortcut(self, name, pressed, ctx))
            .map(AnyMessage::new)
    }

    fn portal_kinds(&self) -> &'static [&'static str] {
        Panel::portal_kinds(self)
    }

    fn portal_ask(&mut self, id: &str, question: &serde_json::Value, ctx: &Ctx) -> Task<AnyMessage> {
        crate::panels::common::as_panel(Panel::name(self), || Panel::portal_ask(self, id, question, ctx))
            .map(AnyMessage::new)
    }

    fn portal_update(&mut self, id: &str, changes: &serde_json::Value, ctx: &Ctx) -> Task<AnyMessage> {
        crate::panels::common::as_panel(Panel::name(self), || Panel::portal_update(self, id, changes, ctx))
            .map(AnyMessage::new)
    }

    fn portal_close(&mut self, id: &str, ctx: &Ctx) -> Task<AnyMessage> {
        crate::panels::common::as_panel(Panel::name(self), || Panel::portal_close(self, id, ctx))
            .map(AnyMessage::new)
    }
}
