//! `claudeFailToast`: the toast for a long command that failed while you were elsewhere
//! (`modules/ii/claude/FailToast.qml` around `ClaudeFailToastWidget.qml`).
//!
//! The shell's nushell hook writes `failed-command.json` (`command`, `status`, `durationMs`,
//! `cwd`, `output`); this shows it top right, under the Claude toasts, until it is dismissed.
//! Nothing goes to Claude before the "ask claude" press, and "sent" lists exactly what that
//! press sends.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures::{SinkExt, Stream};
use haiiro_iced::iced;
use haiiro_iced::shell::code_block;
use haiiro_iced::text::seg;
use haiiro_iced::tokens::{BAR_HEIGHT, TOAST_WIDTH};
use haiiro_iced::{Ink, InkButton, Pixelate, Role, Toast, Urgency, caption, text, toast_stack};
use iced::widget::{Column, container};
use iced::{Element, Length, Subscription, Task};
use notify::event::ModifyKind;
use notify::{EventKind, RecursiveMode, Watcher};
use serde_json::Value;

use super::format;
use super::sessions::TOAST_CELLS;
use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::{Anchor, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey};
use crate::panels::common;
use crate::panels::widgets::state::{home, state_dir};
use crate::services::claude::runner;

/// Room around the toast for the pixelate margin.
const PAD: f32 = 12.;

pub const SYSTEM: &str = "A shell command failed. Explain in at most three plain sentences the most likely cause and the one thing to try next. No markdown. If you cannot tell from what is given, say so.";

/// What the hook wrote.
#[derive(Debug, Clone, Default, PartialEq, Hash)]
pub struct Record {
    pub command: String,
    pub status: String,
    pub duration_ms: u64,
    pub cwd: String,
    pub output: String,
}

pub fn path() -> PathBuf {
    state_dir().join("user/failed-command.json")
}

/// `None` for a missing or empty file, a broken one, or a record without a command.
pub fn parse(text: &str) -> Option<Record> {
    let v: Value = serde_json::from_str(text).ok()?;
    let command = v.get("command")?.as_str()?.to_owned();
    if command.is_empty() {
        return None;
    }
    let status = match v.get("status") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => "?".to_owned(),
    };
    Some(Record {
        command,
        status,
        duration_ms: v.get("durationMs").and_then(Value::as_f64).unwrap_or(0.) as u64,
        cwd: v.get("cwd").and_then(Value::as_str).unwrap_or("").to_owned(),
        output: v.get("output").and_then(Value::as_str).unwrap_or("").to_owned(),
    })
}

/// "42s", "3m 5s".
pub fn took(ms: u64) -> String {
    let s = (ms as f64 / 1000.).round() as u64;
    if s >= 60 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// The directory with `$HOME` as `~`.
pub fn short_cwd(cwd: &str, home: &str) -> String {
    if home.is_empty() {
        cwd.to_owned()
    } else {
        cwd.replacen(home, "~", 1)
    }
}

/// Exactly what "ask claude" sends: the command, its status and directory, and the last 1500
/// characters of its output.
pub fn sent_text(r: &Record, home: &str) -> String {
    let mut lines = vec![
        format!("command: {}", r.command),
        format!("exit status: {}", r.status),
        format!("directory: {}", short_cwd(&r.cwd, home)),
    ];
    if !r.output.is_empty() {
        lines.push("last output:".to_owned());
        let chars: Vec<char> = r.output.chars().collect();
        let from = chars.len().saturating_sub(1500);
        lines.push(chars[from..].iter().collect());
    }
    lines.join("\n")
}

/// How long the hook gets to finish writing (it truncates the file first).
const SETTLE: Duration = Duration::from_millis(50);

/// Says so each time `path` is written, replaced or removed. The directory is watched, not the
/// file, which may not exist yet.
fn changes(path: PathBuf) -> impl Stream<Item = ()> {
    iced::stream::channel(1, async move |mut out: futures::channel::mpsc::Sender<()>| {
        let Some(dir) = path.parent().map(Path::to_owned) else {
            return;
        };
        loop {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Seen>();
            let (file, folder) = (path.clone(), dir.clone());
            let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                let Ok(event) = res else { return };
                if event.kind.is_access() {
                    return;
                }
                if event.paths.contains(&folder)
                    && (event.kind.is_remove()
                        || matches!(event.kind, EventKind::Modify(ModifyKind::Name(_))))
                {
                    let _ = tx.send(Seen::Gone);
                } else if event.paths.iter().any(|p| p.file_name() == file.file_name()) {
                    let _ = tx.send(Seen::Written);
                }
            });
            let _ = std::fs::create_dir_all(&dir);
            let _watcher =
                match watcher.and_then(|mut w| w.watch(&dir, RecursiveMode::NonRecursive).map(|()| w)) {
                    Ok(w) => w,
                    Err(e) => {
                        tracing::warn!("failed-command toast: can't watch {}: {e}", dir.display());
                        return;
                    }
                };
            // What was written before the watch began.
            if out.send(()).await.is_err() {
                return;
            }
            // The watch goes with the directory: a removed one is made and watched again.
            while let Some(Seen::Written) = rx.recv().await {
                tokio::time::sleep(SETTLE).await;
                let mut gone = false;
                while let Ok(seen) = rx.try_recv() {
                    gone |= seen == Seen::Gone;
                }
                if out.send(()).await.is_err() {
                    return;
                }
                if gone {
                    break;
                }
            }
            tokio::time::sleep(SETTLE).await;
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Written,
    /// The directory itself was removed or moved away.
    Gone,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// The hook's file changed.
    Changed,
    Ask,
    /// The answer to the question with this number.
    Answered(u64, Result<String, String>),
    Dismiss,
    Context,
    Closed,
}

#[derive(Debug, Default)]
pub struct ClaudeFailToast {
    rec: Option<Record>,
    /// Counts the commands shown: an answer about an older one is dropped.
    run: u64,
    running: bool,
    answer: String,
    error: String,
    context: bool,
}

impl ClaudeFailToast {
    fn home() -> String {
        home().to_string_lossy().into_owned()
    }

    fn sent(&self) -> String {
        self.rec
            .as_ref()
            .map(|r| sent_text(r, &Self::home()))
            .unwrap_or_default()
    }

    /// What "sent" lists, and how many lines of it there is no room for.
    fn sent_lines(&self) -> (Vec<String>, usize) {
        format::shown_lines(&self.sent(), usize::MAX, 14, TOAST_CELLS - 2)
    }

    fn reload(&mut self) {
        self.reload_from(&path());
    }

    fn reload_from(&mut self, file: &Path) {
        let rec = std::fs::read_to_string(file).ok().and_then(|t| parse(&t));
        // a new failure starts over; the same file saved again does not
        if rec != self.rec {
            self.run += 1;
            self.answer.clear();
            self.error.clear();
            self.running = false;
        }
        self.rec = rec;
    }

    fn height(&self, rec: &Record) -> f32 {
        let title = rec.command.chars().count() + 30 + short_cwd(&rec.cwd, &Self::home()).chars().count();
        let mut h = 2. * PAD + 4. + 40. + (title / 40 + 1) as f32 * 18.;
        if !self.answer.is_empty() {
            h += (self.answer.chars().count() / 44 + 1) as f32 * 18. + 6.;
        }
        if !self.error.is_empty() {
            h += 24.;
        }
        if self.context {
            let (lines, more) = self.sent_lines();
            h += lines.len() as f32 * 18. + 12. + if more > 0 { 24. } else { 0. };
        }
        h + 36.
    }

    fn toast<'a>(&'a self, rec: &'a Record) -> Element<'a, Message> {
        let cwd = short_cwd(&rec.cwd, &Self::home());
        let (command, _) = format::clip(&rec.command, 160);
        let mut t = Toast::new("nushell").urgency(Urgency::Critical).title_segs([
            seg(command, Ink::Gold),
            seg(format!(" failed after {} in ", took(rec.duration_ms)), Ink::Text),
            seg(cwd, Ink::Foam),
        ]);
        if !self.answer.is_empty() {
            t = t.push(text(Role::Code, self.answer.clone()).wrap().width(Length::Fill));
        }
        if !self.error.is_empty() {
            t = t.push(
                text(Role::Code, self.error.clone())
                    .ink(Ink::Love)
                    .wrap()
                    .width(Length::Fill),
            );
        }
        if self.context {
            let (lines, more) = self.sent_lines();
            let lines = lines.into_iter().map(|l| vec![seg(format!("# {l}"), Ink::Muted)]);
            t = t.push(code_block(lines.collect()));
            if more > 0 {
                t = t.push(caption(format!("{} sent", format::more_lines(more))).ink(Ink::Muted));
            }
        }
        if self.answer.is_empty() || !self.error.is_empty() {
            let mut ask = InkButton::new(if self.running { "asking…" } else { "ask claude" }).pine();
            if !self.running {
                ask = ask.on_press(Message::Ask);
            }
            t = t.action(ask);
        }
        t.action(InkButton::new("dismiss").love().on_press(Message::Dismiss))
            .action(InkButton::new("sent").muted().on_press(Message::Context))
            .into()
    }
}

impl Panel for ClaudeFailToast {
    type Message = Message;

    fn name(&self) -> &'static str {
        "claudeFailToast"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        let Some(rec) = &self.rec else { return vec![] };
        if !ctx.config.claude.enable
            || crate::panels::notify::fullscreen_on(&ctx.compositor, ctx.compositor.focused_output.as_deref())
        {
            return vec![];
        }
        let under = super::sessions::TOASTS_HEIGHT.load(Ordering::Relaxed) as i32;
        vec![
            Surface::layer(
                "toast",
                On::Focused,
                LayerSpec {
                    layer: Layer::Overlay,
                    anchor: Anchor::Top | Anchor::Right,
                    size: LayerSize::px((TOAST_WIDTH + 2. * PAD) as u32, self.height(rec).ceil() as u32),
                    exclusive_zone: Some(0),
                    margin: Some(Margin {
                        top: BAR_HEIGHT as i32 + 32 + under - PAD as i32,
                        right: 24 - PAD as i32,
                        bottom: 0,
                        left: 0,
                    }),
                    ..Default::default()
                },
            )
            .namespace("claudeToasts"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let Some(rec) = &self.rec else {
            return container(iced::widget::Space::new()).into();
        };
        let toast = Pixelate::new(self.toast(rec), true)
            .reduced_motion(common::reduced_motion(ctx))
            .on_closed(Message::Closed);
        container(
            Column::new()
                .push(toast_stack([(0, toast.into())]))
                .width(TOAST_WIDTH),
        )
        .padding(PAD)
        .into()
    }

    fn stamp(&self, _: &SurfaceKey, ctx: &Ctx) -> Option<u64> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&self.rec, self.running, &self.answer, &self.error, self.context).hash(&mut h);
        common::reduced_motion(ctx).hash(&mut h);
        Some(h.finish())
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {
            Message::Changed => self.reload(),
            Message::Ask => {
                if self.rec.is_some() && !self.running {
                    self.running = true;
                    self.error.clear();
                    let run = self.run;
                    return Task::perform(runner::run(SYSTEM.to_owned(), self.sent()), move |r| {
                        Message::Answered(run, r)
                    });
                }
            }
            Message::Answered(run, _) if run != self.run => {}
            Message::Answered(_, r) => {
                self.running = false;
                match r {
                    Ok(a) => self.answer = a.trim().to_owned(),
                    Err(e) => self.error = e,
                }
            }
            Message::Dismiss => {
                self.run += 1;
                self.rec = None;
                self.answer.clear();
                self.error.clear();
                self.running = false;
                self.context = false;
                // the hook's file is the record: clearing it is what dismisses
                let _ = std::fs::write(path(), "");
            }
            Message::Context => self.context = !self.context,
            Message::Closed => {}
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(true) => self.reload(),
            Event::Enabled(false) => {
                *self = Self {
                    run: self.run + 1,
                    ..Self::default()
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, _: &Ctx) -> Subscription<Message> {
        Subscription::run_with(path(), |p| changes(p.clone())).map(|()| Message::Changed)
    }
}

#[cfg(test)]
mod tests;
