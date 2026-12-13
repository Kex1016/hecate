//! Scribe, the app (E2): the editor widget in tabs, with the prompt line, saving (as the user or
//! through the root helper), the checks on save and the Nix store bar. Satchel's shape with a
//! file in it (ScribeNormal board): the prompt-line header with the tabs at its right, the text,
//! the bars, one status line.
//!
//! - `mod.rs`: the state, the messages, startup, the subscriptions;
//! - `update.rs`: keys, the editor's events, the prompt, the bars' actions;
//! - `files.rs`: opening, saving, checking, closing;
//! - `view.rs`: drawing;
//! - `command.rs`, `prompt.rs`, `check.rs`, `origin.rs`, `save.rs`, `tab.rs`, `pad.rs`: the
//!   parts, each testable without a window.

pub mod check;
pub mod command;
pub mod origin;
pub mod pad;
pub mod prompt;
pub mod save;
pub mod tab;

pub mod files;
mod update;
mod view;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use haiiro_iced::iced::{self, Size, Subscription, Task, event, keyboard, window};

use crate::helper::client::SaveError as RootError;
use crate::helper::write::FileId;
use crate::widget::{Input, Keys, keys::APP_COMMANDS};

use check::Report;
use origin::Found;
use prompt::Prompt;
use tab::Tab;

/// The app's own keys, between the widget's defaults and the user's.
pub const APP_KEYMAP: &str = include_str!("keymap.toml");

/// What the app was started with.
#[derive(Clone, Debug, Default)]
pub struct Start {
    /// Files to open, each with a 1-based line (and column) to start at.
    pub files: Vec<(PathBuf, Option<(usize, usize)>)>,
}

/// A line on the status bar that fades.
#[derive(Clone, Debug)]
pub struct Notice {
    pub text: String,
    pub error: bool,
    pub until: Instant,
}

/// What a bar's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bar {
    SaveRoot,
    /// Put `:w ~/` in the command line.
    SaveCopy,
    Source,
    Draft,
    GotoError,
    /// The leave question: save them, leave them, stay.
    LeaveSave,
    LeaveDiscard,
    /// The changed-on-disk question: save over it, read it again.
    Overwrite,
    Reload,
    /// Esc on a question.
    Stay,
    /// The find prompt's buttons.
    ReplaceOne,
    ReplaceAll,
    Skip,
    ToggleRegex,
    ToggleCase,
    ToggleWord,
}

#[derive(Clone, Debug)]
pub enum Message {
    Scribe(Input),
    Key {
        key: keyboard::Key,
        modified: keyboard::Key,
        mods: keyboard::Modifiers,
        text: Option<String>,
        repeat: bool,
    },
    TabClick(usize),
    Bar(Bar),
    /// A check on save finished for the text at `rev`.
    Checked {
        tab: u64,
        rev: u64,
        report: Option<Report>,
    },
    /// A save as root finished.
    RootSaved {
        tab: u64,
        rev: u64,
        path: PathBuf,
        result: Result<FileId, RootError>,
    },
    /// `g s` looked for the option in the CakeOS source.
    Found {
        option: String,
        found: Option<Found>,
    },
    PasteText(Option<String>),
    /// The shell's pad route: gamepad mode reached the window (or left), or a pad command.
    Route(haiiro_iced::pad::route::Routed),
    Tick,
    CloseRequested,
    Opened(Option<window::Id>),
    Resized(Size),
    Nothing,
}

pub struct App {
    pub keys: Keys,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub prompt: Option<Prompt>,
    /// The replacement's preview line on the find prompt.
    pub preview: Option<crate::widget::Preview>,
    pub notice: Option<Notice>,
    /// `~`: the key list, and how far it is scrolled.
    pub help: Option<usize>,
    /// Tabs with a save as root in flight (the prompt's answer may take a while).
    pub saving: Vec<u64>,
    /// After a leave question's saves, what to do once they all landed.
    pub then: Option<prompt::After>,
    pub history: Vec<String>,
    pub home: PathBuf,
    pub config: PathBuf,
    pub cwd: PathBuf,
    /// The CakeOS source `g s` searches.
    pub source: PathBuf,
    pub next_id: u64,
    pub window: Option<window::Id>,
    pub size: Size,
    /// The pad reading layout (ScribePad board): drawn when gamepad mode reaches the app.
    pub pad: pad::PadView,
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The user's keymap files, read like Satchel's (`$XDG_CONFIG_HOME/hecate-satchel/keymap.toml`,
/// where Scribe's `[editor]` sections live).
pub fn keymap_files(config: &Path) -> Vec<(String, String)> {
    let mut out = vec![("scribe".to_string(), APP_KEYMAP.to_string())];
    let p = config.join("hecate-satchel/keymap.toml");
    if let Ok(t) = std::fs::read_to_string(&p) {
        out.push((p.display().to_string(), t));
    }
    out
}

impl App {
    pub fn new(start: Start) -> (App, Task<Message>) {
        let home = env_path("HOME").unwrap_or_else(|| "/".into());
        let config = env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
        let files = keymap_files(&config);
        let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        let keys = Keys::load(&refs, APP_COMMANDS);
        let mut app = App {
            keys,
            tabs: Vec::new(),
            active: 0,
            prompt: None,
            preview: None,
            notice: None,
            help: None,
            saving: Vec::new(),
            then: None,
            history: Vec::new(),
            home,
            config,
            cwd,
            source: env_path("SCRIBE_CAKEOS_SOURCE").unwrap_or_else(|| origin::CAKEOS_SOURCE.into()),
            next_id: 1,
            window: None,
            size: Size::new(1280., 800.),
            pad: pad::PadView::default(),
        };
        let diags: Vec<String> = app
            .keys
            .edit
            .diagnostics()
            .iter()
            .map(|d| d.to_string())
            .collect();
        for (path, at) in start.files {
            app.open(&path, at);
        }
        if app.tabs.is_empty() {
            app.new_draft(String::new(), "draft".into(), None);
        }
        app.active = 0;
        if let Some(first) = diags.first() {
            let more = diags.len() - 1;
            let text = if more > 0 {
                format!("keymap: {first} (and {more} more)")
            } else {
                format!("keymap: {first}")
            };
            app.say(text, true);
        }
        (app, window::oldest().map(Message::Opened))
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn say(&mut self, text: impl Into<String>, error: bool) {
        let text = text.into();
        if error {
            tracing::warn!("{text}");
        }
        self.notice = Some(Notice {
            text,
            error,
            until: Instant::now() + Duration::from_secs(if error { 8 } else { 4 }),
        });
    }

    pub fn title(&self) -> String {
        let t = self.tab();
        let changed = if t.unsaved() && t.path.is_some() {
            " [+]"
        } else {
            ""
        };
        format!("scribe: {}{changed}", t.shown(&self.home))
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![event::listen_with(|ev, status, _| match ev {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                text,
                repeat,
                ..
            }) if status == event::Status::Ignored => Some(Message::Key {
                key,
                modified: modified_key,
                mods: modifiers,
                text: text.map(|t| t.to_string()),
                repeat,
            }),
            iced::Event::Window(window::Event::CloseRequested) => Some(Message::CloseRequested),
            iced::Event::Window(window::Event::Resized(s)) => Some(Message::Resized(s)),
            _ => None,
        })];
        // A question redraws until it is armed (its buttons light up then), not after.
        let arming = self.prompt.as_ref().is_some_and(|p| !p.armed(Instant::now()));
        if self.notice.is_some() || arming {
            subs.push(iced::time::every(Duration::from_millis(200)).map(|_| Message::Tick));
        }
        subs.push(haiiro_iced::pad::route::subscription().map(Message::Route));
        Subscription::batch(subs)
    }
}

/// Runs the window.
pub fn run(start: Start) -> iced::Result {
    run_with(move || App::new(start.clone()))
}

/// Runs the window on an app built by `boot` (the screenshot scenes build theirs).
pub fn run_with(boot: impl Fn() -> (App, Task<Message>) + 'static) -> iced::Result {
    haiiro_iced::app(iced::application(boot, App::update, App::view))
        .subscription(App::subscription)
        .title(App::title)
        .theme(|_: &App| haiiro_iced::theme())
        .style(|_, _| iced::theme::Style {
            background_color: iced::Color::TRANSPARENT,
            text_color: haiiro_iced::Ink::Text.color(),
        })
        .window(window::Settings {
            size: Size::new(1280., 800.),
            min_size: Some(Size::new(480., 240.)),
            transparent: true,
            decorations: false,
            exit_on_close_request: false,
            platform_specific: window::settings::PlatformSpecific {
                application_id: "moe.haiiro.scribe".into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .run()
}
