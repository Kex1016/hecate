//! `region`: the region selector, the QML shell's `RegionSelector` + `RegionSelection`. Every
//! output freezes under its own surface (a `grim` capture), the pointer picks a region (a drag,
//! or a click on a window, layer or picture the selector offers), and the mode decides what
//! happens to it: shot (copy and/or save, or edit), ocr, search, ask, record, translate, pick.
//! Tab walks the modes, Enter takes what is selected (else what is under the pointer, else the
//! screen), Esc cancels. What ocr, translate and pick find comes back in a toast in the top
//! right; a recording shows the `● rec` window until it stops. Recordings are Memento's: the
//! record mode hands the region to the recorder service (`services/recorder`), and the record
//! key stops a running recording, or saves a clip while the replay buffer is armed.

pub mod actions;
pub mod capture;
pub mod geometry;
mod view;

use std::time::Duration;

use haiiro_iced::iced;
use haiiro_iced::tokens::Ink;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::image;
use iced::{Color, Element, Point, Subscription, Task, event};
use serde_json::Value;

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::launcher::apps;
use crate::panels::portal::question::{plain, true_id};
use crate::services::recorder;
use geometry::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Action {
    #[default]
    Copy,
    Edit,
    Search,
    Ocr,
    Record,
    RecordWithSound,
    Ask,
    Translate,
    Pick,
}

/// `RegionModes.modes`: the bar's modes in the order Tab walks them.
pub const MODES: [(&str, Action); 7] = [
    ("shot", Action::Copy),
    ("ocr", Action::Ocr),
    ("search", Action::Search),
    ("ask", Action::Ask),
    ("record", Action::Record),
    ("translate", Action::Translate),
    ("pick", Action::Pick),
];

impl Action {
    pub fn mode(self) -> &'static str {
        match self {
            Action::Copy | Action::Edit => "shot",
            Action::Ocr => "ocr",
            Action::Search => "search",
            Action::Ask => "ask",
            Action::Record | Action::RecordWithSound => "record",
            Action::Translate => "translate",
            Action::Pick => "pick",
        }
    }

    pub fn index(self) -> usize {
        MODES.iter().position(|(m, _)| *m == self.mode()).unwrap_or(0)
    }

    pub fn recording(self) -> bool {
        matches!(self, Action::Record | Action::RecordWithSound)
    }

    /// `RegionModes.note`: where the result goes.
    pub fn note(self) -> &'static str {
        match self {
            Action::Copy | Action::Edit => "",
            Action::Ocr | Action::Translate => "text to the clipboard",
            // the host is `actions::SEARCH_HOST`
            Action::Search => "uploads it to uguu.se",
            Action::Ask => "claude: ~/ask",
            Action::Record | Action::RecordWithSound => "stop it from the rec window",
            Action::Pick => "hex to the clipboard",
        }
    }
}

/// What a press takes: a region, the whole screen, or a hand-drawn loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Target {
    #[default]
    Region,
    Screen,
    Free,
}

/// `RegionModes.description`.
pub fn description(action: Action, target: Target) -> &'static str {
    if action == Action::Pick {
        "click a pixel to copy its colour"
    } else if target == Target::Screen {
        "click to use this screen"
    } else if target == Target::Free {
        "draw around it"
    } else {
        "drag to select · click a window to take it"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Window,
    Layer,
    Content,
}

/// A window, layer or picture offered as a one-click target.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub rect: Rect,
    pub kind: Kind,
    pub label: String,
}

/// One frozen output.
#[derive(Debug, Clone)]
pub struct Shot {
    pub output: String,
    pub path: String,
    pub handle: image::Handle,
    /// Position in the layout, in the compositor's logical units.
    pub x: f32,
    pub y: f32,
    /// Size in the board's own units, which are `unit` of the compositor's each (larger text).
    pub width: f32,
    pub height: f32,
    pub unit: f32,
    /// Picture pixels per board unit.
    pub scale: f32,
    pub offers: Vec<Offer>,
}

impl Shot {
    /// A frozen output at `logical`, shown on a board whose units are `unit` logical ones.
    fn frozen(
        output: String,
        path: String,
        handle: image::Handle,
        logical: (i32, i32, u32, u32),
        px_width: u32,
        unit: f32,
    ) -> Self {
        let (x, y, w, h) = logical;
        let width = w as f32 / unit;
        Shot {
            output,
            path,
            handle,
            x: x as f32,
            y: y as f32,
            width,
            height: h as f32 / unit,
            unit,
            scale: px_width as f32 / width.max(1.),
            offers: Vec::new(),
        }
    }

    /// A rectangle the compositor places (global, logical) on this board.
    fn on_board(&self, x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect::new(
            (x as f32 - self.x) / self.unit,
            (y as f32 - self.y) / self.unit,
            width as f32 / self.unit,
            height as f32 / self.unit,
        )
    }

    /// A rectangle of this board in the compositor's global logical units.
    pub fn global(&self, r: Rect) -> Rect {
        Rect::new(
            self.x + r.x * self.unit,
            self.y + r.y * self.unit,
            r.w * self.unit,
            r.h * self.unit,
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drag {
    pub output: String,
    pub start: Point,
    pub at: Point,
    pub right: bool,
    /// The loop of the free target.
    pub points: Vec<Point>,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub label: String,
    pub tone: Ink,
    /// (text, ink, caption)
    pub lines: Vec<(String, Ink, bool)>,
    pub swatch: Option<Color>,
    pub shown: bool,
    pub serial: u64,
}

#[derive(Debug, Clone)]
pub enum Message {
    Captured(u64, Vec<capture::Capture>, Vec<hecate_ipc::Layer>),
    /// The recorder service's state.
    Recorder(std::sync::Arc<recorder::State>),
    /// The board's bar is on screen.
    Drawn,
    Move(String, Point),
    Press(String, bool),
    Release(String, bool),
    Key(Key, keyboard::Modifiers),
    /// A key went down on the board (with what the arm needs).
    KeyDown(Key, keyboard::Modifiers, keyboard::key::Physical, bool),
    KeyUp(keyboard::key::Physical),
    Mode(Action),
    Target(Target),
    Copy,
    Save,
    Edit,
    Sound,
    Mic,
    Done(Action, bool, String, String),
    Translated(String, Result<String, String>),
    AskDone(bool, f32, f32),
    /// The image search's page, when the upload worked.
    Searched(Option<String>),
    ToastHide(u64),
    ToastClosed,
    Tick,
    Stop,
    /// The portal's region is written (or not).
    PortalShot(String, Result<(), String>),
}

#[derive(Default)]
pub struct Region {
    pub open: bool,
    /// Bumped on each open, so a late capture of an older one is dropped.
    generation: u64,
    pub action: Action,
    pub target: Target,
    pub copy: bool,
    pub save: bool,
    pub shots: Vec<Shot>,
    pub pointer: Option<(String, Point)>,
    pub drag: Option<Drag>,
    pub toast: Option<Toast>,
    toast_serial: u64,
    /// A recording runs (Memento's), with the size it was started on.
    pub recording: bool,
    pub rec_size: String,
    pub rec_seconds: u64,
    /// The recorder service as this panel last saw it.
    rec_state: std::sync::Arc<recorder::State>,
    shots_hidden: bool,
    /// The capture file an action uses (and removes).
    taken: Option<String>,
    /// Crossroads asked for this screenshot (an app's interactive Screenshot portal call): the
    /// board takes a region and writes it to the file the question names, nothing else.
    pub portal: Option<PortalShot>,
    /// In portal mode nothing is handed over in the board's first moments, nor by a key held
    /// when it opened (X2 #1).
    pub arm: crate::core::arm::Arm,
    /// Counts the portal's questions, so each one's board is waited for.
    asked: u64,
}

/// The portal question the board answers.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalShot {
    pub id: String,
    /// Where the picture goes (Crossroads makes it and hands its URI to the app).
    pub path: String,
    /// The asking app's name, for the bar: the app's own words, cleaned.
    pub app: String,
    /// Its id where the name alone would hide who asks, or empty.
    pub app_id: String,
}

impl PortalShot {
    fn from_question(id: &str, q: &Value) -> Option<Self> {
        let path = q.get("path")?.as_str()?.to_owned();
        if path.is_empty() {
            return None;
        }
        let app = q
            .get("app_name")
            .and_then(Value::as_str)
            .map(plain)
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "an app".into());
        let app_id = q.get("app_id").and_then(Value::as_str).unwrap_or_default();
        let app_id = true_id(app_id, &app);
        Some(Self {
            id: id.into(),
            path,
            app,
            app_id,
        })
    }
}

/// Cut `px` (pixels) out of the capture at `from` and write it as a PNG to `to`.
pub fn crop_to(from: &str, px: &Rect, to: &str) -> Result<(), String> {
    let img = ::image::open(from).map_err(|e| e.to_string())?;
    let x = px.x.round().max(0.) as u32;
    let y = px.y.round().max(0.) as u32;
    let w = (px.w.round() as u32).min(img.width().saturating_sub(x));
    let h = (px.h.round() as u32).min(img.height().saturating_sub(y));
    if w == 0 || h == 0 {
        return Err("the region is empty".into());
    }
    let part = format!("{to}.part");
    img.crop_imm(x, y, w, h)
        .save_with_format(&part, ::image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    std::fs::rename(&part, to).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })
}

/// Tell the recorder service (started if nothing holds it yet).
fn recorder(command: recorder::Command) {
    crate::services::Handle::<recorder::Recorder>::get().send(command);
}

impl Region {
    /// The rec window's clock, from the recording's own (pauses left out).
    fn tick(&mut self) {
        self.rec_seconds = self
            .rec_state
            .recording
            .as_ref()
            .map_or(0, |r| r.elapsed(std::time::Instant::now()).as_secs());
    }

    pub fn shot(&self, output: &str) -> Option<&Shot> {
        self.shots.iter().find(|s| s.output == output)
    }

    /// An app's question behind the lock starts its wait over when it is back on screen.
    fn under_the_lock(&mut self, ctx: &Ctx) {
        if ctx.locking && self.portal.is_some() {
            self.arm.start();
        }
    }

    fn screen_mode(&self) -> bool {
        self.target == Target::Screen && self.action != Action::Pick
    }

    /// The offer under `p` on `output`: pictures first, then layers, then windows.
    pub fn targeted(&self, output: &str, p: Point) -> Option<&Offer> {
        if self.action == Action::Pick {
            return None;
        }
        let shot = self.shot(output)?;
        let screen = self.screen_mode();
        [Kind::Content, Kind::Layer, Kind::Window]
            .into_iter()
            .filter(|k| !screen || *k == Kind::Window)
            .find_map(|k| shot.offers.iter().find(|o| o.kind == k && o.rect.contains(p)))
    }

    /// The dragged region, while it is one.
    pub fn selection(&self, output: &str) -> Option<Rect> {
        let d = self.drag.as_ref().filter(|d| d.output == output)?;
        Some(Rect::spanning(d.start, d.at))
    }

    pub fn dragged_away(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.start != d.at)
    }

    fn start(&mut self, action: Action, target: Target, ctx: &Ctx) -> Task<Message> {
        self.action = action;
        self.target = target;
        self.copy = true;
        self.save = !ctx.config.screen_snip.save_path.is_empty();
        self.drag = None;
        self.open = true;
        self.generation += 1;
        self.unmap();
        self.shots_hidden = false;
        let wants: Vec<capture::Want> = ctx
            .compositor
            .outputs
            .values()
            .filter_map(|o| {
                let l = o.logical.as_ref()?;
                Some(capture::Want {
                    output: o.name.clone(),
                    width: haiiro_iced::access::px(l.width as f32),
                    height: haiiro_iced::access::px(l.height as f32),
                    content: ctx.config.region_selector.target_regions.content,
                })
            })
            .collect();
        let layers = ctx.config.region_selector.target_regions.layers;
        let generation = self.generation;
        Task::perform(
            async move {
                let layers = if layers { top_layers().await } else { Vec::new() };
                (capture::all(wants).await, layers)
            },
            move |(c, l)| Message::Captured(generation, c, l),
        )
    }

    /// Close the boards (the QML shell unloads them at once).
    fn dismiss(&mut self) {
        if let Some(p) = self.portal.take() {
            crate::core::portal::answer(&p.id, serde_json::json!({ "response": 1 }));
        }
        self.open = false;
        self.drag = None;
        self.pointer = None;
        self.unmap();
    }

    fn unmap(&mut self) {
        // the capture an action took is removed by its command; the rest go here
        let taken = self.taken.take();
        for s in self.shots.drain(..) {
            if taken.as_ref() != Some(&s.path) {
                let _ = std::fs::remove_file(s.path);
            }
        }
    }

    fn captured(&mut self, captures: Vec<capture::Capture>, layers: Vec<hecate_ipc::Layer>, ctx: &Ctx) {
        let cfg = &ctx.config.region_selector.target_regions;
        self.shots = captures
            .into_iter()
            .filter_map(|c| {
                let o = ctx.compositor.outputs.get(&c.output)?;
                let l = o.logical.as_ref()?;
                let mut shot = Shot::frozen(
                    c.output.clone(),
                    c.path,
                    c.handle,
                    (l.x, l.y, l.width, l.height),
                    c.px_width,
                    haiiro_iced::access::scale(),
                );
                let active: Vec<u64> = ctx
                    .compositor
                    .workspaces
                    .iter()
                    .filter(|w| w.is_active && w.output.as_deref() == Some(&c.output))
                    .map(|w| w.id)
                    .collect();
                let layer_offers: Vec<Offer> = layers
                    .iter()
                    .filter(|ly| ly.output == c.output && ly.layer == "top")
                    .filter(|ly| {
                        !(ly.namespace.contains(":bar")
                            || ly.namespace.contains(":verticalBar")
                            || ly.namespace.contains(":dock"))
                    })
                    .map(|ly| Offer {
                        rect: shot.on_board(
                            ly.geometry.x,
                            ly.geometry.y,
                            ly.geometry.width,
                            ly.geometry.height,
                        ),
                        kind: Kind::Layer,
                        label: ly.namespace.clone(),
                    })
                    .collect();
                let layer_rects: Vec<Rect> = layer_offers.iter().map(|o| o.rect).collect();
                // floating windows first, as the QML sort
                let mut wins: Vec<&hecate_ipc::Window> = ctx
                    .compositor
                    .windows
                    .iter()
                    .filter(|w| w.workspace_id.is_some_and(|id| active.contains(&id)) && !w.is_minimized)
                    .collect();
                wins.sort_by_key(|w| std::cmp::Reverse(w.stacking));
                let window_offers: Vec<Offer> = wins
                    .into_iter()
                    .filter_map(|w| {
                        let g = &w.geometry;
                        let rect = shot.on_board(g.x, g.y, g.width, g.height);
                        if geometry::windows_clear_of(vec![rect], &layer_rects).is_empty() {
                            return None;
                        }
                        let app = w.app_id.clone().unwrap_or_default();
                        let label = match &w.title {
                            Some(t) => format!("{app}: {t}"),
                            None => app,
                        };
                        Some(Offer {
                            rect,
                            kind: Kind::Window,
                            label,
                        })
                    })
                    .collect();
                let window_rects: Vec<Rect> = window_offers.iter().map(|o| o.rect).collect();
                let content = geometry::content_regions(c.content.clone(), &window_rects)
                    .into_iter()
                    .map(|rect| Offer {
                        rect,
                        kind: Kind::Content,
                        label: "picture".into(),
                    });
                let mut offers = Vec::new();
                if cfg.windows {
                    offers.extend(window_offers);
                }
                if cfg.layers {
                    offers.extend(layer_offers);
                }
                offers.extend(content);
                shot.offers = offers;
                Some(shot)
            })
            .collect();
        let _ = layers;
        if self.shots.is_empty() {
            self.dismiss();
        }
    }

    fn step_mode(&mut self, step: isize) {
        if self.portal.is_some() {
            return;
        }
        let n = MODES.len() as isize;
        let i = (self.action.index() as isize + step).rem_euclid(n) as usize;
        self.set_mode(MODES[i].1);
    }

    fn set_mode(&mut self, action: Action) {
        if self.portal.is_some() {
            return;
        }
        self.action = action;
        if action.recording() && self.target == Target::Free {
            self.target = Target::Region;
        }
    }

    fn pointer_on(&self) -> Option<(String, Point)> {
        self.pointer
            .clone()
            .or_else(|| self.shots.first().map(|s| (s.output.clone(), Point::ORIGIN)))
    }

    /// Enter: what is selected, else what is under the pointer, else the screen.
    fn take_now(&mut self, ctx: &Ctx) -> Task<Message> {
        let Some((output, p)) = self.pointer_on() else {
            return Task::none();
        };
        let Some(shot) = self.shot(&output).cloned() else {
            return Task::none();
        };
        let full = Rect::new(0., 0., shot.width, shot.height);
        let rect = if self.action == Action::Pick {
            Rect::new(p.x, p.y, 1., 1.)
        } else if self.screen_mode() {
            full
        } else if let Some(sel) = self.selection(&output).filter(|r| r.w >= 1. && r.h >= 1.) {
            sel
        } else if let Some(o) = self.targeted(&output, p) {
            o.rect
                .grow(ctx.config.region_selector.target_regions.selection_padding as f32)
        } else {
            full
        };
        self.snip(&shot, rect, false, ctx)
    }

    fn release(&mut self, output: &str, right: bool, ctx: &Ctx) -> Task<Message> {
        let Some(shot) = self.shot(output).cloned() else {
            return Task::none();
        };
        let p = self
            .pointer
            .as_ref()
            .filter(|(o, _)| o == output)
            .map_or(Point::ORIGIN, |(_, p)| *p);
        if self.action == Action::Pick {
            return self.snip(&shot, Rect::new(p.x, p.y, 1., 1.), right, ctx);
        }
        if self.screen_mode() {
            return self.snip(&shot, Rect::new(0., 0., shot.width, shot.height), right, ctx);
        }
        let Some(drag) = self.drag.take().filter(|d| d.output == output) else {
            return Task::none();
        };
        let rect = if drag.start == drag.at {
            match self.targeted(output, drag.start) {
                Some(o) => o
                    .rect
                    .grow(ctx.config.region_selector.target_regions.selection_padding as f32),
                None => Rect::default(),
            }
        } else if self.target == Target::Free {
            let c = &ctx.config.region_selector.circle;
            let pad = c.padding as f32 + c.stroke_width as f32 / 2.;
            let pts = if drag.points.is_empty() {
                vec![drag.at]
            } else {
                drag.points.clone()
            };
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for q in &pts {
                x0 = x0.min(q.x);
                y0 = y0.min(q.y);
                x1 = x1.max(q.x);
                y1 = y1.max(q.y);
            }
            Rect::new(x0 - pad, y0 - pad, x1 - x0 + 2. * pad, y1 - y0 + 2. * pad)
        } else {
            Rect::spanning(drag.start, drag.at)
        };
        self.snip(&shot, rect, drag.right, ctx)
    }

    /// `snip`: run the mode on `rect` of `shot`.
    fn snip(&mut self, shot: &Shot, rect: Rect, right: bool, ctx: &Ctx) -> Task<Message> {
        if rect.w <= 0. || rect.h <= 0. {
            self.dismiss();
            return Task::none();
        }
        let rect = rect.clamp_to(shot.width, shot.height);
        let px = rect.scaled(shot.scale);
        let path = shot.path.clone();
        if self.portal.is_some() && !self.arm.ready() {
            return Task::none();
        }
        if let Some(p) = self.portal.take() {
            self.taken = Some(path.clone());
            self.dismiss();
            return Task::perform(
                async move {
                    let (from, to) = (path.clone(), p.path.clone());
                    let done = tokio::task::spawn_blocking(move || crop_to(&from, &px, &to))
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r);
                    let _ = tokio::fs::remove_file(&path).await;
                    (p.id, done)
                },
                |(id, done)| Message::PortalShot(id, done),
            );
        }
        let mut action = self.action;
        if action == Action::Copy && right {
            action = Action::Edit;
        }
        // a recording is of the screen itself, not of its capture
        self.taken = (!action.recording()).then(|| path.clone());
        self.dismiss();
        let snip_dir = ctx.config.screen_snip.save_path.clone();
        match action {
            Action::Ocr | Action::Translate | Action::Pick => {
                let script = if action == Action::Pick {
                    actions::pick(&path, &px)
                } else {
                    actions::ocr(&path, &px, &source_language(ctx))
                };
                Task::perform(actions::run(script), move |(ok, out)| {
                    Message::Done(action, ok, out, String::new())
                })
            }
            Action::Ask => {
                if !ctx.config.claude.enable {
                    let _ = std::fs::remove_file(&path);
                    return self.show_toast(
                        "claude: ~/ask",
                        Ink::Gold,
                        vec![
                            ("Claude is off.".into(), Ink::Text, false),
                            ("Switch it on under settings, services.".into(), Ink::Muted, true),
                        ],
                        None,
                    );
                }
                let to = actions::ask_path();
                let (w, h) = (px.w, px.h);
                Task::perform(actions::run(actions::ask(&path, &px, &to)), move |(ok, _)| {
                    Message::AskDone(ok, w, h)
                })
            }
            Action::Copy => {
                let dir = if self.save {
                    if snip_dir.is_empty() {
                        default_save_dir()
                    } else {
                        snip_dir
                    }
                } else {
                    String::new()
                };
                if self.save && !self.copy {
                    actions::detach(&actions::save_only(&path, &px, &dir));
                } else {
                    actions::detach(&actions::copy(&path, &px, &dir));
                }
                Task::none()
            }
            Action::Edit => {
                actions::detach(&actions::edit(
                    &path,
                    &px,
                    ctx.config.region_selector.annotation.use_satty,
                ));
                Task::none()
            }
            Action::Search => {
                let engine = ctx
                    .config
                    .search
                    .image_search
                    .image_search_engine_base_url
                    .clone();
                Task::perform(actions::search(path, px, engine), Message::Searched)
            }
            Action::Record | Action::RecordWithSound => {
                let rec = &ctx.config.screen_record;
                let global = shot.global(rect);
                let sound = rec.system_audio || action == Action::RecordWithSound;
                recorder(recorder::Command::Start(actions::record(
                    &global,
                    &shot.output,
                    sound,
                    rec.microphone,
                )));
                self.rec_size = format!("{}×{}", global.w.round(), global.h.round());
                self.rec_seconds = 0;
                Task::none()
            }
        }
    }

    fn show_toast(
        &mut self,
        label: &str,
        tone: Ink,
        lines: Vec<(String, Ink, bool)>,
        swatch: Option<Color>,
    ) -> Task<Message> {
        self.toast_serial += 1;
        let serial = self.toast_serial;
        self.toast = Some(Toast {
            label: label.into(),
            tone,
            lines,
            swatch,
            shown: true,
            serial,
        });
        Task::perform(common::sleep(Duration::from_secs(6)), move |_| {
            Message::ToastHide(serial)
        })
    }

    fn done(&mut self, action: Action, ok: bool, out: String, ctx: &Ctx) -> Task<Message> {
        let text = out.trim().to_owned();
        match action {
            Action::Pick => {
                let valid = text.len() == 7
                    && text.starts_with('#')
                    && text[1..].chars().all(|c| c.is_ascii_hexdigit());
                if !ok && !valid || !valid {
                    return self.show_toast(
                        "pick: failed",
                        Ink::Love,
                        vec![("Could not read that pixel.".into(), Ink::Text, false)],
                        None,
                    );
                }
                common::copy_text(&text);
                let swatch = u32::from_str_radix(&text[1..], 16)
                    .ok()
                    .map(haiiro_iced::tokens::hex);
                self.show_toast("pick: copied", Ink::Foam, vec![(text, Ink::Text, false)], swatch)
            }
            _ if text.is_empty() => self.show_toast(
                "ocr: nothing",
                Ink::Gold,
                vec![
                    ("No text in the region.".into(), Ink::Text, false),
                    ("Is hecate-ocr installed?".into(), Ink::Muted, true),
                ],
                None,
            ),
            Action::Translate => {
                let argv = crate::panels::launcher::translate_argv(ctx, &text);
                Task::perform(translate(argv), move |r| Message::Translated(text.clone(), r))
            }
            _ => {
                common::copy_text(&text);
                self.show_toast("ocr: copied", Ink::Foam, vec![(text, Ink::Text, false)], None)
            }
        }
    }
}

/// The translator's source language (`auto` when unset), for the OCR's first recognizer.
fn source_language(ctx: &Ctx) -> String {
    ctx.config
        .language
        .translator
        .extra
        .get("sourceLanguage")
        .and_then(|v| v.as_str())
        .unwrap_or("auto")
        .to_owned()
}

/// hecate's top layers, for the layer targets.
async fn top_layers() -> Vec<hecate_ipc::Layer> {
    let fut = crate::ipc::compositor::request(hecate_ipc::Request::Layers);
    match crate::services::hub::runtime().spawn(fut).await {
        Ok(Ok(hecate_ipc::Payload::Layers(l))) => l,
        _ => Vec::new(),
    }
}

fn default_save_dir() -> String {
    let pictures = std::process::Command::new("xdg-user-dir")
        .arg("PICTURES")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| format!("{}/Pictures", std::env::var("HOME").unwrap_or_default()));
    format!("{pictures}/Screenshots")
}

async fn translate(argv: Vec<String>) -> Result<String, String> {
    let fut = tokio::process::Command::new(&argv[0]).args(&argv[1..]).output();
    match crate::services::hub::runtime().spawn(fut).await {
        Ok(Ok(o)) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned()),
        Ok(Ok(o)) => Err(String::from_utf8_lossy(&o.stderr).trim().to_owned()),
        Ok(Err(e)) => Err(format!("{}: {e}", argv[0])),
        Err(e) => Err(e.to_string()),
    }
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            physical_key,
            repeat,
            ..
        }) if status == event::Status::Ignored => {
            Some(Message::KeyDown(key, modifiers, physical_key, repeat))
        }
        iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyUp(physical_key))
        }
        _ => None,
    }
}

/// Top right windows: the toast and the rec window.
fn corner(width: u32, height: u32, top: i32) -> LayerSpec {
    LayerSpec {
        layer: Layer::Overlay,
        anchor: Anchor::Top | Anchor::Right,
        size: LayerSize::px(width, height),
        exclusive_zone: Some(-1),
        margin: Some(Margin {
            top,
            right: 40,
            ..Margin::default()
        }),
        keyboard: KeyboardInteractivity::None,
        events_transparent: false,
    }
}

pub const CORNER_WIDTH: u32 = 380;
pub const REC_HEIGHT: u32 = 96;

impl Panel for Region {
    type Message = Message;

    fn name(&self) -> &'static str {
        "region"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        let mut out = Vec::new();
        let focused = ctx.compositor.focused_output.as_deref();
        // nobody sees an app's question behind the lock: it comes back, and waits, afterwards
        let behind = self.portal.is_some() && ctx.locking;
        for s in self.shots.iter().filter(|_| !self.shots_hidden && !behind) {
            let keyboard = if !self.open {
                KeyboardInteractivity::None
            } else if Some(s.output.as_str()) == focused || focused.is_none() {
                KeyboardInteractivity::Exclusive
            } else {
                KeyboardInteractivity::OnDemand
            };
            out.push(Surface::layer(
                &s.output,
                On::Named(s.output.clone()),
                common::fullscreen(Layer::Overlay, keyboard, 0),
            ));
        }
        let mut top = 56;
        if self.recording {
            out.push(
                Surface::layer("rec", On::Focused, corner(CORNER_WIDTH, REC_HEIGHT, top))
                    .namespace("regionRecord"),
            );
            top += REC_HEIGHT as i32 + 16;
        }
        if let Some(t) = &self.toast {
            out.push(
                Surface::layer(
                    "toast",
                    On::Focused,
                    corner(CORNER_WIDTH, view::toast_height(t), top),
                )
                .namespace("regionToast"),
            );
        }
        out
    }

    fn view<'a>(&'a self, key: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        match key.key.as_str() {
            "rec" => view::rec(self, ctx),
            "toast" => view::toast(self, ctx),
            output => view::board(self, output, ctx),
        }
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        self.under_the_lock(ctx);
        match message {
            Message::Captured(generation, captures, layers) => {
                if generation != self.generation || !self.open {
                    for c in captures {
                        let _ = std::fs::remove_file(c.path);
                    }
                    return Task::none();
                }
                if captures.is_empty()
                    && let Some(p) = self.portal.take()
                {
                    // nothing to pick from: tell the app it failed rather than leave it waiting
                    crate::core::portal::answer(&p.id, serde_json::json!({ "response": 2 }));
                    self.dismiss();
                    return Task::none();
                }
                self.captured(captures, layers, ctx);
                Task::none()
            }
            Message::Drawn => {
                // also when it comes back from behind the lock
                self.arm.start();
                self.arm.drawn();
                Task::none()
            }
            Message::Recorder(state) => {
                let now = state.recording.is_some();
                if now != self.recording {
                    self.rec_seconds = 0;
                    if !now {
                        self.rec_size.clear();
                    }
                }
                self.recording = now;
                self.rec_state = state;
                self.tick();
                Task::none()
            }
            Message::Move(output, p) => {
                if let Some(d) = self.drag.as_mut().filter(|d| d.output == output) {
                    d.at = p;
                    if self.target == Target::Free {
                        d.points.push(p);
                    }
                }
                self.pointer = Some((output, p));
                Task::none()
            }
            Message::Press(output, right) => {
                if !self.open {
                    return Task::none();
                }
                let p = self
                    .pointer
                    .as_ref()
                    .filter(|(o, _)| *o == output)
                    .map_or(Point::ORIGIN, |(_, p)| *p);
                self.drag = Some(Drag {
                    output,
                    start: p,
                    at: p,
                    right,
                    points: Vec::new(),
                });
                Task::none()
            }
            Message::Release(output, right) => {
                if !self.open {
                    return Task::none();
                }
                self.release(&output, right, ctx)
            }
            Message::KeyDown(key, modifiers, physical, repeat) => {
                let enter = matches!(key.as_ref(), Key::Named(Named::Enter));
                let may = self.arm.answer_without_arrows(&key, &physical, repeat, enter);
                if self.portal.is_some() && enter && !may.yes {
                    return Task::none();
                }
                self.update(Message::Key(key, modifiers), ctx)
            }
            Message::KeyUp(physical) => {
                self.arm.release(&physical);
                Task::none()
            }
            Message::Key(key, modifiers) => {
                if !self.open {
                    return Task::none();
                }
                match key.as_ref() {
                    Key::Named(Named::Escape) => {
                        self.dismiss();
                        Task::none()
                    }
                    Key::Named(Named::Tab) => {
                        self.step_mode(if modifiers.shift() { -1 } else { 1 });
                        Task::none()
                    }
                    Key::Named(Named::Enter) => self.take_now(ctx),
                    _ => Task::none(),
                }
            }
            Message::Mode(a) => {
                self.set_mode(a);
                Task::none()
            }
            Message::Target(t) => {
                self.target = t;
                Task::none()
            }
            // at least one of the two stays on
            Message::Copy => {
                if !self.copy || self.save {
                    self.copy = !self.copy;
                }
                Task::none()
            }
            Message::Save => {
                if !self.save || self.copy {
                    self.save = !self.save;
                }
                Task::none()
            }
            Message::Edit if self.portal.is_some() => Task::none(),
            Message::Edit => {
                self.action = if self.action == Action::Edit {
                    Action::Copy
                } else {
                    Action::Edit
                };
                Task::none()
            }
            Message::Sound => {
                common::set_config(
                    "screenRecord.systemAudio",
                    Value::Bool(!ctx.config.screen_record.system_audio),
                );
                Task::none()
            }
            Message::Mic => {
                common::set_config(
                    "screenRecord.microphone",
                    Value::Bool(!ctx.config.screen_record.microphone),
                );
                Task::none()
            }
            Message::Done(action, ok, out, _) => self.done(action, ok, out, ctx),
            Message::Translated(source, result) => match result {
                Ok(t) if !t.is_empty() => {
                    let tr = &ctx.config.language.translator.target_language;
                    let to = if tr == "auto" { "en" } else { tr.as_str() };
                    let label = format!("tr: auto » {to}");
                    self.show_toast(
                        &label,
                        Ink::Pine,
                        vec![(source, Ink::Muted, false), (t, Ink::Text, false)],
                        None,
                    )
                }
                Ok(_) => self.show_toast(
                    "tr: failed",
                    Ink::Love,
                    vec![("trans gave nothing back.".into(), Ink::Text, false)],
                    None,
                ),
                Err(e) => self.show_toast("tr: failed", Ink::Love, vec![(e, Ink::Text, false)], None),
            },
            Message::AskDone(ok, w, h) => {
                if ok {
                    apps::spawn(&[
                        "hecate-shell".into(),
                        "msg".into(),
                        "claudeAsk".into(),
                        "region".into(),
                        actions::ask_path(),
                        format!("{}", w.round()),
                        format!("{}", h.round()),
                    ]);
                    Task::none()
                } else {
                    self.show_toast(
                        "claude: ~/ask",
                        Ink::Love,
                        vec![("Could not take the region.".into(), Ink::Text, false)],
                        None,
                    )
                }
            }
            Message::Searched(page) => {
                actions::searched(page);
                Task::none()
            }
            Message::ToastHide(serial) => {
                if let Some(t) = self.toast.as_mut().filter(|t| t.serial == serial) {
                    t.shown = false;
                }
                Task::none()
            }
            Message::ToastClosed => {
                if self.toast.as_ref().is_some_and(|t| !t.shown) {
                    self.toast = None;
                }
                Task::none()
            }
            Message::Tick => {
                self.tick();
                Task::none()
            }
            Message::Stop => {
                recorder(recorder::Command::Stop);
                Task::none()
            }
            Message::PortalShot(id, done) => {
                let response = match done {
                    Ok(()) => 0,
                    Err(e) => {
                        tracing::warn!("region: the portal screenshot failed: {e}");
                        2
                    }
                };
                crate::core::portal::answer(&id, serde_json::json!({ "response": response }));
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        self.under_the_lock(ctx);
        if let Event::Enabled(enabled) = event {
            if !enabled {
                self.dismiss();
                self.unmap();
                self.toast = None;
            }
            self.recording = *enabled && self.rec_state.recording.is_some();
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let state = crate::services::watch::<recorder::Recorder>(ctx).map(Message::Recorder);
        if self.recording {
            // the rec window's clock; nothing ticks while nothing records
            Subscription::batch([
                state,
                iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick),
            ])
        } else {
            state
        }
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["region"]
    }

    fn portal_kinds(&self) -> &'static [&'static str] {
        &["screenshot"]
    }

    fn portal_ask(&mut self, id: &str, question: &Value, ctx: &Ctx) -> Task<Message> {
        let Some(shot) = PortalShot::from_question(id, question) else {
            crate::core::portal::answer(id, serde_json::json!({ "response": 2 }));
            return Task::none();
        };
        // a selector already open for the person's own shot gives way
        self.dismiss();
        let task = self.start(Action::Copy, Target::Region, ctx);
        self.portal = Some(shot);
        self.arm.start();
        self.asked += 1;
        task
    }

    fn portal_close(&mut self, id: &str, _: &Ctx) -> Task<Message> {
        if self.portal.as_ref().is_some_and(|p| p.id == id) {
            // Crossroads gave up on it: no answer is owed
            self.portal = None;
            self.dismiss();
        }
        Task::none()
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        let rect = Target::Region;
        let task = match call.function() {
            "screenshot" => self.start(Action::Copy, rect, ctx),
            "search" => {
                let t = if ctx.config.search.image_search.use_circle_selection {
                    Target::Free
                } else {
                    rect
                };
                self.start(Action::Search, t, ctx)
            }
            "ocr" => self.start(Action::Ocr, rect, ctx),
            "ask" => self.start(Action::Ask, rect, ctx),
            "translate" => self.start(Action::Translate, rect, ctx),
            "pick" => self.start(Action::Pick, rect, ctx),
            // Lens's "a region": always pick one (the record key would save a clip when the
            // replay buffer is armed), and not while a recording runs
            "recordRegion" => {
                let state = crate::services::Handle::<recorder::Recorder>::get().state();
                if state.recording.is_some() {
                    return Answer::Done(Err("a recording is already running".into()), Task::none());
                }
                self.start(Action::Record, rect, ctx)
            }
            "record" | "recordWithSound" => {
                // the record key: stop what records, else save the replay buffer's last
                // moments, else pick a region to record (boards CaptureMarks and Lens)
                let state = crate::services::Handle::<recorder::Recorder>::get().state();
                match state.key() {
                    recorder::Key::Stop => {
                        recorder(recorder::Command::Stop);
                        return Answer::ok(Task::none());
                    }
                    recorder::Key::SaveClip => {
                        recorder(recorder::Command::SaveClip);
                        return Answer::ok(Task::none());
                    }
                    recorder::Key::Start => {}
                }
                if call.function() == "recordWithSound" {
                    common::set_config("screenRecord.systemAudio", Value::Bool(true));
                }
                self.start(Action::Record, rect, ctx)
            }
            _ => return Answer::Pass,
        };
        Answer::ok(task)
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &[
            "regionScreenshot",
            "regionSearch",
            "regionOcr",
            "regionAsk",
            "regionTranslate",
            "regionPick",
            "regionRecord",
            "regionRecordWithSound",
        ]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        let function = match name {
            "regionScreenshot" => "screenshot",
            "regionSearch" => "search",
            "regionOcr" => "ocr",
            "regionAsk" => "ask",
            "regionTranslate" => "translate",
            "regionPick" => "pick",
            "regionRecord" => "record",
            "regionRecordWithSound" => "recordWithSound",
            _ => return Task::none(),
        };
        match crate::ipc::Call::new("region", function, &[]).check() {
            Ok(call) => match self.ipc(&call, ctx) {
                Answer::Pass | Answer::Later(_) => Task::none(),
                Answer::Done(_, task) => task,
            },
            Err(_) => Task::none(),
        }
    }
}

#[cfg(test)]
mod tests;
