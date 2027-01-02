//! `claudeSessions`: the sessions panel (Mod+Shift+/, the `claudeSessionsToggle` shortcut),
//! the permission and done toasts on their own layer, and the gold border on the window of a
//! session that waits for you (`modules/ii/claude/Sessions*.qml`).
//!
//! All three read one source, [`Bridge`], and answer through it. Nothing here answers a request
//! by itself: allow, deny and "always in this repo" leave only from a press the person made,
//! and there is no IPC target or shortcut that answers.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced;
use haiiro_iced::shell::code_block;
use haiiro_iced::text::{cells, seg};
use haiiro_iced::tokens::{BAR_HEIGHT, CH, TOAST_GAP, TOAST_WIDTH};
use haiiro_iced::{
    Frame, Ink, InkButton, Pixelate, Role, Toast, Urgency, caption, deco, hint, level, text, toast_stack,
};
use iced::keyboard::{self, Key, Modifiers, key::Named, key::Physical};
use iced::widget::{Column, Row, Space, column, container, mouse_area, opaque, row, stack};
use iced::{Alignment, Element, Length, Subscription, Task, event};

use super::format;
use super::tint::{self, Target, Tint};
use super::toasts::{self, Kind, Toasts};
use crate::core::arm::Arm;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::ipc::{Checked, compositor};
use crate::panels::common;
use crate::services::claude::bridge::{self, Bridge, Request, Session};
use crate::services::claude::usage::{self, Usage};
use crate::services::notifications::Notifications;
use crate::services::{self, Handle};

/// The panel sits 60px from the left and 30px under the bar.
const LEFT: f32 = 60.;
const TOP: f32 = 30.;
const WIDTH: f32 = 620.;
/// Between the parts of the window, the cards among them.
const CARD_GAP: f32 = 12.;
/// How tall the Claude toast stack is now, for the failed-command toast to sit under.
pub static TOASTS_HEIGHT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Room around each toast for the pixelate margin.
const PAD: f32 = 12.;

/// Where an answer's button was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Panel,
    Toast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Always,
    Deny,
}

#[derive(Debug, Clone)]
pub enum Message {
    Bridge(Arc<bridge::State>),
    Usage(Arc<usage::State>),
    /// A key went down: key, modifiers, captured, physical key, repeat.
    Key(Key, Modifiers, bool, Physical, bool),
    /// A key went up.
    KeyUp(Physical),
    Select(String),
    /// A press on a button: the session, the request on screen when it happened, the answer.
    Answer(String, String, Decision, Place),
    Go(String),
    Diff(String),
    Dismiss(String),
    Close,
    Closed,
    Tick,
    Renew,
    /// The panel drew this question.
    Drawn(u64),
    /// A toast was first drawn where it is now.
    ToastDrawn(String, u64),
    /// A toast's look button: the terminal, else the panel.
    Look(String),
    ToastDismiss(String),
    ToastClosed(String),
    Done,
}

#[derive(Default)]
pub struct ClaudeSessions {
    open: bool,
    /// Mapped from the open until the close frames have played.
    mapped: bool,
    bridge: Arc<bridge::State>,
    usage: Arc<usage::State>,
    usage_handle: Option<Handle<Usage>>,
    selected: String,
    /// Nothing in the panel answers until what it asks has been on screen for a moment, and a
    /// held letter answers one request, not the next one too.
    arm: Arm,
    /// Counts the questions the panel asked.
    asked: u64,
    /// The request the letters answer and the requests on the cards, to notice a change: a card
    /// that comes or goes moves the buttons of the others.
    shown: (String, Vec<String>),
    /// The same wait for each toast on screen, top to bottom.
    waits: Vec<Wait>,
    now_ms: i64,
    tick: usize,
    toasts: Toasts,
    tint: Tint,
    looks_seen: u64,
    /// Answers given, for the tests.
    #[cfg(test)]
    sent: Vec<bridge::Command>,
}

/// A toast's own wait. It starts again when something above the toast comes or goes, since that
/// moves its buttons.
#[derive(Default)]
struct Wait {
    key: String,
    asked: u64,
    arm: Arm,
}

/// A session with the request it waits on.
#[derive(Debug, Clone, Copy)]
struct Card<'a> {
    session: &'a Session,
    request: Option<&'a Request>,
}

impl ClaudeSessions {
    /// Ended sessions stay only while they have a result to show.
    fn cards(&self) -> Vec<Card<'_>> {
        let live = self
            .bridge
            .sessions
            .iter()
            .filter(|s| !s.ended || s.state == "done");
        format::order(live)
            .into_iter()
            .map(|session| Card {
                session,
                request: format::request_of(session, &self.bridge.requests),
            })
            .collect()
    }

    fn selected_card(&self) -> Option<Card<'_>> {
        let cards = self.cards();
        cards
            .iter()
            .find(|c| c.session.id == self.selected)
            .copied()
            .or_else(|| cards.first().copied())
    }

    fn set_open(&mut self, open: bool) -> Task<Message> {
        if open == self.open {
            return Task::none();
        }
        self.open = open;
        if open {
            self.mapped = true;
            self.now_ms = super::now_ms();
            self.usage_handle = Some(Handle::get());
            // a request that was there long before the panel is new to whoever is typing now
            self.refresh_arm();
            self.ask_again();
        }
        Task::none()
    }

    /// The wait before an answer starts over, once the panel has drawn again.
    fn ask_again(&mut self) {
        self.arm.start();
        self.asked += 1;
    }

    /// Nothing answers before the requests on screen have stood still for a moment.
    fn refresh_arm(&mut self) {
        let id = |c: Card<'_>| c.request.map(|r| r.id.clone());
        let now = (
            self.selected_card().and_then(id).unwrap_or_default(),
            self.cards().into_iter().filter_map(id).collect(),
        );
        if now != self.shown {
            self.shown = now;
            self.ask_again();
        }
    }

    /// Starts the wait of each toast that is new or has moved. Under a fullscreen window there
    /// are none, so they all wait again when it goes.
    fn settle_toasts(&mut self, ctx: &Ctx) {
        let keys: Vec<String> = if hidden(ctx) {
            vec![]
        } else {
            self.toasts.visible().iter().map(|e| e.key.clone()).collect()
        };
        let same = self
            .waits
            .iter()
            .zip(&keys)
            .take_while(|(w, k)| w.key == **k)
            .count();
        let mut old: HashMap<String, Wait> = self.waits.drain(same..).map(|w| (w.key.clone(), w)).collect();
        for key in keys.into_iter().skip(same) {
            let mut w = old.remove(&key).unwrap_or_default();
            w.key = key;
            w.asked += 1;
            w.arm.start();
            self.waits.push(w);
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let cards = self.cards();
        if cards.is_empty() {
            return;
        }
        let at = cards
            .iter()
            .position(|c| {
                c.session.id
                    == self
                        .selected_card()
                        .map(|s| s.session.id.clone())
                        .unwrap_or_default()
            })
            .unwrap_or(0) as isize;
        let n = cards.len() as isize;
        self.selected = cards[((at + delta).rem_euclid(n)) as usize].session.id.clone();
        self.refresh_arm();
    }

    /// The compositor window of a session's terminal, when the hook knew its id (or its
    /// process has exactly one window) and it is still the same program.
    fn window_for<'a>(&self, session: &Session, ctx: &'a Ctx) -> Option<&'a hecate_ipc::Window> {
        let pid = session.terminal.pid;
        let by_pid = if pid > 0 {
            let own: Vec<_> = ctx
                .compositor
                .windows
                .iter()
                .filter(|w| w.pid == Some(pid as i32))
                .collect();
            (own.len() == 1).then(|| own[0])
        } else {
            None
        };
        let by_id = session
            .terminal
            .window_id
            .parse::<u64>()
            .ok()
            .filter(|i| *i != 0)
            .and_then(|id| ctx.compositor.windows.iter().find(|w| w.id == id));
        let name = session.terminal.name.to_lowercase();
        by_pid
            .or(by_id)
            .filter(|w| name.is_empty() || w.app_id.as_deref().unwrap_or("").to_lowercase().contains(&name))
    }

    /// `kitty · ws 3`.
    fn place_of(&self, session: &Session, ctx: &Ctx) -> String {
        let name = &session.terminal.name;
        match self.window_for(session, ctx) {
            Some(w) => {
                let ws = w
                    .workspace_id
                    .and_then(|id| ctx.compositor.workspaces.iter().find(|x| x.id == id))
                    .map(|x| u64::from(x.idx))
                    .or(w.workspace_id)
                    .unwrap_or(0);
                format!("{name} · ws {ws}")
            }
            None => name.clone(),
        }
    }

    /// Focus the terminal the session runs in. False when nothing is known about it.
    fn go_to_terminal(&mut self, id: &str, ctx: &Ctx) -> Option<Task<Message>> {
        let session = self.bridge.sessions.iter().find(|s| s.id == id)?;
        let target = match self.window_for(session, ctx) {
            Some(w) => Selector::Id(w.id),
            None if session.terminal.pid > 0 => Selector::Pid(session.terminal.pid as i32),
            None => return None,
        };
        self.open = false;
        let focus = send(vec![(serde_json::json!("focus"), target)]);
        Some(focus)
    }

    /// A press answers the request that was on screen when it happened, and only while that
    /// request is still pending for that session: a session that has moved on to another
    /// request, or none, is answered by nothing.
    fn answer(&mut self, session: &str, request: &str, decision: Decision) {
        let Some(r) = self.bridge.requests.iter().find(|r| r.id == request) else {
            return;
        };
        if r.session_id != session {
            return;
        }
        let command = match decision {
            Decision::Allow => bridge::Command::Allow(request.to_owned()),
            Decision::Always if r.can_always => bridge::Command::AllowAlways(request.to_owned()),
            Decision::Always => return,
            Decision::Deny => bridge::Command::Deny {
                id: request.to_owned(),
                message: String::new(),
                stop: false,
            },
        };
        #[cfg(test)]
        self.sent.push(command);
        #[cfg(not(test))]
        Handle::<Bridge>::get().send(command);
    }

    fn silent(&self) -> bool {
        // Do-not-disturb lives in the notification server: known while the native one runs.
        Handle::<Notifications>::is_running() && Handle::<Notifications>::get().state().keeps_quiet()
    }

    fn sync_toasts(&mut self) {
        let now = super::now_ms();
        let silent = self.silent();
        self.toasts
            .sync(&self.bridge.sessions, &self.bridge.requests, silent, now);
    }

    /// Tint the terminals of the sessions that wait.
    fn retint(&mut self, ctx: &Ctx) -> Task<Message> {
        let mut want = BTreeSet::new();
        for s in self.bridge.sessions.iter().filter(|s| s.state == "waiting") {
            if let Some(w) = self.window_for(s, ctx) {
                want.insert(Target::Id(w.id));
            } else if s.terminal.pid > 0 {
                want.insert(Target::Pid(s.terminal.pid as i32));
            }
        }
        let calls = self.tint.apply(want, ctx.compositor.connected);
        send_tint(calls)
    }

    fn on_bridge(&mut self, state: Arc<bridge::State>, ctx: &Ctx) -> Task<Message> {
        let looked = state.looks != self.looks_seen;
        let look = state.look.clone();
        self.looks_seen = state.looks;
        self.bridge = state;
        self.sync_toasts();
        self.refresh_arm();
        let mut tasks = vec![self.retint(ctx)];
        if looked {
            tasks.push(self.look(&look, ctx));
        }
        Task::batch(tasks)
    }

    /// A toast's look button, or the "look" action of a request's notification: the terminal,
    /// else the panel.
    fn look(&mut self, id: &str, ctx: &Ctx) -> Task<Message> {
        match self.go_to_terminal(id, ctx) {
            Some(task) => task,
            None => self.set_open(true),
        }
    }

    fn show_diff(&mut self, id: &str, ctx: &Ctx) {
        let Some(s) = self.bridge.sessions.iter().find(|s| s.id == id) else {
            return;
        };
        if s.cwd.is_empty() {
            return;
        }
        let terminal = ctx.config.apps.terminal.clone();
        super::bash(
            &format!("{terminal} sh -c 'git diff --color=always | less -R'"),
            &[],
            Some(&s.cwd),
        );
        self.open = false;
    }

    /// `may`: the key may answer. One that is pressed too early starts the wait over, so
    /// somebody who is typing as the question comes up doesn't answer it.
    fn key(&mut self, key: Key, mods: Modifiers, captured: bool, may: bool, ctx: &Ctx) -> Task<Message> {
        if !self.arm.ready() {
            self.ask_again();
        }
        if captured || mods.control() || mods.alt() || mods.logo() {
            return Task::none();
        }
        let waiting_card = self.selected_card().filter(|c| c.session.state == "waiting");
        let (sid, rid) = waiting_card
            .map(|c| {
                (
                    c.session.id.clone(),
                    c.request.map(|r| r.id.clone()).unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        let selected = self.selected_card().map(|c| c.session.id.clone());
        let answers = may && !sid.is_empty();
        match key {
            Key::Named(Named::Escape) => {
                self.open = false;
            }
            Key::Named(Named::ArrowUp) => self.move_selection(-1),
            Key::Named(Named::ArrowDown) => self.move_selection(1),
            Key::Named(Named::Enter) => {
                if let Some(id) = selected {
                    return self.go_to_terminal(&id, ctx).unwrap_or_else(Task::none);
                }
            }
            Key::Character(c) if c.as_str().eq_ignore_ascii_case("a") && answers => {
                self.answer(&sid, &rid, Decision::Allow);
            }
            Key::Character(c) if c.as_str().eq_ignore_ascii_case("d") && answers => {
                self.answer(&sid, &rid, Decision::Deny);
            }
            _ => {}
        }
        Task::none()
    }
}

use hecate_ipc::Selector;

fn send(calls: Vec<(serde_json::Value, Selector)>) -> Task<Message> {
    if calls.is_empty() {
        return Task::none();
    }
    Task::perform(
        async move {
            for (action, target) in calls {
                if let Err(e) = compositor::request(hecate_ipc::Request::Action {
                    action,
                    target: Some(target),
                })
                .await
                {
                    tracing::debug!("claude: {e}");
                }
            }
        },
        |_| Message::Done,
    )
}

fn send_tint(calls: Vec<tint::Call>) -> Task<Message> {
    send(
        calls
            .into_iter()
            .map(|c| (c.action, c.target.selector()))
            .collect(),
    )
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

// ---- drawing ----

fn state_word(c: &Card<'_>) -> (String, Ink) {
    let s = c.session;
    let failed = s.state == "done" && !s.error.is_empty();
    if s.state == "waiting" {
        ("waiting for you".into(), Ink::Gold)
    } else if failed {
        ("stopped".into(), Ink::Love)
    } else if s.state == "done" || s.state == "idle" {
        (s.state.clone(), Ink::Muted)
    } else {
        (s.state.clone(), Ink::Pine)
    }
}

/// Lines of a command for a code block.
pub fn code_lines(lines: Vec<String>) -> Vec<Vec<haiiro_iced::text::Seg>> {
    lines.into_iter().map(|l| vec![seg(l, Ink::Text)]).collect()
}

/// A fullscreen window on the focused output hides the toasts.
fn hidden(ctx: &Ctx) -> bool {
    crate::panels::notify::fullscreen_on(&ctx.compositor, ctx.compositor.focused_output.as_deref())
}

/// Cells that fit a command line in a toast and in the panel.
pub const TOAST_CELLS: usize = 50;
const PANEL_CELLS: usize = 76;
/// About how many characters of a command a toast shows.
const TOAST_CHARS: usize = 240;
/// Cells of body text across a toast.
const TOAST_TEXT: usize = 47;

/// The rule an "always" button writes down, drawn whole: it is what the button agrees to.
fn always_rule<'a>(label: &str) -> Element<'a, Message> {
    let words = format::wrap_lines(&format!("always = {label}"), TOAST_TEXT).join("\n");
    caption(words).ink(Ink::Muted).wrap().width(Length::Fill).into()
}

fn session_card<'a>(
    c: Card<'a>,
    selected: bool,
    now: i64,
    tick: usize,
    place: String,
) -> Element<'a, Message> {
    let s = c.session;
    let state = s.state.as_str();
    let waiting = state == "waiting";
    let done = state == "done";
    let idle = state == "idle";
    let failed = done && !s.error.is_empty();
    let repo = format::repo(&s.dir, &s.cwd);
    let (word, word_ink) = state_word(&c);

    let mut head = Row::new().spacing(8).align_y(Alignment::Center);
    if selected {
        head = head.push(text(Role::Body, "»").ink(Ink::Rose));
    }
    let repo_width = (cells(&repo) as f32 * CH).min(300.);
    head = head
        .push(text(Role::Body, repo).ink(Ink::Foam).truncate().width(repo_width))
        .push(text(Role::Body, word).ink(word_ink))
        .push(Space::new().width(Length::Fill));
    let right = if done {
        let since = if s.done_at > 0 {
            s.done_at
        } else if s.updated_at > 0 {
            s.updated_at
        } else {
            now
        };
        format!("{} ago", format::age(since, now))
    } else if state == "working" {
        let since = if s.turn_started_at > 0 {
            s.turn_started_at
        } else if s.started_at > 0 {
            s.started_at
        } else {
            now
        };
        format!(
            "{}{}{}",
            format::span(since, now),
            if place.is_empty() { "" } else { " · " },
            place
        )
    } else {
        place
    };
    head = head.push(caption(right).ink(Ink::Muted));

    let mut body = Column::new().spacing(6).push(head);
    let sid = s.id.clone();
    let rid = c.request.map(|r| r.id.clone()).unwrap_or_default();

    if waiting {
        let intro = match c.request {
            Some(r) => format!("wants to {}:", if r.verb.is_empty() { "use" } else { &r.verb }),
            None if !s.message.is_empty() => s.message.clone(),
            None => "is asking you something in its terminal.".into(),
        };
        body = body.push(text(Role::Body, intro).wrap().width(Length::Fill));
        if let Some(r) = c.request {
            let source = [&r.detail, &r.subject, &r.tool]
                .into_iter()
                .find(|x| !x.is_empty())
                .cloned()
                .unwrap_or_default();
            let (shown, more) = format::shown(&source, 600, PANEL_CELLS);
            body = body.push(code_block(code_lines(shown)));
            if more > 0 {
                body = body.push(
                    caption(format!(
                        "{}: answer in the terminal to see all of it",
                        format::more_lines(more)
                    ))
                    .ink(Ink::Gold)
                    .wrap()
                    .width(Length::Fill),
                );
            }
        }
        let mut buttons = Row::new().spacing(8);
        if c.request.is_some() {
            let answer = |d| Message::Answer(sid.clone(), rid.clone(), d, Place::Panel);
            buttons = buttons.push(
                InkButton::new("allow once")
                    .gold()
                    .on_press(answer(Decision::Allow)),
            );
            if let Some(r) = c.request.filter(|r| r.can_always) {
                buttons = buttons.push(
                    InkButton::new(format::always_words(&r.always_where))
                        .pine()
                        .on_press(answer(Decision::Always)),
                );
            }
            buttons = buttons.push(InkButton::new("deny").love().on_press(answer(Decision::Deny)));
        }
        let go = InkButton::new("go to terminal").on_press(Message::Go(sid.clone()));
        buttons = buttons.push(if c.request.is_some() { go.flat() } else { go.gold() });
        body = body.push(buttons);
        if let Some(r) = c.request.filter(|r| r.can_always && !r.always_label.is_empty()) {
            body = body.push(always_rule(&r.always_label));
        }
    } else if state == "working" {
        let activity = if s.activity.is_empty() {
            "thinking"
        } else {
            &s.activity
        };
        body = body.push(
            text(Role::Code, format!("» {activity}"))
                .ink(Ink::Muted)
                .truncate()
                .width(Length::Fill),
        );
        // a session reports a fraction when it has one; otherwise the bar steps along so you
        // can see it is alive
        let fraction = match s.progress {
            Some(p) if p >= 0. => p as f32,
            _ => (tick % 11) as f32 / 10.,
        };
        body = body.push(level(fraction));
    } else if done {
        let said = if failed {
            format!("stopped: {}", s.error)
        } else if s.summary.is_empty() {
            "Finished.".into()
        } else {
            s.summary.clone()
        };
        let (said, _) = format::clip(&said, 210);
        body = body.push(
            text(Role::Code, said)
                .ink(if failed { Ink::Love } else { Ink::Text })
                .wrap()
                .width(Length::Fill),
        );
        body = body.push(
            row![
                InkButton::new("show diff")
                    .muted()
                    .on_press(Message::Diff(sid.clone())),
                InkButton::new("dismiss")
                    .flat()
                    .on_press(Message::Dismiss(sid.clone())),
            ]
            .spacing(8),
        );
    } else if idle {
        let mut buttons = Row::new().spacing(8).push(
            InkButton::new("go to terminal")
                .muted()
                .on_press(Message::Go(sid.clone())),
        );
        if s.ended {
            buttons = buttons.push(
                InkButton::new("dismiss")
                    .flat()
                    .on_press(Message::Dismiss(sid.clone())),
            );
        }
        body = body.push(buttons);
    }

    let border = if waiting {
        Ink::Gold
    } else if selected {
        Ink::Subtle
    } else {
        Ink::InkHairline
    };
    let card = deco(body)
        .width(Length::Fill)
        .padding([8., 10.])
        .over(move |r, b| haiiro_iced::draw::outline(r, b, 1., border));
    haiiro_iced::card(&s.id, card)
        .on_press(Message::Select(sid))
        .into()
}

impl ClaudeSessions {
    fn window<'a>(&'a self, ctx: &'a Ctx) -> Element<'a, Message> {
        let cards = self.cards();
        let selected = self.selected_card().map(|c| c.session.id.clone());
        let mut frame = Frame::new()
            .label("claude: ~/sessions")
            .width(WIDTH)
            .gap(CARD_GAP)
            .push(Space::new().height(0));
        if self.usage.shown() {
            let percent = (self.usage.fraction() * 100.).round() as i64;
            let resets = if self.usage.resets_at > 0 {
                format!(" · resets {}", format::clock(self.usage.resets_at))
            } else {
                String::new()
            };
            frame = frame.push(
                column![
                    row![
                        text(Role::Body, "usage"),
                        text(Role::Caption, "this window").ink(Ink::Muted),
                        Space::new().width(Length::Fill),
                        text(Role::Code, format!("{percent}%{resets}")).ink(Ink::InkMuted),
                    ]
                    .spacing(8),
                    level(self.usage.fraction() as f32),
                ]
                .spacing(4),
            );
        }
        if cards.is_empty() {
            frame = frame
                .push(text(Role::Body, "No Claude Code sessions are running.").wrap().width(Length::Fill))
                .push(
                    text(
                        Role::Body,
                        "Start claude in a terminal and it reports here; a request to run something waits here and in a toast until you answer it.",
                    )
                    .ink(Ink::Muted)
                    .wrap()
                    .width(Length::Fill),
                );
        }
        if !cards.is_empty() {
            // by session and request, so a button held down never answers another one
            let cards = cards.into_iter().map(|c| {
                let place = self.place_of(c.session, ctx);
                let on = selected.as_deref() == Some(c.session.id.as_str());
                let id = (c.session.id.clone(), c.request.map(|r| r.id.clone()));
                (id, session_card(c, on, self.now_ms, self.tick, place))
            });
            frame = frame.push(haiiro_iced::by_id(cards).spacing(CARD_GAP).width(Length::Fill));
        }
        frame
            .foot(hint("enter", "go to session"))
            .foot(hint("a", "allow"))
            .foot(hint("d", "deny"))
            .foot_right(caption("Mod+Shift+/ closes").ink(Ink::Muted))
            .into()
    }

    fn panel_view<'a>(&'a self, ctx: &'a Ctx) -> Element<'a, Message> {
        let window = common::drawn(self.window(ctx), self.asked, Message::Drawn(self.asked));
        let window = Pixelate::new(opaque(window), self.open)
            .reduced_motion(common::reduced_motion(ctx))
            .on_closed(Message::Closed);
        stack([
            // a click anywhere else closes the panel (the QML focus grab)
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(Message::Close)
                .into(),
            container(window)
                .padding(iced::Padding {
                    top: TOP,
                    left: LEFT,
                    ..iced::Padding::ZERO
                })
                .into(),
        ])
        .into()
    }

    fn toast<'a>(&'a self, e: &'a toasts::Entry) -> Element<'a, Message> {
        let key = e.key.clone();
        match e.kind {
            Kind::Permission => {
                let (cmd, more) = toast_command(e);
                let mut t = Toast::new("claude").urgency(Urgency::Needed).title_segs([
                    seg(e.repo.clone(), Ink::Foam),
                    seg(format!(" wants to {} ", e.verb), Ink::Text),
                    seg(e.subject.clone(), Ink::Gold),
                ]);
                if !cmd.is_empty() {
                    t = t.push(code_block(code_lines(cmd)));
                }
                if more > 0 {
                    t = t.push(
                        caption(format!(
                            "{}, the panel shows more of it (Mod+Shift+/)",
                            format::more_lines(more)
                        ))
                        .ink(Ink::Gold)
                        .wrap()
                        .width(Length::Fill),
                    );
                }
                if e.can_always && !e.always_label.is_empty() {
                    t = t.push(always_rule(&e.always_label));
                }
                let answer = |d| Message::Answer(e.session_id.clone(), e.request_id.clone(), d, Place::Toast);
                t = t.action(InkButton::new("allow").gold().on_press(answer(Decision::Allow)));
                if e.can_always {
                    t = t.action(
                        InkButton::new(format::always_words(&e.always_where))
                            .pine()
                            .on_press(answer(Decision::Always)),
                    );
                }
                let look = Message::Look(e.session_id.clone());
                t.action(InkButton::new("deny").love().on_press(answer(Decision::Deny)))
                    .action(InkButton::new("look").muted().on_press(look))
                    .into()
            }
            Kind::Done => {
                let failed = !e.error.is_empty();
                let mut t = Toast::new("claude")
                    .urgency(if failed { Urgency::Critical } else { Urgency::Done })
                    .title_segs([
                        seg(e.repo.clone(), Ink::Foam),
                        if failed {
                            seg(" stopped.", Ink::Love)
                        } else {
                            seg(" is done.", Ink::Text)
                        },
                    ]);
                if failed || !e.summary.is_empty() {
                    let (words, ink) = if failed {
                        (e.error.clone(), Ink::Love)
                    } else {
                        (e.summary.clone(), Ink::Muted)
                    };
                    t = t.push(text(Role::Code, words).ink(ink).wrap().width(Length::Fill));
                }
                haiiro_iced::card(&e.key, t)
                    .on_press(Message::ToastDismiss(key))
                    .into()
            }
        }
    }

    fn toasts_view<'a>(&'a self, ctx: &'a Ctx) -> Element<'a, Message> {
        let reduced = common::reduced_motion(ctx);
        let list = self.toasts.visible();
        let items = list.iter().enumerate().map(|(i, e)| {
            let asked = self.waits.iter().find(|w| w.key == e.key).map_or(0, |w| w.asked);
            let toast = common::drawn(self.toast(e), asked, Message::ToastDrawn(e.key.clone(), asked));
            let toast = Pixelate::new(toast, e.shown)
                .index(i)
                .reduced_motion(reduced)
                .on_closed(Message::ToastClosed(e.key.clone()));
            (&e.key, toast.into())
        });
        container(Column::new().push(toast_stack(items)).width(TOAST_WIDTH))
            .padding(PAD)
            .into()
    }

    /// How tall the toast stack draws: each toast's estimate and the gaps.
    fn toasts_height(&self) -> f32 {
        let mut h = 2. * PAD + 4.;
        for (i, e) in self.toasts.visible().iter().enumerate() {
            if i > 0 {
                h += TOAST_GAP;
            }
            h += toast_height(e);
        }
        h
    }
}

/// The lines a toast shows of its command, none when the title says it all, and how many it
/// leaves out.
fn toast_command(e: &toasts::Entry) -> (Vec<String>, usize) {
    if e.command.trim() == e.subject {
        return (vec![], 0);
    }
    format::shown(&e.command, TOAST_CHARS, TOAST_CELLS)
}

/// How tall a toast draws: the frame (40px), the title, the command, the buttons.
pub fn toast_height(e: &toasts::Entry) -> f32 {
    let mut h = 40. + 18.;
    match e.kind {
        Kind::Permission => {
            let (cmd, more) = toast_command(e);
            if !cmd.is_empty() {
                // the title wraps in 380px (47 cells); a command block is 14px lines
                h += cmd.len() as f32 * 18. + 12. + 8.;
            }
            if more > 0 {
                h += 2. * 18. + 6.;
            }
            if e.can_always && !e.always_label.is_empty() {
                let rule = format::wrap_lines(&format!("always = {}", e.always_label), TOAST_TEXT);
                h += rule.len() as f32 * 18. + 6.;
            }
            // the title can wrap to a second line
            let title = e.repo.chars().count() + e.verb.chars().count() + e.subject.chars().count() + 12;
            if title > 47 {
                h += 18.;
            }
            h += 24. + 6.;
        }
        Kind::Done => {
            if !e.summary.is_empty() || !e.error.is_empty() {
                let words = if e.error.is_empty() { &e.summary } else { &e.error };
                let lines = (words.chars().count() / 47 + 1).min(3);
                h += lines as f32 * 16. + 6.;
            }
        }
    }
    h
}

impl ClaudeSessions {
    fn handle(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Bridge(s) => return self.on_bridge(s, ctx),
            Message::Usage(u) => self.usage = u,
            Message::Key(key, mods, captured, physical, repeat) => {
                let may = self.arm.press(&physical, repeat);
                return self.key(key, mods, captured, may, ctx);
            }
            Message::KeyUp(physical) => self.arm.release(&physical),
            Message::Select(id) => {
                self.selected = id;
                self.refresh_arm();
            }
            Message::Answer(session, request, decision, place) => {
                let may = match place {
                    Place::Panel => self.open && self.arm.may_click(),
                    Place::Toast => {
                        let key = toasts::request_key(&request);
                        self.waits.iter().any(|w| w.key == key && w.arm.may_click())
                    }
                };
                if may {
                    self.answer(&session, &request, decision);
                }
            }
            Message::Go(id) => return self.go_to_terminal(&id, ctx).unwrap_or_else(Task::none),
            Message::Diff(id) => self.show_diff(&id, ctx),
            Message::Dismiss(id) => Handle::<Bridge>::get().send(bridge::Command::Dismiss(id)),
            Message::Close => self.open = false,
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                    self.usage_handle = None;
                }
            }
            Message::Tick => {
                self.now_ms = super::now_ms();
                self.tick = self.tick.wrapping_add(1);
                if self.silent() {
                    self.toasts.silence();
                }
                self.toasts.expire(self.now_ms);
            }
            Message::Renew => return send_tint(self.tint.renew()),
            Message::Drawn(asked) => {
                if self.open && asked == self.asked {
                    self.arm.drawn();
                }
            }
            Message::ToastDrawn(key, asked) => {
                if let Some(w) = self.waits.iter_mut().find(|w| w.key == key && w.asked == asked) {
                    w.arm.drawn();
                }
            }
            Message::Look(id) => return self.look(&id, ctx),
            Message::ToastDismiss(key) => self.toasts.close(&key),
            Message::ToastClosed(key) => self.toasts.drop_entry(&key),
            Message::Done => {}
        }
        Task::none()
    }
}

impl Panel for ClaudeSessions {
    type Message = Message;

    fn name(&self) -> &'static str {
        "claudeSessions"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        let mut out = Vec::new();
        if self.mapped {
            out.push(
                Surface::layer(
                    "panel",
                    On::Focused,
                    common::fullscreen(
                        Layer::Overlay,
                        if self.open {
                            KeyboardInteractivity::Exclusive
                        } else {
                            KeyboardInteractivity::None
                        },
                        BAR_HEIGHT as i32,
                    ),
                )
                .namespace("claudeSessions"),
            );
        }
        // the bar's count says what waits meanwhile
        let hidden = hidden(ctx);
        TOASTS_HEIGHT.store(
            if self.toasts.any() && !hidden {
                self.toasts_height().ceil() as u32 + 8
            } else {
                0
            },
            std::sync::atomic::Ordering::Relaxed,
        );
        if self.toasts.any() && !hidden {
            out.push(
                Surface::layer(
                    "toasts",
                    On::Focused,
                    LayerSpec {
                        layer: Layer::Overlay,
                        anchor: Anchor::Top | Anchor::Right,
                        size: LayerSize::px(
                            (TOAST_WIDTH + 2. * PAD) as u32,
                            self.toasts_height().ceil() as u32,
                        ),
                        exclusive_zone: Some(0),
                        margin: Some(Margin {
                            top: BAR_HEIGHT as i32 + 32 - PAD as i32,
                            right: 24 - PAD as i32,
                            bottom: 0,
                            left: 0,
                        }),
                        ..Default::default()
                    },
                )
                .namespace("claudeToasts"),
            );
        }
        out
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        if surface.key == "toasts" {
            self.toasts_view(ctx)
        } else {
            haiiro_iced::focus::walk(self.panel_view(ctx))
        }
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        let task = self.handle(message, ctx);
        self.settle_toasts(ctx);
        task
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        let task = match event {
            Event::Enabled(false) => {
                self.open = false;
                self.mapped = false;
                self.usage_handle = None;
                self.toasts = Toasts::default();
                send_tint(self.tint.clear())
            }
            // a terminal's window came or went, or hecate connected
            Event::Compositor(_) => self.retint(ctx),
            _ => Task::none(),
        };
        self.settle_toasts(ctx);
        task
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![services::watch::<Bridge>(ctx).map(Message::Bridge)];
        if self.open {
            subs.push(services::watch::<Usage>(ctx).map(Message::Usage));
        }
        let working = self.open && self.bridge.sessions.iter().any(|s| s.state == "working");
        if working || self.toasts.ticking() {
            subs.push(iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick));
        } else if self.open {
            // the ages and spans move slowly
            subs.push(iced::time::every(Duration::from_secs(5)).map(|_| Message::Tick));
        }
        if self.tint.active() {
            subs.push(iced::time::every(Duration::from_millis(tint::RENEW_MS)).map(|_| Message::Renew));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["claudeSessions"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        let open = match call.function() {
            "toggle" => !self.open,
            "open" => true,
            "close" => false,
            _ => return Answer::Pass,
        };
        Answer::ok(self.set_open(open))
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["claudeSessionsToggle"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, _: &Ctx) -> Task<Message> {
        if name == "claudeSessionsToggle" && pressed {
            let open = !self.open;
            return self.set_open(open);
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests;
