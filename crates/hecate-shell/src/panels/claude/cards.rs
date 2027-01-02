//! `appleCards`: the Claude cards for Apple things (`AppleCardsPanel.qml`, `AppleCards.qml`
//! and its four cards). The launcher's `?` tries them first (through `claudeAsk ask`): a new
//! event ("dinner with kuro sat 8"), a free-time question ("when am I free this week") or a
//! music request ("play something for focus"); anything else goes to the ask panel. The note
//! before an event comes up by itself ten minutes before it starts. Every card waits for a
//! press before it sends anything, so showing one never asks Claude.
//! While calendar reminders are on the note only comes for an invite with text to read, since
//! the reminder is the notice.
//!
//! Where the ask panel sits (50px under the bar, 60px from the right), which it stands in for:
//! a card the launcher opened takes the keyboard until it closes; the note is a toast in the
//! toasts' corner and takes the keyboard only on a click.
//!
//! The questions run through `services/claude/runner.rs` (`claude -p`, no tools, no MCP, no
//! hooks, no CLAUDE.md). The events come from `services/apple/calendars.rs`, the library from
//! `services/apple/cider.rs`.
//!
//! No IPC target, as in the QML shell: `claudeAsk ask <words>` (the launcher's `?`) hands the
//! words to [`route`] first.

pub mod logic;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use haiiro_iced::iced;
use haiiro_iced::text::seg;
use haiiro_iced::tokens::BAR_HEIGHT;
use haiiro_iced::{
    Frame, Ink, InkButton, Pixelate, PromptLine, Role, TextInput, Toggle, caption, chip, hint, rich, text,
};
use iced::keyboard::{self, Key, key::Named, key::Physical};
use iced::widget::{Column, Row, Space, container, mouse_area, opaque, stack};
use iced::{Alignment, Element, Length, Subscription, Task, event};

use crate::core::arm::Arm;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::panels::common;
use crate::panels::widgets::time::{Ms, now_ms};
use crate::services::apple::calendars::{self, Calendars};
use crate::services::apple::cider::{self, Cider};
use crate::services::claude::runner;
use crate::services::{self, Handle};
use logic::{Ev, Kind, Proposal, Queue};
use tokio::sync::watch;

/// The panel is on: `claudeAsk ask` hands the launcher's words to it first.
pub static ON: AtomicBool = AtomicBool::new(false);

/// The last words a card took, numbered.
static ROUTED: LazyLock<watch::Sender<(u64, Kind, String)>> =
    LazyLock::new(|| watch::channel((0, Kind::Event, String::new())).0);

/// The launcher's `?` (through `claudeAsk ask`): true when a card took the words. The card
/// comes up after the launcher has closed and given the keyboard back.
pub fn route(text: &str) -> bool {
    if !ON.load(Ordering::Relaxed) {
        return false;
    }
    let Some(kind) = logic::intent(text) else {
        return false;
    };
    ROUTED.send_modify(|r| *r = (r.0 + 1, kind, text.to_owned()));
    true
}

fn routed() -> impl futures::Stream<Item = Message> {
    let mut rx = ROUTED.subscribe();
    rx.mark_unchanged();
    futures::stream::unfold(rx, |mut rx| async move {
        rx.changed().await.ok()?;
        let (_, kind, text) = rx.borrow_and_update().clone();
        tokio::time::sleep(Duration::from_millis(LAUNCHER_DELAY_MS)).await;
        Some((Message::Show(kind, text), rx))
    })
}

const TOP: f32 = 50.;
const RIGHT: f32 = 60.;
const WIDTH: f32 = 480.;
const NOTE_WIDTH: f32 = 440.;
const PAD: f32 = 12.;
/// The launcher closes and gives keyboard focus back first.
const LAUNCHER_DELAY_MS: u64 = 120;
/// The note comes up this long before an event.
const NOTE_LEAD_MS: Ms = 10 * 60 * 1000;
const FIELDS: [&str; 5] = ["title", "start", "end", "where", "with"];
const FIELD_KEYS: [&str; 5] = ["title", "start", "end", "location", "invite"];

const FIELD_IDS: [&str; 5] = [
    "apple-card-title",
    "apple-card-start",
    "apple-card-end",
    "apple-card-where",
    "apple-card-with",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Pending,
    Thinking,
    Proposed,
    Editing,
    Adding,
    Added,
    Answered,
    Played,
    Noted,
    Empty,
    Error,
}

#[derive(Debug, Clone)]
pub enum Message {
    Show(Kind, String),
    Cal(Arc<calendars::State>),
    Cider(Arc<cider::State>),
    Ask,
    Answer(u64, Result<String, String>),
    Add,
    Added(Result<(), String>),
    Edit(bool),
    Field(usize, String),
    Calendar(usize),
    Remove(usize),
    Expand,
    Play,
    No,
    Close,
    Closed,
    Tick,
    /// Closes the card of this run, if it is still up.
    Expire(u64),
    /// A key went down: key, captured, physical key, repeat.
    Key(Key, bool, Physical, bool),
    /// A key went up.
    KeyUp(Physical),
    /// The card drew this question.
    Drawn(u64),
}

#[derive(Default)]
pub struct AppleCards {
    enabled: bool,
    mode: Option<Kind>,
    /// Mapped from the show until the close frames have played.
    mapped: bool,
    phase: Phase,
    message: String,
    request: String,
    /// When the card came up: what "now" means to its prompt.
    now: Ms,
    /// Bumped on every show: an answer for an older card is dropped.
    run: u64,
    /// Nothing is sent, added or played until what the card asks has been on screen for a moment.
    arm: Arm,
    /// Counts the questions the card asked.
    asked: u64,
    proposal: Option<Proposal>,
    fields: [String; 5],
    invalid: [bool; 5],
    answer: String,
    note_event: Option<Ev>,
    note_text: String,
    queue: Option<Queue>,
    expanded: bool,
    /// Events already offered (start|title), so each comes up once.
    noted: HashSet<String>,
    cal: Arc<calendars::State>,
    cider: Arc<cider::State>,
    cider_handle: Option<Handle<Cider>>,
    /// `calendars.newEventsTo`.
    default_target: String,
}

impl AppleCards {
    fn open(&self) -> bool {
        self.mode.is_some()
    }

    fn toast(&self) -> bool {
        self.mode == Some(Kind::Note)
    }

    /// The wait before an answer starts over, once the card has drawn again.
    fn ask_again(&mut self) {
        self.arm.start();
        self.asked += 1;
    }

    fn reset(&mut self) {
        self.run += 1;
        self.ask_again();
        self.phase = Phase::Pending;
        self.message.clear();
        self.proposal = None;
        self.answer.clear();
        self.note_text.clear();
        self.queue = None;
        self.expanded = false;
        self.invalid = [false; 5];
        self.now = now_ms();
    }

    fn show(&mut self, kind: Kind, text: String) -> Task<Message> {
        self.reset();
        self.mode = Some(kind);
        self.mapped = true;
        self.request = text;
        self.note_event = None;
        if kind == Kind::Queue {
            // the titles Claude may choose from; nothing is sent until the press
            let h = self.cider_handle.get_or_insert_with(Handle::<Cider>::get);
            h.send(cider::Command::LoadLibrary(false));
        }
        Task::none()
    }

    fn show_note(&mut self, ev: Ev) -> Task<Message> {
        self.reset();
        self.mode = Some(Kind::Note);
        self.mapped = true;
        self.note_event = Some(ev);
        Task::none()
    }

    fn close(&mut self) -> Task<Message> {
        self.run += 1;
        self.mode = None;
        Task::none()
    }

    fn cals(&self) -> Vec<logic::Cal> {
        logic::calendar_list(&self.cal.targets)
    }

    fn events(&self) -> Vec<Ev> {
        logic::event_list(&self.cal.events)
    }

    fn library(&self) -> Vec<cider::LibTrack> {
        logic::library_context(&self.cider.library)
    }

    fn ask_claude(&mut self, prompt: String) -> Task<Message> {
        self.message.clear();
        self.phase = Phase::Thinking;
        let run = self.run;
        Task::perform(runner::run(String::new(), prompt), move |r| {
            Message::Answer(run, r)
        })
    }

    fn ask(&mut self) -> Task<Message> {
        if !matches!(self.phase, Phase::Pending | Phase::Error) {
            return Task::none();
        }
        match self.mode {
            Some(Kind::Event) if !self.request.trim().is_empty() => {
                let prompt = logic::event_prompt(&self.request, self.now, &self.cals());
                self.ask_claude(prompt)
            }
            Some(Kind::Free) if !self.request.trim().is_empty() => {
                let ctx = logic::free_context(&self.events(), self.now);
                let prompt = logic::free_prompt(&self.request, &ctx, self.now);
                self.ask_claude(prompt)
            }
            Some(Kind::Queue) if !self.request.trim().is_empty() => {
                let lib = self.library();
                if lib.is_empty() {
                    self.message = if self.cider.library_loading {
                        "still reading your library from cider"
                    } else if !self.cider.open {
                        "cider is not running"
                    } else {
                        "cider has no library to pick from yet"
                    }
                    .into();
                    self.phase = Phase::Error;
                    return Task::none();
                }
                self.ask_claude(logic::queue_prompt(&self.request, &lib))
            }
            Some(Kind::Note) => match &self.note_event {
                Some(ev) if logic::note_has_content(ev) => {
                    let prompt = logic::note_prompt(ev);
                    self.ask_claude(prompt)
                }
                _ => Task::none(),
            },
            _ => Task::none(),
        }
    }

    fn answered(&mut self, r: Result<String, String>) {
        let text = match r {
            Ok(t) => t,
            Err(e) => {
                self.message = logic::error_text(&e);
                self.phase = Phase::Error;
                return;
            }
        };
        let fail = |s: &mut Self, e: String| {
            s.message = e;
            s.phase = Phase::Error;
        };
        match self.mode {
            Some(Kind::Event) => {
                let json = logic::extract_json(&text);
                match logic::normalize_event(json.as_ref(), self.now, &self.cals(), &self.cal_default()) {
                    Ok(p) => {
                        self.proposal = Some(p);
                        self.fill_fields();
                        self.phase = Phase::Proposed;
                    }
                    Err(e) => fail(self, e),
                }
            }
            Some(Kind::Free) => {
                let t = logic::clean_answer(&text);
                if t.is_empty() {
                    fail(self, "claude had nothing to say".into());
                } else {
                    self.answer = t;
                    self.phase = Phase::Answered;
                }
            }
            Some(Kind::Queue) => {
                let json = logic::extract_json(&text);
                match logic::normalize_queue(json.as_ref(), &self.library()) {
                    Ok(q) => {
                        self.queue = Some(q);
                        self.expanded = false;
                        self.phase = Phase::Proposed;
                    }
                    Err(e) => fail(self, e),
                }
            }
            Some(Kind::Note) => {
                let n = logic::clean_note(&text);
                if n.is_empty() {
                    self.phase = Phase::Empty;
                } else {
                    self.note_text = n;
                    self.phase = Phase::Noted;
                }
            }
            None => {}
        }
    }

    fn cal_default(&self) -> String {
        self.default_target.clone()
    }

    fn fill_fields(&mut self) {
        if let Some(p) = &self.proposal {
            self.fields = [
                p.title.clone(),
                p.start.clone(),
                p.end.clone(),
                p.location.clone(),
                p.invite.join(", "),
            ];
        }
        self.invalid = [false; 5];
    }

    fn add(&mut self) -> Task<Message> {
        if !matches!(self.phase, Phase::Proposed | Phase::Editing) {
            return Task::none();
        }
        let Some(p) = &self.proposal else {
            return Task::none();
        };
        if p.calendar.is_empty() && !self.cal.targets.is_empty() {
            self.message = "pick a calendar first".into();
            return Task::none();
        }
        let wrong: Vec<&str> = (0..FIELDS.len())
            .filter(|i| self.invalid[*i])
            .map(|i| FIELDS[i])
            .collect();
        if !wrong.is_empty() {
            // the event still has what was there before
            self.message = format!("can't read the {}", wrong.join(" and the "));
            return Task::none();
        }
        self.message.clear();
        self.phase = Phase::Adding;
        let payload = logic::create_payload(p);
        let default = self.cal_default();
        Task::perform(calendars::create(payload, default), |r| {
            Message::Added(r.map(|_| ()))
        })
    }

    /// Ten minutes before an event: its note, once.
    fn check_upcoming(&mut self, ctx: &Ctx) -> Task<Message> {
        self.note_upcoming(ctx, crate::panels::quick::alarm::running())
    }

    fn note_upcoming(&mut self, ctx: &Ctx, scheduler: bool) -> Task<Message> {
        // with calendar reminders on they are the notice for an event, and the card only comes
        // for what they can't say: the invite's own text
        let reminded = scheduler && ctx.config.schedule.reminders;
        let silent = Handle::<crate::services::notifications::Notifications>::is_running()
            && Handle::<crate::services::notifications::Notifications>::get()
                .state()
                .keeps_quiet();
        if !self.cal.ready || self.open() || silent || ctx.locking {
            return Task::none();
        }
        let now = now_ms();
        let next = calendars::upcoming(&self.cal.events, now, 5)
            .into_iter()
            .find(|e| {
                !e.all_day
                    && (!reminded || !e.notes.trim().is_empty())
                    && e.start_ms().is_some_and(|s| s - now <= NOTE_LEAD_MS)
                    && !self.noted.contains(&format!("{}|{}", e.start, e.title))
            })
            .cloned();
        let Some(next) = next else {
            return Task::none();
        };
        self.noted.insert(format!("{}|{}", next.start, next.title));
        match logic::event_list(std::slice::from_ref(&next)).pop() {
            Some(ev) => self.show_note(ev),
            None => Task::none(),
        }
    }

    /// `may`: the key may answer. One that is pressed too early starts the wait over, so
    /// somebody who is typing as the card comes up doesn't answer it.
    fn key(&mut self, key: Key, captured: bool, may: bool) -> Task<Message> {
        if !self.open() {
            return Task::none();
        }
        if !self.arm.ready() {
            self.ask_again();
        }
        match key {
            Key::Named(Named::Escape) => {
                if self.phase == Phase::Editing {
                    self.phase = Phase::Proposed;
                    self.fill_fields();
                    return Task::none();
                }
                self.update_no()
            }
            Key::Named(Named::Enter) if !captured && may => match self.phase {
                Phase::Pending | Phase::Error => self.ask(),
                Phase::Proposed | Phase::Editing => match self.mode {
                    Some(Kind::Event) => self.add(),
                    Some(Kind::Queue) => self.play(),
                    _ => Task::none(),
                },
                _ => Task::none(),
            },
            _ => Task::none(),
        }
    }

    fn update_no(&mut self) -> Task<Message> {
        self.close()
    }

    fn play(&mut self) -> Task<Message> {
        if self.phase != Phase::Proposed {
            return Task::none();
        }
        let Some(q) = &self.queue else {
            return Task::none();
        };
        let items = q.tracks.iter().map(|t| (t.id.clone(), t.kind.clone())).collect();
        self.cider_handle
            .get_or_insert_with(Handle::<Cider>::get)
            .send(cider::Command::PlayItems(items));
        self.phase = Phase::Played;
        Task::none()
    }

    // ── drawing ──────────────────────────────────────────────────────────────────────────

    fn label(&self) -> String {
        match self.mode {
            Some(Kind::Event) => "claude: new event".into(),
            Some(Kind::Free) => "claude: free time".into(),
            Some(Kind::Queue) => "claude: queue".into(),
            Some(Kind::Note) => {
                let minutes = self.note_event.as_ref().map_or(0, |e| {
                    ((e.start - now_ms()) as f64 / 60_000.).round().max(0.) as i64
                });
                if minutes > 0 {
                    format!("notify: in {minutes} min")
                } else {
                    "notify: now".into()
                }
            }
            None => String::new(),
        }
    }

    fn tone(&self) -> Ink {
        match (self.mode, self.phase) {
            (Some(Kind::Note), _) => Ink::Gold,
            (_, Phase::Error) => Ink::Love,
            (_, Phase::Proposed | Phase::Editing) => Ink::Gold,
            (_, Phase::Added | Phase::Played) => Ink::Foam,
            _ => Ink::Pine,
        }
    }

    fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match (self.mode, self.phase) {
            (Some(Kind::Note), Phase::Pending) if self.readable() => vec![("enter", "note")],
            (Some(Kind::Note), _) => vec![],
            (_, Phase::Pending) => vec![("enter", "ask"), ("esc", "close")],
            (Some(Kind::Event), Phase::Proposed | Phase::Editing) => vec![("enter", "add"), ("esc", "no")],
            (Some(Kind::Queue), Phase::Proposed) => vec![("enter", "play"), ("esc", "no")],
            _ => vec![("esc", "close")],
        }
    }

    fn note(&self) -> String {
        if self.phase == Phase::Pending {
            return "nothing sent yet".into();
        }
        match self.mode {
            Some(Kind::Event) => "sent: your words, calendar names, the time".into(),
            Some(Kind::Free) => "sent: titles and times only".into(),
            Some(Kind::Queue) => format!("sent: your words, {} titles", self.library().len()),
            Some(Kind::Note) => "sent: invite text only".into(),
            None => String::new(),
        }
    }

    fn readable(&self) -> bool {
        self.note_event.as_ref().is_some_and(logic::note_has_content)
    }

    fn card(&self) -> Element<'_, Message> {
        let mut f = Frame::new()
            .label(self.label())
            .tone(self.tone())
            .width(if self.toast() { NOTE_WIDTH } else { WIDTH })
            .gap(6.);
        f = match self.mode {
            Some(Kind::Event) => self.event_body(f),
            Some(Kind::Free) => self.free_body(f),
            Some(Kind::Queue) => self.queue_body(f),
            Some(Kind::Note) => self.note_body(f),
            None => f,
        };
        if !self.message.is_empty() {
            f = f.push(text(Role::Body, self.message.clone()).ink(Ink::Love).wrap());
        }
        f = f.push(self.buttons());
        for (k, d) in self.hints() {
            f = f.foot(hint(k, d));
        }
        f.foot_right(caption(self.note()).ink(Ink::Muted)).into()
    }

    fn question(&self) -> Element<'_, Message> {
        rich([seg("? ", Ink::Gold), seg(self.request.clone(), Ink::Text)])
    }

    fn chips(&self, word: &'static str, chips: Vec<String>) -> Element<'_, Message> {
        let mut r = Row::new()
            .spacing(6)
            .align_y(Alignment::Center)
            .push(text(Role::Label, word).ink(Ink::Muted));
        for c in chips {
            r = r.push(chip(c, true));
        }
        r.wrap().into()
    }

    fn waiting(&self) -> bool {
        matches!(self.phase, Phase::Pending | Phase::Thinking)
    }

    fn thinking_line(&self, words: &'static str) -> Option<Element<'_, Message>> {
        (self.phase == Phase::Thinking).then(|| text(Role::Body, words).ink(Ink::Muted).into())
    }

    fn event_body<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        f = f.push(rich(
            PromptLine::shell("~", "?").arg(self.request.clone()).segments(),
        ));
        if self.waiting() {
            f = f.push(self.chips(
                "sending",
                vec![
                    "your words".into(),
                    format!("{} calendar names", self.cal.targets.len()),
                    "the time".into(),
                ],
            ));
        }
        if let Some(t) = self.thinking_line("asking claude…") {
            f = f.push(t);
        }
        if self.phase == Phase::Adding {
            f = f.push(text(Role::Body, "adding…").ink(Ink::Muted));
        }
        if let Some(p) = &self.proposal {
            if matches!(self.phase, Phase::Proposed | Phase::Added) {
                let lines = logic::event_card_lines(p);
                let col = Column::with_children(lines.into_iter().enumerate().map(|(i, l)| {
                    text(Role::Body, l)
                        .ink(match i {
                            0 => Ink::Gold,
                            1 => Ink::Text,
                            _ => Ink::Muted,
                        })
                        .wrap()
                        .into()
                }))
                .spacing(2);
                f = f.push(
                    container(col)
                        .padding([6, 10])
                        .width(Length::Fill)
                        .style(|_| container::Style::default().background(Ink::Base.color())),
                );
            }
            if self.phase == Phase::Editing {
                for (i, name) in FIELDS.iter().enumerate() {
                    f = f.push(
                        Row::new()
                            .align_y(Alignment::Center)
                            .push(text(Role::Body, *name).ink(Ink::Gold).width(Length::Fixed(72.)))
                            .push(
                                TextInput::new(&self.fields[i])
                                    .id(FIELD_IDS[i])
                                    .bad(self.invalid[i])
                                    .on_input(move |v| Message::Field(i, v))
                                    .width(Length::Fill),
                            ),
                    );
                }
                let mut r = Row::new()
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .push(text(Role::Label, "calendar").ink(Ink::Muted));
                for (i, c) in self.cals().into_iter().enumerate() {
                    let on = p.calendar == c.id;
                    r = r.push(
                        Toggle::new(on)
                            .words(c.id.clone(), c.id)
                            .on_toggle(move |_| Message::Calendar(i)),
                    );
                }
                f = f.push(r.wrap());
            }
            if p.past && matches!(self.phase, Phase::Proposed | Phase::Editing) {
                f = f.push(caption("that time is already past").ink(Ink::Love));
            }
            if self.phase == Phase::Added {
                f = f.push(text(Role::Body, format!("added to {}", p.calendar)).ink(Ink::Foam));
            }
        }
        f
    }

    fn free_body<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        let ctx = logic::free_context(&self.events(), self.now);
        f = f.push(self.question());
        if self.waiting() {
            let mut chips = ctx.calendar_names.clone();
            chips.push(format!("{} events", ctx.events.len()));
            chips.push(ctx.summary.rsplit(" · ").next().unwrap_or("").to_owned());
            f = f.push(self.chips("reading", chips));
        }
        if let Some(t) = self.thinking_line("asking claude…") {
            f = f.push(t);
        }
        if self.phase == Phase::Answered {
            f = f.push(text(Role::Body, self.answer.clone()).wrap());
            f = f.push(caption(ctx.summary).ink(Ink::Muted).wrap());
        }
        f
    }

    fn queue_body<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        f = f.push(self.question());
        let lib = self.library();
        if self.waiting() {
            f = f.push(self.chips(
                "sending",
                vec![
                    "your words".into(),
                    logic::queue_summary(&lib, self.cider.library.len()),
                ],
            ));
        }
        if let Some(t) = self.thinking_line("asking claude…") {
            f = f.push(t);
        }
        if let Some(q) = &self.queue
            && matches!(self.phase, Phase::Proposed | Phase::Played)
        {
            let shown = if self.expanded {
                q.tracks.len()
            } else {
                q.tracks.len().min(2)
            };
            for (i, t) in q.tracks.iter().take(shown).enumerate() {
                let mut r = Row::new().align_y(Alignment::Center).push(
                    text(Role::Body, logic::track_line(t))
                        .width(Length::Fill)
                        .truncate(),
                );
                if self.phase == Phase::Proposed {
                    r = r.push(InkButton::new("x").flat().muted().on_press(Message::Remove(i)));
                }
                f = f.push(r);
            }
            if q.tracks.len() > 2 {
                let words = if self.expanded {
                    "show fewer".to_owned()
                } else {
                    format!("+ {} more, {}", q.tracks.len() - 2, logic::duration(q.seconds))
                };
                f = f.push(InkButton::new(words).flat().muted().on_press(Message::Expand));
            }
            if q.dropped > 0 {
                f = f.push(
                    caption(format!(
                        "{} suggested {} not in your library and left out",
                        q.dropped,
                        if q.dropped == 1 {
                            "track was"
                        } else {
                            "tracks were"
                        }
                    ))
                    .ink(Ink::Muted),
                );
            }
        }
        if self.phase == Phase::Played {
            f = f.push(text(Role::Body, "playing in cider").ink(Ink::Foam));
        }
        f
    }

    fn note_body<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        let Some(ev) = &self.note_event else { return f };
        let when = if ev.all_day {
            "all day".to_owned()
        } else {
            logic::time_str(ev.start)
        };
        let mut segs = vec![
            seg(format!("{when} "), Ink::Gold),
            seg(ev.title.clone(), Ink::Text),
        ];
        if !ev.calendar.is_empty() {
            let place = if ev.account.is_empty() {
                ev.calendar.clone()
            } else {
                format!("{} · {}", ev.account, ev.calendar)
            };
            segs.push(seg(format!(" · {place}"), Ink::Muted));
        }
        f = f.push(rich(segs));
        if self.phase == Phase::Pending {
            f = f.push(
                caption(if self.readable() {
                    logic::note_summary(ev)
                } else {
                    "no invite text to read".into()
                })
                .ink(Ink::Muted),
            );
        }
        if let Some(t) = self.thinking_line("reading the invite…") {
            f = f.push(t);
        }
        if self.phase == Phase::Noted {
            f = f.push(text(Role::Body, self.note_text.clone()).ink(Ink::Rose).wrap());
        }
        if self.phase == Phase::Empty {
            f = f.push(text(Role::Body, "nothing in the invite needs doing first").ink(Ink::Muted));
        }
        f
    }

    fn buttons(&self) -> Element<'_, Message> {
        let mut r = Row::new().spacing(8);
        let asking = matches!(self.phase, Phase::Pending | Phase::Error);
        let ask_words = if self.phase == Phase::Error {
            "try again"
        } else {
            "ask claude"
        };
        match self.mode {
            Some(Kind::Note) => {
                if asking {
                    r = r.push(
                        InkButton::new(if self.phase == Phase::Error {
                            "try again"
                        } else {
                            "note"
                        })
                        .gold()
                        .disabled(!self.readable())
                        .on_press(Message::Ask),
                    );
                }
                r = r
                    .push(InkButton::new("open invite").muted().on_press(Message::Close))
                    .push(InkButton::new("snooze").muted().on_press(Message::Close));
            }
            Some(Kind::Event) => {
                if matches!(self.phase, Phase::Added | Phase::Thinking | Phase::Adding) {
                    return Space::new().into();
                }
                let proposed = matches!(self.phase, Phase::Proposed | Phase::Editing);
                if asking {
                    r = r.push(
                        InkButton::new(ask_words)
                            .gold()
                            .disabled(self.request.trim().is_empty())
                            .on_press(Message::Ask),
                    );
                }
                if proposed {
                    r = r.push(InkButton::new("add").gold().on_press(Message::Add));
                }
                if self.phase == Phase::Proposed {
                    r = r.push(InkButton::new("edit").muted().on_press(Message::Edit(true)));
                }
                if self.phase == Phase::Editing {
                    r = r.push(InkButton::new("done").muted().on_press(Message::Edit(false)));
                }
                r = r.push(
                    InkButton::new(if proposed { "no" } else { "close" })
                        .muted()
                        .on_press(Message::No),
                );
            }
            Some(Kind::Free) => {
                if !asking {
                    return Space::new().into();
                }
                r = r
                    .push(
                        InkButton::new(ask_words)
                            .gold()
                            .disabled(self.request.trim().is_empty())
                            .on_press(Message::Ask),
                    )
                    .push(InkButton::new("close").muted().on_press(Message::Close));
            }
            Some(Kind::Queue) => {
                let proposed = self.phase == Phase::Proposed;
                if !asking && !proposed {
                    return Space::new().into();
                }
                if asking {
                    r = r.push(
                        InkButton::new(ask_words)
                            .gold()
                            .disabled(self.request.trim().is_empty())
                            .on_press(Message::Ask),
                    );
                }
                if proposed {
                    r = r.push(InkButton::new("play in cider").gold().on_press(Message::Play));
                }
                r = r.push(
                    InkButton::new(if proposed { "no" } else { "close" })
                        .muted()
                        .on_press(Message::No),
                );
            }
            None => {}
        }
        r.into()
    }

    /// The note toast's height, estimated as the fail toast does: the surface is sized up front.
    fn toast_height(&self) -> f32 {
        let mut h = 2. * PAD + 40. + 18. + 36. + 24.;
        if self.phase == Phase::Pending || self.phase == Phase::Thinking || self.phase == Phase::Empty {
            h += 22.;
        }
        if self.phase == Phase::Noted {
            h += (self.note_text.chars().count() / 48 + 1) as f32 * 18. + 6.;
        }
        if !self.message.is_empty() {
            h += (self.message.chars().count() / 48 + 1) as f32 * 18. + 6.;
        }
        h
    }
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            repeat,
            ..
        }) => Some(Message::Key(
            key,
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

impl Panel for AppleCards {
    type Message = Message;

    fn name(&self) -> &'static str {
        "appleCards"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        if !self.mapped || !self.enabled {
            return vec![];
        }
        if self.toast() {
            let under = super::sessions::TOASTS_HEIGHT.load(Ordering::Relaxed) as i32;
            return vec![
                Surface::layer(
                    "toast",
                    On::Focused,
                    LayerSpec {
                        layer: Layer::Overlay,
                        anchor: Anchor::Top | Anchor::Right,
                        size: LayerSize::px(
                            (NOTE_WIDTH + 2. * PAD) as u32,
                            self.toast_height().ceil() as u32,
                        ),
                        exclusive_zone: Some(0),
                        keyboard: KeyboardInteractivity::OnDemand,
                        margin: Some(Margin {
                            top: BAR_HEIGHT as i32 + 32 + under - PAD as i32,
                            right: 24 - PAD as i32,
                            bottom: 0,
                            left: 0,
                        }),
                        ..Default::default()
                    },
                )
                .namespace("claudeCards"),
            ];
        }
        let _ = ctx;
        vec![
            Surface::layer(
                "main",
                On::Focused,
                common::fullscreen(
                    Layer::Overlay,
                    if self.open() {
                        KeyboardInteractivity::Exclusive
                    } else {
                        KeyboardInteractivity::None
                    },
                    BAR_HEIGHT as i32,
                ),
            )
            .namespace("claudeCards"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let card = common::drawn(self.card(), self.asked, Message::Drawn(self.asked));
        let card = Pixelate::new(opaque(card), self.open())
            .reduced_motion(common::reduced_motion(ctx))
            .on_closed(Message::Closed);
        if self.toast() {
            return container(card).padding(PAD).into();
        }
        stack([
            // a click anywhere else closes it (the QML focus grab)
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
                .on_press(Message::Close)
                .into(),
            container(card)
                .align_right(Length::Fill)
                .padding(iced::Padding {
                    top: TOP,
                    right: RIGHT,
                    ..iced::Padding::ZERO
                })
                .into(),
        ])
        .into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Show(kind, text) => return self.show(kind, text),
            Message::Cal(s) => {
                self.cal = s;
                return self.check_upcoming(ctx);
            }
            Message::Cider(s) => self.cider = s,
            // a button that came up under the pointer
            Message::Ask | Message::Add | Message::Play if !self.arm.may_click() => {}
            Message::Ask => return self.ask(),
            Message::Answer(run, r) => {
                if run == self.run && self.phase == Phase::Thinking {
                    self.answered(r);
                    self.ask_again();
                }
            }
            Message::Add => return self.add(),
            Message::Added(r) => {
                if self.phase != Phase::Adding {
                    return Task::none();
                }
                match r {
                    Ok(_) => {
                        self.phase = Phase::Added;
                        // the card has done its job; a moment to read it, then it goes
                        let run = self.run;
                        return Task::perform(common::sleep(Duration::from_millis(1500)), move |_| {
                            Message::Expire(run)
                        });
                    }
                    Err(e) => {
                        self.message = e;
                        self.phase = Phase::Error;
                        self.ask_again();
                    }
                }
            }
            Message::Edit(on) => {
                if on && self.phase == Phase::Proposed {
                    self.fill_fields();
                    self.phase = Phase::Editing;
                    return common::focus(FIELD_IDS[0]);
                }
                if !on && self.phase == Phase::Editing {
                    self.phase = Phase::Proposed;
                    self.fill_fields();
                }
            }
            Message::Field(i, v) => {
                self.fields[i] = v.clone();
                if let Some(p) = &self.proposal {
                    match logic::apply_edit(p, FIELD_KEYS[i], &v) {
                        Some(next) => {
                            self.invalid[i] = false;
                            self.proposal = Some(next);
                            // a start past the end moved the end along
                            if i == 1
                                && let Some(p) = &self.proposal
                            {
                                self.fields[2] = p.end.clone();
                                self.invalid[2] = false;
                            }
                        }
                        None => self.invalid[i] = true,
                    }
                }
            }
            Message::Calendar(i) => {
                let cal = self.cals().get(i).cloned();
                if let (Some(p), Some(c)) = (self.proposal.as_mut(), cal) {
                    p.calendar = c.id;
                    p.calendar_name = c.name;
                    p.account = c.account;
                }
            }
            Message::Remove(i) => {
                if let Some(q) = self.queue.as_mut()
                    && i < q.tracks.len()
                {
                    q.tracks.remove(i);
                    q.seconds = q.tracks.iter().map(|t| t.seconds).sum();
                    if q.tracks.is_empty() {
                        return self.close();
                    }
                }
            }
            Message::Expand => self.expanded = !self.expanded,
            Message::Play => return self.play(),
            Message::No | Message::Close => return self.close(),
            Message::Closed => {
                if !self.open() {
                    self.mapped = false;
                }
            }
            Message::Tick => return self.check_upcoming(ctx),
            Message::Expire(run) => {
                if run == self.run {
                    return self.close();
                }
            }
            Message::Key(key, captured, physical, repeat) => {
                let may = self.arm.press(&physical, repeat);
                return self.key(key, captured, may);
            }
            Message::KeyUp(physical) => self.arm.release(&physical),
            Message::Drawn(asked) => {
                if self.open() && asked == self.asked {
                    self.arm.drawn();
                }
            }
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(on) => {
                self.enabled = *on;
                ON.store(*on && ctx.config.claude.enable, Ordering::Relaxed);
                if !*on {
                    self.cider_handle = None;
                    return self.close();
                }
            }
            Event::Config => {
                ON.store(self.enabled && ctx.config.claude.enable, Ordering::Relaxed);
                if !ctx.config.claude.enable {
                    return self.close();
                }
            }
            _ => {}
        }
        self.default_target = ctx.config.calendars.new_events_to.clone();
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if !self.enabled || !ctx.config.claude.enable {
            return Subscription::none();
        }
        let mut subs = vec![
            Subscription::run(routed),
            services::watch::<Calendars>(ctx).map(Message::Cal),
            iced::time::every(Duration::from_secs(30)).map(|_| Message::Tick),
        ];
        if self.mode == Some(Kind::Queue) {
            subs.push(services::watch::<Cider>(ctx).map(Message::Cider));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open() {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }
}

#[cfg(test)]
mod tests;
