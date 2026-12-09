//! The screen translator (`screenTranslator/*.qml`): the focused output frozen, its text read
//! and translated, each translated paragraph drawn over the original in a box of the colours
//! that were there, with the original text under a flat surface box. Scroll zooms, a drag
//! moves, Esc closes. `Mod+Ctrl+Shift+T` (`screenTranslate`) or `screenTranslator translate`.
//!
//! The QML one read the screen with Google Cloud Vision and translated it with Google Cloud
//! Translation, signed in with a service-account key pasted into its bar. This one takes the
//! region translate's path (`regionTranslate`): tesseract reads the screen (every installed
//! language, its TSV gives the paragraphs and their boxes) and `trans` translates each
//! paragraph with `language.translator`'s engine and languages. Nothing leaves the machine but
//! what `trans` sends, and there is no key to set.

pub mod ocr;

use haiiro_iced::iced;
use haiiro_iced::{Frame, Ink, Pixelate, body, caption, draw, hint};
use iced::keyboard::{Key, key::Named};
use iced::mouse::ScrollDelta;
use iced::widget::{Space, container, image, mouse_area, pin, stack, text};
use iced::{Color, Element, Length, Point, Subscription, Task, event};

use self::ocr::Paragraph;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::region::capture::{self, Capture};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Capturing,
    Reading,
    Translating,
    Done,
    Failed,
}

#[derive(Debug, Clone)]
pub enum Message {
    Captured(Option<Box<Capture>>, f32),
    Read(u64, Result<Vec<Paragraph>, String>),
    Translated(u64, Vec<Option<String>>),
    Key(Key),
    Press,
    Release,
    Move(Point),
    Scroll(ScrollDelta),
    Closed,
}

#[derive(Default)]
pub struct Translator {
    phase: Phase,
    open: bool,
    mapped: bool,
    output: String,
    capture: Option<Box<Capture>>,
    /// Capture pixels per logical pixel.
    px_scale: f32,
    paragraphs: Vec<Paragraph>,
    translations: Vec<Option<String>>,
    error: String,
    scale: f32,
    offset: (f32, f32),
    drag: Option<Point>,
    cursor: Point,
    /// A run started before the last close is ignored when it answers.
    run: u64,
}

async fn read(path: String, source: String) -> Result<Vec<Paragraph>, String> {
    let listed = tokio::process::Command::new("sh")
        .args(["-c", ocr::LIST])
        .output()
        .await
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let installed: Vec<String> = listed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    let langs = ocr::languages(&installed, &source, &std::env::var("LANG").unwrap_or_default());
    let out = tokio::process::Command::new("sh")
        .args(["-c", ocr::SCRIPT, "ocr", &path, &langs])
        .output()
        .await
        .map_err(|e| format!("tesseract: {e}"))?;
    let tsv = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() || tsv.is_empty() {
        return Err("Could not read the screen. Is tesseract installed?".into());
    }
    tokio::task::spawn_blocking(move || {
        let mut p = ocr::paragraphs(&tsv);
        if let Ok(img) = ::image::open(&path) {
            ocr::colour(&mut p, &img.to_rgb8());
        }
        p
    })
    .await
    .map_err(|e| e.to_string())
}

/// [`read`], then the capture is removed: the panel keeps the picture it shows in memory.
async fn read_once(path: String, source: String) -> Result<Vec<Paragraph>, String> {
    let r = read(path.clone(), source).await;
    let _ = tokio::fs::remove_file(&path).await;
    r
}

/// Every paragraph through `trans`, four at a time; `None` where it failed.
async fn translate_all(argvs: Vec<Vec<String>>) -> Vec<Option<String>> {
    use futures::StreamExt;
    futures::stream::iter(argvs.into_iter().map(|argv| async move {
        let out = tokio::process::Command::new(&argv[0])
            .args(&argv[1..])
            .output()
            .await
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .filter(|s| !s.is_empty())
    }))
    .buffered(4)
    .collect()
    .await
}

/// `#rrggbb` as a colour at alpha `a` (the overlay ink when it isn't one).
fn hex(s: &str, a: f32) -> Color {
    let rgb = s
        .strip_prefix('#')
        .filter(|h| h.len() == 6)
        .and_then(|h| u32::from_str_radix(h, 16).ok());
    let c = match rgb {
        Some(v) => Color::from_rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8),
        None => Ink::Overlay.color(),
    };
    Color { a, ..c }
}

impl Translator {
    fn start(&mut self, ctx: &Ctx) -> Task<Message> {
        if self.phase != Phase::Idle {
            return Task::none();
        }
        let output = ctx
            .compositor
            .focused_output
            .clone()
            .or_else(|| ctx.outputs.iter().next().cloned())
            .unwrap_or_default();
        let logical = ctx
            .compositor
            .outputs
            .get(&output)
            .and_then(|o| o.logical.as_ref())
            .map_or((0., 0.), |l| (l.width as f32, l.height as f32));
        self.run += 1;
        self.phase = Phase::Capturing;
        self.output = output.clone();
        self.scale = 1.;
        self.offset = (0., 0.);
        self.error.clear();
        self.paragraphs.clear();
        self.translations.clear();
        let want = capture::Want {
            output,
            width: logical.0,
            height: logical.1,
            content: false,
        };
        let width = logical.0;
        // the panel shows only once the screen is captured, so it is never in the picture
        Task::perform(capture::all(vec![want]), move |mut c| {
            let one = c.pop().map(Box::new);
            let scale = one
                .as_ref()
                .map_or(1., |c| if width > 0. { c.px_width as f32 / width } else { 1. });
            Message::Captured(one, scale)
        })
    }

    fn close(&mut self) -> Task<Message> {
        if self.phase == Phase::Idle {
            return Task::none();
        }
        self.open = false;
        self.phase = Phase::Idle;
        self.drag = None;
        if !self.mapped {
            self.capture = None;
        }
        Task::none()
    }

    fn status(&self) -> (&'static str, Ink, String) {
        match self.phase {
            Phase::Failed => ("tr: failed", Ink::Love, self.error.clone()),
            Phase::Capturing => ("tr: working", Ink::Gold, "freezing the screen".into()),
            Phase::Reading => ("tr: working", Ink::Gold, "reading it".into()),
            Phase::Translating => ("tr: working", Ink::Gold, "translating".into()),
            _ => ("tr: working", Ink::Gold, String::new()),
        }
    }

    fn content<'a>(&'a self) -> Element<'a, Message> {
        let Some(c) = &self.capture else {
            return Space::new().into();
        };
        let s = self.scale;
        let (ox, oy) = self.offset;
        let w = c.px_width as f32 / self.px_scale * s;
        let h = c.px_height as f32 / self.px_scale * s;
        let mut layers: Vec<Element<'a, Message>> = vec![
            pin(image(c.handle.clone()).width(w).height(h))
                .x(ox)
                .y(oy)
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        ];
        if self.phase == Phase::Done {
            for (p, t) in self.paragraphs.iter().zip(&self.translations) {
                let Some(t) = t.as_ref().filter(|t| **t != p.text) else {
                    continue;
                };
                let bw = p.at.w / self.px_scale;
                let bh = p.at.h / self.px_scale;
                let size = ocr::fit(t, bw, bh) * s;
                let bg = hex(&p.background, 0.6);
                let ink = hex(&p.ink, 1.);
                let words = text(t.clone())
                    .size(size)
                    .color(ink)
                    .font(haiiro_iced::fonts::MONO);
                let tile = haiiro_iced::deco(words)
                    .width(bw * s)
                    .height(bh * s)
                    .under(move |r, b| {
                        draw::rect(r, b, Ink::Surface);
                        draw::rect(r, b, bg);
                    });
                layers.push(
                    pin(tile)
                        .x(ox + p.at.x / self.px_scale * s)
                        .y(oy + p.at.y / self.px_scale * s)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into(),
                );
            }
        }
        let area = mouse_area(stack(layers).width(Length::Fill).height(Length::Fill))
            .on_press(Message::Press)
            .on_release(Message::Release)
            .on_move(Message::Move)
            .on_scroll(Message::Scroll)
            .interaction(iced::mouse::Interaction::Grab);
        container(area)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .into()
    }

    fn bar<'a>(&'a self, ctx: &'a Ctx) -> Element<'a, Message> {
        let tr = &ctx.config.language.translator;
        let engine = tr
            .extra
            .get("engine")
            .and_then(|v| v.as_str())
            .unwrap_or("google");
        let target = if tr.target_language.is_empty() || tr.target_language == "auto" {
            "en"
        } else {
            tr.target_language.as_str()
        };
        let found = self.translations.iter().filter(|t| t.is_some()).count();
        let words = if self.phase == Phase::Done && self.paragraphs.is_empty() {
            "no text on this screen".to_owned()
        } else {
            format!("tesseract + trans · {engine} → {target} · {found} paragraphs")
        };
        Frame::new()
            .label("hecate: ~/translate")
            .tone(Ink::Pine)
            .width(560)
            .push(caption(words).ink(Ink::Muted))
            .foot(hint("scroll", "zoom"))
            .foot(hint("drag", "move"))
            .foot(hint("esc", "close"))
            .into()
    }
}

fn keys(event: iced::Event, _: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, .. }) => Some(Message::Key(key)),
        _ => None,
    }
}

impl Panel for Translator {
    type Message = Message;

    fn name(&self) -> &'static str {
        "screenTranslator"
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
                On::Named(self.output.clone()),
                common::fullscreen(Layer::Overlay, keyboard, 0),
            )
            .namespace("screenTranslator"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let reduced = common::reduced_motion(ctx);
        let mut layers = vec![
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style::default().background(Color::BLACK))
                .into(),
            self.content(),
        ];
        let working = !matches!(self.phase, Phase::Done | Phase::Idle);
        if working {
            let (label, tone, words) = self.status();
            let mut w = Frame::new()
                .label(label)
                .tone(tone)
                .width(420)
                .push(body(words).wrap().width(Length::Fill));
            w = w.push(caption("esc to stop").ink(Ink::Muted));
            layers.push(common::veil(true, None));
            layers.push(container(w).center(Length::Fill).into());
        }
        let bar = Pixelate::new(self.bar(ctx), self.open)
            .reduced_motion(reduced)
            .on_closed(Message::Closed);
        layers.push(
            container(bar)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Bottom)
                .padding(iced::Padding {
                    bottom: 40.,
                    ..iced::Padding::ZERO
                })
                .into(),
        );
        stack(layers).into()
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Captured(c, scale) => {
                if self.phase != Phase::Capturing {
                    // closed meanwhile: nothing reads it
                    if let Some(c) = c {
                        let _ = std::fs::remove_file(&c.path);
                    }
                    return Task::none();
                }
                let Some(c) = c else {
                    self.phase = Phase::Idle;
                    return Task::none();
                };
                let path = c.path.clone();
                self.capture = Some(c);
                self.px_scale = scale.max(0.01);
                self.open = true;
                self.mapped = true;
                self.phase = Phase::Reading;
                let run = self.run;
                let source = ctx
                    .config
                    .language
                    .translator
                    .extra
                    .get("sourceLanguage")
                    .and_then(|v| v.as_str())
                    .unwrap_or("auto")
                    .to_owned();
                Task::perform(read_once(path, source), move |r| Message::Read(run, r))
            }
            Message::Read(run, r) => {
                if self.phase != Phase::Reading || run != self.run {
                    return Task::none();
                }
                match r {
                    Err(e) => {
                        self.phase = Phase::Failed;
                        self.error = e;
                        Task::none()
                    }
                    Ok(p) => {
                        self.paragraphs = p;
                        self.phase = Phase::Translating;
                        let argvs = self
                            .paragraphs
                            .iter()
                            .map(|p| crate::panels::launcher::translate_argv(ctx, &p.text))
                            .collect();
                        let run = self.run;
                        Task::perform(translate_all(argvs), move |t| Message::Translated(run, t))
                    }
                }
            }
            Message::Translated(run, t) => {
                if self.phase != Phase::Translating || run != self.run {
                    return Task::none();
                }
                if !self.paragraphs.is_empty() && t.iter().all(Option::is_none) {
                    self.phase = Phase::Failed;
                    self.error =
                        "Could not translate. Is trans (translate-shell) installed, and online?".into();
                } else {
                    self.phase = Phase::Done;
                }
                self.translations = t;
                Task::none()
            }
            Message::Key(k) => match k.as_ref() {
                Key::Named(Named::Escape) => self.close(),
                _ => Task::none(),
            },
            Message::Press => {
                self.drag = Some(self.cursor);
                Task::none()
            }
            Message::Release => {
                self.drag = None;
                Task::none()
            }
            Message::Move(p) => {
                if let Some(last) = self.drag {
                    self.offset.0 += p.x - last.x;
                    self.offset.1 += p.y - last.y;
                    self.drag = Some(p);
                }
                self.cursor = p;
                Task::none()
            }
            Message::Scroll(d) => {
                let y = match d {
                    ScrollDelta::Lines { y, .. } => y,
                    ScrollDelta::Pixels { y, .. } => y,
                };
                if y == 0. {
                    return Task::none();
                }
                let old = self.scale;
                let new = (old * if y > 0. { 1.1 } else { 0.9 }).clamp(0.1, 5.);
                // keep the point under the cursor where it is
                let lx = (self.cursor.x - self.offset.0) / old;
                let ly = (self.cursor.y - self.offset.1) / old;
                self.scale = new;
                self.offset = (self.cursor.x - lx * new, self.cursor.y - ly * new);
                Task::none()
            }
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                    self.capture = None;
                }
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            *self = Translator::default();
        }
        Task::none()
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["screenTranslator"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        match call.function() {
            "translate" => Answer::ok(self.start(ctx)),
            _ => Answer::Pass,
        }
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["screenTranslate"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if pressed && name == "screenTranslate" {
            return self.start(ctx);
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests;
