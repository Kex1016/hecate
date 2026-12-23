//! `notify`: the notification popups (`modules/ii/notificationPopup/`). A stack of notify
//! windows under the bar, top right of the focused output, 420px wide. At most three show,
//! urgent first, then newest; the rest are counted under the stack. Critical ones (love) and
//! permission requests (gold) stay until answered; the rest follow the server's timeout.
//!
//! Do-not-disturb and a fullscreen window on the output (`notifications.silentInFullscreen`)
//! hold every toast back; held-back notifications wait in the quick panel.
//!
//! A notification with the `value` hint (a copy, a download) draws its progress bar under the
//! body; the app replacing it moves the bar without counting a new unread one.
//!
//! Switching `notify` on starts the notification server ([`notifications`]), which takes
//! `org.freedesktop.Notifications`.

pub mod pad;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::slider::{Job, progress};
use haiiro_iced::{Ink, Role};
use haiiro_iced::{InkButton, Pixelate, Toast, Urgency, caption, text, toast_stack};
use iced::widget::{Column, Space, container, image, mouse_area, row};
use iced::{Element, Length, Subscription, Task};

use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::KeyboardInteractivity;
use crate::core::surfaces::{Anchor, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey};
use crate::ipc::compositor;
use crate::panels::pad as pp;
use crate::services::notifications::{self, Notification};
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

#[derive(Debug, Clone)]
pub enum Message {
    Notes(Arc<notifications::State>),
    Tick,
    Image(String, Option<image::Handle>),
    /// Left click on the card.
    Click(u32),
    /// Right click: gone.
    Discard(u32),
    Invoke(u32, String),
    Closed(u32),
    // the pad list (plan part 5)
    OpenList(bool),
    CloseList,
    ListClosed,
    /// A on a card: its default action, else it goes.
    PadOpen(u32),
    PadClearAll,
    Pad(kit::Input),
    PadTick(Instant),
    PadEvent(kit::Event),
    Gamepad(Arc<crate::services::gamepad::State>),
}

#[derive(Debug, Clone)]
struct Entry {
    /// A snapshot, so the close frames still have something to draw after the server dropped it.
    n: Notification,
    shown: bool,
}

#[derive(Default)]
pub struct Notify {
    notes: Arc<notifications::State>,
    entries: Vec<Entry>,
    images: HashMap<String, Option<image::Handle>>,
    now_ms: i64,
    more: usize,
    handle: Option<Handle<notifications::Notifications>>,
    /// The pad list (square menu's bell cell).
    pub list_open: bool,
    list_mapped: bool,
    pub pad: kit::Pad,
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

/// What should be on screen now: urgent first, then newest. `None` when muted.
pub fn wanted(notes: &notifications::State, muted: bool) -> Vec<&Notification> {
    if muted {
        return Vec::new();
    }
    let mut list: Vec<&Notification> = notes.popups().collect();
    let urgent = |n: &Notification| is_critical(n) || is_permission(n);
    list.sort_by(|a, b| urgent(b).cmp(&urgent(a)).then(b.time.cmp(&a.time)));
    list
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
    fn muted(&self, ctx: &Ctx) -> bool {
        self.notes.silent
            || (ctx.config.notifications.silent_in_fullscreen
                && fullscreen_on(&ctx.compositor, ctx.compositor.focused_output.as_deref()))
    }

    /// Bring `entries` in line with what is wanted: new ones queue at the top, the rest are
    /// marked shown or not (a hidden one stays until its close frames played).
    fn sync(&mut self, ctx: &Ctx) -> Task<Message> {
        let muted = self.muted(ctx);
        let mut wanted = wanted(&self.notes, muted);
        // pad mode: the pad bar shows new ones instead; only what needs an answer pops up
        if pp::on(ctx) || self.list_open {
            wanted.retain(|n| is_critical(n) || is_permission(n));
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
        if !open {
            return t;
        }
        self.list_mapped = true;
        self.now_ms = now_ms();
        self.send(notifications::Command::MarkAllRead);
        self.pad.release_all();
        // the surface has no widget tree yet for a focus operation: start on the top card
        let first = pad::listed(self).first().map(|n| pad::card_id(n.id));
        self.pad.set_focus(first);
        t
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
        let buttons: Vec<&notifications::Action> =
            n.actions.iter().filter(|a| a.identifier != "default").collect();
        for (i, a) in buttons.iter().enumerate() {
            let lower = a.text.to_lowercase();
            let ink = if ["deny", "refuse", "reject", "no", "block"]
                .iter()
                .any(|w| lower.starts_with(w))
            {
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
        mouse_area(t)
            .on_press(Message::Click(n.id))
            .on_right_press(Message::Discard(n.id))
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
    let buttons = n.actions.iter().any(|a| a.identifier != "default") || is_critical(n) || is_permission(n);
    if buttons {
        h += 18. + 6.;
    }
    h
}

/// The app's picture: 48x48, cropped to fill, nearest-neighbour like the QML `smooth: false`.
async fn load_art(path: String) -> Option<image::Handle> {
    let path = path.strip_prefix("file://").unwrap_or(&path).to_owned();
    if !path.starts_with('/') {
        // an icon name: no picture
        return None;
    }
    services::hub::runtime()
        .spawn_blocking(move || {
            let img = ::image::open(&path).ok()?;
            let img = img
                .resize_to_fill(48, 48, ::image::imageops::FilterType::Nearest)
                .to_rgba8();
            Some(image::Handle::from_rgba(
                img.width(),
                img.height(),
                img.into_raw(),
            ))
        })
        .await
        .ok()
        .flatten()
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
        let bar = pp::bar_height(ctx) as i32;
        out.extend([Surface::layer(
            "main",
            On::Focused,
            LayerSpec {
                layer: Layer::Overlay,
                anchor: Anchor::Top | Anchor::Right,
                size: LayerSize::px((WIDTH + 2. * PAD) as u32, self.height().ceil() as u32),
                exclusive_zone: Some(0),
                margin: Some(Margin {
                    top: bar + 32 - PAD as i32,
                    right: 24 - PAD as i32,
                    bottom: 0,
                    left: 0,
                }),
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
        let toasts = self.entries.iter().enumerate().map(|(i, e)| {
            Pixelate::new(self.toast(e), e.shown)
                .index(i)
                .reduced_motion(reduced)
                .on_closed(Message::Closed(e.n.id))
                .into()
        });
        let mut col = Column::new().push(toast_stack(toasts)).width(WIDTH);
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
                self.notes = s;
                self.now_ms = now_ms();
                let t = self.sync(ctx);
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
                let cmds = self.pad.input(input, Instant::now());
                return self.pad_cmds(cmds);
            }
            Message::PadTick(now) => {
                let cmds = self.pad.tick(now);
                return self.pad_cmds(cmds);
            }
            Message::PadEvent(e) => self.pad.apply(e, Instant::now()),
            Message::PadClearAll => self.send(notifications::Command::DiscardAll),
            Message::Gamepad(_) => {
                // toasts give way to the pad bar in pad mode, and come back after
                let t = self.sync(ctx);
                if self.list_open {
                    return Task::batch([t, kit::ensure_focus(&self.pad, Message::PadEvent)]);
                }
                return t;
            }
        }
        Task::none()
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.list_open {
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
        &["notificationsToggle", "notificationsOpen", "notificationsClose"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        match name {
            "notificationsToggle" => self.set_list(!self.list_open, ctx),
            "notificationsOpen" => self.set_list(true, ctx),
            "notificationsClose" => self.set_list(false, ctx),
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
                    self.list_open = false;
                    self.list_mapped = false;
                }
                Task::none()
            }
            // fullscreen came or went, or the config changed
            Event::Compositor(_) | Event::Config => self.sync(ctx),
            Event::Outputs => Task::none(),
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![
            services::watch::<notifications::Notifications>(ctx).map(Message::Notes),
            Subscription::batch([
                pp::watch(ctx).map(Message::Gamepad),
                pp::input(ctx, self.list_open).map(Message::Pad),
            ]),
        ];
        if self.list_open {
            subs.push(self.pad.subscription().map(Message::PadTick));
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
