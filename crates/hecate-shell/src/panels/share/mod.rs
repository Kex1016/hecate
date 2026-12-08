//! `share`: the screen sharing picker, the QML shell's `SharePicker`. xdg-desktop-portal-wlr
//! runs `hecate-share-picker`, which calls `sharePicker.pick(<fifo>)` (or `pickFor(<fifo>,
//! <app>)`) and prints what is written into the fifo: `Monitor: <output>`, `Window: <the
//! window's ext-foreign-toplevel-list identifier>`, or nothing to decline.
//!
//! Screens and windows sit on one sheet under a pair of tabs. Arrow keys move the choice, Tab
//! switches between screens and windows, Enter shares, Esc or a click on the veil cancels, a
//! double click shares at once.
//!
//! The previews are `grim` stills taken when the picker opens, before its own surface maps
//! (there is no screencopy client in the native shell yet): screens, and the windows on a
//! shown workspace. Other windows keep the dithered placeholder.

use std::collections::HashMap;
use std::time::Duration;

use haiiro_iced::iced;
use haiiro_iced::tokens::BAR_HEIGHT;
use haiiro_iced::{Dith, Frame, Ink, InkButton, Pixelate, checker, dith, hint};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Column, Row, Space, column, container, image, mouse_area, row, scrollable, stack};
use iced::{Border, Color, Element, Length, Subscription, Task, event};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::launcher::apps;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Category {
    #[default]
    Screens,
    Windows,
}

/// One screen or window to offer.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// What goes into the fifo.
    pub answer: String,
    /// For the share button.
    pub short: String,
    pub label: String,
    pub screen: bool,
    /// Where `grim -g` finds it, when it is on screen.
    pub geometry: Option<String>,
    /// The output name for `grim -o`.
    pub output: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Key(Key),
    Tab(Category),
    Select(String),
    Share(String),
    Cancel,
    Previews(HashMap<String, image::Handle>),
    Closed,
}

#[derive(Default)]
pub struct Share {
    pub answer_path: String,
    pub requester: String,
    pub mapped: bool,
    pub category: Category,
    pub selected: String,
    previews: HashMap<String, image::Handle>,
    /// What was offered when the picker opened.
    pub screens: Vec<Choice>,
    pub windows: Vec<Choice>,
}

/// hecate's ext-foreign-toplevel-list identifier for a window id.
pub fn window_identifier(id: u64) -> String {
    format!("hecate-{id:016x}")
}

pub fn screen_choices(ctx: &Ctx) -> Vec<Choice> {
    let focused = ctx.compositor.focused_output.as_deref();
    ctx.compositor
        .outputs
        .values()
        .filter_map(|o| {
            let l = o.logical.as_ref()?;
            let main = if focused == Some(o.name.as_str()) {
                " · main"
            } else {
                ""
            };
            Some(Choice {
                answer: format!("Monitor: {}", o.name),
                short: o.name.clone(),
                label: format!("{} · {}×{}{main}", o.name, l.width, l.height),
                screen: true,
                geometry: None,
                output: Some(o.name.clone()),
            })
        })
        .collect()
}

pub fn window_choices(ctx: &Ctx) -> Vec<Choice> {
    let shown = |ws: Option<u64>| {
        ctx.compositor
            .workspaces
            .iter()
            .any(|w| Some(w.id) == ws && w.is_active)
    };
    ctx.compositor
        .windows
        .iter()
        .map(|w| {
            let app = w.app_id.clone().unwrap_or_default();
            let title = w.title.clone().unwrap_or_default();
            let g = &w.geometry;
            let visible =
                (shown(w.workspace_id) || w.omnipresent) && !w.is_minimized && g.width > 0 && g.height > 0;
            Choice {
                answer: format!("Window: {}", window_identifier(w.id)),
                short: if title.is_empty() {
                    app.clone()
                } else {
                    title.clone()
                },
                label: if title.is_empty() {
                    app
                } else {
                    format!("{app}: {title}")
                },
                screen: false,
                geometry: visible.then(|| format!("{},{} {}x{}", g.x, g.y, g.width, g.height)),
                output: None,
            }
        })
        .collect()
}

impl Share {
    pub fn open(&self) -> bool {
        !self.answer_path.is_empty()
    }

    fn current(&self) -> &[Choice] {
        match self.category {
            Category::Screens => &self.screens,
            Category::Windows => &self.windows,
        }
    }

    fn chosen(&self) -> Option<&Choice> {
        self.screens
            .iter()
            .chain(&self.windows)
            .find(|c| c.answer == self.selected)
    }

    /// Answer the request (`""` declines) and close.
    fn finish(&mut self, answer: &str) -> Task<Message> {
        if !self.open() {
            return Task::none();
        }
        // The picker script may already have given up (timeout): don't block on its fifo.
        apps::spawn(&[
            "timeout".into(),
            "5".into(),
            "sh".into(),
            "-c".into(),
            "printf \"%s\" \"$1\" > \"$2\"".into(),
            "sh".into(),
            answer.into(),
            std::mem::take(&mut self.answer_path),
        ]);
        self.selected.clear();
        Task::none()
    }

    pub fn begin(&mut self, answer_path: &str, requester: &str, ctx: &Ctx) -> Task<Message> {
        // A request still open is declined.
        let _ = self.finish("");
        self.requester = requester.to_owned();
        self.category = Category::Screens;
        self.screens = screen_choices(ctx);
        self.windows = window_choices(ctx);
        self.selected = self.screens.first().map(|c| c.answer.clone()).unwrap_or_default();
        self.answer_path = answer_path.to_owned();
        self.previews.clear();
        let wanted: Vec<(String, Vec<String>)> = self
            .screens
            .iter()
            .chain(&self.windows)
            .filter_map(|c| {
                let args = match (&c.output, &c.geometry) {
                    (Some(o), _) => vec!["-o".into(), o.clone(), "-s".into(), "0.25".into()],
                    (None, Some(g)) => vec!["-g".into(), g.clone(), "-s".into(), "0.4".into()],
                    _ => return None,
                };
                Some((c.answer.clone(), args))
            })
            .collect();
        // The surface maps once the stills are taken, so they don't show the picker itself.
        Task::perform(previews(wanted), Message::Previews)
    }

    fn switch_to(&mut self, category: Category) {
        if self.category == category {
            return;
        }
        self.category = category;
        self.selected = self
            .current()
            .first()
            .map(|c| c.answer.clone())
            .unwrap_or_default();
    }

    fn step(&mut self, step: isize) {
        let list = self.current();
        if list.is_empty() {
            return;
        }
        let at = list.iter().position(|c| c.answer == self.selected);
        let i = match at {
            None => 0,
            Some(at) => (at as isize + step).clamp(0, list.len() as isize - 1) as usize,
        };
        self.selected = list[i].answer.clone();
    }

    fn key(&mut self, key: Key) -> Task<Message> {
        let columns = if self.category == Category::Screens { 2 } else { 3 };
        match key.as_ref() {
            Key::Named(Named::Escape) => self.finish(""),
            Key::Named(Named::Enter) => {
                if self.selected.is_empty() {
                    return Task::none();
                }
                let s = self.selected.clone();
                self.finish(&s)
            }
            Key::Named(Named::ArrowLeft) => {
                self.step(-1);
                Task::none()
            }
            Key::Named(Named::ArrowRight) => {
                self.step(1);
                Task::none()
            }
            Key::Named(Named::ArrowUp) => {
                self.step(-columns);
                Task::none()
            }
            Key::Named(Named::ArrowDown) => {
                self.step(columns);
                Task::none()
            }
            Key::Named(Named::Tab) => {
                self.switch_to(match self.category {
                    Category::Screens => Category::Windows,
                    Category::Windows => Category::Screens,
                });
                Task::none()
            }
            _ => Task::none(),
        }
    }
}

/// `grim` stills, at most 400 ms in all.
async fn previews(wanted: Vec<(String, Vec<String>)>) -> HashMap<String, image::Handle> {
    let fut = async move {
        let mut out = HashMap::new();
        for (answer, args) in wanted {
            let got = tokio::process::Command::new("grim")
                .args(&args)
                .args(["-t", "ppm", "-"])
                .stderr(std::process::Stdio::null())
                .output()
                .await;
            if let Ok(o) = got
                && o.status.success()
                && let Some(handle) = ppm(&o.stdout)
            {
                out.insert(answer, handle);
            }
        }
        out
    };
    let rt = crate::services::hub::runtime();
    let (tx, rx) = tokio::sync::oneshot::channel();
    rt.spawn(async move {
        let mut partial = HashMap::new();
        if let Ok(all) = tokio::time::timeout(Duration::from_millis(400), fut).await {
            partial = all;
        }
        let _ = tx.send(partial);
    });
    rx.await.unwrap_or_default()
}

/// A binary PPM (grim's fastest format) as RGBA pixels.
pub fn ppm(data: &[u8]) -> Option<image::Handle> {
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while i < data.len() && data[i].is_ascii_whitespace() {
            i += 1;
        }
        if data.get(i) == Some(&b'#') {
            while i < data.len() && data[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < data.len() && !data[i].is_ascii_whitespace() {
            i += 1;
        }
        if start == i {
            return None;
        }
        fields.push(std::str::from_utf8(&data[start..i]).ok()?.to_owned());
    }
    if fields[0] != "P6" || fields[3] != "255" {
        return None;
    }
    let (w, h): (u32, u32) = (fields[1].parse().ok()?, fields[2].parse().ok()?);
    let pixels = data.get(i + 1..i + 1 + (w * h * 3) as usize)?;
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for [r, g, b] in pixels.as_chunks::<3>().0 {
        rgba.extend_from_slice(&[*r, *g, *b, 255]);
    }
    Some(image::Handle::from_rgba(w, h, rgba))
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, .. })
            if status == event::Status::Ignored =>
        {
            Some(Message::Key(key))
        }
        _ => None,
    }
}

impl Panel for Share {
    type Message = Message;

    fn name(&self) -> &'static str {
        "share"
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
        if !self.mapped {
            return vec![];
        }
        let keyboard = if self.open() {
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
            common::veil(true, self.open().then_some(Message::Cancel)),
            container(
                Pixelate::new(window(self), self.open())
                    .reduced_motion(common::reduced_motion(ctx))
                    .on_closed(Message::Closed),
            )
            .center(Length::Fill)
            .into(),
        ])
        .into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {
            Message::Key(key) => self.key(key),
            Message::Tab(c) => {
                self.switch_to(c);
                Task::none()
            }
            Message::Select(a) => {
                self.category = if a.starts_with("Monitor: ") {
                    Category::Screens
                } else {
                    Category::Windows
                };
                self.selected = a;
                Task::none()
            }
            Message::Share(a) => self.finish(&a),
            Message::Cancel => self.finish(""),
            Message::Previews(p) => {
                self.previews = p;
                if self.open() {
                    self.mapped = true;
                }
                Task::none()
            }
            Message::Closed => {
                if !self.open() {
                    self.mapped = false;
                    self.previews.clear();
                }
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            let _ = self.finish("");
            self.mapped = false;
        }
        Task::none()
    }

    fn subscription(&self, _: &Ctx) -> Subscription<Message> {
        if self.open() {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["sharePicker"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        match call.function() {
            "pick" => Answer::ok(self.begin(call.str_arg(0), "", ctx)),
            "pickFor" => Answer::ok(self.begin(call.str_arg(0), call.str_arg(1), ctx)),
            _ => Answer::Pass,
        }
    }
}

fn border(width: f32, color: Color) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        border: Border {
            width,
            color,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    }
}

/// One screen or window: its still in a frame, and what it is.
fn source<'a>(s: &'a Share, c: &'a Choice, preview_height: f32, quiet: bool) -> Element<'a, Message> {
    let on = s.selected == c.answer;
    let mut picture: Vec<Element<'a, Message>> = vec![
        dith(if on { Dith::Pine } else { Dith::Muted })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    ];
    if let Some(h) = s.previews.get(&c.answer) {
        picture.push(
            image(h.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(iced::ContentFit::Cover)
                .into(),
        );
        // the veil's checker over the capture, as images
        picture.push(
            checker(Ink::Base, Color::TRANSPARENT)
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        );
    }
    let picture = stack(picture).width(Length::Fill).height(Length::Fill);
    let pine: Color = Ink::Pine.into();
    let framed: Element<'a, Message> = if on {
        // the 5px double pine frame
        container(
            container(container(picture).padding(1.))
                .style(border(2., pine))
                .padding(2.),
        )
        .style(border(2., pine))
        .padding(1.)
        .width(Length::Fill)
        .height(preview_height)
        .into()
    } else {
        container(picture)
            .style(border(2., Ink::HighlightHigh.into()))
            .padding(2.)
            .width(Length::Fill)
            .height(preview_height)
            .into()
    };
    let label = haiiro_iced::label(c.label.as_str())
        .ink(if quiet && !on { Ink::Muted } else { Ink::Text })
        .truncate()
        .width(Length::Fill);
    let body = container(column![framed, label].spacing(6.))
        .padding(6.)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: on.then(|| Ink::Overlay.into()),
            ..container::Style::default()
        });
    mouse_area(body)
        .on_press(Message::Select(c.answer.clone()))
        .on_double_click(Message::Share(c.answer.clone()))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}

fn grid<'a>(
    s: &'a Share,
    list: &'a [Choice],
    columns: usize,
    preview_height: f32,
    quiet: bool,
) -> Element<'a, Message> {
    let mut rows = Column::new().spacing(12.).width(Length::Fill);
    for chunk in list.chunks(columns) {
        let mut r = Row::new().spacing(12.).width(Length::Fill);
        for c in chunk {
            r = r.push(container(source(s, c, preview_height, quiet)).width(Length::FillPortion(1)));
        }
        for _ in chunk.len()..columns {
            r = r.push(Space::new().width(Length::FillPortion(1)));
        }
        rows = rows.push(r);
    }
    rows.into()
}

fn tab<'a>(s: &Share, text: &'static str, c: Category) -> Element<'a, Message> {
    let b = InkButton::new(text)
        .pine()
        .on(s.category == c)
        .on_press(Message::Tab(c));
    if s.category == c {
        b.into()
    } else {
        b.flat().into()
    }
}

fn window(s: &Share) -> Element<'_, Message> {
    let label = if s.requester.is_empty() {
        "share: your screen".to_owned()
    } else {
        format!("share: {} wants your screen", s.requester)
    };
    let mut sections = column![grid(s, &s.screens, 2, 110., true), haiiro_iced::label("windows"),]
        .spacing(12.)
        .width(Length::Fill);
    if s.windows.is_empty() {
        sections = sections.push(haiiro_iced::body("No windows to share.").ink(Ink::Muted));
    } else {
        sections = sections.push(grid(s, &s.windows, 3, 80., false));
    }
    let share_text = s
        .chosen()
        .map_or("share".to_owned(), |c| format!("share {}", c.short));
    let buttons = row![
        Space::new().width(Length::Fill),
        InkButton::new("cancel").muted().on_press(Message::Cancel),
        InkButton::new(share_text)
            .gold()
            .disabled(s.chosen().is_none())
            .on_press(Message::Share(s.selected.clone())),
    ]
    .spacing(8.);
    Frame::new()
        .label(label)
        .width(680.)
        .gap(12.)
        .push(row![
            tab(s, "screens", Category::Screens),
            tab(s, "windows", Category::Windows)
        ])
        .push(scrollable(sections).height(Length::Shrink).width(Length::Fill))
        .push(buttons)
        .foot(hint("←↑↓→", "move"))
        .foot(hint("tab", "screens / windows"))
        .foot(hint("enter", "share"))
        .foot(hint("esc", "cancel"))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::sync::Arc;

    fn ctx() -> Ctx {
        Ctx::new(Arc::new(Config::default()))
    }

    fn share() -> Share {
        let screen = |n: &str| Choice {
            answer: format!("Monitor: {n}"),
            short: n.into(),
            label: n.into(),
            screen: true,
            geometry: None,
            output: Some(n.into()),
        };
        let win = |id: u64| Choice {
            answer: format!("Window: {}", window_identifier(id)),
            short: format!("w{id}"),
            label: format!("w{id}"),
            screen: false,
            geometry: None,
            output: None,
        };
        Share {
            answer_path: "/nonexistent/fifo".into(),
            mapped: true,
            screens: vec![screen("DP-1"), screen("DP-2"), screen("HDMI-A-1")],
            windows: (1..=7).map(win).collect(),
            selected: "Monitor: DP-1".into(),
            ..Share::default()
        }
    }

    #[test]
    fn identifiers() {
        assert_eq!(window_identifier(42), "hecate-000000000000002a");
    }

    #[test]
    fn arrows_move_within_the_grid_and_tab_switches() {
        let mut s = share();
        let _ = s.update(Message::Key(Key::Named(Named::ArrowDown)), &ctx());
        assert_eq!(s.selected, "Monitor: HDMI-A-1");
        let _ = s.update(Message::Key(Key::Named(Named::ArrowRight)), &ctx());
        assert_eq!(s.selected, "Monitor: HDMI-A-1");
        let _ = s.update(Message::Key(Key::Named(Named::Tab)), &ctx());
        assert_eq!(s.category, Category::Windows);
        assert_eq!(s.selected, format!("Window: {}", window_identifier(1)));
        let _ = s.update(Message::Key(Key::Named(Named::ArrowDown)), &ctx());
        assert_eq!(s.selected, format!("Window: {}", window_identifier(4)));
        let _ = s.update(Message::Select("Monitor: DP-2".into()), &ctx());
        assert_eq!(s.category, Category::Screens);
    }

    #[test]
    fn enter_answers_and_closes() {
        let mut s = share();
        let _ = s.update(Message::Key(Key::Named(Named::Enter)), &ctx());
        assert!(!s.open() && s.mapped);
        let _ = s.update(Message::Closed, &ctx());
        assert!(s.surfaces(&ctx()).is_empty());
    }

    #[test]
    fn reads_ppm() {
        let mut data = b"P6\n# grim\n2 1\n255\n".to_vec();
        data.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        assert!(ppm(&data).is_some());
        assert!(ppm(b"P6\n2 1\n255\n\x01").is_none());
    }
}
