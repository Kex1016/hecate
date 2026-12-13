//! A window around the Scry widget for checks and screenshots (not the Scry app, which is V3):
//!
//!   scry-harness <file or folder> [--layout full|pane] [--script <keys>] [--step-ms <ms>]
//!
//! `full` is the viewer's layout (stage, info pane, a status line); `pane` is Satchel's: a file
//! list on the left, the preview (widget in preview mode) on the right. Keys: h/l previous/next
//! file, +/- zoom, 0 fit, 1 1:1, r/R rotate, x/y flip, b background, d dither, m native or mpv,
//! p play, s stop, space pause, i info, q quit. `--script` plays keys (comma separated, `.`
//! waits, `spc` is space) one per step (default 1500 ms) once the first file is up, then
//! quits. It prints `step <n> <key>`, `ready <file> <ms>` (open to something on the stage) and
//! `mpv started at step <n>` on stdout.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use haiiro_iced::iced;
use haiiro_iced::tokens::{hex, palette};
use haiiro_iced::{Ink, Role, keycap, text};
use hecate_preview::gallery;
use hecate_scry::{Mode, Options, Scry, info};
use iced::widget::{column, container, row, space};
use iced::{Color, Element, Length, Subscription, Task, keyboard, window};

static STEP_MS: AtomicU64 = AtomicU64::new(1500);

struct App {
    scry: Scry,
    files: Vec<PathBuf>,
    current: usize,
    info: bool,
    dither: bool,
    script: Vec<String>,
    step: usize,
    opened_at: Option<Instant>,
    had_player: bool,
}

#[derive(Debug, Clone)]
enum Message {
    Opened(Option<window::Id>),
    Scry(hecate_scry::Message),
    Key(keyboard::Key),
    Step,
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let mut args = std::env::args().skip(1);
        let (mut target, mut pane, mut script) = (None, false, Vec::new());
        while let Some(a) = args.next() {
            match a.as_str() {
                "--layout" => pane = args.next().as_deref() == Some("pane"),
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
                    STEP_MS.store(ms, Ordering::Relaxed);
                }
                _ => target = Some(PathBuf::from(a)),
            }
        }
        let target = target.unwrap_or_else(|| PathBuf::from("."));
        let db = hecate_preview::mime::MimeDb::load();
        let (dir, file) = if target.is_dir() {
            (target.clone(), None)
        } else {
            (
                target.parent().unwrap_or(Path::new(".")).to_path_buf(),
                Some(target.clone()),
            )
        };
        let files: Vec<PathBuf> = gallery::list(&dir, &db, &gallery::Options::default())
            .map(|v| v.into_iter().map(|e| e.path).collect())
            .unwrap_or_default();
        let current = file.and_then(|f| files.iter().position(|p| *p == f)).unwrap_or(0);
        let opts = if pane { Options::preview() } else { Options::full() };
        let app = App {
            scry: Scry::new(opts),
            files,
            current,
            info: true,
            dither: false,
            script,
            step: 0,
            opened_at: None,
            had_player: false,
        };
        (app, window::oldest().map(Message::Opened))
    }

    fn open(&mut self) -> Task<Message> {
        let Some(p) = self.files.get(self.current).cloned() else {
            return Task::none();
        };
        self.opened_at = Some(Instant::now());
        self.scry.focus(&self.files, self.current);
        self.scry.open(p).map(Message::Scry)
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        let task = match msg {
            Message::Opened(Some(id)) => Task::batch([self.scry.attach(id).map(Message::Scry), self.open()]),
            Message::Opened(None) => iced::exit(),
            Message::Scry(m) => self.scry.update(m).map(Message::Scry),
            Message::Key(k) => self.key(k),
            Message::Step => {
                let Some(key) = self.script.get(self.step).cloned() else {
                    return iced::exit();
                };
                self.step += 1;
                println!("step {} {key}", self.step);
                if key == "." {
                    Task::none()
                } else {
                    let k = match key.as_str() {
                        "spc" => keyboard::Key::Named(keyboard::key::Named::Space),
                        k => keyboard::Key::Character(k.into()),
                    };
                    self.key(k)
                }
            }
        };
        if let Some(t) = self.opened_at
            && self.scry.ready()
        {
            self.opened_at = None;
            let name = self.scry.path().and_then(|p| p.file_name()).unwrap_or_default();
            println!(
                "ready {} {:.1} ms ({:?})",
                name.to_string_lossy(),
                t.elapsed().as_secs_f64() * 1000.0,
                self.scry.draw()
            );
        }
        if !self.had_player && self.scry.player().is_some() {
            self.had_player = true;
            println!(
                "mpv started at step {} ({:?})",
                self.step,
                self.scry.player().map(|p| p.route())
            );
        }
        task
    }

    fn key(&mut self, k: keyboard::Key) -> Task<Message> {
        let s = &mut self.scry;
        match k.as_ref() {
            keyboard::Key::Named(keyboard::key::Named::Space) => s.toggle_pause(),
            keyboard::Key::Character(c) => match c {
                "l" | "h" => {
                    if !self.files.is_empty() {
                        let n = self.files.len();
                        self.current = if c == "l" {
                            (self.current + 1) % n
                        } else {
                            (self.current + n - 1) % n
                        };
                        return self.open();
                    }
                }
                "+" => s.zoom_in(),
                "-" => s.zoom_out(),
                "0" => s.fit(),
                "1" => s.actual_size(),
                "r" => s.rotate_cw(),
                "R" => s.rotate_ccw(),
                "x" => return s.flip(true).map(Message::Scry),
                "y" => return s.flip(false).map(Message::Scry),
                "b" => s.cycle_background(),
                "d" => {
                    self.dither = !self.dither;
                    return s.set_dither(self.dither).map(Message::Scry);
                }
                "m" => return s.toggle_draw().map(Message::Scry),
                "p" => return s.play().map(Message::Scry),
                "s" => s.stop(),
                "i" => self.info = !self.info,
                "q" => return iced::exit(),
                _ => {}
            },
            _ => {}
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let stage = self.scry.view().map(Message::Scry);
        let content: Element<'_, Message> = match self.scry.mode() {
            Mode::Full => {
                let mut top = row![stage];
                if self.info {
                    top = top.push(
                        container(info::view(&self.scry.info()))
                            .width(380)
                            .height(Length::Fill)
                            .style(panel),
                    );
                }
                column![top.height(Length::Fill), self.status()].into()
            }
            Mode::Preview => {
                let list = column(self.files.iter().enumerate().map(|(i, f)| {
                    let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let on = i == self.current;
                    container(
                        text(Role::Body, format!("{} {name}", if on { "»" } else { " " }))
                            .ink(if on { Ink::Text } else { Ink::Subtle })
                            .truncate(),
                    )
                    .padding([3, 10])
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: on.then(|| hex(palette::OVERLAY).into()),
                        ..Default::default()
                    })
                    .into()
                }));
                let side = container(list.spacing(2))
                    .padding([8, 0])
                    .width(320)
                    .height(Length::Fill)
                    .style(panel);
                let mut right = column![container(stage).height(Length::FillPortion(3))];
                if self.info {
                    right = right.push(
                        container(info::view(&self.scry.info()))
                            .height(Length::FillPortion(2))
                            .width(Length::Fill)
                            .style(panel),
                    );
                }
                row![side, right.width(Length::Fill)].into()
            }
        };
        hecate_scry::host(&[&self.scry], content)
    }

    fn status(&self) -> Element<'_, Message> {
        let i = self.scry.info();
        let playing = self.scry.is_playing();
        let mut line = row![
            container(text(Role::Badge, if playing { "PLAY" } else { "VIEW" }).ink(Ink::Base))
                .padding([2, 8])
                .style(|_| container::Style {
                    background: Some(hex(palette::PINE).into()),
                    ..Default::default()
                }),
            text(Role::Body, i.name()).ink(Ink::Text),
        ]
        .spacing(12)
        .align_y(iced::Alignment::Center);
        if playing {
            let pb = self.scry.playback();
            if let Some(pos) = pb.position {
                line = line.push(
                    text(
                        Role::Body,
                        format!(
                            "{} / {}",
                            info::clock(pos),
                            pb.duration.map(info::clock).unwrap_or_default()
                        ),
                    )
                    .ink(Ink::Subtle),
                );
            }
        } else if let Some(s) = &i.shown {
            line = line.push(text(Role::Body, s.clone()).ink(Ink::Subtle));
        }
        line = line.push(space::horizontal());
        for (k, w) in [
            ("h l", "previous, next"),
            ("+ -", "zoom"),
            ("r", "rotate"),
            ("m", "path"),
            ("p", "play"),
        ] {
            line = line.push(row![keycap(k), text(Role::Caption, w).ink(Ink::Subtle)].spacing(4));
        }
        line = line.push(
            text(
                Role::Body,
                format!("{}/{}", self.current + 1, self.files.len().max(1)),
            )
            .ink(Ink::Text),
        );
        container(line)
            .padding([8, 12])
            .width(Length::Fill)
            .style(panel)
            .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            self.scry.subscription().map(Message::Scry),
            keyboard::listen().filter_map(|e| match e {
                keyboard::Event::KeyPressed { key, .. } => Some(Message::Key(key)),
                _ => None,
            }),
        ];
        if !self.script.is_empty() && (self.step > 0 || self.scry.ready()) {
            subs.push(
                iced::time::every(Duration::from_millis(STEP_MS.load(Ordering::Relaxed)))
                    .map(|_| Message::Step),
            );
        }
        Subscription::batch(subs)
    }
}

fn panel(_: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(hex(palette::SURFACE).into()),
        text_color: Some(hex(palette::TEXT)),
        border: iced::Border {
            color: hex(palette::HIGHLIGHT_MED),
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "hecate_mpv=info,hecate_scry=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    haiiro_iced::app(iced::application(App::new, App::update, App::view))
        .subscription(App::subscription)
        .style(|_, _| iced::theme::Style {
            background_color: Color::TRANSPARENT,
            text_color: hex(palette::TEXT),
        })
        .window(window::Settings {
            size: iced::Size::new(1440.0, 900.0),
            transparent: true,
            decorations: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "hecate-scry-harness".into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .title("scry harness")
        .run()
}
