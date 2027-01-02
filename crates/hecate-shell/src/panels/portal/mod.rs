//! `portal`: the dialogs Crossroads (the portal backend) asks the person through the shell,
//! drawn after the D0 boards PortalDialogs and PortalControl: one gold window over the heavy
//! veil on the focused output, one at a time (the core queues them and holds them while the
//! session is locked, see [`crate::core::portal`]).
//!
//! | Kind | Asked for | Keys |
//! | --- | --- | --- |
//! | `access` | a permission (camera, location, ...) | y allow, n deny, Esc |
//! | `app_chooser` | which program opens a file or link | j k row, 1-9 pick, a always, Enter open, Esc |
//! | `shortcuts` | global shortcuts an app wants | j k row, Enter then the chord, Del leave unbound, y bind, n none |
//! | `background` | an app that keeps running with no window | y let it run, n close it, r remember, Esc |
//! | `wallpaper` | an app that sets the wallpaper | y set it, n keep mine, d dither, s screen, Esc |
//! | `remote_desktop` | a program that wants to drive this computer ([`remote`]) | j k row, space tick, s screen, r remember, y allow, n deny, Esc |
//! | `input_capture` | a program that takes the input at a screen edge ([`remote`]) | y allow, n deny, Esc |
//!
//! Every dialog says who asks and for what, and never answers for the person: a click on the
//! veil does nothing. The wallpaper is set here (copied into the wallpaper folder, then the
//! same config keys the picker writes) before the answer goes back.

pub mod chord;
pub mod question;
pub mod remote;
mod view;

use std::path::{Path, PathBuf};

use haiiro_iced::iced;
use iced::advanced::image::Handle;
use iced::keyboard::{self, Key, Modifiers, key::Named, key::Physical};
use iced::widget::{container, stack};
use iced::{Element, Length, Subscription, Task, event};
use serde_json::Value;

use crate::core::arm::May;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::panels::common;
use haiiro_iced::tokens::BAR_HEIGHT;
use question::{Kind, Question};

/// The preview's size in the wallpaper dialog, in logical pixels.
pub const PREVIEW: (f32, f32) = (240., 150.);

#[derive(Debug, Clone)]
pub enum Message {
    /// y, or the gold button.
    Yes,
    /// n, or the love button.
    No,
    /// Esc: closed without deciding.
    Cancel,
    /// A key went down: key, modifiers, captured, physical key, repeat.
    Key(Key, Modifiers, bool, Physical, bool),
    /// The end of the dialog's words came on screen, or left it.
    Seen(bool),
    /// The question is on screen.
    Drawn,
    /// A key went up.
    KeyUp(Physical),
    /// access: a choice's new value.
    Choice(usize, String),
    /// app chooser: the cursor, `always`.
    Pick(usize),
    Always(bool),
    /// shortcuts: the cursor, listen for a row's chord, leave a row unbound.
    Row(usize),
    Listen(usize),
    Unbind(usize),
    /// background: remember the answer.
    Remember(bool),
    /// wallpaper: where (0 every screen, then the outputs), dither, a preview of a picture
    /// (dithered or not, nothing when it can't be read), set.
    Place(usize),
    Dither(bool),
    Preview(String, bool, Option<Handle>),
    Applied(String, Result<(), String>),
    /// remote: tick or untick a row (and put the cursor on it).
    Tick(usize),
    Closed,
}

/// The dialog's scrolling body, and the list inside it.
const MIDDLE: &str = "portal-middle";
const LIST: &str = "portal-list";
/// A row of the lists (chooser, shortcuts).
const ROW: f32 = 28.;

#[derive(Default)]
pub struct Portal {
    /// The question being asked; kept while the window pixelates out.
    pub shown: Option<Question>,
    /// It still waits for the person (false while pixelating out).
    pub active: bool,
    mapped: bool,
    /// Setting the wallpaper: the buttons wait.
    busy: bool,
    /// That work, so that it ends with its question.
    job: Option<iced::task::Handle>,
    /// Answers wait until the person can have read the dialog (X2 #1).
    pub arm: crate::core::arm::Arm,
    /// The end of the dialog's words is on screen; until it is, nothing says yes.
    pub seen: bool,
    /// Counts the questions, so each one is looked at afresh.
    asked: u64,
    /// Answers given, for the tests (the core's list is shared by every test).
    #[cfg(test)]
    pub sent: Vec<(String, Value)>,
}

impl Portal {
    /// Send the answer and let the window go.
    fn answer(&mut self, answer: Value) -> Task<Message> {
        if let Some(q) = &self.shown
            && self.active
        {
            #[cfg(test)]
            self.sent.push((q.id.clone(), answer.clone()));
            crate::core::portal::answer(&q.id, answer);
            self.active = false;
        }
        Task::none()
    }

    /// Nothing is drawn under the lock: a question that was up is looked at afresh once it is back,
    /// and one that is over has no window left to pixelate out.
    fn under_the_lock(&mut self, ctx: &Ctx) {
        if ctx.locking || ctx.compositor.session_locked {
            self.arm.start();
            self.seen = false;
            if !self.active {
                self.mapped = false;
                self.shown = None;
            }
        }
    }

    fn decide(&mut self, yes: Option<bool>, ctx: &Ctx) -> Task<Message> {
        if !self.active || self.busy {
            return Task::none();
        }
        // only a yes waits for the arm: cancelling or refusing is always safe
        if yes == Some(true) && !self.arm.ready() {
            return Task::none();
        }
        let Some(q) = &self.shown else { return Task::none() };
        // Nor is what wasn't shown said yes to. "close it" ends a program, so it waits too.
        let says = yes == Some(true) || (yes == Some(false) && matches!(q.kind, Kind::Background(_)));
        if says && !self.seen {
            return crate::panels::common::more(MIDDLE);
        }
        let answer = match &q.kind {
            Kind::Access(a) => question::access_answer(a, yes == Some(true)),
            Kind::Chooser(c) => question::chooser_answer(c, yes == Some(true)),
            Kind::Shortcuts(s) => question::shortcuts_answer(s, yes == Some(true)),
            Kind::Background(b) => question::background_answer(b, yes),
            Kind::Remote(r) => {
                // allowing nothing isn't an answer: tick something or deny
                if yes == Some(true) && r.nothing() {
                    return Task::none();
                }
                r.answer(yes == Some(true))
            }
            Kind::Capture(c) => c.answer(yes == Some(true)),
            Kind::Wallpaper(w) => {
                if yes == Some(true) && w.unreadable() {
                    return Task::none();
                }
                if yes == Some(true) {
                    self.busy = true;
                    let id = q.id.clone();
                    let job = set_wallpaper(w.clone(), ctx.config.background.source.clone());
                    let (task, handle) =
                        Task::perform(job, move |r| Message::Applied(id.clone(), r)).abortable();
                    self.job = Some(handle);
                    return task;
                }
                question::wallpaper_answer(w, false)
            }
        };
        self.answer(answer)
    }

    fn handle(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Seen(seen) => {
                self.seen = seen;
                Task::none()
            }
            Message::Drawn => {
                // said once for each window it comes up in, so it was not in sight before
                self.arm.start();
                self.arm.drawn();
                Task::none()
            }
            Message::Yes if !self.arm.may_click() => Task::none(),
            Message::Yes => self.decide(Some(true), ctx),
            Message::No => self.decide(Some(false), ctx),
            Message::Cancel => self.decide(None, ctx),
            Message::Key(key, mods, captured, physical, repeat) => {
                // every key goes through the arm, so keys held from before are known
                if captured {
                    self.arm.press(&physical, repeat);
                    return Task::none();
                }
                let may = self.arm.answer(&key, &physical, repeat, self.answers(&key, mods));
                self.key(key, mods, may, ctx)
            }
            Message::KeyUp(physical) => {
                self.arm.release(&physical);
                Task::none()
            }
            Message::Closed => {
                if !self.active {
                    self.mapped = false;
                    self.shown = None;
                }
                Task::none()
            }
            Message::Applied(id, r) => {
                let Some(q) = &mut self.shown else {
                    return Task::none();
                };
                if q.id != id || !self.active {
                    return Task::none();
                }
                self.busy = false;
                let Kind::Wallpaper(w) = &mut q.kind else {
                    return Task::none();
                };
                match r {
                    Ok(()) => {
                        let a = question::wallpaper_answer(w, true);
                        self.answer(a)
                    }
                    Err(e) => {
                        w.error = e;
                        Task::none()
                    }
                }
            }
            Message::Preview(path, dithered, picture) => {
                if let Some(Question {
                    kind: Kind::Wallpaper(w),
                    ..
                }) = &mut self.shown
                    && w.path == path
                {
                    if dithered {
                        w.dithered = Some(picture);
                    } else {
                        w.plain = Some(picture);
                    }
                }
                Task::none()
            }
            other => {
                self.edit(other);
                Task::none()
            }
        }
    }

    /// The controls inside a dialog.
    fn edit(&mut self, message: Message) {
        let Some(q) = &mut self.shown else { return };
        match (&mut q.kind, message) {
            (Kind::Access(a), Message::Choice(i, v)) => {
                if let Some(c) = a.choices.get_mut(i) {
                    c.value = v;
                }
            }
            (Kind::Chooser(c), Message::Pick(i)) => {
                if i < c.apps.len() {
                    c.cursor = i;
                }
            }
            (Kind::Chooser(c), Message::Always(on)) => c.always = on,
            (Kind::Shortcuts(s), Message::Row(i)) => {
                if i < s.rows.len() {
                    s.cursor = i;
                    s.listening = false;
                }
            }
            (Kind::Shortcuts(s), Message::Listen(i)) => {
                if i < s.rows.len() {
                    s.cursor = i;
                    s.listening = true;
                }
            }
            (Kind::Shortcuts(s), Message::Unbind(i)) => {
                if let Some(r) = s.rows.get_mut(i) {
                    r.key.clear();
                    r.error.clear();
                    r.changed = true;
                }
                s.listening = false;
            }
            (Kind::Background(b), Message::Remember(on)) => b.remember = on,
            (Kind::Wallpaper(w), Message::Place(i)) => {
                if i <= w.outputs.len() {
                    w.place = i;
                }
            }
            (Kind::Wallpaper(w), Message::Dither(on)) => w.dither = on,
            (Kind::Remote(r), Message::Tick(i)) => r.tick(i),
            (Kind::Remote(r), Message::Remember(on)) => r.remember = on,
            _ => {}
        }
    }

    /// Whether this key says yes or no to what is asked now.
    fn answers(&self, key: &Key, mods: Modifiers) -> bool {
        let Some(q) = &self.shown else { return false };
        if !plain_mods(mods) || matches!(&q.kind, Kind::Shortcuts(s) if s.listening) {
            return false;
        }
        match key.as_ref() {
            Key::Character(c) => c.eq_ignore_ascii_case("y") || c.eq_ignore_ascii_case("n"),
            Key::Named(Named::Enter) => matches!(q.kind, Kind::Chooser(_)),
            _ => false,
        }
    }

    /// `may`: what this press may say ([`Arm::answer`](crate::core::arm::Arm::answer)). What makes an
    /// answer last ("remember", "always") waits like a yes.
    fn key(&mut self, key: Key, mods: Modifiers, may: May, ctx: &Ctx) -> Task<Message> {
        if !self.active {
            return Task::none();
        }
        let Some(q) = &mut self.shown else {
            return Task::none();
        };
        let ch = match &key {
            Key::Character(c) => c.as_str().to_ascii_lowercase(),
            _ => String::new(),
        };
        let plain = plain_mods(mods);
        let esc = key == Key::Named(Named::Escape);
        let enter = key == Key::Named(Named::Enter);
        let down = ch == "j" || key == Key::Named(Named::ArrowDown);
        let up = ch == "k" || key == Key::Named(Named::ArrowUp);
        match &mut q.kind {
            Kind::Shortcuts(s) if s.listening => {
                if esc && mods.is_empty() {
                    s.listening = false;
                    return Task::none();
                }
                if is_modifier(&key) {
                    return Task::none();
                }
                let row = &mut s.rows[s.cursor];
                match chord::chord(&key, mods) {
                    Ok(k) => {
                        row.key = k;
                        row.error.clear();
                        row.changed = true;
                    }
                    Err(e) => row.error = e,
                }
                s.listening = false;
                // another row with the same keys loses them: one key, one shortcut
                let (cursor, key) = (s.cursor, s.rows[s.cursor].key.clone());
                for (i, r) in s.rows.iter_mut().enumerate() {
                    if i != cursor && !key.is_empty() && r.key == key {
                        r.key.clear();
                        r.changed = true;
                    }
                }
                return Task::none();
            }
            Kind::Shortcuts(s) if plain => {
                if down {
                    s.cursor = (s.cursor + 1).min(s.rows.len().saturating_sub(1));
                    return follow(MIDDLE, s.cursor);
                } else if up {
                    s.cursor = s.cursor.saturating_sub(1);
                    return follow(MIDDLE, s.cursor);
                } else if enter && !s.rows.is_empty() {
                    s.listening = true;
                } else if matches!(key, Key::Named(Named::Delete | Named::Backspace)) {
                    let i = s.cursor;
                    self.edit(Message::Unbind(i));
                } else if ch == "y" {
                    return if may.yes {
                        self.decide(Some(true), ctx)
                    } else {
                        Task::none()
                    };
                } else if (ch == "n" && may.no) || esc {
                    return self.decide(Some(false), ctx);
                }
                return Task::none();
            }
            Kind::Chooser(c) if plain => {
                if down {
                    c.cursor = (c.cursor + 1).min(c.apps.len().saturating_sub(1));
                    return follow(LIST, c.cursor);
                } else if up {
                    c.cursor = c.cursor.saturating_sub(1);
                    return follow(LIST, c.cursor);
                } else if let Some(n) = ch.parse::<usize>().ok().filter(|n| (1..=9).contains(n)) {
                    if n <= c.apps.len() {
                        c.cursor = n - 1;
                        return follow(LIST, c.cursor);
                    }
                } else if ch == "a" {
                    c.always ^= may.yes;
                } else if enter || ch == "y" {
                    return if may.yes {
                        self.decide(Some(true), ctx)
                    } else {
                        Task::none()
                    };
                } else if esc || (ch == "n" && may.no) {
                    return self.decide(None, ctx);
                }
                return Task::none();
            }
            Kind::Background(b) if plain && ch == "r" => {
                b.remember ^= may.yes;
                return Task::none();
            }
            Kind::Wallpaper(w) if plain && ch == "d" => {
                w.dither = !w.dither;
                return Task::none();
            }
            Kind::Wallpaper(w) if plain && ch == "s" => {
                w.place = (w.place + 1) % (w.outputs.len() + 1);
                return Task::none();
            }
            Kind::Remote(r) if plain && (down || up) => {
                r.step(down);
                return Task::none();
            }
            Kind::Remote(r) if plain && key == Key::Named(Named::Space) => {
                let i = r.cursor;
                r.tick(i);
                return Task::none();
            }
            Kind::Remote(r) if plain && ch == "s" => {
                r.next_screen();
                return Task::none();
            }
            Kind::Remote(r) if plain && ch == "r" && r.persist > 0 => {
                r.remember ^= may.yes;
                return Task::none();
            }
            _ => {}
        }
        if !plain {
            return Task::none();
        }
        if ch == "y" {
            if may.yes {
                self.decide(Some(true), ctx)
            } else {
                Task::none()
            }
        } else if ch == "n" {
            // "close it" ends a program, so it waits like a yes
            let ends = matches!(self.shown.as_ref().map(|q| &q.kind), Some(Kind::Background(_)));
            let may = if ends { may.yes } else { may.no };
            if may {
                self.decide(Some(false), ctx)
            } else {
                Task::none()
            }
        } else if esc {
            self.decide(None, ctx)
        } else {
            Task::none()
        }
    }

    fn ask(&mut self, id: &str, q: &Value, ctx: &Ctx) -> Task<Message> {
        let outputs: Vec<String> = ctx.outputs.iter().cloned().collect();
        let Some(mut question) = Question::read(id, q, &outputs) else {
            tracing::warn!("portal: a question this panel can't read: {q}");
            #[cfg(test)]
            self.sent
                .push((id.to_owned(), serde_json::json!({ "response": 2 })));
            crate::core::portal::answer(id, serde_json::json!({ "response": 2 }));
            return Task::none();
        };
        let mut task = Task::none();
        if let Kind::Wallpaper(w) = &mut question.kind {
            w.dither = ctx.config.background.dither;
            let (pw, ph) = (PREVIEW.0 as u32 * 2, PREVIEW.1 as u32 * 2);
            task = Task::batch([false, true].map(|dithered| {
                let path = w.path.clone();
                Task::perform(
                    crate::panels::wallpapers::preview(path.clone(), dithered, pw, ph),
                    move |picture| Message::Preview(path.clone(), dithered, picture),
                )
            }));
        }
        self.shown = Some(question);
        self.seen = false;
        self.asked += 1;
        self.active = true;
        self.mapped = true;
        self.busy = false;
        // the router calls this when the dialog is shown, also for a question held behind the lock
        self.arm.start();
        task
    }
}

/// Scrolls `id` so the row `cursor` is in view, a row above where there is one. In the
/// dialog's body the rows start a few lines down, so the row lands that much lower.
fn follow<M: 'static>(id: &'static str, cursor: usize) -> Task<M> {
    iced::widget::operation::scroll_to(
        iced::widget::Id::new(id),
        iced::widget::operation::AbsoluteOffset {
            x: 0.,
            y: cursor.saturating_sub(1) as f32 * ROW,
        },
    )
}

fn plain_mods(mods: Modifiers) -> bool {
    !(mods.control() || mods.alt() || mods.logo())
}

fn is_modifier(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(
            Named::Shift
                | Named::Control
                | Named::Alt
                | Named::Super
                | Named::Meta
                | Named::Hyper
                | Named::AltGraph
                | Named::CapsLock
                | Named::NumLock
        )
    )
}

/// Where a picture from an app goes: the wallpaper folder, under its own name, or with `-2`,
/// `-3`... when another picture has it. The same picture again is used as it is.
pub fn destination(dir: &Path, src: &Path) -> PathBuf {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "wallpaper".into());
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_owned(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let same = |p: &Path| match (std::fs::metadata(p), std::fs::metadata(src)) {
        (Ok(a), Ok(b)) if a.len() == b.len() => std::fs::read(p).ok() == std::fs::read(src).ok(),
        _ => false,
    };
    for n in 1.. {
        let candidate = if n == 1 {
            dir.join(&name)
        } else {
            dir.join(format!("{stem}-{n}{ext}"))
        };
        if !candidate.exists() || same(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

/// Copy the picture into the wallpaper folder and set it, as the picker does.
async fn set_wallpaper(w: question::Wallpaper, source: String) -> Result<(), String> {
    use crate::services::wallpapers as wp;
    use serde_json::json;
    let src = PathBuf::from(&w.path);
    let dir = wp::folder();
    let dest = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let dest = destination(&dir, &src);
        if !dest.exists() {
            let tmp = dest.with_extension("part");
            std::fs::copy(&src, &tmp).map_err(|e| format!("copying {}: {e}", src.display()))?;
            std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
        }
        Ok(dest)
    })
    .await
    .map_err(|e| e.to_string())??;
    let path = dest.to_string_lossy().into_owned();
    common::set_config("background.mode", json!("wallpaper"));
    common::set_config("background.dither", json!(w.dither));
    if source != "folder" {
        common::set_config("background.source", json!("folder"));
    }
    match w.place {
        0 => {
            common::set_config("background.perMonitor", json!(false));
            wp::apply(&path);
        }
        n => {
            let Some(output) = w.outputs.get(n - 1) else {
                return Err("that screen is gone".into());
            };
            let config = crate::config::Store::load(&crate::config::path())
                .map(|s| s.config().clone())
                .map_err(|e| e.to_string())?;
            if config.background.wallpaper_path.is_empty() {
                wp::apply(&path);
            }
            common::set_config("background.perMonitor", json!(true));
            wp::apply_to_monitor(&config, output, &path);
        }
    }
    Ok(())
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

impl Panel for Portal {
    type Message = Message;

    fn name(&self) -> &'static str {
        "portal"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        if !self.mapped || ctx.locking {
            return vec![];
        }
        let keyboard = if self.active {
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
        let Some(q) = &self.shown else {
            return iced::widget::Space::new().into();
        };
        // each question's own buttons: one held down on the question before doesn't answer this one
        let window =
            haiiro_iced::by_id([(self.asked, view::dialog(q, ctx, self.busy, self.asked, self.seen))]);
        stack([
            common::veil(true, None),
            container(
                haiiro_iced::Pixelate::new(common::drawn(window, self.asked, Message::Drawn), self.active)
                    .reduced_motion(common::reduced_motion(ctx))
                    .on_closed(Message::Closed),
            )
            .center(Length::Fill)
            .into(),
        ])
        .into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        let task = self.handle(message, ctx);
        self.under_the_lock(ctx);
        // the pad drives nothing behind the dialog
        crate::services::gamepad::block("portal", self.active);
        task
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        self.under_the_lock(ctx);
        if let Event::Enabled(false) = event {
            self.mapped = false;
            self.shown = None;
            self.active = false;
            if let Some(job) = self.job.take() {
                job.abort();
            }
            crate::services::gamepad::block("portal", false);
        }
        Task::none()
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.active {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn portal_kinds(&self) -> &'static [&'static str] {
        question::KINDS
    }

    fn portal_ask(&mut self, id: &str, q: &Value, ctx: &Ctx) -> Task<Message> {
        let task = self.ask(id, q, ctx);
        crate::services::gamepad::block("portal", self.active);
        task
    }

    fn portal_update(&mut self, id: &str, changes: &Value, _: &Ctx) -> Task<Message> {
        if let Some(q) = &mut self.shown
            && q.id == id
        {
            // another app is marked than the one the person was looking at
            if q.update(changes) {
                self.arm.start();
                self.arm.drawn();
            }
        }
        Task::none()
    }

    fn portal_close(&mut self, id: &str, _: &Ctx) -> Task<Message> {
        if self.shown.as_ref().is_some_and(|q| q.id == id) {
            self.active = false;
            self.busy = false;
            if let Some(job) = self.job.take() {
                job.abort();
            }
            crate::services::gamepad::block("portal", false);
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests;
