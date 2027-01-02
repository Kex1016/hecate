//! `padSquare`: the square menu (plan part 7, the "square menu" board). Hold the shell button
//! (View + Menu) and a 3x3 grid appears in the middle of the focused output; a stick or the
//! D-pad points at one of the eight outer cells, releasing the buttons opens it, the centre
//! cancels, B cancels. The cell is chosen by direction, never by a moving focus, so a quick
//! flick-and-release works without looking.
//!
//! The button timing is the shell button's (G7, `gamepad::menu::button`): it calls [`post`]
//! with [`Input::Open`] when the hold passes 250 ms, [`Input::Point`] as the direction changes
//! and [`Input::Release`] when both buttons are up. The cells are `gamepad.square` in the
//! config: eight action names for the eight directions clockwise from up (up, up-right, right,
//! down-right, down, down-left, left, up-left).

#[cfg(test)]
mod tests;

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Glyph, Icon, Look, Scale};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{Frame, Pixelate, body};
use iced::widget::{Column, Row, Space, column, container, row};
use iced::{Alignment, Background, Border, Element, Length, Padding, Subscription, Task};

use crate::core::panel::{Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::panels::common;
use crate::panels::gamepad::bus::Bus;
use crate::panels::gamepad::menu::actions::{self, Action};
use crate::panels::gamepad::{home, shut};

/// Where the stick or D-pad points while the shell button is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
    UpLeft,
    UpRight,
    DownLeft,
    DownRight,
    #[default]
    Centre,
}

impl Dir {
    /// The grid cell, 0 to 8 in reading order; 4 is the centre.
    pub fn cell(self) -> usize {
        match self {
            Dir::UpLeft => 0,
            Dir::Up => 1,
            Dir::UpRight => 2,
            Dir::Left => 3,
            Dir::Centre => 4,
            Dir::Right => 5,
            Dir::DownLeft => 6,
            Dir::Down => 7,
            Dir::DownRight => 8,
        }
    }

    /// The index into `gamepad.square` (`None` for the centre).
    pub fn slot(self) -> Option<usize> {
        DIRS.iter().position(|d| *d == self)
    }

    pub fn arrow(self) -> &'static str {
        ["↖", "↑", "↗", "←", "", "→", "↙", "↓", "↘"][self.cell()]
    }

    /// A stick position (x right, y down, both -1..1) as a direction: the centre inside
    /// `deadzone`, else the nearest of the eight 45° sectors.
    pub fn from_stick(x: f32, y: f32, deadzone: f32) -> Dir {
        if (x * x + y * y).sqrt() < deadzone {
            return Dir::Centre;
        }
        // 0 = right, counter-clockwise in screen terms (y down, so negate)
        let a = (-y).atan2(x).to_degrees().rem_euclid(360.);
        match ((a + 22.5) / 45.) as u32 % 8 {
            0 => Dir::Right,
            1 => Dir::UpRight,
            2 => Dir::Up,
            3 => Dir::UpLeft,
            4 => Dir::Left,
            5 => Dir::DownLeft,
            6 => Dir::Down,
            _ => Dir::DownRight,
        }
    }
}

/// The eight outer cells in `gamepad.square`'s order: clockwise from up.
pub const DIRS: [Dir; 8] = [
    Dir::Up,
    Dir::UpRight,
    Dir::Right,
    Dir::DownRight,
    Dir::Down,
    Dir::DownLeft,
    Dir::Left,
    Dir::UpLeft,
];

/// The default cells, where the board draws them (clockwise from up).
pub const DEFAULT: [&str; 8] = [
    "launcher",
    "quick",
    "notifications",
    "session",
    "home",
    "screenshot",
    "windows",
    "media",
];

/// What the shell button asks of the square.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Open,
    Point(Dir),
    /// Both buttons up: open the pointed cell (the centre cancels).
    Release,
    /// B, or the shell button's hold was dropped for another reason.
    Cancel,
    /// The pad in use, for the glyphs.
    Kind(pad::Kind),
}

static BUS: Bus<Input> = Bus::new();

/// Tell the square something, from any thread.
pub fn post(input: Input) {
    BUS.post(input);
}

/// What is posted from now on, for tests elsewhere in the shell.
#[cfg(test)]
pub fn test_inbox() -> tokio::sync::broadcast::Receiver<Input> {
    BUS.subscribe()
}

fn inbox() -> impl futures::Stream<Item = Input> {
    BUS.stream()
}

/// `gamepad.square`: eight action names. Missing or empty entries keep the default of their
/// cell; a list of another length is read as far as it goes.
pub fn cells(ctx: &Ctx) -> [String; 8] {
    let list = &ctx.config.gamepad.square;
    std::array::from_fn(|i| {
        list.get(i)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT[i])
            .to_owned()
    })
}

/// A cell's icon.
pub fn icon(action: &str) -> Icon {
    match action.split_whitespace().next().unwrap_or("") {
        "home" => Icon::Home,
        "launcher" => Icon::Search,
        "quick" => Icon::Quick,
        "notifications" => Icon::Bell,
        "media" => Icon::Media,
        "windows" => Icon::Windows,
        "screenshot" => Icon::Screenshot,
        "record" => Icon::Record,
        "session" => Icon::Power,
        "gamemode" => Icon::Gamemode,
        "volume" => Icon::Volume,
        "mic-mute" => Icon::Mic,
        "steam" => Icon::Games,
        "settings" => Icon::Settings,
        _ => Icon::Apps,
    }
}

/// A cell's name and the small word under it.
pub fn describe(action: &str) -> (String, &'static str) {
    let key = match action {
        "media" => "now playing",
        "launcher" => "search",
        "quick" => "toggles",
        "windows" => "picker",
        "notifications" => "list",
        "screenshot" => "region",
        "home" => "controller",
        "session" => "power",
        "record" => "clip",
        "gamemode" => "toggle",
        "mic-mute" => "toggle",
        "steam" => "gamescope",
        _ => "",
    };
    (action.to_owned(), key)
}

/// What a cell's action comes to.
#[derive(Debug, Clone, PartialEq)]
pub enum Runs {
    /// The controller home, opened rather than toggled.
    Home,
    /// The region picker: the square is the desktop's, where there is something to pick.
    Region,
    /// The shortcut of the pad's notifications list.
    Notifications,
    /// The shell menu's held A: a cell runs as the button is let go, with nothing to hold.
    QuitGame,
    /// As a chord or the shell menu's row would.
    Action(Action),
}

/// `None` for a name nobody knows.
pub fn runs(action: &str) -> Option<Runs> {
    Some(match action.trim() {
        "home" => Runs::Home,
        "screenshot" => Runs::Region,
        "notifications" => Runs::Notifications,
        other => match actions::parse(other)? {
            Action::QuitGame => Runs::QuitGame,
            a => Runs::Action(a),
        },
    })
}

/// Runs a cell's action.
pub fn run(action: &str, ctx: &Ctx) {
    let shell = |args: &[&str]| {
        let mut argv = vec!["hecate-shell".to_owned(), "msg".into()];
        argv.extend(args.iter().map(|s| (*s).to_owned()));
        crate::panels::launcher::apps::spawn(&argv);
    };
    match runs(action) {
        Some(Runs::Home) => home::post(home::Request::Open),
        Some(Runs::Region) => shell(&["region", "screenshot"]),
        // G6's pad notifications list
        Some(Runs::Notifications) => shell(&["shortcut", "trigger", "notificationsOpen"]),
        Some(Runs::QuitGame) => shell(&["shortcut", "trigger", "padQuitGame"]),
        Some(Runs::Action(a)) => actions::run(&a, &ctx.config, ctx.compositor.focused_output.as_deref()),
        None => tracing::warn!("padSquare: no action named {action:?}"),
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Input(Input),
    Cancel,
    Closed,
}

#[derive(Default)]
pub struct PadSquare {
    pub open: bool,
    mapped: bool,
    pub pointed: Dir,
    /// The glyph set of the pad in use.
    pub kind: pad::Kind,
    /// The action that ran on the last release (tests).
    pub last_run: Option<String>,
    /// Run actions for real (off in tests).
    dry: bool,
}

impl PadSquare {
    #[cfg(test)]
    pub fn dry() -> PadSquare {
        PadSquare {
            dry: true,
            ..PadSquare::default()
        }
    }

    pub fn input(&mut self, input: Input, ctx: &Ctx) -> Task<Message> {
        // under the lock or a question nothing opens or runs
        if shut(ctx) && !matches!(input, Input::Kind(_)) {
            self.open = false;
            return Task::none();
        }
        match input {
            Input::Kind(kind) => self.kind = kind,
            Input::Open => {
                self.open = true;
                self.mapped = true;
                self.pointed = Dir::Centre;
            }
            Input::Point(d) if self.open => self.pointed = d,
            Input::Point(_) => {}
            Input::Release if self.open => {
                self.open = false;
                if let Some(slot) = self.pointed.slot() {
                    let action = cells(ctx)[slot].clone();
                    if !self.dry {
                        run(&action, ctx);
                    }
                    self.last_run = Some(action);
                }
            }
            Input::Release => {}
            Input::Cancel => self.open = false,
        }
        Task::none()
    }
}

fn cell<'a>(dir: Dir, action: &str, focused: bool) -> Element<'a, Message> {
    let (name, key) = describe(action);
    let ink = if focused { Ink::Rose } else { Ink::Text };
    let inner = column![
        row![
            body(dir.arrow()).ink(Ink::Muted),
            Space::new().width(Length::Fill)
        ],
        pad::icon_ink(icon(action), Scale::X3, ink.color()),
        body(name).size(24.).ink(ink),
        body(key).ink(Ink::Muted),
    ]
    .align_x(Alignment::Center)
    .spacing(6.);
    let tile = container(inner)
        .width(200.)
        .height(200.)
        .padding(Padding::from([4., 10.]))
        .style(|_| container::Style {
            border: Border {
                color: Ink::HighlightMed.color(),
                width: 2.,
                radius: 0.into(),
            },
            background: Some(Background::Color(Ink::Surface.color())),
            ..container::Style::default()
        });
    // the kit's cell focus: rose frame, overlay fill, rose text
    pad::frame(tile, focused, Look::Cell)
}

fn hub<'a>(kind: pad::Kind) -> Element<'a, Message> {
    container(
        column![
            pad::glyph(Glyph::shell(kind), Scale::X2),
            body("release: open").ink(Ink::Subtle),
            body("back to centre: cancel").ink(Ink::Subtle),
        ]
        .spacing(10.)
        .align_x(Alignment::Center),
    )
    .center(200.)
    .style(|_| container::Style {
        border: Border {
            color: Ink::Pine.color(),
            width: 5.,
            radius: 0.into(),
        },
        background: Some(Background::Color(Ink::Base.color())),
        ..container::Style::default()
    })
    .into()
}

fn view<'a>(s: &'a PadSquare, ctx: &'a Ctx) -> Element<'a, Message> {
    let actions = cells(ctx);
    let mut grid = Column::new().spacing(12.);
    for r in 0..3 {
        let mut line = Row::new().spacing(12.);
        for c in 0..3 {
            let at = r * 3 + c;
            if at == 4 {
                line = line.push(hub(s.kind));
                continue;
            }
            let dir = [
                Dir::UpLeft,
                Dir::Up,
                Dir::UpRight,
                Dir::Left,
                Dir::Centre,
                Dir::Right,
                Dir::DownLeft,
                Dir::Down,
                Dir::DownRight,
            ][at];
            let slot = dir.slot().unwrap_or(0);
            line = line.push(cell(dir, &actions[slot], s.pointed == dir));
        }
        grid = grid.push(line);
    }
    let frame = Frame::new()
        .label("hecate: ~/summon")
        // three 200 px cells, two 12 px gaps, 24 px padding each side
        .width(3. * 200. + 2. * 12. + 2. * 24. + 10.)
        .padding(24.)
        .push(grid)
        .foot(pad::hints(
            &Actions::new().moves("point").shell("release: open").b("cancel"),
            s.kind,
        ));
    let reduced = common::reduced_motion(ctx);
    iced::widget::stack![
        common::veil(true, s.open.then_some(Message::Cancel)),
        container(
            Pixelate::new(frame, s.open)
                .reduced_motion(reduced)
                .on_closed(Message::Closed)
        )
        .center(Length::Fill),
    ]
    .into()
}

impl Panel for PadSquare {
    type Message = Message;

    fn name(&self) -> &'static str {
        "padSquare"
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
        if !self.mapped {
            return vec![];
        }
        // the pad drives it; the keyboard stays where it was
        vec![Surface::layer(
            "main",
            On::Focused,
            common::fullscreen(Layer::Overlay, KeyboardInteractivity::None, home::PAD_BAR),
        )]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        view(self, ctx)
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Input(i) => self.input(i, ctx),
            Message::Cancel => self.input(Input::Cancel, ctx),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.open = false;
            self.mapped = false;
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![Subscription::run(inbox).map(Message::Input)];
        if self.mapped {
            subs.push(
                crate::services::watch::<crate::services::gamepad::Gamepad>(ctx).map(|s| {
                    Message::Input(Input::Kind(
                        s.pads
                            .first()
                            .map_or(pad::Kind::default(), |p| home::kit_kind(p.kind)),
                    ))
                }),
            );
        }
        Subscription::batch(subs)
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &[
            "padSquareOpen",
            "padSquareRelease",
            "padSquareCancel",
            "padSquareUp",
            "padSquareDown",
            "padSquareLeft",
            "padSquareRight",
            "padSquareUpLeft",
            "padSquareUpRight",
            "padSquareDownLeft",
            "padSquareDownRight",
            "padSquareCentre",
        ]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        let input = match name {
            "padSquareOpen" => Input::Open,
            "padSquareRelease" => Input::Release,
            "padSquareCancel" => Input::Cancel,
            "padSquareUp" => Input::Point(Dir::Up),
            "padSquareDown" => Input::Point(Dir::Down),
            "padSquareLeft" => Input::Point(Dir::Left),
            "padSquareRight" => Input::Point(Dir::Right),
            "padSquareUpLeft" => Input::Point(Dir::UpLeft),
            "padSquareUpRight" => Input::Point(Dir::UpRight),
            "padSquareDownLeft" => Input::Point(Dir::DownLeft),
            "padSquareDownRight" => Input::Point(Dir::DownRight),
            "padSquareCentre" => Input::Point(Dir::Centre),
            _ => return Task::none(),
        };
        self.input(input, ctx)
    }
}
