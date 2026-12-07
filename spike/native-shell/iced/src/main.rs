//! N1 spike, iced side: a bar on every output with a popup menu, a launcher with a text field
//! (IME through text-input-v3), and a session lock on every output.
//!
//!   spike-iced shell [--launcher] [--popup]    bar on all outputs; optionally open the
//!                                              launcher and/or the bar's menu once bars exist
//!   spike-iced lock                            lock every output; typing "unlock" + Enter unlocks
//!
//! Prints `SPIKE <event> <value>` lines on stdout for the harness.

#[path = "../../shared/apps.rs"]
mod apps;

use std::collections::HashSet;
use std::time::Duration;

use iced::widget::{Space, column, container, row, text, text_input};
use iced::window::Id;
use iced::{Border, Color, Element, Event, Font, Length, Task, event, keyboard};
use iced_layershell::actions::IcedNewPopupSettings;
use iced_layershell::reexport::{
    Anchor, KeyboardInteractivity, Layer, NewLayerShellSettings, OutputOption, PopupAnchor, PopupGravity,
};
use iced_layershell::settings::{LayerShellSettings, Settings, StartMode};
use iced_layershell::to_layer_message;

const BASE: Color = rgb(0x19, 0x17, 0x24);
const SURFACE: Color = rgb(0x1f, 0x1d, 0x2e);
const OVERLAY: Color = rgb(0x26, 0x23, 0x3a);
const MUTED: Color = rgb(0x6e, 0x6a, 0x86);
const TEXT: Color = rgb(0xe0, 0xde, 0xf4);
const GOLD: Color = rgb(0xf6, 0xc1, 0x77);
const PINE: Color = rgb(0x31, 0x74, 0x8f);
const FOAM: Color = rgb(0x9c, 0xcf, 0xd8);

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb8(r, g, b)
}

const VGA: Font = Font::with_name("IBM VGA 8x16");
const BAR_H: u32 = 32;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    say("launch", now_us());
    let result = match args.get(1).map(String::as_str) {
        Some("lock") => lock::run(),
        _ => shell(
            args.iter().any(|a| a == "--launcher"),
            args.iter().any(|a| a == "--popup"),
        ),
    };
    if let Err(err) = result {
        eprintln!("spike-iced: {err}");
        std::process::exit(1);
    }
}

pub fn now_us() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros()
}

pub fn say(event: &str, value: impl std::fmt::Display) {
    println!("SPIKE {event} {value}");
}

/// The haiiro fonts, read at start from `HAIIRO_FONTS_DIR` (hecate's `haiiro-fonts`).
fn fonts() -> Vec<Vec<u8>> {
    let dir = std::env::var("HAIIRO_FONTS_DIR").unwrap_or_default();
    [
        "truetype/haiiro/IBMVGA8x16-Regular.ttf",
        "opentype/haiiro/Unifont.otf",
    ]
    .iter()
    .filter_map(|f| std::fs::read(format!("{dir}/share/fonts/{f}")).ok())
    .collect()
}

fn shell(open_launcher: bool, open_popup: bool) -> Result<(), String> {
    let mut app = iced_layershell::build_pattern::daemon(
        move || Shell::new(open_launcher, open_popup),
        || "spike-bar".to_string(),
        Shell::update,
        Shell::view,
    )
    .subscription(Shell::subscription)
    .settings(Settings {
        layer_settings: LayerShellSettings {
            size: Some((0, BAR_H)),
            exclusive_zone: BAR_H as i32,
            anchor: Anchor::Top | Anchor::Left | Anchor::Right,
            layer: Layer::Top,
            keyboard_interactivity: KeyboardInteractivity::None,
            start_mode: StartMode::AllScreens,
            ..Default::default()
        },
        ..Default::default()
    })
    .default_font(VGA)
    .default_text_size(16);
    for f in fonts() {
        app = app.font(f);
    }
    app.run().map_err(|e| e.to_string())
}

#[derive(Default)]
struct Shell {
    bars: Vec<Id>,
    launcher: Option<Id>,
    popup: Option<Id>,
    mine: HashSet<Id>,
    query: String,
    results: Vec<&'static str>,
    clock: String,
    want_launcher: bool,
    want_popup: bool,
}

#[to_layer_message(multi)]
#[derive(Debug, Clone)]
enum Message {
    Opened(Id),
    Closed(Id),
    Tick,
    ToggleMenu(Id),
    ToggleLauncher,
    Query(String),
    Submit,
    Event(Event),
}

const INPUT: &str = "launcher-input";

fn next_minute() -> Task<Message> {
    let secs = 60 - (now_us() / 1_000_000 % 60) as u64;
    Task::perform(tokio::time::sleep(Duration::from_secs(secs)), |_| Message::Tick)
}

fn clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

impl Shell {
    fn new(want_launcher: bool, want_popup: bool) -> (Self, Task<Message>) {
        let mut s = Shell {
            clock: clock(),
            want_launcher,
            want_popup,
            ..Default::default()
        };
        s.results = apps::search("");
        (s, next_minute())
    }

    fn subscription(&self) -> iced::Subscription<Message> {
        iced::Subscription::batch([
            iced::window::open_events().map(Message::Opened),
            iced::window::close_events().map(Message::Closed),
            event::listen().map(Message::Event),
        ])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Opened(id) => {
                if self.mine.contains(&id) {
                    if Some(id) == self.launcher {
                        return iced::widget::operation::focus(INPUT);
                    }
                    return Task::none();
                }
                self.bars.push(id);
                say("bar-opened", self.bars.len());
                let mut tasks = vec![];
                if std::mem::take(&mut self.want_launcher) {
                    tasks.push(Task::done(Message::ToggleLauncher));
                }
                if std::mem::take(&mut self.want_popup) {
                    tasks.push(Task::done(Message::ToggleMenu(id)));
                }
                Task::batch(tasks)
            }
            Message::Closed(id) => {
                self.bars.retain(|b| *b != id);
                self.mine.remove(&id);
                if self.launcher == Some(id) {
                    self.launcher = None;
                }
                if self.popup == Some(id) {
                    self.popup = None;
                }
                Task::none()
            }
            Message::Tick => {
                self.clock = clock();
                next_minute()
            }
            Message::ToggleMenu(parent) => {
                if let Some(id) = self.popup.take() {
                    return iced::window::close(id);
                }
                let id = Id::unique();
                self.popup = Some(id);
                self.mine.insert(id);
                say("popup", "open");
                Task::done(Message::NewPopUp {
                    settings: IcedNewPopupSettings::new(parent, (220, 152), (8, 0, 72, BAR_H as i32))
                        .anchor(PopupAnchor::BottomLeft)
                        .gravity(PopupGravity::BottomRight),
                    id,
                })
            }
            Message::ToggleLauncher => {
                if let Some(id) = self.launcher.take() {
                    return iced::window::close(id);
                }
                let id = Id::unique();
                self.launcher = Some(id);
                self.mine.insert(id);
                self.query.clear();
                self.results = apps::search("");
                Task::done(Message::NewLayerShell {
                    settings: NewLayerShellSettings {
                        size: Some((640, 420)),
                        layer: Layer::Overlay,
                        anchor: Anchor::empty(),
                        exclusive_zone: None,
                        margin: None,
                        keyboard_interactivity: KeyboardInteractivity::Exclusive,
                        output_option: OutputOption::Active,
                        events_transparent: false,
                        namespace: Some("spike-launcher".into()),
                    },
                    id,
                })
            }
            Message::Query(q) => {
                self.results = apps::search(&q);
                self.query = q;
                say("query", &self.query);
                Task::none()
            }
            Message::Submit => {
                say("submit", self.results.first().copied().unwrap_or(""));
                Task::none()
            }
            Message::Event(Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            })) => match self.launcher.take() {
                Some(id) => iced::window::close(id),
                None => Task::none(),
            },
            Message::Event(_) => Task::none(),
            _ => Task::none(),
        }
    }

    fn view(&self, id: Id) -> Element<'_, Message> {
        if Some(id) == self.launcher {
            self.launcher_view()
        } else if Some(id) == self.popup {
            menu_view()
        } else {
            self.bar_view(id)
        }
    }

    fn bar_view(&self, id: Id) -> Element<'_, Message> {
        let ws = row((1..=4).map(|i| {
            let on = i == 1;
            container(text(i.to_string()).color(if on { BASE } else { MUTED }))
                .padding([4, 10])
                .style(move |_| container::Style {
                    background: on.then(|| GOLD.into()),
                    ..Default::default()
                })
                .into()
        }))
        .spacing(4);
        let menu = iced::widget::button(text("hecate").color(GOLD))
            .padding([4, 10])
            .style(|_, _| iced::widget::button::Style {
                background: None,
                text_color: GOLD,
                ..Default::default()
            })
            .on_press(Message::ToggleMenu(id));
        let bar = row![
            menu,
            ws,
            Space::new().width(Length::Fill),
            text("vol 62%").color(FOAM),
            text(self.clock.clone()).color(TEXT),
        ]
        .spacing(16)
        .padding([0, 12])
        .align_y(iced::alignment::Vertical::Center)
        .height(Length::Fill);
        container(bar)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(BASE.into()),
                border: Border {
                    color: PINE,
                    width: 0.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn launcher_view(&self) -> Element<'_, Message> {
        let input = text_input("search apps", &self.query)
            .id(INPUT)
            .on_input(Message::Query)
            .on_submit(Message::Submit)
            .padding(10)
            .size(16)
            .style(|_, _| text_input::Style {
                background: SURFACE.into(),
                border: Border {
                    color: GOLD,
                    width: 2.0,
                    radius: 0.0.into(),
                },
                icon: MUTED,
                placeholder: MUTED,
                value: TEXT,
                selection: PINE,
            });
        let list = column(self.results.iter().take(9).enumerate().map(|(i, name)| {
            let sel = i == 0;
            container(text(*name).color(if sel { BASE } else { TEXT }))
                .width(Length::Fill)
                .padding([6, 10])
                .style(move |_| container::Style {
                    background: sel.then(|| FOAM.into()),
                    ..Default::default()
                })
                .into()
        }))
        .spacing(2);
        container(column![input, list].spacing(12))
            .padding(16)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| frame())
            .into()
    }
}

fn frame() -> container::Style {
    container::Style {
        background: Some(BASE.into()),
        text_color: Some(TEXT),
        border: Border {
            color: PINE,
            width: 2.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

fn menu_view<'a>() -> Element<'a, Message> {
    let items = ["Settings", "Screenshot", "Lock", "Log out"];
    container(
        column(items.iter().enumerate().map(|(i, s)| {
            container(text(*s).color(if i == 0 { BASE } else { TEXT }))
                .width(Length::Fill)
                .padding([6, 10])
                .style(move |_| container::Style {
                    background: (i == 0).then(|| GOLD.into()),
                    ..Default::default()
                })
                .into()
        }))
        .spacing(2),
    )
    .padding(8)
    .width(Length::Fill)
    .height(Length::Fill)
    .style(|_| container::Style {
        background: Some(OVERLAY.into()),
        ..frame()
    })
    .into()
}

mod lock {
    use super::{BASE, GOLD, INPUT, MUTED, PINE, SURFACE, TEXT, VGA, clock, fonts, now_us, say};
    use iced::widget::{column, container, text, text_input};
    use iced::window::Id;
    use iced::{Border, Element, Length, Task};
    use iced_sessionlock::to_session_message;
    use std::collections::HashSet;

    pub fn run() -> Result<(), String> {
        let mut app = iced_sessionlock::application(Lock::new, Lock::update, Lock::view)
            .subscription(Lock::subscription)
            .default_font(VGA)
            .default_text_size(16);
        for f in fonts() {
            app = app.font(f);
        }
        app.run().map_err(|e| e.to_string())
    }

    #[derive(Default)]
    struct Lock {
        pass: String,
        seen: HashSet<Id>,
    }

    #[to_session_message]
    #[derive(Debug, Clone)]
    enum Message {
        Opened(Id),
        Pass(String),
        Submit,
    }

    impl Lock {
        fn new() -> (Self, Task<Message>) {
            (Self::default(), Task::none())
        }

        pub fn subscription(&self) -> iced::Subscription<Message> {
            iced::window::open_events().map(Message::Opened)
        }

        fn update(&mut self, message: Message) -> Task<Message> {
            match message {
                Message::Opened(id) => {
                    self.seen.insert(id);
                    say("lock-surface", self.seen.len());
                    iced::widget::operation::focus(INPUT)
                }
                Message::Pass(p) => {
                    self.pass = p;
                    Task::none()
                }
                Message::Submit => {
                    if self.pass == "unlock" {
                        say("unlock", now_us());
                        Task::done(Message::UnLock)
                    } else {
                        self.pass.clear();
                        Task::none()
                    }
                }
                _ => Task::none(),
            }
        }

        fn view(&self, _id: Id) -> Element<'_, Message> {
            let field = text_input("password", &self.pass)
                .id(INPUT)
                .secure(true)
                .on_input(Message::Pass)
                .on_submit(Message::Submit)
                .padding(10)
                .width(320)
                .style(|_, _| text_input::Style {
                    background: SURFACE.into(),
                    border: Border {
                        color: GOLD,
                        width: 2.0,
                        radius: 0.0.into(),
                    },
                    icon: MUTED,
                    placeholder: MUTED,
                    value: TEXT,
                    selection: PINE,
                });
            container(
                column![
                    text(clock()).size(64).color(GOLD),
                    text("locked").color(MUTED),
                    field
                ]
                .spacing(16)
                .align_x(iced::alignment::Horizontal::Center),
            )
            .center(Length::Fill)
            .style(|_| container::Style {
                background: Some(BASE.into()),
                ..Default::default()
            })
            .into()
        }
    }
}
