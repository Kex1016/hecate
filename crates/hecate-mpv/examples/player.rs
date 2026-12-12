//! A test player for hecate-mpv, and the harness V1 measures the routes with.
//!
//!   player <media> [--layout full|pane] [--scenario play|storm|scroll|hide]
//!          [--duration <s>] [--loop off|file|reopen] [--sw] [--mpv key=value]...
//!
//! `full` is Scry's layout (video under a transport bar); `pane` is Satchel's preview pane (a
//! file list, a scrolling column with the video in it, an info column). Scenarios run after a
//! three-second warm-up for five seconds: `storm` resizes the window from the compositor
//! (`hecate msg action resize_to`, needs `HECATE_SOCKET`) or the pane, `scroll` scrolls the
//! video out of view and back, `hide` drops the view from the tree every half second (the
//! subsurface must unmap). At the end it prints the route, the renderer and the counters as
//! JSON on stdout. Keys: space pauses, q quits.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use haiiro_iced::iced;
use haiiro_iced::tokens::{hex, palette};
use hecate_mpv::{Event, Looping, Options, Player, RawHandles};
use iced::widget::{column, container, row, scrollable, space, text};
use iced::{Color, Element, Length, Size, Subscription, Task, keyboard, window};

const WARMUP: f64 = 3.0;
const ANIM: f64 = 5.0;
const SCROLL_ID: &str = "pane";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Play,
    Storm,
    Scroll,
    Hide,
}

#[derive(Debug, Clone)]
struct Args {
    file: PathBuf,
    pane: bool,
    scenario: Scenario,
    duration: f64,
    looping: Looping,
    software: bool,
    size: Size,
    /// More mpv options (`--mpv key=value`).
    mpv: Vec<(String, String)>,
}

fn parse_args() -> Args {
    let mut a = Args {
        file: PathBuf::new(),
        pane: false,
        scenario: Scenario::Play,
        duration: 10.0,
        looping: Looping::File,
        software: false,
        size: Size::new(1280.0, 720.0),
        mpv: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--layout" => a.pane = it.next().as_deref() == Some("pane"),
            "--scenario" => {
                a.scenario = match it.next().as_deref() {
                    Some("storm") => Scenario::Storm,
                    Some("scroll") => Scenario::Scroll,
                    Some("hide") => Scenario::Hide,
                    _ => Scenario::Play,
                }
            }
            "--duration" => a.duration = it.next().and_then(|d| d.parse().ok()).unwrap_or(10.0),
            "--loop" => {
                a.looping = match it.next().as_deref() {
                    Some("off") => Looping::Off,
                    Some("reopen") => Looping::Reopen,
                    _ => Looping::File,
                }
            }
            "--sw" => a.software = true,
            "--mpv" => {
                if let Some((k, v)) = it.next().as_deref().and_then(|o| o.split_once('=')) {
                    a.mpv.push((k.into(), v.into()));
                }
            }
            _ => a.file = PathBuf::from(x),
        }
    }
    if a.file.as_os_str().is_empty() {
        eprintln!(
            "usage: player <media> [--layout full|pane] [--scenario play|storm|scroll|hide] [--duration s] [--loop off|file|reopen] [--sw]"
        );
        std::process::exit(2);
    }
    a
}

static ARGS: std::sync::OnceLock<Args> = std::sync::OnceLock::new();

struct App {
    args: Args,
    player: Option<Player>,
    error: Option<String>,
    window: Option<window::Id>,
    loaded_at: Option<Instant>,
    anim_t0: Option<Instant>,
    frames_at_warmup: u64,
    pane: Size,
    shown: bool,
    paused: bool,
    restarted: bool,
    finished: bool,
}

#[derive(Debug, Clone)]
enum Message {
    Opened(Option<window::Id>),
    Handles(Option<RawHandles>),
    Mpv(Event),
    Tick(Instant),
    Key(keyboard::Key),
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let args = ARGS.get().unwrap().clone();
        (
            App {
                args,
                player: None,
                error: None,
                window: None,
                loaded_at: None,
                anim_t0: None,
                frames_at_warmup: 0,
                pane: Size::new(640.0, 360.0),
                shown: true,
                paused: false,
                restarted: false,
                finished: false,
            },
            window::oldest().map(Message::Opened),
        )
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Opened(Some(id)) => {
                self.window = Some(id);
                window::run(id, |w| hecate_mpv::raw_handles(w)).map(Message::Handles)
            }
            Message::Opened(None) => iced::exit(),
            Message::Handles(h) => {
                let opts = Options {
                    software: self.args.software || Options::default().software,
                    mpv: self.args.mpv.clone(),
                    ..Options::default()
                };
                match Player::new(h, &opts).and_then(|p| {
                    p.load_looping(&self.args.file, self.args.looping)?;
                    Ok(p)
                }) {
                    Ok(p) => {
                        eprintln!("route {:?} on {}", p.route(), p.renderer());
                        self.player = Some(p);
                        self.loaded_at = Some(Instant::now());
                    }
                    Err(e) => {
                        eprintln!("player: {e}");
                        self.error = Some(e.to_string());
                    }
                }
                Task::none()
            }
            Message::Mpv(e) => {
                match e {
                    Event::PlaybackRestart => self.restarted = true,
                    Event::EndFile(r) => eprintln!("end of file: {r:?}"),
                    Event::Log { prefix, text, .. } => eprint!("mpv[{prefix}]: {text}"),
                    _ => {}
                }
                Task::none()
            }
            Message::Key(k) => {
                match k.as_ref() {
                    keyboard::Key::Named(keyboard::key::Named::Space) => {
                        if let Some(p) = &self.player {
                            self.paused = !self.paused;
                            let _ = p.set_paused(self.paused);
                        }
                    }
                    keyboard::Key::Character("q") => return self.finish(),
                    _ => {}
                }
                Task::none()
            }
            Message::Tick(now) => self.tick(now),
        }
    }

    fn tick(&mut self, now: Instant) -> Task<Message> {
        let Some(loaded) = self.loaded_at else {
            return Task::none();
        };
        let t = now.saturating_duration_since(loaded).as_secs_f64();
        if self.anim_t0.is_none() && t >= WARMUP {
            self.anim_t0 = Some(now);
            self.frames_at_warmup = self.player.as_ref().map_or(0, |p| p.stats().frames);
            if self.args.scenario == Scenario::Storm && !self.args.pane {
                compositor_resizes(self.args.size);
            }
        }
        let mut task = Task::none();
        if let Some(a0) = self.anim_t0 {
            let at = now.saturating_duration_since(a0).as_secs_f64();
            if at < ANIM {
                let phase = (at * std::f64::consts::TAU * 0.7).sin() as f32;
                match self.args.scenario {
                    Scenario::Storm if self.args.pane => {
                        self.pane = Size::new(640.0 + 280.0 * phase, 360.0 + 160.0 * phase);
                    }
                    Scenario::Scroll => {
                        let y = (900.0 * (0.5 - 0.5 * (at * std::f64::consts::TAU * 0.4).cos())) as f32;
                        task = iced::widget::operation::scroll_to(
                            SCROLL_ID,
                            scrollable::AbsoluteOffset { x: None, y: Some(y) },
                        );
                    }
                    Scenario::Hide => self.shown = ((at * 2.0) as u64).is_multiple_of(2),
                    _ => {}
                }
            } else {
                self.shown = true;
            }
        }
        if t >= self.args.duration {
            return self.finish();
        }
        task
    }

    fn finish(&mut self) -> Task<Message> {
        if std::mem::replace(&mut self.finished, true) {
            return Task::none();
        }
        let Some(p) = &self.player else {
            println!("{{\"error\": {:?}}}", self.error.clone().unwrap_or_default());
            return iced::exit();
        };
        let s = p.stats();
        let measured = self.anim_t0.map_or(0.0, |a| a.elapsed().as_secs_f64()).max(1e-6);
        let drops = p.mpv().get_i64("frame-drop-count").unwrap_or(0);
        println!(
            "{{\"route\": {:?}, \"renderer\": {:?}, \"scenario\": {:?}, \"layout\": {:?}, \"restarted\": {}, \"frames\": {}, \"fps_after_warmup\": {:.1}, \"geometry_changes\": {}, \"late\": {}, \"wait_p50_ms\": {:.2}, \"wait_max_ms\": {:.2}, \"resize_p50_ms\": {:.2}, \"resize_max_ms\": {:.2}, \"render_p50_ms\": {:.2}, \"render_p95_ms\": {:.2}, \"mpv_drops\": {}}}",
            format!("{:?}", p.route()).to_lowercase(),
            p.renderer(),
            format!("{:?}", self.args.scenario).to_lowercase(),
            if self.args.pane { "pane" } else { "full" },
            self.restarted,
            s.frames,
            (s.frames - self.frames_at_warmup) as f64 / measured,
            s.geometry_changes,
            s.late,
            s.wait_p50_ms,
            s.wait_max_ms,
            s.resize_p50_ms,
            s.resize_max_ms,
            s.render_p50_ms,
            s.render_p95_ms,
            drops,
        );
        // Drop the player (stops mpv's threads) before the window goes.
        self.player = None;
        iced::exit()
    }

    fn view(&self) -> Element<'_, Message> {
        let Some(p) = &self.player else {
            let msg = self.error.clone().unwrap_or_else(|| "starting…".into());
            return container(text(msg).color(hex(palette::TEXT)))
                .center(Length::Fill)
                .style(panel)
                .into();
        };
        let video: Element<'_, Message> = if self.shown {
            hecate_mpv::video(p).into()
        } else {
            container(text("hidden").color(hex(palette::SUBTLE)))
                .center(Length::Fill)
                .style(panel)
                .into()
        };
        let content: Element<'_, Message> = if self.args.pane {
            self.pane(video)
        } else {
            let bar = container(
                row![
                    text(if self.paused { "paused" } else { "playing" }).size(16),
                    space::horizontal(),
                    text(format!("{:?} · {}", p.route(), p.renderer())).size(16),
                ]
                .padding(12),
            )
            .style(scrim)
            .width(Length::Fill);
            iced::widget::stack![video, column![space::vertical(), bar]].into()
        };
        hecate_mpv::host(&[p], content)
    }

    /// Satchel's preview pane: only the video's own area has no background.
    fn pane<'a>(&'a self, video: Element<'a, Message>) -> Element<'a, Message> {
        let block = |label: String, h: f32| -> Element<'a, Message> {
            container(text(label).size(14))
                .padding(10)
                .width(Length::Fill)
                .height(h)
                .style(panel)
                .into()
        };
        let mut items = column![block("header".into(), 160.0)];
        items = items.push(container(video).width(Length::Fill).height(self.pane.height));
        for i in 0..8 {
            items = items.push(block(format!("row {i}"), 140.0));
        }
        let pane = scrollable(items)
            .id(SCROLL_ID)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(0).scroller_width(0),
            ))
            .width(self.pane.width)
            .height(Length::Fill);
        let side = container(
            column((0..30).map(|i| text(format!("file-{i:02}.mkv")).size(14).into()))
                .spacing(6)
                .padding(10),
        )
        .width(240)
        .height(Length::Fill)
        .style(panel);
        let info = container(text("info").size(14))
            .padding(10)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(panel);
        row![side, pane, info].into()
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            iced::time::every(Duration::from_millis(16)).map(Message::Tick),
            keyboard::listen().filter_map(|e| match e {
                keyboard::Event::KeyPressed { key, .. } => Some(Message::Key(key)),
                _ => None,
            }),
        ];
        if let Some(p) = &self.player {
            subs.push(p.events().map(Message::Mpv));
        }
        Subscription::batch(subs)
    }
}

/// Resizes the focused window from the compositor's side, as an interactive resize does.
fn compositor_resizes(base: Size) {
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut n = 0;
        while t0.elapsed().as_secs_f64() < ANIM {
            let phase = (t0.elapsed().as_secs_f64() * std::f64::consts::TAU * 0.7).sin() as f32;
            let (w, h) = (
                (base.width + 300.0 * phase) as i32,
                (base.height + 180.0 * phase) as i32,
            );
            let json = format!("{{\"resize_to\":{{\"width\":{w},\"height\":{h}}}}}");
            let ok = std::process::Command::new("hecate")
                .args(["msg", "action", &json])
                .stdout(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                eprintln!("hecate msg action resize_to failed");
                break;
            }
            n += 1;
            std::thread::sleep(Duration::from_millis(8));
        }
        eprintln!("compositor resizes sent: {n}");
    });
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

fn scrim(_: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(
            Color {
                a: 0.8,
                ..hex(palette::BASE)
            }
            .into(),
        ),
        text_color: Some(hex(palette::TEXT)),
        ..Default::default()
    }
}

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "hecate_mpv=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args = parse_args();
    let size = args.size;
    ARGS.set(args).unwrap();
    haiiro_iced::app(iced::application(App::new, App::update, App::view))
        .subscription(App::subscription)
        .style(|_, _| iced::theme::Style {
            background_color: Color::TRANSPARENT,
            text_color: hex(palette::TEXT),
        })
        .window(window::Settings {
            size,
            transparent: true,
            decorations: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "hecate-mpv-player".into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .title("hecate-mpv player")
        .run()
}
