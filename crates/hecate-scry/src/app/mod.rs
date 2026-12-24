//! Scry's window (plan part 10d, the D0 Scry boards): one file at a time with the folder as a
//! strip, the folder as a grid, video and audio with mpv drawing the picture and Scry drawing
//! everything around it.
//!
//! - `mod.rs`: the state, what workers send, the messages, startup and subscriptions;
//! - `update.rs`: keys, commands, the player's events, MPRIS, the pad, the slideshow;
//! - `view.rs`: the layouts (single, grid, video, audio, pad, fullscreen), header and status.

pub mod bus;
pub mod config;
pub mod files;
pub mod keys;
pub mod pad;
mod script;
mod update;
mod view;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::iced::widget::image::Handle;
use haiiro_iced::iced::{self, Size, Subscription, Task, event, keyboard, window};
use hecate_keys::{HelpEntry, Key, Keymap};
use hecate_preview::mime::MimeDb;
use hecate_scry::{Background, Options, Scry};

use self::bus::Bus;
use self::config::{Config, Dirs};
use self::pad::PadState;
use crate::gallery::{self, Gallery, Item, Kind as GKind, Thumb, Thumbs};
use crate::media::{Media, Tags, TrackKind, mpris};

/// What the window starts with.
#[derive(Debug, Clone)]
pub enum Start {
    /// One file: it shows at once, its folder fills in around it.
    File(PathBuf),
    /// A folder: the grid.
    Dir(PathBuf),
    /// Several files (from a file manager's selection): just those, in that order.
    Files(Vec<PathBuf>),
}

/// What workers send.
#[derive(Debug, Clone)]
pub enum Event {
    Listed { dir: PathBuf, items: Vec<Item> },
    ListFailed { dir: PathBuf, error: String },
    Thumb(PathBuf, Option<Arc<Thumb>>),
    Tags(PathBuf, Tags),
    SeekPreview(PathBuf, u32, Option<Handle>),
    Trashed { gone: Vec<PathBuf>, errors: Vec<String> },
    Said { text: String, error: bool },
}

#[derive(Debug, Clone)]
pub enum Message {
    Opened(Option<window::Id>),
    Scry(hecate_scry::Message),
    Key {
        key: keyboard::Key,
        modified: keyboard::Key,
        mods: keyboard::Modifiers,
        text: Option<String>,
    },
    Bus(Event),
    Mpris(mpris::Cmd),
    /// One raw pad event (the headless harness's; see `pad`).
    Pad(haiiro_iced::pad::Input),
    /// The shell's pad route: gamepad mode reached the window (or left), a pad command, the
    /// right stick.
    Route(haiiro_iced::pad::route::Routed),
    Tick,
    Resized(Size),
    CloseRequested,
    /// A click on a grid tile.
    Pick(usize),
    GridOpen(usize),
    /// Rows to scroll the grid.
    GridWheel(f32),
    StripPick(usize),
    /// Header choices.
    Background(usize),
    FontBackground(usize),
    Size(usize),
    Show(usize),
    /// Seek bar.
    SeekTo(f32),
    SeekHover(Option<f32>),
    /// The finger that looked along the bar was lifted here.
    SeekDrop(f32),
    Volume(f64),
    Track(TrackKind, Option<i64>),
    Chapter(usize),
    PlaylistPick(usize),
}

/// Single file or the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Single,
    Grid,
}

pub struct Notice {
    pub text: String,
    pub error: bool,
    pub until: Instant,
}

#[derive(Debug, Clone)]
pub enum PromptFor {
    /// The filter as it was before, for Esc.
    Filter {
        before: Option<String>,
    },
    Rename(PathBuf),
    /// The sample line as it was before, for Esc.
    Sample {
        before: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Prompt {
    pub purpose: PromptFor,
    pub text: String,
    /// In chars.
    pub cursor: usize,
}

pub struct Help {
    pub section: String,
    pub entries: Vec<HelpEntry>,
    pub top: usize,
}

pub struct App {
    pub cfg: Config,
    pub keymap: Keymap,
    pub db: Arc<MimeDb>,
    pub scry: Scry,
    pub window: Option<window::Id>,
    pub screen: Screen,
    pub gallery: Gallery,
    /// The gallery is a folder sorted Satchel's way (not files given in order).
    pub sorted: bool,
    pub thumbs: Thumbs,
    /// The grid's columns and rows as last drawn.
    pub layout: Cell<(usize, usize)>,
    pub media: Media,
    pub background: Background,
    pub info: bool,
    pub fullscreen: bool,
    pub pending: Vec<Key>,
    pub pending_at: Option<Instant>,
    pub prompt: Option<Prompt>,
    pub help: Option<Help>,
    pub notice: Option<Notice>,
    /// When the slideshow moves on next.
    pub slideshow: Option<Instant>,
    pub pad: PadState,
    /// The last input was a pad's: the ScryPad layout.
    pub pad_mode: bool,
    pub mpris_last: Option<mpris::Snapshot>,
    pub mpris_at: Instant,
    pub seeked: bool,
    /// The cover written for MPRIS, by file.
    pub art: Option<(PathBuf, Option<String>)>,
    pub thumbnailer: Option<PathBuf>,
    pub preview_busy: bool,
    pub size: Size,
    pub listing: bool,
    pub script: Option<script::Script>,
    /// The folder is listed for its fonts: the file it was opened on is one.
    pub fonts: bool,
    /// The audio files whose tags were asked for (once per folder).
    pub tags_asked: Option<PathBuf>,
}

/// Grid layout before the first draw.
const LAYOUT: (usize, usize) = (6, 4);

impl App {
    pub fn new(start: Start, script: Option<script::Script>) -> (App, Task<Message>) {
        let dirs = Dirs::from_env();
        let (cfg, warnings) = Config::load(&dirs);
        let keymap = keys::load(&dirs.config);
        let db = Arc::new(MimeDb::load());
        let mut opts = Options::full();
        opts.background = cfg.background;
        opts.mpv.hwdec = cfg.hwdec.clone();
        opts.mpv.mpv.extend(cfg.mpv.iter().cloned());
        let mut scry = Scry::with_mime_db(opts, db.clone());
        // a file named on the command line is opened before the window is there
        scry.will_attach();
        let bus = Bus::get();
        let thumbs = Thumbs::new(
            2,
            scry.options().thumbnails.clone(),
            scry.options().poster.clone(),
            move |p, t| bus.send(Event::Thumb(p, t)),
        );
        let fonts = matches!(&start, Start::File(p)
            if hecate_scry::font::is_font(p, db.guess_path(p).as_str()));
        let (screen, gallery, sorted, list_dir, first) = match start {
            Start::File(p) => {
                let parent = p.parent().map(Path::to_path_buf);
                let items = gallery::of_files(std::slice::from_ref(&p), &db);
                (
                    Screen::Single,
                    Gallery::new(parent.clone(), items),
                    true,
                    parent,
                    Some(p),
                )
            }
            Start::Dir(d) => (
                Screen::Grid,
                Gallery::new(Some(d.clone()), Vec::new()),
                true,
                Some(d),
                None,
            ),
            Start::Files(v) => {
                let items = gallery::of_files(&v, &db);
                let first = v.first().cloned();
                (Screen::Single, Gallery::new(None, items), false, None, first)
            }
        };
        let mut gallery = gallery;
        gallery.size = cfg.gallery_size.min(gallery::SIZES.len() - 1);
        let mut app = App {
            background: cfg.background,
            info: cfg.info,
            keymap,
            db,
            scry,
            window: None,
            screen,
            gallery,
            sorted,
            thumbs,
            layout: Cell::new((0, 0)),
            media: Media::default(),
            fullscreen: false,
            pending: Vec::new(),
            pending_at: None,
            prompt: None,
            help: None,
            notice: None,
            slideshow: None,
            pad: PadState::default(),
            pad_mode: false,
            mpris_last: None,
            mpris_at: Instant::now(),
            seeked: false,
            art: None,
            thumbnailer: files::which("ffmpegthumbnailer"),
            preview_busy: false,
            size: Size::new(1280., 800.),
            listing: false,
            script,
            tags_asked: None,
            fonts,
            cfg,
        };
        let mut warn: Vec<String> = warnings;
        warn.extend(app.keymap.diagnostics().iter().map(|d| d.to_string()));
        if let Some(w) = warn.first() {
            let more = if warn.len() > 1 {
                format!(" (+{} more, see the help)", warn.len() - 1)
            } else {
                String::new()
            };
            app.say(format!("{w}{more}"), true);
        }
        if let Some(d) = list_dir {
            app.list(d);
        }
        let open = match first {
            Some(p) => app.scry.open(p).map(Message::Scry),
            None => Task::none(),
        };
        app.want_thumbs();
        (app, Task::batch([open, window::oldest().map(Message::Opened)]))
    }

    /// List `dir` on a worker.
    pub fn list(&mut self, dir: PathBuf) {
        self.listing = true;
        let db = self.db.clone();
        let sort = self.cfg.sort;
        let fonts = self.fonts;
        let bus = Bus::get();
        let _ = std::thread::Builder::new()
            .name("scry-list".into())
            .spawn(move || {
                let listed = if fonts {
                    gallery::list_fonts(&dir, &db, sort)
                } else {
                    // A folder with nothing to see or hear may be a folder of fonts.
                    gallery::list(&dir, &db, sort).and_then(|items| {
                        if items.is_empty() {
                            gallery::list_fonts(&dir, &db, sort)
                        } else {
                            Ok(items)
                        }
                    })
                };
                bus.send(match listed {
                    Ok(items) => Event::Listed { dir, items },
                    Err(e) => Event::ListFailed {
                        dir,
                        error: e.to_string(),
                    },
                })
            });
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

    /// The grid's columns and rows (a guess before the first draw).
    pub fn grid_layout(&self) -> (usize, usize) {
        match self.layout.get() {
            (0, _) | (_, 0) => LAYOUT,
            l => l,
        }
    }

    /// Ask for the thumbnails on screen, then the ones around them.
    pub fn want_thumbs(&mut self) {
        let (cols, rows) = self.grid_layout();
        let g = &self.gallery;
        let range = match self.screen {
            Screen::Grid => {
                let top = gallery::view::top_row(g, cols, rows);
                top.saturating_sub(1) * cols..(top + rows + 2) * cols
            }
            Screen::Single => g.cursor().saturating_sub(10)..g.cursor() + 11,
        };
        let on = range.clone().filter_map(|i| g.get(i));
        let wanted: Vec<(PathBuf, GKind)> = on.map(|it| (it.path.clone(), it.kind)).collect();
        self.thumbs.want(wanted);
    }

    /// The kind the widget picked for the file on show.
    pub fn kind(&self) -> Option<hecate_scry::Kind> {
        self.scry.kind()
    }

    /// Video or audio: the media keys and layout.
    pub fn is_media(&self) -> bool {
        matches!(
            self.kind(),
            Some(hecate_scry::Kind::Video | hecate_scry::Kind::Audio)
        )
    }

    pub fn is_font(&self) -> bool {
        self.kind() == Some(hecate_scry::Kind::Font)
    }

    pub fn is_audio(&self) -> bool {
        self.kind() == Some(hecate_scry::Kind::Audio)
    }

    /// The key section in use.
    pub fn section(&self) -> &'static str {
        if self.prompt.is_some() {
            "prompt"
        } else if self.screen == Screen::Grid {
            "gallery"
        } else if self.is_media() {
            "media"
        } else if self.is_font() {
            "font"
        } else {
            "scry"
        }
    }

    /// The pad's context.
    pub fn pad_context(&self) -> pad::Context {
        if self.screen == Screen::Grid {
            pad::Context::Grid
        } else if self.is_media() {
            pad::Context::Media
        } else if self.is_font() {
            pad::Context::Font
        } else {
            pad::Context::Picture
        }
    }

    /// The folder's audio files in gallery order (the playlist).
    pub fn audio_list(&self) -> Vec<PathBuf> {
        self.gallery
            .items()
            .iter()
            .filter(|i| i.kind == GKind::Audio)
            .map(|i| i.path.clone())
            .collect()
    }

    pub fn title(&self) -> String {
        match (self.screen, self.scry.path(), &self.gallery.dir) {
            (Screen::Single, Some(p), _) => format!(
                "scry: {}",
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
            (_, _, Some(d)) => format!("scry: {}", hecate_scry::info::home_relative(d)),
            _ => "scry".into(),
        }
    }

    fn timed(&self) -> bool {
        let now = Instant::now();
        self.notice.is_some()
            || self.pending_at.is_some()
            || self.slideshow.is_some()
            || self.script.is_some()
            || self.pad.ticking()
            || (self.pad_mode && self.pad.hints_shown(now))
            || (self.scry.is_playing() && self.mpris_last.as_ref().is_some_and(|s| s.active))
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            bus::subscription().map(Message::Bus),
            mpris::subscription().map(Message::Mpris),
            event::listen_with(|ev, status, _| match ev {
                iced::Event::Keyboard(keyboard::Event::KeyPressed {
                    key,
                    modified_key,
                    modifiers,
                    text,
                    ..
                }) if status == event::Status::Ignored => Some(Message::Key {
                    key,
                    modified: modified_key,
                    mods: modifiers,
                    text: text.map(|t| t.to_string()),
                }),
                iced::Event::Window(window::Event::Resized(s)) => Some(Message::Resized(s)),
                iced::Event::Window(window::Event::CloseRequested) => Some(Message::CloseRequested),
                _ => None,
            }),
            self.scry.subscription().map(Message::Scry),
            haiiro_iced::pad::route::subscription().map(Message::Route),
        ];
        if self.timed() {
            let every = if self.pad.ticking() { 16 } else { 100 };
            subs.push(iced::time::every(Duration::from_millis(every)).map(|_| Message::Tick));
        }
        Subscription::batch(subs)
    }
}

/// Runs the window.
pub fn run(start: Start, script: Option<PathBuf>) -> iced::Result {
    let script = match script.map(|p| script::Script::load(&p)) {
        Some(Ok(s)) => Some(s),
        Some(Err(e)) => {
            eprintln!("hecate-scry: {e}");
            None
        }
        None => None,
    };
    haiiro_iced::app(iced::application(
        move || App::new(start.clone(), script.clone()),
        App::update,
        App::view,
    ))
    .subscription(App::subscription)
    .title(App::title)
    .theme(|_: &App| haiiro_iced::theme())
    .style(|_, _| iced::theme::Style {
        background_color: iced::Color::TRANSPARENT,
        text_color: haiiro_iced::Ink::Text.color(),
    })
    .window(window::Settings {
        size: Size::new(1280., 800.),
        min_size: Some(Size::new(480., 320.)),
        transparent: true,
        decorations: false,
        exit_on_close_request: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: "hecate-scry".into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .run()
}
