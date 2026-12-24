//! The wallpaper picker (`wallpaperSelector/WallpaperSelector*.qml`, `LocalWallpaperGrid.qml`):
//! one window over the focused output with the background mode, the dither and per-monitor
//! switches, and the pictures of the wallpaper folder five to a row, the current one in a pine
//! double frame, the cursor in a foam outline. With dithering on, each preview is the copy
//! pressed into two tones at the cell's size, what the desktop will show.
//!
//! It opens only in wallpaper mode (the default desktop is hecate's blobs): `Mod+Ctrl+T`
//! (`wallpaperSelectorToggle`), the `wallpaperSelector toggle` target, settings' "open picker".
//! `Mod+Ctrl+Alt+T` (`wallpaperSelectorRandom`, `wallpaperSelector random`) sets a random one
//! without opening it. `wallpapers apply|setSortMode|moveWallpaper` are `Wallpapers.qml`'s.
//! The folder, the sort and setting one are [`crate::services::wallpapers`].

use std::collections::{HashMap, VecDeque};

use haiiro_iced::iced;
use haiiro_iced::{
    Frame, Ink, Pixelate, Toggle, body, caption, card, draw, hint, label, scroll, segmented, text,
};
use iced::advanced::image::Handle;
use iced::keyboard::{Key, key::Named};
use iced::widget::{Column, Row, Space, container, image, mouse_area, stack};
use iced::{Alignment, Element, Length, Subscription, Task, event};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::widgets::{art, photos, wallpaper};
use crate::services::wallpapers::{self as wp, Item};

const WIDTH: f32 = 1100.;
const HEIGHT: f32 = 680.;
const COLUMNS: usize = 5;
const GAP: f32 = 20.;
const THUMB_H: f32 = 150.;
/// A cell: the picture, 6px, the caption, the gap under it.
const CELL_H: f32 = THUMB_H + 6. + 16. + GAP;
const GRID: &str = "wallpapers-grid";
/// Previews made at once.
const AT_ONCE: usize = 3;

/// Which picture the picker sets (`GlobalStates.wallpaperSelectorTarget`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Target {
    #[default]
    Main,
    Monitor(String),
}

#[derive(Debug, Clone)]
pub enum Message {
    Listed(Vec<Item>, Vec<String>),
    /// A preview: (picture, dithered), the image or nothing.
    Thumb((String, bool), Option<Handle>),
    Pick(usize),
    Key(Key),
    Mode(usize),
    Dither(bool),
    PerMonitor(bool),
    Target(Target),
    /// Random, from a fresh listing (the binds and the target, picker closed).
    RandomFrom(Vec<Item>),
    /// `moveWallpaper` on a fresh listing.
    MoveIn(Vec<Item>, Vec<String>, usize, usize),
    Close,
    Closed,
    Photos(photos::Msg),
}

#[derive(Default)]
pub struct Wallpapers {
    open: bool,
    mapped: bool,
    items: Vec<Item>,
    cursor: usize,
    target: Target,
    thumbs: HashMap<(String, bool), Option<Handle>>,
    queue: VecDeque<(String, bool)>,
    loading: usize,
    photos: photos::State,
}

fn enabled(ctx: &Ctx) -> bool {
    ctx.config.background.mode == "wallpaper"
}

/// The folder listed and sorted, with its saved order, off the UI thread.
async fn listing(mode: String) -> (Vec<Item>, Vec<String>) {
    tokio::task::spawn_blocking(move || {
        let dir = wp::folder();
        let order = wp::order_for(&wp::load_order(&wp::order_path()), &dir.to_string_lossy());
        let items = wp::list(&dir);
        let mode = wp::effective_mode(&mode, &order).to_owned();
        (wp::sort(&items, &mode, &order), order)
    })
    .await
    .unwrap_or_default()
}

fn list_task<T: Send + 'static>(
    ctx: &Ctx,
    then: impl Fn((Vec<Item>, Vec<String>)) -> T + Send + 'static,
) -> Task<T> {
    let mode = ctx.config.wallpaper_selector.sort_mode.clone();
    Task::perform(listing(mode), then)
}

/// A preview at the cell's size: the dithered copy (exact pixels), else the freedesktop
/// thumbnail (or the picture itself when there is none), cut to cover.
pub async fn preview(path: String, dither: bool, w: u32, h: u32) -> Option<Handle> {
    if dither {
        let file = wallpaper::dither(path, w, h).await.ok()?;
        return art::load(file, w, h, true).await;
    }
    let p = path.clone();
    let thumb = tokio::task::spawn_blocking(move || {
        use crate::services::images::thumbs;
        let root = thumbs::cache_root();
        let file = std::path::Path::new(&p);
        match thumbs::make_thumbnail(&root, thumbs::Size::Large, file) {
            thumbs::Outcome::Made | thumbs::Outcome::Fresh => Some(
                thumbs::thumbnail_path(&root, thumbs::Size::Large, &thumbs::file_uri(file))
                    .to_string_lossy()
                    .into_owned(),
            ),
            _ => None,
        }
    })
    .await
    .ok()
    .flatten();
    match thumb {
        Some(t) => art::load(t, w, h, false).await,
        None => art::load(path, w, h, false).await,
    }
}

/// A cell's picture size in pixels.
fn thumb_size() -> (u32, u32) {
    let cell_w = ((WIDTH - 2. * 24.) / COLUMNS as f32).floor() - GAP;
    ((cell_w - 4.).max(1.) as u32, (THUMB_H - 4.) as u32)
}

impl Wallpapers {
    fn current_path(&self, ctx: &Ctx) -> String {
        let bg = &ctx.config.background;
        match &self.target {
            Target::Main => bg.wallpaper_path.clone(),
            Target::Monitor(m) => {
                let own = wp::monitor_wallpaper(&bg.monitor_wallpapers, m);
                if own.is_empty() {
                    bg.wallpaper_path.clone()
                } else {
                    own
                }
            }
        }
    }

    fn set_open(&mut self, open: bool, ctx: &Ctx) -> Task<Message> {
        if open && !enabled(ctx) {
            return Task::none();
        }
        if open == self.open {
            return Task::none();
        }
        self.open = open;
        if !open {
            self.target = Target::Main;
            return Task::none();
        }
        self.mapped = true;
        Task::batch([
            list_task(ctx, |(i, o)| Message::Listed(i, o)),
            self.photos.opened(ctx).map(Message::Photos),
        ])
    }

    fn pick(&mut self, path: &str, ctx: &Ctx) -> Task<Message> {
        if path.is_empty() {
            return Task::none();
        }
        match &self.target {
            Target::Main => wp::apply(path),
            Target::Monitor(m) => wp::apply_to_monitor(&ctx.config, m, path),
        }
        if ctx.config.wallpaper_selector.close_after_selection {
            return self.set_open(false, ctx);
        }
        Task::none()
    }

    /// Queue the previews the grid needs and start up to [`AT_ONCE`].
    fn want_thumbs(&mut self, ctx: &Ctx) -> Task<Message> {
        let dither = ctx.config.background.dither;
        for it in &self.items {
            let key = (it.path.clone(), dither);
            if !self.thumbs.contains_key(&key) && !self.queue.contains(&key) {
                self.queue.push_back(key);
            }
        }
        self.pump()
    }

    fn pump(&mut self) -> Task<Message> {
        let mut tasks = vec![];
        let (w, h) = thumb_size();
        while self.loading < AT_ONCE {
            let Some(key) = self.queue.pop_front() else { break };
            if self.thumbs.contains_key(&key) {
                continue;
            }
            self.loading += 1;
            let (path, dither) = key.clone();
            tasks.push(Task::perform(preview(path, dither, w, h), move |h| {
                Message::Thumb(key.clone(), h)
            }));
        }
        Task::batch(tasks)
    }

    fn step(&mut self, by: i64) -> Task<Message> {
        if self.items.is_empty() {
            return Task::none();
        }
        let last = self.items.len() as i64 - 1;
        self.cursor = (self.cursor as i64 + by).clamp(0, last) as usize;
        // keep the cursor's row in view
        let row = (self.cursor / COLUMNS) as f32;
        iced::widget::operation::scroll_to(
            iced::widget::Id::new(GRID),
            iced::widget::scrollable::AbsoluteOffset {
                x: 0.,
                y: (row * CELL_H - CELL_H).max(0.),
            },
        )
    }

    fn key(&mut self, key: Key, ctx: &Ctx) -> Task<Message> {
        match key.as_ref() {
            Key::Named(Named::Escape) => self.set_open(false, ctx),
            Key::Named(Named::ArrowLeft) => self.step(-1),
            Key::Named(Named::ArrowRight) => self.step(1),
            Key::Named(Named::ArrowUp) => self.step(-(COLUMNS as i64)),
            Key::Named(Named::ArrowDown) => self.step(COLUMNS as i64),
            Key::Named(Named::Enter) => {
                let path = self
                    .items
                    .get(self.cursor)
                    .map(|i| i.path.clone())
                    .unwrap_or_default();
                self.pick(&path, ctx)
            }
            Key::Character("r") => {
                if self.items.is_empty() {
                    return Task::none();
                }
                let i = (wp::seed() % self.items.len() as u64) as usize;
                let path = self.items[i].path.clone();
                self.pick(&path, ctx)
            }
            Key::Character("o") => {
                crate::panels::launcher::apps::spawn(&[
                    "xdg-open".into(),
                    wp::folder().to_string_lossy().into_owned(),
                ]);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// `randomFromCurrentFolder`: wallpaper mode only, the main picture.
    fn random(&self, ctx: &Ctx) -> Task<Message> {
        if !enabled(ctx) {
            return Task::none();
        }
        list_task(ctx, |(items, _)| Message::RandomFrom(items))
    }

    fn window<'a>(&'a self, ctx: &'a Ctx) -> Element<'a, Message> {
        let bg = &ctx.config.background;
        let mut f = Frame::new()
            .label("ls ~/pictures/wallpapers")
            .width(WIDTH)
            .height(HEIGHT)
            .gap(14.);
        let outputs: Vec<&String> = ctx.outputs.iter().collect();
        let mut head = Row::new()
            .spacing(8)
            .align_y(Alignment::Center)
            .push(label("background").ink(Ink::Muted))
            .push(segmented(
                ["blobs", "wallpaper"],
                usize::from(enabled(ctx)),
                Message::Mode,
            ))
            .push(Space::new().width(16))
            .push(
                Toggle::new(bg.dither)
                    .words("dither to haiiro", "dither to haiiro")
                    .on_toggle(Message::Dither),
            )
            .push(
                Toggle::new(bg.per_monitor)
                    .words("per monitor", "per monitor")
                    .on_toggle(Message::PerMonitor),
            )
            .push(Space::new().width(Length::Fill));
        if bg.per_monitor {
            head = head.push(caption("applies to").ink(Ink::Muted));
            let editing = match &self.target {
                Target::Main => outputs.first().map(|s| s.as_str()).unwrap_or_default(),
                Target::Monitor(m) => m.as_str(),
            };
            for (i, name) in outputs.iter().enumerate() {
                let t = if i == 0 {
                    Target::Main
                } else {
                    Target::Monitor((*name).clone())
                };
                head = head.push(
                    Toggle::new(name.as_str() == editing)
                        .words(name.as_str(), name.as_str())
                        .on_toggle(move |_| Message::Target(t.clone())),
                );
            }
        }
        f = f.push(head);
        if let Some(p) = self.photos.view(ctx) {
            f = f.push(container(p.map(Message::Photos)).width(360));
        }
        f = f.push(self.grid(ctx));
        f = f.push(
            body("The colours never change with the picture. With dithering on, whatever you choose is pressed into two tones of the night sky; with it off, the picture shows as it is.")
                .ink(Ink::Rose)
                .wrap()
                .width(Length::Fill),
        );
        for (k, d) in [
            ("←↑↓→", "move"),
            ("enter", "set"),
            ("r", "random"),
            ("o", "open folder"),
            ("esc", "close"),
        ] {
            f = f.foot(hint(k, d));
        }
        f.foot_right(caption("Mod+Ctrl+T opens this · Mod+Ctrl+Alt+T picks at random").ink(Ink::Muted))
            .into()
    }

    fn grid<'a>(&'a self, ctx: &'a Ctx) -> Element<'a, Message> {
        let current = self.current_path(ctx);
        let dither = ctx.config.background.dither;
        if self.items.is_empty() {
            return container(
                text(
                    haiiro_iced::Role::Body,
                    format!("# nothing in {}", wp::folder().display()),
                )
                .ink(Ink::Muted),
            )
            .height(Length::Fill)
            .into();
        }
        let rows = self.items.chunks(COLUMNS).enumerate().map(|(r, chunk)| {
            let mut row = Row::new().spacing(GAP);
            for (c, it) in chunk.iter().enumerate() {
                let i = r * COLUMNS + c;
                row = row.push(self.cell(i, it, it.path == current, dither));
            }
            for _ in chunk.len()..COLUMNS {
                row = row.push(Space::new().width(Length::Fill));
            }
            row.into()
        });
        scroll(Column::with_children(rows).spacing(GAP).padding([4., 4.]))
            .id(iced::widget::Id::new(GRID))
            .height(Length::Fill)
            .into()
    }

    fn cell<'a>(&'a self, i: usize, it: &'a Item, current: bool, dither: bool) -> Element<'a, Message> {
        let cursor = i == self.cursor && self.open;
        let pic: Element<'a, Message> = match self.thumbs.get(&(it.path.clone(), dither)) {
            Some(Some(h)) => image(h.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(iced::ContentFit::Cover)
                .filter_method(if dither {
                    iced::widget::image::FilterMethod::Nearest
                } else {
                    iced::widget::image::FilterMethod::Linear
                })
                .into(),
            _ => Space::new().width(Length::Fill).height(Length::Fill).into(),
        };
        let inset = if current { 5. } else { 2. };
        let frame = haiiro_iced::deco(pic)
            .width(Length::Fill)
            .height(THUMB_H)
            .padding(inset)
            .layered()
            .under(|r, b| draw::rect(r, b, Ink::Base))
            .over(move |r, b| {
                if current {
                    draw::outline(r, b, 2., Ink::Pine);
                    draw::outline(r, draw::inset(b, 3.), 2., Ink::Pine);
                } else {
                    draw::outline(r, b, 2., Ink::HighlightHigh);
                }
                if cursor {
                    draw::outline(r, draw::expand(b, 4.), 2., Ink::Foam);
                }
            });
        let name = if current {
            format!("{} · current", it.name)
        } else {
            it.name.clone()
        };
        let col = Column::new()
            .spacing(6)
            .width(Length::Fill)
            .push(frame)
            .push(caption(name).ink(Ink::Subtle));
        card(&it.path, col).on_press(Message::Pick(i)).into()
    }
}

fn keys(event: iced::Event, _: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. })
            if !modifiers.control() && !modifiers.alt() && !modifiers.logo() =>
        {
            Some(Message::Key(key))
        }
        _ => None,
    }
}

impl Panel for Wallpapers {
    type Message = Message;

    fn name(&self) -> &'static str {
        "wallpapers"
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
        if !self.mapped {
            return vec![];
        }
        let keyboard = if self.open {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        };
        vec![
            Surface::layer(
                "main",
                On::Focused,
                common::fullscreen(Layer::Overlay, keyboard, 0),
            )
            .namespace("wallpaperSelector"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let window = Pixelate::new(self.window(ctx), self.open)
            .reduced_motion(common::reduced_motion(ctx))
            .on_closed(Message::Closed);
        // nothing over the desktop; a click outside the window closes it (QML's focus grab)
        let outside =
            mouse_area(Space::new().width(Length::Fill).height(Length::Fill)).on_press(Message::Close);
        stack([outside.into(), container(window).center(Length::Fill).into()]).into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Listed(items, _) => {
                self.items = items;
                if self.cursor >= self.items.len() {
                    self.cursor = self.items.len().saturating_sub(1);
                }
                self.want_thumbs(ctx)
            }
            Message::Thumb(key, h) => {
                self.loading = self.loading.saturating_sub(1);
                self.thumbs.insert(key, h);
                self.pump()
            }
            Message::Pick(i) => {
                self.cursor = i;
                let path = self.items.get(i).map(|it| it.path.clone()).unwrap_or_default();
                self.pick(&path, ctx)
            }
            Message::Key(k) => self.key(k, ctx),
            Message::Mode(i) => {
                let mode = if i == 1 { "wallpaper" } else { "blobs" };
                common::set_config("background.mode", mode.into());
                if mode != "wallpaper" {
                    return self.set_open(false, ctx);
                }
                Task::none()
            }
            Message::Dither(on) => {
                common::set_config("background.dither", on.into());
                Task::none()
            }
            Message::PerMonitor(on) => {
                common::set_config("background.perMonitor", on.into());
                if !on {
                    common::set_config("background.monitorWallpapers", serde_json::json!([]));
                    self.target = Target::Main;
                }
                Task::none()
            }
            Message::Target(t) => {
                self.target = t;
                Task::none()
            }
            Message::RandomFrom(items) => {
                let current = ctx.config.background.wallpaper_path.clone();
                if let Some(it) = wp::random(&items, &current, wp::seed()) {
                    wp::apply(&it.path);
                }
                Task::none()
            }
            Message::MoveIn(items, _, from, to) => {
                let Some(moved) = wp::moved(&items, from, to) else {
                    return Task::none();
                };
                common::set_config("wallpaperSelector.sortMode", "custom".into());
                let path = wp::order_path();
                let mut map = wp::load_order(&path);
                let dir = wp::folder().to_string_lossy().trim_end_matches('/').to_owned();
                map.insert(
                    dir,
                    serde_json::Value::Array(moved.iter().map(|i| i.name.clone().into()).collect()),
                );
                if let Err(e) = wp::save_order(&path, &map) {
                    tracing::warn!("wallpapers: can't save the order: {e}");
                }
                if self.open {
                    self.items = moved;
                }
                Task::none()
            }
            Message::Close => self.set_open(false, ctx),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
                Task::none()
            }
            Message::Photos(m) => self.photos.update(m, ctx).map(Message::Photos),
        }
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(false) => {
                self.open = false;
                self.mapped = false;
            }
            // dithering switched while open: the other previews
            Event::Config if self.open => {
                if !enabled(ctx) {
                    return self.set_open(false, ctx);
                }
                return self.want_thumbs(ctx);
            }
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        self.photos.subscription(ctx).map(Message::Photos)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["wallpaperSelector", "wallpapers", "icloudPhotos"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        let task = match (call.target(), call.function()) {
            ("wallpaperSelector", "toggle") => self.set_open(!self.open, ctx),
            ("wallpaperSelector", "random") => self.random(ctx),
            ("wallpapers", "apply") => {
                if enabled(ctx) {
                    wp::apply(call.str_arg(0));
                }
                Task::none()
            }
            ("wallpapers", "setSortMode") => {
                if !wp::SORT_MODES.contains(&call.str_arg(0)) {
                    let why = format!(
                        "unknown sort mode '{}' (one of {})",
                        call.str_arg(0),
                        wp::SORT_MODES.join(", ")
                    );
                    return Answer::Done(Err(why), Task::none());
                }
                common::set_config("wallpaperSelector.sortMode", call.str_arg(0).into());
                if self.open {
                    let mode = call.str_arg(0).to_owned();
                    Task::perform(listing(mode), |(i, o)| Message::Listed(i, o))
                } else {
                    Task::none()
                }
            }
            ("wallpapers", "moveWallpaper") => {
                let (from, to) = (call.int_arg(0), call.int_arg(1));
                if from < 0 || to < 0 {
                    return Answer::ok(Task::none());
                }
                let (from, to) = (from as usize, to as usize);
                list_task(ctx, move |(i, o)| Message::MoveIn(i, o, from, to))
            }
            ("icloudPhotos", f) => match self.photos.ipc(f, ctx) {
                Some(Ok(v)) => return Answer::value(v),
                Some(Err(task)) => task.map(Message::Photos),
                None => return Answer::Pass,
            },
            _ => return Answer::Pass,
        };
        Answer::ok(task)
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["wallpaperSelectorToggle", "wallpaperSelectorRandom"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        match name {
            "wallpaperSelectorToggle" => self.set_open(!self.open, ctx),
            "wallpaperSelectorRandom" => self.random(ctx),
            _ => Task::none(),
        }
    }
}

#[cfg(test)]
mod tests;
