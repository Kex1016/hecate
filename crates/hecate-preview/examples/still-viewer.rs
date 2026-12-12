//! A small gallery over hecate-preview: what Scry does with stills, and the harness V1 takes
//! its screenshots with.
//!
//!   still-viewer <file or directory> [--script <keys>] [--step-ms <ms>]
//!
//! Keys: h/l or arrows previous/next, +/- zoom, 0 1:1, f fit, r/R rotate, x/y flip, b
//! background, i EXIF, q quit. Wheel zooms about the cursor, drag pans, double-click toggles
//! fit and 1:1. `--script` plays keys (comma separated, `.` waits) one per step (default
//! 1500 ms) after the first image is up, then quits; each step is printed as `step <n> <key>`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use haiiro_iced::iced;
use haiiro_iced::tokens::{hex, palette};
use hecate_preview::cache::{Loaded, Prefetcher};
use hecate_preview::gallery;
use hecate_preview::mime::MimeDb;
use hecate_preview::widget::{Shown, View, prefetcher, still};
use iced::futures::channel::mpsc;
use iced::widget::{column, container, row, space, text};
use iced::{Color, Element, Length, Subscription, Task, keyboard, window};

static WAKE: Mutex<Option<mpsc::UnboundedReceiver<PathBuf>>> = Mutex::new(None);

struct App {
    files: Vec<PathBuf>,
    current: usize,
    view: View,
    cache: Prefetcher<Shown>,
    /// A flipped copy of the current still, when flipped.
    flipped: Option<(PathBuf, Arc<Shown>)>,
    exif: Option<Vec<(&'static str, String)>>,
    /// The still on screen (the widget borrows it).
    showing: Option<Arc<Shown>>,
    script: Vec<String>,
    step: usize,
    error: Option<String>,
}

#[derive(Debug, Clone)]
enum Message {
    Decoded,
    View(View),
    Key(keyboard::Key),
    Step,
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let mut args = std::env::args().skip(1);
        let mut target = None;
        let mut script = Vec::new();
        while let Some(a) = args.next() {
            match a.as_str() {
                "--script" => {
                    script = args
                        .next()
                        .unwrap_or_default()
                        .split(',')
                        .map(str::to_string)
                        .collect()
                }
                "--step-ms" => {
                    let ms = args.next().and_then(|m| m.parse().ok()).unwrap_or(1500);
                    STEP_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
                }
                _ => target = Some(PathBuf::from(a)),
            }
        }
        let target = target.unwrap_or_else(|| PathBuf::from("."));
        let (files, current, error) = gallery_of(&target);
        let (tx, rx) = mpsc::unbounded();
        *WAKE.lock().unwrap() = Some(rx);
        let cache = prefetcher(2, 512 << 20, None, move |p: &Path| {
            let _ = tx.unbounded_send(p.to_path_buf());
        });
        let app = App {
            files,
            current,
            view: View::default(),
            cache,
            flipped: None,
            exif: None,
            showing: None,
            script,
            step: 0,
            error,
        };
        app.focus();
        (app, Task::none())
    }

    fn focus(&self) {
        if !self.files.is_empty() {
            self.cache.focus(&self.files, self.current, 2, 1);
        }
    }

    fn path(&self) -> Option<&Path> {
        self.files.get(self.current).map(PathBuf::as_path)
    }

    fn shown(&self) -> Option<Arc<Shown>> {
        let path = self.path()?;
        if let Some((p, s)) = &self.flipped
            && p == path
        {
            return Some(s.clone());
        }
        match self.cache.get(path) {
            Loaded::Ready(s) => Some(s),
            _ => None,
        }
    }

    fn go(&mut self, by: isize) {
        if self.files.is_empty() {
            return;
        }
        let n = self.files.len() as isize;
        self.current = (self.current as isize + by).rem_euclid(n) as usize;
        self.view.reset();
        self.flipped = None;
        if self.exif.is_some() {
            self.exif = self.path().map(exif_of);
        }
        self.focus();
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        let task = self.handle(msg);
        self.showing = self.shown();
        task
    }

    fn handle(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Decoded => Task::none(),
            Message::View(v) => {
                self.view = v;
                Task::none()
            }
            Message::Step => {
                let Some(key) = self.script.get(self.step).cloned() else {
                    return iced::exit();
                };
                self.step += 1;
                println!("step {} {key}", self.step);
                if key == "." {
                    return Task::none();
                }
                let k = match key.as_str() {
                    "right" => keyboard::Key::Named(keyboard::key::Named::ArrowRight),
                    "left" => keyboard::Key::Named(keyboard::key::Named::ArrowLeft),
                    k => keyboard::Key::Character(k.into()),
                };
                self.handle(Message::Key(k))
            }
            Message::Key(k) => {
                use keyboard::key::Named;
                match k.as_ref() {
                    keyboard::Key::Named(Named::ArrowRight) | keyboard::Key::Character("l") => self.go(1),
                    keyboard::Key::Named(Named::ArrowLeft) | keyboard::Key::Character("h") => self.go(-1),
                    keyboard::Key::Character("+" | "=") => self.view.zoom_in(),
                    keyboard::Key::Character("-") => self.view.zoom_out(),
                    keyboard::Key::Character("0") => self.view.actual_size(),
                    keyboard::Key::Character("f") => self.view.fit(),
                    keyboard::Key::Character("r") => self.view.rotate_cw(),
                    keyboard::Key::Character("R") => self.view.rotate_ccw(),
                    keyboard::Key::Character("b") => self.view.background = self.view.background.next(),
                    keyboard::Key::Character(c @ ("x" | "y")) => {
                        if let Some(s) = self.shown() {
                            let f = Arc::new(s.flipped(c == "x"));
                            self.flipped = Some((s.path.clone(), f));
                        }
                    }
                    keyboard::Key::Character("i") => {
                        self.exif = match self.exif {
                            Some(_) => None,
                            None => self.path().map(exif_of),
                        }
                    }
                    keyboard::Key::Character("q") => return iced::exit(),
                    _ => {}
                }
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = match (self.path(), &self.showing) {
            (_, Some(s)) => still(s, &self.view).on_change(Message::View).into(),
            (Some(p), None) => {
                let msg = match self.cache.get(p) {
                    Loaded::Failed(e) => format!("can't show this here: {e}"),
                    _ => "decoding…".into(),
                };
                centred(msg)
            }
            (None, None) => centred(self.error.clone().unwrap_or_else(|| "no images".into())),
        };
        let mut info = String::new();
        if let Some(p) = self.path() {
            info = format!(
                "{}  {}/{}",
                p.file_name().unwrap_or_default().to_string_lossy(),
                self.current + 1,
                self.files.len()
            );
        }
        let right = self.showing.as_ref().map(|s| {
            format!(
                "{:?}  {}×{}  {:.0}%  {:?}  cache {} MiB",
                s.format,
                s.source_size.0,
                s.source_size.1,
                self.view.current_scale() * 100.0,
                self.view.background,
                self.cache.bytes() >> 20
            )
        });
        let bar = container(
            row![
                text(info).size(16),
                space::horizontal(),
                text(right.unwrap_or_default())
                    .size(16)
                    .color(hex(palette::SUBTLE)),
            ]
            .padding([8, 12]),
        )
        .style(|_| container::Style {
            background: Some(hex(palette::SURFACE).into()),
            text_color: Some(hex(palette::TEXT)),
            ..Default::default()
        })
        .width(Length::Fill);
        let mut main = row![container(body).width(Length::Fill).height(Length::Fill)];
        if let Some(fields) = &self.exif {
            let lines = fields.iter().map(|(k, v)| {
                column![
                    text(*k).size(14).color(hex(palette::SUBTLE)),
                    text(v.clone()).size(16)
                ]
                .spacing(2)
                .into()
            });
            main = main.push(
                container(column(lines).spacing(10).padding(12))
                    .width(280)
                    .height(Length::Fill)
                    .style(|_| container::Style {
                        background: Some(hex(palette::SURFACE).into()),
                        text_color: Some(hex(palette::TEXT)),
                        ..Default::default()
                    }),
            );
        }
        column![main, bar].into()
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run(|| {
                use iced::futures::StreamExt;
                let rx = WAKE.lock().unwrap().take();
                iced::futures::stream::iter(rx)
                    .flatten()
                    .map(|_| Message::Decoded)
            }),
            keyboard::listen().filter_map(|e| match e {
                keyboard::Event::KeyPressed { key, .. } => Some(Message::Key(key)),
                _ => None,
            }),
        ];
        if !self.script.is_empty() && (self.step > 0 || self.showing.is_some()) {
            let ms = STEP_MS.load(std::sync::atomic::Ordering::Relaxed);
            subs.push(iced::time::every(Duration::from_millis(ms)).map(|_| Message::Step));
        }
        Subscription::batch(subs)
    }
}

static STEP_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1500);

fn centred<'a>(msg: String) -> Element<'a, Message> {
    container(text(msg).color(hex(palette::SUBTLE)))
        .center(Length::Fill)
        .into()
}

fn exif_of(p: &Path) -> Vec<(&'static str, String)> {
    match hecate_preview::exif::read(p) {
        Some(s) if !s.fields.is_empty() => s.fields,
        _ => vec![("EXIF", "none".to_string())],
    }
}

/// The images next to `target` (a file opens at itself, a directory at its first image).
fn gallery_of(target: &Path) -> (Vec<PathBuf>, usize, Option<String>) {
    let db = MimeDb::load();
    let (dir, file) = if target.is_dir() {
        (target.to_path_buf(), None)
    } else {
        (
            target.parent().unwrap_or(Path::new(".")).to_path_buf(),
            Some(target),
        )
    };
    let opts = gallery::Options {
        video: false,
        audio: false,
        ..Default::default()
    };
    match gallery::list(&dir, &db, &opts) {
        Ok(entries) => {
            let at = file.map_or(0, |f| gallery::position(&entries, f));
            (entries.into_iter().map(|e| e.path).collect(), at, None)
        }
        Err(e) => (Vec::new(), 0, Some(format!("{}: {e}", dir.display()))),
    }
}

fn main() -> iced::Result {
    haiiro_iced::app(iced::application(App::new, App::update, App::view))
        .subscription(App::subscription)
        .theme(|_: &App| haiiro_iced::theme())
        .style(|_, _| iced::theme::Style {
            background_color: hex(palette::BASE),
            text_color: Color::WHITE,
        })
        .window(window::Settings {
            platform_specific: window::settings::PlatformSpecific {
                application_id: "hecate-still-viewer".into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .title("hecate-preview still viewer")
        .run()
}
