//! `notify`: the notification popups (`modules/ii/notificationPopup/`). A stack of notify
//! windows in a corner of the focused output (`notifications.corner`, top right under the bar
//! by default), 420px wide. At most three show, urgent first, then newest; the rest are counted
//! under the stack. Critical ones (love) and permission requests (gold) stay until answered; the
//! rest follow the server's timeout.
//!
//! What pops up is the server's decision ([`notifications::store`]). This panel only tells it
//! what is on the screen: a fullscreen window on the focused output, and whether anyone sees the
//! screen (a portal cast, a capture that lasts, a recording).
//!
//! A notification with the `value` hint (a copy, a download) draws its progress bar under the
//! body; the app replacing it moves the bar without counting a new unread one.
//!
//! One whose app takes a reply has a reply button; it, or the shortcut `notificationReply`, opens
//! a line in the toast, which has the keyboard until the reply is sent or left with escape.
//! Never while the session locks.
//!
//! Switching `notify` on starts the notification server ([`notifications`]), which takes
//! `org.freedesktop.Notifications`.

pub mod pad;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::slider::{Job, progress};
use haiiro_iced::{Ink, Role};
use haiiro_iced::{InkButton, Pixelate, TextInput, Toast, Urgency, caption, text};
use iced::widget::{Column, Space, column, container, image, mouse_area, row};
use iced::{Element, Length, Subscription, Task};

use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::KeyboardInteractivity;
use crate::core::surfaces::{Anchor, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey};
use crate::ipc::compositor;
use crate::panels::pad as pp;
use crate::panels::widgets::art;
use crate::services::casts::{self, Casts};
use crate::services::claude::bridge::{self, Bridge};
use crate::services::notifications::{self, Notification};
use crate::services::recorder::{self, Recorder};
use crate::services::schedule::face;
use crate::services::{self, Handle};
use haiiro_iced::pad as kit;
use std::time::Instant;

/// At most this many toasts at once.
pub const MAX_SHOWN: usize = 3;
/// Room around each window for the pixelate margin.
const PAD: f32 = 12.;
const WIDTH: f32 = haiiro_iced::tokens::TOAST_WIDTH;
/// Characters per body line beside the 48px art (the 380px inside less 60px).
const BODY_COLS: usize = ((WIDTH - 40.) / haiiro_iced::tokens::CH) as usize;
/// The same beside the app's 48px picture.
const BODY_COLS_ART: usize = ((WIDTH - 40. - 60.) / haiiro_iced::tokens::CH) as usize;
/// Body lines at most (`maximumLineCount: 4`).
const BODY_LINES: usize = 4;
/// The reply line's field.
const REPLY_FIELD: &str = "notify-reply";
/// Characters of a reply.
const REPLY_MAX: usize = 2000;
/// A capture shorter than this is a screenshot, not somebody watching.
const LASTS: Duration = Duration::from_secs(1);
/// How long a pad's A does nothing after its focus moved to another card by itself.
const SETTLE: Duration = Duration::from_millis(500);
/// A let go sooner than this on a card that wants it held was a tap.
const TAP: Duration = Duration::from_millis(300);

#[derive(Debug, Clone)]
pub enum Message {
    Notes(Arc<notifications::State>),
    /// A ringing alarm's window came or went: the toasts move.
    AlarmRoom,
    Tick,
    Image(String, Option<image::Handle>),
    /// Left click on the card.
    Click(u32),
    /// Right click: gone.
    Discard(u32),
    Invoke(u32, String),
    Closed(u32),
    // the reply line
    Hover(u32, bool),
    Reply(u32),
    ReplyText(String),
    ReplySend,
    ReplyBack,
    // who sees the screen
    Casts(Arc<casts::State>),
    Recorder(Arc<recorder::State>),
    CaptureLasted,
    // the pad list (plan part 5)
    OpenList(bool),
    CloseList,
    ListClosed,
    /// A on a card: its default action, else it goes.
    PadOpen(u32),
    /// A on a session's request: its terminal, else its panel. Answers nothing.
    PadLook(u32),
    /// A was held on a session's request: the card and the request it showed.
    PadAllow(u32, String),
    /// A was held on another app's question: the card and the action.
    PadAnswer(u32, String),
    PadClearAll,
    Pad(kit::Input),
    PadTick(Instant),
    PadEvent(kit::Event),
    Gamepad(Arc<crate::services::gamepad::State>),
    /// The sessions' requests, while the pad list is open.
    Bridge(Arc<bridge::State>),
}

/// A went down on a question.
struct Down {
    card: u32,
    asked: pad::Asked,
    at: Instant,
}

#[derive(Debug, Clone)]
struct Entry {
    /// A snapshot, so the close frames still have something to draw after the server dropped it.
    n: Notification,
    shown: bool,
}

/// A reply being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reply {
    id: u32,
    text: String,
    /// How many replies had been sent when the line opened ([`notifications::State::replied`]).
    before: u64,
}

#[derive(Default)]
pub struct Notify {
    notes: Arc<notifications::State>,
    entries: Vec<Entry>,
    images: HashMap<String, Option<image::Handle>>,
    now_ms: i64,
    more: usize,
    handle: Option<Handle<notifications::Notifications>>,
    reply: Option<Reply>,
    /// The toast under the pointer.
    hover: Option<u32>,
    casts: Arc<casts::State>,
    recorder: Arc<recorder::State>,
    /// Since when something captures the screen by itself, without the portal.
    captured: Option<Instant>,
    /// The pad list (square menu's bell cell).
    pub list_open: bool,
    list_mapped: bool,
    pub pad: kit::Pad,
    /// When the pad's focus last moved by itself.
    moved: Option<Instant>,
    bridge: Arc<bridge::State>,
    down: Option<Down>,
    /// What was sent, for the tests.
    #[cfg(test)]
    sent: Vec<notifications::Command>,
    #[cfg(test)]
    allowed: Vec<String>,
}

/// A request that needs an answer: the `permission` category, or Claude asking whether it may
/// do something (`Toasts.isPermission`).
pub fn is_permission(n: &Notification) -> bool {
    if n.category == "permission" || n.category == "permission.request" {
        return true;
    }
    let s = n.summary.to_lowercase();
    n.app_name.to_lowercase().contains("claude")
        && ["permission", "allow", "approve"].iter().any(|w| s.contains(w))
}

/// Whether a button says no.
pub fn refuses(label: &str) -> bool {
    let label = label.to_lowercase();
    ["deny", "refuse", "reject", "no", "block"]
        .iter()
        .any(|w| label.starts_with(w))
}

pub fn is_critical(n: &Notification) -> bool {
    n.urgency == notifications::Urgency::Critical
}

/// Body markup to plain text (`Toasts.plain`).
pub fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tag_end = rest[i..].find('>').map(|j| i + j + 1);
        match tag_end {
            Some(end) => {
                let tag = rest[i..end].to_lowercase();
                if tag.starts_with("<br") {
                    out.push('\n');
                }
                rest = &rest[end..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
        .trim()
        .to_owned()
}

/// `now`, `5m`, `2h`, `3d`.
pub fn age(time_ms: i64, now_ms: i64) -> String {
    let s = ((now_ms - time_ms) / 1000).max(0);
    if s < 60 {
        "now".into()
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h", s / 3600)
    } else {
        format!("{}d", s / 86_400)
    }
}

/// The body broken into lines of `cols` cells and cut to four of them, with `…` when it was longer.
/// The first line starts after `taken` cells (the sender).
pub fn clip_body(body: &str, cols: usize, taken: usize) -> String {
    let mut lines = haiiro_iced::text::wrapped(body, cols, taken, BODY_LINES + 1);
    if lines.len() > BODY_LINES {
        lines.truncate(BODY_LINES);
        if let Some(last) = lines.last_mut() {
            while haiiro_iced::text::cells(last) >= cols {
                last.pop();
            }
            last.push('…');
        }
    }
    lines.join("\n")
}

/// A toast's body, as it is drawn and measured.
fn toast_body(n: &Notification) -> String {
    let cols = if n.image.is_empty() {
        BODY_COLS
    } else {
        BODY_COLS_ART
    };
    clip_body(&plain(&n.body), cols, 0)
}

/// What should be on screen now: the one being answered, then urgent ones, then the newest.
pub fn wanted(notes: &notifications::State, answering: Option<u32>) -> Vec<&Notification> {
    let mut list: Vec<&Notification> = notes.popups().collect();
    let urgent = |n: &Notification| is_critical(n) || is_permission(n);
    list.sort_by_key(|n| (Some(n.id) != answering, !urgent(n), std::cmp::Reverse(n.time)));
    list
}

/// What is above the toasts in their corner, in pixels: a ringing alarm's window, which is
/// always at the top right.
fn above(corner: &str, ringing: u32) -> i32 {
    if corner.starts_with("bottom") || corner.ends_with("left") {
        0
    } else {
        ringing as i32
    }
}

/// The corner's anchor and margins for a stack at `corner`, under a bar of `bar` pixels.
fn place(corner: &str, bar: i32, ringing: u32) -> (Anchor, Margin) {
    let pad = PAD as i32;
    let (bottom, left) = (corner.starts_with("bottom"), corner.ends_with("left"));
    let mut margin = Margin {
        top: 0,
        right: 0,
        bottom: 0,
        left: 0,
    };
    let vertical = if bottom {
        margin.bottom = 24 - pad;
        Anchor::Bottom
    } else {
        margin.top = bar + 32 + above(corner, ringing) - pad;
        Anchor::Top
    };
    let side = if left {
        margin.left = 24 - pad;
        Anchor::Left
    } else {
        margin.right = 24 - pad;
        Anchor::Right
    };
    (vertical | side, margin)
}

/// A calendar reminder's buttons keep their inks (board AlarmRinging).
fn reminder_ink(app: &str, action: &str) -> Option<Ink> {
    app.to_lowercase().starts_with("remind: ").then_some(())?;
    match action {
        "snooze" => Some(Ink::Gold),
        "open" => Some(Ink::Pine),
        "dismiss" => Some(Ink::Muted),
        _ => None,
    }
}

/// Whether a fullscreen window sits on `output`'s visible workspace.
pub fn fullscreen_on(c: &compositor::State, output: Option<&str>) -> bool {
    let Some(output) = output else { return false };
    c.windows.iter().any(|w| {
        w.is_fullscreen
            && !w.is_minimized
            && w.output.as_deref() == Some(output)
            && c.workspaces
                .iter()
                .any(|ws| Some(ws.id) == w.workspace_id && ws.is_active)
    })
}

impl Notify {
    /// Whether a program captures the screen by itself; the shell's own helpers don't count.
    fn captures(&self, ctx: &Ctx) -> bool {
        use crate::panels::bar::captures;
        captures::marks(
            &ctx.compositor.captures,
            &self.casts,
            &ctx.compositor.windows,
            std::process::id() as i32,
            services::capture_helpers::is_helper,
        )
        .iter()
        .any(|m| matches!(m.stop, captures::Stop::Compositor(_)))
    }

    /// Tell the server what is on the screen and who sees it, when that changed.
    fn look(&mut self, ctx: &Ctx) -> Task<Message> {
        let n = &ctx.config.notifications;
        let fullscreen = n.silent_in_fullscreen
            && fullscreen_on(&ctx.compositor, ctx.compositor.focused_output.as_deref());
        let mut task = Task::none();
        let (mut shared, mut recording) = (false, false);
        if n.silent_while_shared {
            if !self.captures(ctx) {
                self.captured = None;
            } else if self.captured.is_none() {
                self.captured = Some(Instant::now());
                task = Task::perform(crate::panels::common::sleep(LASTS), |()| Message::CaptureLasted);
            }
            recording = self.recorder.recording.is_some();
            shared = self.casts.casts.iter().any(|c| !c.sources.is_empty())
                || self.captured.is_some_and(|t| t.elapsed() >= LASTS);
        }
        if self.notes.situation != (fullscreen, shared, recording) {
            self.send(notifications::Command::Situation {
                fullscreen,
                shared,
                recording,
            });
        }
        task
    }

    // ── the reply line ───────────────────────────────────────────────────────────────────

    /// The toast the reply shortcut answers: the one under the pointer, else the newest that
    /// takes a reply.
    fn answerable(&self) -> Option<u32> {
        let takes = |e: &&Entry| e.shown && e.n.live && e.n.reply.is_some();
        self.entries
            .iter()
            .filter(takes)
            .max_by_key(|e| (Some(e.n.id) == self.hover, e.n.time))
            .map(|e| e.n.id)
    }

    fn answering(&self) -> Option<u32> {
        self.reply.as_ref().map(|r| r.id)
    }

    fn open_reply(&mut self, id: u32, ctx: &Ctx) -> Task<Message> {
        if ctx.locking || !self.takes_reply(id) || self.answering() == Some(id) {
            return Task::none();
        }
        self.close_reply();
        self.reply = Some(Reply {
            id,
            text: String::new(),
            before: self.notes.replied.0,
        });
        self.send(notifications::Command::Pin(id, true));
        Task::batch([self.sync(ctx), crate::panels::common::focus(REPLY_FIELD)])
    }

    /// Whether `id` can be answered: its popup is still there and still takes a reply.
    fn takes_reply(&self, id: u32) -> bool {
        self.notes
            .popups()
            .any(|n| n.id == id && n.live && n.reply.is_some())
    }

    fn close_reply(&mut self) {
        if let Some(r) = self.reply.take() {
            self.send(notifications::Command::Pin(r.id, false));
        }
    }

    /// Bring `entries` in line with what is wanted: new ones queue at the top, the rest are
    /// marked shown or not (a hidden one stays until its close frames played).
    fn sync(&mut self, ctx: &Ctx) -> Task<Message> {
        // the lock takes the keyboard, and a reply that was sent is done
        let (count, id) = self.notes.replied;
        let done = |r: &Reply| ctx.locking || (r.id == id && r.before < count);
        if self.reply.as_ref().is_some_and(done) {
            self.close_reply();
        }
        let answering = self.answering();
        let mut wanted = wanted(&self.notes, answering);
        // An app can close its message while a reply to it is typed (it was read on the phone).
        // The line stays until Escape, or the rest of the sentence would go to the window behind.
        let taken = self
            .entries
            .iter()
            .find(|e| Some(e.n.id) == answering && !wanted.iter().any(|n| n.id == e.n.id))
            .map(|e| e.n.clone());
        if let Some(n) = &taken {
            wanted.insert(0, n);
        }
        // pad mode: the pad bar shows new ones instead; only what needs an answer pops up
        if pp::on(ctx) || self.list_open {
            wanted.retain(|n| is_critical(n) || is_permission(n) || Some(n.id) == answering);
        }
        let ids: Vec<u32> = wanted.iter().take(MAX_SHOWN).map(|n| n.id).collect();
        self.more = wanted.len().saturating_sub(MAX_SHOWN);
        let reduced = ctx.config.motion.reduced;
        for e in &mut self.entries {
            e.shown = ids.contains(&e.n.id);
            if let Some(live) = self.notes.list.iter().find(|n| n.id == e.n.id) {
                e.n = live.clone();
            }
        }
        if reduced {
            self.entries.retain(|e| e.shown);
        }
        for n in wanted.iter().take(MAX_SHOWN).rev() {
            if !self.entries.iter().any(|e| e.n.id == n.id) {
                self.entries.insert(
                    0,
                    Entry {
                        n: (*n).clone(),
                        shown: true,
                    },
                );
            }
        }
        // shown ones in the wanted order; closing ones keep the tail
        self.entries
            .sort_by_key(|e| ids.iter().position(|i| *i == e.n.id).unwrap_or(usize::MAX));
        let mut tasks = Vec::new();
        for e in &self.entries {
            let path = e.n.image.clone();
            if !path.is_empty() && !self.images.contains_key(&path) {
                self.images.insert(path.clone(), None);
                tasks.push(Task::perform(load_art(path.clone()), move |h| {
                    Message::Image(path.clone(), h)
                }));
            }
        }
        // forget pictures no toast shows
        let used: Vec<String> = self.entries.iter().map(|e| e.n.image.clone()).collect();
        self.images.retain(|k, _| used.contains(k));
        Task::batch(tasks)
    }

    fn set_list(&mut self, open: bool, ctx: &Ctx) -> Task<Message> {
        if open == self.list_open {
            return Task::none();
        }
        self.list_open = open;
        let t = self.sync(ctx);
        self.let_go();
        if !open {
            self.bridge = Arc::default();
            return t;
        }
        self.list_mapped = true;
        self.now_ms = now_ms();
        self.send(notifications::Command::MarkAllRead);
        // the surface has no widget tree yet for a focus operation: start on the top card
        let first = pad::listed(self).first().map(|n| pad::card_id(n.id));
        self.pad.set_focus(first);
        t
    }

    /// The new state. A card that goes hands the pad's focus to the one that takes its place.
    fn take(&mut self, s: Arc<notifications::State>, now: Instant) {
        self.refocus(s, now);
        self.recheck();
    }

    fn refocus(&mut self, s: Arc<notifications::State>, now: Instant) {
        let before: Vec<u32> = pad::listed(self).iter().map(|n| n.id).collect();
        self.notes = s;
        let Some(at) = before
            .iter()
            .position(|id| self.pad.is_focused(&pad::card_id(*id)))
        else {
            return;
        };
        let stays = |id: &&u32| self.notes.list.iter().any(|n| n.id == **id);
        if stays(&&before[at]) {
            return;
        }
        let next = before[at..]
            .iter()
            .find(stays)
            .or_else(|| before[..at].iter().rev().find(stays));
        if let Some(id) = next {
            self.pad.set_focus(Some(pad::card_id(*id)));
            self.moved = Some(now);
        }
    }

    /// `cmds` without an A meant for the card that just went.
    fn meant(&self, mut cmds: Vec<kit::Cmd>, now: Instant) -> Vec<kit::Cmd> {
        if self.moved.is_some_and(|t| now.duration_since(t) < SETTLE) {
            cmds.retain(|c| *c != kit::Cmd::A);
        }
        cmds
    }

    /// What `input` asks for, and the card of a session's request it was a tap on. A press that is
    /// let go halfway is neither a tap nor a hold.
    fn pad_input(&mut self, input: kit::Input, now: Instant) -> (Vec<kit::Cmd>, Option<u32>) {
        let cmds = self.pad.input(input, now);
        let cmds = self.meant(cmds, now);
        match input {
            kit::Input::Pressed(kit::Button::A) => {
                self.down = cmds
                    .contains(&kit::Cmd::A)
                    .then(|| pad::asked(self))
                    .flatten()
                    .map(|(card, asked)| Down { card, asked, at: now });
            }
            kit::Input::Released(kit::Button::A) => {
                let tap = self.down.take().filter(|d| now.duration_since(d.at) < TAP);
                let tap = tap
                    .filter(|d| matches!(d.asked, pad::Asked::Request(_)))
                    .map(|d| d.card);
                return (cmds, tap.filter(|c| self.pad.is_focused(&pad::card_id(*c))));
            }
            _ => {}
        }
        (cmds, None)
    }

    /// What a held button asks for by `now`.
    fn pad_tick(&mut self, now: Instant, heard: bool) -> Vec<kit::Cmd> {
        if !heard {
            self.let_go();
        }
        self.pad.tick(now)
    }

    /// Nothing is held any more: the let-go can no longer be heard.
    fn let_go(&mut self) {
        self.pad.release_all();
        self.down = None;
    }

    /// A session's request: its terminal, else the sessions panel.
    fn look_at(&mut self, id: u32, ctx: &Ctx) -> Task<Message> {
        self.send(notifications::Command::Invoke {
            id,
            action: pad::LOOK.into(),
            activation_token: None,
        });
        self.set_list(false, ctx)
    }

    /// What A was held on for the whole second, if the card still asks it. Once for each press.
    fn held(&mut self, card: u32, now: Instant) -> Option<pad::Asked> {
        let down = self.down.take()?;
        let full = down.card == card && now.duration_since(down.at) >= kit::HOLD;
        (full && self.still_asks(&down)).then_some(down.asked)
    }

    fn still_asks(&self, down: &Down) -> bool {
        pad::asked(self).is_some_and(|(card, asked)| card == down.card && asked == down.asked)
    }

    /// Ends a hold whose question went or became another one.
    fn recheck(&mut self) {
        if self.down.as_ref().is_some_and(|d| !self.still_asks(d)) {
            self.let_go();
        }
    }

    /// Allows the request A was held on, through the session service: what goes through a
    /// notification can be answered by whoever serves them. Only the one that was on the card
    /// when A went down, and only while it waits.
    fn allow(&mut self, card: u32, request: String, now: Instant) {
        if !self
            .held(card, now)
            .is_some_and(|q| q == pad::Asked::Request(request.clone()))
        {
            return;
        }
        #[cfg(test)]
        self.allowed.push(request);
        #[cfg(not(test))]
        Handle::<Bridge>::get().send(bridge::Command::Allow(request));
    }

    /// Gives another app's question the answer A was held for, as it was when A went down.
    fn answer(&mut self, card: u32, action: String, now: Instant) {
        if !matches!(self.held(card, now), Some(pad::Asked::Answer { action: a, .. }) if a.identifier == action)
        {
            return;
        }
        self.send(notifications::Command::Invoke {
            id: card,
            action,
            activation_token: None,
        });
    }

    /// The pad's commands: Y clears the list, B closes it.
    fn pad_cmds(&self, cmds: Vec<kit::Cmd>) -> Task<Message> {
        pp::handle(&self.pad, cmds, Message::PadEvent, |cmd| match cmd {
            kit::Cmd::Y => Some(Message::PadClearAll),
            kit::Cmd::B => Some(Message::CloseList),
            _ => None,
        })
    }

    fn send(&mut self, c: notifications::Command) {
        // a panel's test has no bus to serve
        #[cfg(test)]
        self.sent.push(c);
        #[cfg(not(test))]
        self.handle.get_or_insert_with(Handle::get).send(c);
    }

    /// The surface's height: each toast's estimate, the gaps and the "more" line.
    fn height(&self) -> f32 {
        let mut h = 2. * PAD + 4.;
        for (i, e) in self.entries.iter().enumerate() {
            if i > 0 {
                h += haiiro_iced::tokens::TOAST_GAP;
            }
            h += toast_height(&e.n);
            if self.answering() == Some(e.n.id) {
                h += REPLY_H - BUTTONS_H;
            }
        }
        if self.more > 0 {
            h += 6. + 16.;
        }
        h
    }

    fn toast<'a>(&'a self, e: &'a Entry) -> Element<'a, Message> {
        let n = &e.n;
        let critical = is_critical(n);
        let permission = is_permission(n);
        let urgency = if permission {
            Urgency::Needed
        } else if critical {
            Urgency::Critical
        } else {
            Urgency::Normal
        };
        let app = if critical {
            "critical".to_owned()
        } else if n.app_name.is_empty() {
            "system".into()
        } else {
            n.app_name.to_lowercase()
        };
        let title_ink = if permission {
            Ink::Gold
        } else if critical {
            Ink::Love
        } else {
            Ink::Pine
        };
        let mut t = Toast::new(app).urgency(urgency).push(
            row![
                text(Role::Body, n.summary.clone())
                    .ink(title_ink)
                    .truncate()
                    .width(Length::Fill),
                caption(age(n.time, self.now_ms)).ink(Ink::Muted),
            ]
            .spacing(8),
        );
        let body = toast_body(n);
        if !body.is_empty() {
            t = t.body(body);
        }
        if let Some(p) = n.progress {
            t = t.push(progress_bar(p));
        }
        if let Some(Some(h)) = self.images.get(&n.image) {
            t = t.art(
                iced::widget::stack![
                    haiiro_iced::dith(haiiro_iced::dither::Dith::Pine).size(48., 48.),
                    image(h.clone())
                        .width(48)
                        .height(48)
                        .filter_method(image::FilterMethod::Nearest),
                ]
                .width(48)
                .height(48),
            );
        }
        if let Some(r) = self.reply.as_ref().filter(|r| r.id == n.id) {
            return mouse_area(t.push(self.reply_line(n, r))).into();
        }
        if let Some(line) = n.reply.as_ref().filter(|_| n.live) {
            let word = if line.label.trim().is_empty() {
                "reply"
            } else {
                line.label.as_str()
            };
            t = t.action(
                InkButton::new(word.to_lowercase())
                    .foam()
                    .on_press(Message::Reply(n.id)),
            );
        }
        let buttons: Vec<&notifications::Action> =
            n.actions.iter().filter(|a| a.identifier != "default").collect();
        for (i, a) in buttons.iter().enumerate() {
            let ink = if let Some(ink) = reminder_ink(&n.app_name, &a.identifier) {
                ink
            } else if refuses(&a.text) {
                Ink::Love
            } else if i == 0 && (permission || critical) {
                Ink::Gold
            } else if permission {
                Ink::Pine
            } else {
                Ink::Muted
            };
            t = t.action(
                InkButton::new(a.text.clone())
                    .ink(ink)
                    .on_press(Message::Invoke(n.id, a.identifier.clone())),
            );
        }
        if critical || permission {
            t = t.action(InkButton::new("dismiss").muted().on_press(Message::Discard(n.id)));
        }
        mouse_area(haiiro_iced::card(n.id, t).on_press(Message::Click(n.id)))
            .on_enter(Message::Hover(n.id, true))
            .on_exit(Message::Hover(n.id, false))
            .on_right_press(Message::Discard(n.id))
            .into()
    }

    /// The line a reply is typed in, and what is under it.
    fn reply_line<'a>(&'a self, n: &'a Notification, r: &'a Reply) -> Element<'a, Message> {
        let line = n.reply.as_ref();
        let words = |f: fn(&notifications::ReplyLine) -> &str, or: &'a str| {
            line.map(f).filter(|s| !s.trim().is_empty()).unwrap_or(or)
        };
        let failed = self.notes.undelivered.contains(&n.id);
        let closed = !self.takes_reply(n.id);
        let send = if closed {
            InkButton::new("close").muted().on_press(Message::ReplyBack)
        } else {
            InkButton::new(words(|l| &l.submit, "send").to_lowercase())
                .foam()
                .disabled(r.text.trim().is_empty())
                .on_press(Message::ReplySend)
        };
        let under: Element<'a, Message> = if closed {
            caption("can't be sent: this message was closed. your text is still here")
                .ink(Ink::Love)
                .truncate()
                .into()
        } else if failed {
            caption("not sent: the app is gone. your text is still here")
                .ink(Ink::Love)
                .truncate()
                .into()
        } else {
            row![
                haiiro_iced::hint("esc", "back"),
                haiiro_iced::hint("enter", "send")
            ]
            .spacing(16)
            .into()
        };
        column![
            row![
                text(Role::Body, "»").ink(Ink::Rose),
                TextInput::new(&r.text)
                    .boxed()
                    .width(Length::Fill)
                    .placeholder(words(|l| &l.placeholder, ""))
                    .max_len(REPLY_MAX)
                    .id(REPLY_FIELD)
                    .on_input(Message::ReplyText)
                    .on_submit(Message::ReplySend),
                send,
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
            under,
        ]
        .spacing(8)
        .into()
    }
}

/// The progress bar's height: a 14px code line, 4px, the 10px track.
const PROGRESS_H: f32 = 18. + 4. + haiiro_iced::slider::TRACK;

/// The kit's Progress for the `value` hint: `progress  42%`, foam `done` at 100.
pub fn progress_bar<'a, M: 'a>(percent: u8) -> Element<'a, M> {
    let (word, job) = progress_words(percent);
    progress(word, format!("{percent}%"), job)
}

/// The word and the job for a percentage.
pub fn progress_words(percent: u8) -> (&'static str, Job) {
    if percent >= 100 {
        ("done", Job::Done)
    } else {
        ("progress", Job::Running(percent as f32 / 100.))
    }
}

/// A row of buttons and the gap over it.
const BUTTONS_H: f32 = 18. + 6.;
/// The reply line instead of it: the field, the hints and their gaps.
const REPLY_H: f32 = 28. + 8. + 18. + 6.;

/// How tall a toast draws: the frame (40px), the title, the body lines, the buttons.
pub fn toast_height(n: &Notification) -> f32 {
    let lines = toast_body(n).lines().count();
    let mut h = 40. + 18. + lines as f32 * (18. + 6.);
    let has_art = !n.image.is_empty();
    if has_art {
        h = h.max(40. + 48.);
    }
    if n.progress.is_some() {
        h += PROGRESS_H + 6.;
    }
    let buttons = n.actions.iter().any(|a| a.identifier != "default")
        || (n.live && n.reply.is_some())
        || is_critical(n)
        || is_permission(n);
    if buttons {
        h += BUTTONS_H;
    }
    h
}

/// The app's picture: 48x48, cropped to fill, nearest-neighbour like the QML `smooth: false`.
async fn load_art(path: String) -> Option<image::Handle> {
    if !path.starts_with('/') && !path.starts_with("file://") {
        // an icon name: no picture
        return None;
    }
    let img = art::foreign(&path, |img| {
        services::images::fill(&img, 48, 48, ::image::imageops::FilterType::Nearest).to_rgba8()
    })
    .await?;
    Some(image::Handle::from_rgba(
        img.width(),
        img.height(),
        img.into_raw(),
    ))
}

impl Panel for Notify {
    type Message = Message;

    fn name(&self) -> &'static str {
        "notify"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        // pad mode bookkeeping (the core asks for surfaces after every message): the pad
        // bar's crumb
        pp::set_open("notifications", kit::Icon::Bell, self.list_open);
        let mut out = Vec::new();
        if self.list_mapped {
            let keyboard = if self.list_open {
                KeyboardInteractivity::Exclusive
            } else {
                KeyboardInteractivity::None
            };
            out.push(
                Surface::layer(
                    "list",
                    On::Focused,
                    crate::panels::common::fullscreen(Layer::Overlay, keyboard, 0),
                )
                .namespace("notificationList"),
            );
        }
        if self.entries.is_empty() {
            return out;
        }
        let (anchor, margin) = place(
            &ctx.config.notifications.corner,
            pp::bar_height(ctx) as i32,
            face::ringing_height(),
        );
        let keyboard = if self.reply.is_some() && !ctx.locking {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        };
        out.extend([Surface::layer(
            "main",
            On::Focused,
            LayerSpec {
                layer: Layer::Overlay,
                anchor,
                size: LayerSize::px((WIDTH + 2. * PAD) as u32, self.height().ceil() as u32),
                exclusive_zone: Some(0),
                margin: Some(margin),
                keyboard,
                ..Default::default()
            },
        )
        .namespace("notificationPopup")]);
        out
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        if surface.key == "list" {
            return pad::view(self, ctx);
        }
        let reduced = ctx.config.motion.reduced;
        // by id: a toast keeps its field and its frames when another comes in over it
        let stack = haiiro_iced::toast_stack(self.entries.iter().enumerate().map(|(i, e)| {
            let toast = Pixelate::new(self.toast(e), e.shown)
                .index(i)
                .reduced_motion(reduced)
                .on_closed(Message::Closed(e.n.id));
            (e.n.id, toast.into())
        }));
        let mut col = Column::new().push(stack).width(WIDTH);
        if self.more > 0 {
            col = col.push(Space::new().height(6)).push(
                caption(format!("+{} more in the quick panel (Mod+N)", self.more))
                    .ink(Ink::Muted)
                    .right()
                    .width(Length::Fill),
            );
        }
        container(col).padding(PAD).into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Notes(s) => {
                self.take(s, Instant::now());
                self.now_ms = now_ms();
                let t = Task::batch([self.look(ctx), self.sync(ctx)]);
                if self.list_open {
                    // a dismissed card takes its focus with it
                    return Task::batch([t, kit::ensure_focus(&self.pad, Message::PadEvent)]);
                }
                return t;
            }
            Message::Tick => self.now_ms = now_ms(),
            Message::Image(path, h) => {
                if self.images.contains_key(&path) {
                    self.images.insert(path, h);
                }
            }
            Message::Click(id) => {
                let Some(n) = self.entries.iter().find(|e| e.n.id == id).map(|e| e.n.clone()) else {
                    return Task::none();
                };
                if is_critical(&n) || is_permission(&n) {
                    return Task::none();
                }
                if n.has_default_action {
                    self.send(notifications::Command::Invoke {
                        id,
                        action: "default".into(),
                        activation_token: None,
                    });
                } else {
                    self.send(notifications::Command::Discard(vec![id]));
                }
            }
            Message::Discard(id) => self.send(notifications::Command::Discard(vec![id])),
            Message::Invoke(id, action) => self.send(notifications::Command::Invoke {
                id,
                action,
                activation_token: None,
            }),
            Message::Closed(id) => self.entries.retain(|e| e.shown || e.n.id != id),
            Message::Hover(id, true) => self.hover = Some(id),
            // the next toast's enter can come before this one's exit
            Message::Hover(id, false) => {
                if self.hover == Some(id) {
                    self.hover = None;
                }
            }
            Message::Reply(id) => return self.open_reply(id, ctx),
            Message::ReplyText(text) => {
                if let Some(r) = &mut self.reply {
                    r.text = text;
                }
            }
            Message::ReplySend => {
                if let Some(r) = self.reply.clone().filter(|r| !r.text.trim().is_empty())
                    && !ctx.locking
                    && self.takes_reply(r.id)
                {
                    self.send(notifications::Command::Reply {
                        id: r.id,
                        text: r.text,
                    });
                }
            }
            Message::ReplyBack => {
                self.close_reply();
                return self.sync(ctx);
            }
            Message::Casts(s) => {
                self.casts = s;
                return self.look(ctx);
            }
            Message::Recorder(s) => {
                self.recorder = s;
                return self.look(ctx);
            }
            Message::CaptureLasted => return self.look(ctx),
            Message::AlarmRoom => {}
            Message::OpenList(open) => return self.set_list(open, ctx),
            Message::CloseList => return self.set_list(false, ctx),
            Message::ListClosed => {
                if !self.list_open {
                    self.list_mapped = false;
                }
            }
            Message::PadOpen(id) => {
                let has_default = self
                    .notes
                    .list
                    .iter()
                    .find(|n| n.id == id)
                    .is_some_and(|n| n.has_default_action);
                if has_default {
                    self.send(notifications::Command::Invoke {
                        id,
                        action: "default".into(),
                        activation_token: None,
                    });
                    return self.set_list(false, ctx);
                }
                self.send(notifications::Command::Discard(vec![id]));
            }
            Message::Pad(input) => {
                if !self.list_open {
                    return Task::none();
                }
                let (cmds, tap) = self.pad_input(input, Instant::now());
                let t = self.pad_cmds(cmds);
                return match tap {
                    Some(card) => Task::batch([t, self.look_at(card, ctx)]),
                    None => t,
                };
            }
            Message::PadTick(now) => {
                let cmds = self.pad_tick(now, pp::heard(ctx));
                return self.pad_cmds(cmds);
            }
            Message::PadEvent(e) => self.pad.apply(e, Instant::now()),
            Message::PadLook(id) => return self.look_at(id, ctx),
            Message::PadAllow(card, request) => {
                if !ctx.locking {
                    self.allow(card, request, Instant::now());
                }
            }
            Message::PadAnswer(card, action) => {
                if !ctx.locking {
                    self.answer(card, action, Instant::now());
                }
            }
            Message::Bridge(s) => {
                self.bridge = s;
                self.recheck();
            }
            Message::PadClearAll => self.send(notifications::Command::DiscardAll),
            Message::Gamepad(_) => {
                // toasts give way to the pad bar in pad mode, and come back after
                let t = self.sync(ctx);
                if !pp::heard(ctx) {
                    self.let_go();
                }
                if self.list_open {
                    return Task::batch([t, kit::ensure_focus(&self.pad, Message::PadEvent)]);
                }
                return t;
            }
        }
        Task::none()
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.reply.is_some() {
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::ReplyBack),
                _ => None,
            })
        } else if self.list_open {
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    ..
                }) => Some(Message::CloseList),
                _ => None,
            })
        } else {
            Subscription::none()
        }
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &[
            "notificationsToggle",
            "notificationsOpen",
            "notificationsClose",
            "notificationReply",
        ]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        match name {
            "notificationsToggle" => self.set_list(!self.list_open, ctx),
            "notificationsOpen" => self.set_list(true, ctx),
            "notificationsClose" => self.set_list(false, ctx),
            "notificationReply" => match self.answerable() {
                Some(id) => self.open_reply(id, ctx),
                None => Task::none(),
            },
            _ => Task::none(),
        }
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(on) => {
                if *on {
                    self.now_ms = now_ms();
                } else {
                    self.entries.clear();
                    self.handle = None;
                    self.reply = None;
                    self.list_open = false;
                    self.list_mapped = false;
                }
                Task::none()
            }
            // fullscreen came or went, or the config changed
            Event::Compositor(_) | Event::Config => Task::batch([self.look(ctx), self.sync(ctx)]),
            Event::Outputs => Task::none(),
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![
            services::watch::<notifications::Notifications>(ctx).map(Message::Notes),
            face::watch().map(|_| Message::AlarmRoom),
            Subscription::batch([
                pp::watch(ctx).map(Message::Gamepad),
                pp::input(ctx, self.list_open).map(Message::Pad),
            ]),
        ];
        if ctx.config.notifications.silent_while_shared {
            subs.push(services::watch::<Casts>(ctx).map(Message::Casts));
            subs.push(services::watch::<Recorder>(ctx).map(Message::Recorder));
        }
        if self.list_open {
            subs.push(self.pad.subscription().map(Message::PadTick));
            // a request's card needs it; this list doesn't start it
            if Handle::<Bridge>::is_running() {
                subs.push(services::watch::<Bridge>(ctx).map(Message::Bridge));
            }
            subs.push(iced::time::every(Duration::from_secs(15)).map(|_| Message::Tick));
        }
        // the ages only move while toasts show
        if !self.entries.is_empty() {
            subs.push(iced::time::every(Duration::from_secs(15)).map(|_| Message::Tick));
        }
        Subscription::batch(subs)
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
