//! The Game Mode overlay on its own, over a made-up machine (a game at 144 fps), for the
//! headless screenshots: `cargo run -p hecate-wisp --example overlay [rest]`. Keys stand in
//! for the pad: arrows move, X (held) ends, A asks, Y priority, B back, Q/E the corner.
//! The pad menu's page and the `wisp` panel in hecate-shell draw the same view.

use std::time::Duration;

use haiiro_iced::iced::widget::{container, stack};
use haiiro_iced::iced::{self, Element, Length, Size, Subscription, keyboard, window};
use haiiro_iced::pad::Kind;
use hecate_sysinfo::{Cpu, Gpu, GpuInfo, Hwmon, Memory, Process, Snapshot, Temp, Unit, UnitKind};
use hecate_wisp::config::Overlay as Settings;
use hecate_wisp::history::History;
use hecate_wisp::overlay::{self, Effect, Key, Overlay};

struct Demo {
    overlay: Overlay,
    snap: Snapshot,
    history: History,
    fps: f64,
}

#[derive(Debug, Clone)]
enum Message {
    Down(keyboard::Key),
    Up(keyboard::Key),
    Tick,
}

fn unit(name: &str) -> Option<Unit> {
    Some(Unit {
        name: name.into(),
        kind: UnitKind::Scope,
        user: Some(1000),
        cgroup: String::new(),
    })
}

fn machine() -> Snapshot {
    let mut s = Snapshot {
        cpu: Some(Cpu {
            load: 0.38,
            ..Default::default()
        }),
        memory: Some(Memory {
            total: 32 * 1024 * 1024,
            used: (14.2 * 1024. * 1024.) as u64,
            ..Default::default()
        }),
        ..Default::default()
    };
    s.sensors.push(Hwmon {
        name: "k10temp".into(),
        temps: vec![Temp {
            label: "Tctl".into(),
            celsius: 61.,
            crit: None,
        }],
        ..Default::default()
    });
    s.gpus.push(Gpu {
        info: GpuInfo {
            driver: "amdgpu".into(),
            vendor: 0x1002,
            ..Default::default()
        },
        busy: Some(0.96),
        vram_used: Some((6.1 * 1024. * 1024. * 1024.) as u64),
        vram_total: Some(8 * 1024 * 1024 * 1024),
        temp_edge: Some(72.),
        ..Default::default()
    });
    let p = |pid, name: &str, cpu, rss, u: Option<&str>| Process {
        pid,
        name: name.into(),
        cpu,
        rss,
        uid: 1000,
        unit: u.and_then(unit),
        ..Default::default()
    };
    s.processes.push(p(
        100,
        "deepwell.x86_64",
        0.41,
        5_200_000,
        Some("app-steam-deepwell-100.scope"),
    ));
    for i in 0..15 {
        s.processes.push(p(
            200 + i,
            "zen",
            0.07 / 15.,
            3_100_000 / 15,
            Some("app-zen-200.scope"),
        ));
    }
    s.processes
        .push(p(300, "hecate", 0.03, 212_000, Some("hecate.service")));
    s.processes
        .push(p(301, "memento", 0.01, 120_000, Some("app-memento-301.scope")));
    s.processes
        .push(p(302, "kitty", 0.01, 96_000, Some("app-kitty-302.scope")));
    s
}

impl Demo {
    fn new() -> Demo {
        let mut overlay = Overlay::new(&Settings::default());
        let snap = machine();
        let mut entries = overlay::entries(&snap, 1);
        for e in &mut entries {
            if e.name == "deepwell.x86_64" {
                e.name = "deepwell".into();
            }
        }
        overlay.set_entries(entries);
        if !std::env::args().any(|a| a == "rest") {
            overlay.open();
        }
        let mut history = History::default();
        for i in 0..240 {
            let wobble = ((i * 37) % 11) as f32 - 5.;
            history.push_fps(144. + wobble * 0.8 - if i % 53 == 0 { 20. } else { 0. });
        }
        Demo {
            overlay,
            snap,
            history,
            fps: 144.,
        }
    }

    fn update(&mut self, m: Message) {
        let key = |k: &keyboard::Key| {
            use keyboard::key::Named;
            Some(match k.as_ref() {
                keyboard::Key::Named(Named::ArrowUp) => Key::Up,
                keyboard::Key::Named(Named::ArrowDown) => Key::Down,
                keyboard::Key::Named(Named::ArrowLeft) => Key::Left,
                keyboard::Key::Named(Named::ArrowRight) => Key::Right,
                keyboard::Key::Character("a") => Key::A,
                keyboard::Key::Character("b") => Key::B,
                keyboard::Key::Character("x") => Key::X,
                keyboard::Key::Character("y") => Key::Y,
                keyboard::Key::Character("q") => Key::Prev,
                keyboard::Key::Character("e") => Key::Next,
                _ => return None,
            })
        };
        match m {
            Message::Down(k) => {
                if k.as_ref() == keyboard::Key::Character("o") {
                    self.overlay.open();
                }
                if let Some(k) = key(&k) {
                    let e = self.overlay.press(k);
                    self.react(e);
                }
            }
            Message::Up(k) => {
                if let Some(k) = key(&k) {
                    self.overlay.release(k);
                }
            }
            Message::Tick => {
                let e = self.overlay.tick(0.02);
                self.react(e);
            }
        }
    }

    fn react(&mut self, effect: Effect) {
        match effect {
            Effect::Run(_, note) => self.overlay.notice = Some(note),
            Effect::Rest | Effect::Corner(_) | Effect::None => {}
        }
    }

    fn view(&self) -> Element<'_, Message> {
        use hecate_wisp::config::Corner;
        let (x, y) = match self.overlay.corner {
            Corner::TopLeft => (iced::Alignment::Start, iced::Alignment::Start),
            Corner::TopRight => (iced::Alignment::End, iced::Alignment::Start),
            Corner::BottomLeft => (iced::Alignment::Start, iced::Alignment::End),
            Corner::BottomRight => (iced::Alignment::End, iced::Alignment::End),
        };
        let o = overlay::view(
            &self.overlay,
            &self.snap,
            &self.history,
            Some(self.fps),
            Kind::One,
        );
        stack([container(o)
            .padding(24.)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(x)
            .align_y(y)
            .into()])
        .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            keyboard::listen().filter_map(|e| match e {
                keyboard::Event::KeyPressed { key, .. } => Some(Message::Down(key)),
                keyboard::Event::KeyReleased { key, .. } => Some(Message::Up(key)),
                _ => None,
            }),
            iced::time::every(Duration::from_millis(20)).map(|_| Message::Tick),
        ])
    }
}

fn main() -> iced::Result {
    haiiro_iced::app(iced::application(Demo::new, Demo::update, Demo::view))
        .subscription(Demo::subscription)
        .theme(|_: &Demo| haiiro_iced::theme())
        .style(|_, _| iced::theme::Style {
            background_color: iced::Color::from_rgb8(0x0e, 0x0c, 0x16),
            text_color: haiiro_iced::Ink::Text.color(),
        })
        .window(window::Settings {
            size: Size::new(1000., 640.),
            decorations: false,
            ..Default::default()
        })
        .run()
}
