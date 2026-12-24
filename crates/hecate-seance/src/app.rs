//! Seance's windows: the tabs in each, what the keys do to them, and the states a tab can be in.
//!
//! One process has them all (`single`). What happens inside the grid is the library's: the terminal
//! ([`Term`](hecate_seance::widget::Term)) and what the keys and the mouse do to it (`hand`). Here is
//! what is around it: the windows and their tabs (`crate::tabs`), the keymap (`keys`), what is drawn
//! around the grid (`view`, `help`), and the gamepad (`pad`).

mod bell;
pub mod cli;
mod close;
mod help;
mod keys;
mod notices;
mod pad;
mod sight;
pub mod single;
#[cfg(test)]
mod tests;
mod update;
mod view;
mod watch;

use std::collections::BTreeMap;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use haiiro_iced::iced::futures::StreamExt;
use haiiro_iced::iced::keyboard::key::Physical;
use haiiro_iced::iced::{self, Size, Subscription, Task, event, window};
use haiiro_iced::pad::route::{self, Routed};
use haiiro_iced::{Ink, access, fonts};
use hecate_keys::Keymap;
use hecate_seance::input as hand;
use hecate_seance::widget::{Event, KeyPress, Zoom};

use crate::config::{Config, Dirs};
use crate::shell::notify::{self, Post};
use crate::tabs::Tab;
use cli::{Ask, Open};
use single::{Client, Request};

/// The first size of a window: 100 cells by 36, more or less.
const FIRST: Size = Size::new(840., 600.);
const SMALLEST: Size = Size::new(320., 160.);
/// The size in cells stands in the middle this long after the window changed.
const SIZE_SHOWN: Duration = Duration::from_millis(700);
/// How soon after something happened the program in front is looked up.
const LOOK: Duration = Duration::from_millis(200);
/// A process that has no window after this long has no use.
const IDLE: Duration = Duration::from_secs(20);

/// A window.
pub struct Win {
    pub tabs: Vec<Tab>,
    pub at: usize,
    /// Its title when it was given one.
    title: Option<String>,
    /// What its title starts with while hecate is asked to give it the keys.
    raising: Option<String>,
    size: Size,
    zoom: Zoom,
    /// The window's pixels in a logical one, without the text size.
    scale: f32,
    /// It has the keys.
    focused: bool,
    /// It was drawn, so its size is known.
    ready: bool,
    help: bool,
    /// The size in cells is shown, until the ticket with this number comes back.
    sized: Option<u64>,
    /// The keys of a chord so far.
    pending: Vec<KeyPress>,
    /// Keys that went down for Seance, so that the program doesn't hear them come up.
    ours: Vec<Physical>,
    /// Said at the foot for a while.
    notice: Option<(String, Ink)>,
    /// Asked before something that runs is ended.
    closing: Option<close::Closing>,
    /// All its keys, and when a yes counts: to the question about closing, and on a tab that is over.
    arm: hand::Arm,
    /// The tab in sight that is over, with a new number each time it comes into sight.
    over: Option<(u64, u64)>,
}

impl Win {
    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.at)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.at)
    }

    /// This key went down for Seance.
    fn mine(&mut self, key: Physical) {
        if !self.ours.contains(&key) {
            self.ours.push(key);
        }
    }
}

pub struct App {
    dirs: Dirs,
    config: Config,
    keymap: Keymap,
    windows: BTreeMap<window::Id, Win>,
    ids: u64,
    /// The socket others ask for windows on. Without one this process has only its own.
    place: Option<PathBuf>,
    pad: pad::PadState,
    /// The window that had the keys last: the gamepad's.
    front: Option<window::Id>,
    /// Where notices go. None where there is no desktop to take them.
    post: Option<Post>,
}

/// What a tab that is over is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    Close,
    Again,
    /// A shell in the place of a command that can't be started.
    Shell,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Another start of Seance wants a window.
    Asked(Arc<(Request, Mutex<Option<Client>>)>),
    Window(window::Id, window::Event),
    /// A key that the grid didn't take, because something of Seance's own has them.
    Key(window::Id, KeyPress),
    Scale(window::Id, f32),
    /// Something happened in a tab.
    Term(u64, Event),
    Hand(u64, hand::Message),
    Show(window::Id, u64),
    CloseTab(u64),
    Over(u64, Over),
    /// The keys of a tab that is over are on the screen.
    OverSeen(window::Id, u64),
    /// The shell's keyboard is gone by now.
    KeysGone(u64),
    /// Time to see which program is in front.
    Look(u64),
    Sized(window::Id, u64),
    NoticeGone(window::Id),
    /// The settings or the keymap changed on disk.
    Changed,
    Access(access::Access),
    /// Nothing came for a while.
    Idle,
    Pad(Routed),
    PadTick,
    PadAct(usize),
    /// A notice's "show" was chosen.
    Toasted(u64),
    /// Hecate has been asked for the window with this mark.
    Raised(window::Id, String),
    Closing(window::Id, close::Msg),
}

/// The status to end with, when nobody waits for one at the socket.
static STATUS: AtomicI32 = AtomicI32::new(0);

impl App {
    pub fn new(dirs: Dirs, place: Option<PathBuf>) -> App {
        let mut app = App {
            config: Config::default(),
            keymap: Keymap::default(),
            dirs,
            windows: BTreeMap::new(),
            ids: 0,
            place,
            pad: pad::PadState::default(),
            front: None,
            post: None,
        };
        app.read_settings();
        app
    }

    /// Reads the settings and the keymap. Gives what is wrong with them.
    fn read_settings(&mut self) -> Vec<String> {
        let (config, mut wrong) = Config::load(&self.dirs);
        self.config = config;
        self.keymap = keys::load(&self.dirs.config);
        wrong.extend(self.keymap.diagnostics().iter().map(|d| d.message.clone()));
        for w in &wrong {
            tracing::warn!("{w}");
        }
        wrong
    }

    fn id(&mut self) -> u64 {
        self.ids += 1;
        self.ids
    }

    /// The window a tab is in, and where.
    fn find(&self, tab: u64) -> Option<(window::Id, usize)> {
        self.windows
            .iter()
            .find_map(|(id, win)| Some((*id, win.tabs.iter().position(|t| t.id == tab)?)))
    }

    fn tab_mut(&mut self, tab: u64) -> Option<&mut Tab> {
        let (window, at) = self.find(tab)?;
        self.windows.get_mut(&window)?.tabs.get_mut(at)
    }

    /// Whether the user is looking at a tab: it is in front in the window that has the keys.
    fn sees(&self, tab: u64) -> bool {
        self.find(tab)
            .and_then(|(id, at)| Some((self.windows.get(&id)?, at)))
            .is_some_and(|(win, at)| win.focused && win.at == at)
    }

    pub fn title(&self, id: window::Id) -> String {
        let Some(win) = self.windows.get(&id) else {
            return "seance".into();
        };
        let words = match (&win.title, win.tab()) {
            (Some(title), _) => title.clone(),
            (None, Some(tab)) => format!("seance: {}", tab.name(&self.dirs.home).long),
            (None, None) => "seance".into(),
        };
        match &win.raising {
            Some(mark) => format!("{mark}{words}"),
            None => words,
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut all = vec![
            event::listen_with(|event, status, id| match event {
                iced::Event::Keyboard(event) if status == event::Status::Ignored => {
                    Some(Message::Key(id, KeyPress::from_iced(&event)?))
                }
                // these two come with every frame and every move
                iced::Event::Window(window::Event::RedrawRequested(_) | window::Event::Moved(_)) => None,
                iced::Event::Window(event) => Some(Message::Window(id, event)),
                _ => None,
            }),
            route::subscription().map(Message::Pad),
            access::watch().map(Message::Access),
            watch::subscription(self.dirs.config.clone()).map(|()| Message::Changed),
        ];
        if let Some(every) = self.pad.ticking() {
            all.push(iced::time::every(every).map(|_| Message::PadTick));
        }
        Subscription::batch(all)
    }
}

/// A message after some time.
fn after(time: Duration, message: Message) -> Task<Message> {
    Task::perform(async move { tokio::time::sleep(time).await }, move |()| {
        message.clone()
    })
}

fn settings(class: Option<&str>) -> window::Settings {
    window::Settings {
        size: FIRST,
        // iced puts the text size on the first size, not on the smallest one
        min_size: Some(SMALLEST * access::scale()),
        transparent: true,
        decorations: false,
        exit_on_close_request: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: class.unwrap_or(cli::APP_ID).into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// What this process begins with.
pub enum Begin {
    /// Windows for whoever asks at the socket.
    Serve(UnixListener, PathBuf),
    /// One window.
    Alone(Request),
}

/// Runs the windows until the last one is closed, and gives the status to end with.
pub fn run(begin: Begin) -> Result<i32, iced::Error> {
    fonts::load();
    access::load();
    let begin = Mutex::new(Some(begin));
    let boot = move || {
        let begin = begin.lock().ok().and_then(|mut b| b.take());
        let place = match &begin {
            Some(Begin::Serve(_, place)) => Some(place.clone()),
            _ => None,
        };
        let mut app = App::new(Dirs::from_env(), place);
        let (post, toasts) = Post::new();
        app.post = Some(post);
        let shows = Task::run(notify::serve(toasts), Message::Toasted);
        let asked = |request, client| Message::Asked(Arc::new((request, Mutex::new(client))));
        let task = match begin {
            Some(Begin::Serve(listener, _)) => Task::batch([
                Task::run(
                    single::requests(listener).map(|(request, client)| (request, Some(client))),
                    move |(request, client)| asked(request, client),
                ),
                after(IDLE, Message::Idle),
            ]),
            Some(Begin::Alone(request)) => app.update(asked(request, None)),
            None => Task::none(),
        };
        (app, Task::batch([task, shows]))
    };
    iced::daemon(boot, App::update, App::view)
        .title(App::title)
        .subscription(App::subscription)
        .default_font(fonts::MONO)
        .theme(|_: &App, _| haiiro_iced::theme())
        .style(|_, _| iced::theme::Style {
            background_color: iced::Color::TRANSPARENT,
            text_color: Ink::Text.color(),
        })
        .scale_factor(|_, _| access::scale())
        .run()?;
    Ok(STATUS.load(Ordering::Relaxed))
}
