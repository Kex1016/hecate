//! Satchel's window (F2a): Miller columns over the engine in `hecate_satchel::core`.
//!
//! - `mod.rs`: the state, the events workers send, the messages, startup and subscriptions;
//! - `nav.rs`: folders (listing, watching, the cache), tabs, the cursor, the preview;
//! - `update.rs`: keys and the commands they run, the mouse, menus, prompts;
//! - `ops.rs`: what turns into tasks (paste, trash, rename, archives, open);
//! - `view.rs`: the header, the columns, the status and prompt lines, overlays.

mod actions;
pub mod bulk;
pub mod bus;
pub mod connect;
pub mod fmt;
pub mod goto;
pub mod hints;
pub mod icons;
pub mod list;
pub mod menu;
pub mod model;
mod osk;
pub mod prompt;
pub mod session;
pub mod spot;
pub mod tab;
pub mod tasks;
pub mod trash;

mod nav;
mod ops;
mod pad_route;
#[cfg(test)]
pub(crate) mod rig;
mod update;
mod view;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use haiiro_iced::iced::{self, Point, Size, Subscription, Task, event, keyboard, window};
use hecate_keys::{Key, Keymap};
use hecate_mpv::RawHandles;
use hecate_satchel::core::archive::{self, Archives, Problem};
use hecate_satchel::core::config::{Config, Dirs};
use hecate_satchel::core::git::RepoStatus;
use hecate_satchel::core::keys::load_keymap;
use hecate_satchel::core::mime::Mimes;
use hecate_satchel::core::open::Opener;
use hecate_satchel::core::search::{Hit, Summary};
use hecate_satchel::core::state::{Folders, Marks};
use hecate_satchel::core::tasks::{Scheduler, TaskEvent, TaskInfo};
use hecate_satchel::core::vfs::watch::{Change, Watcher};
use hecate_satchel::core::vfs::{Entry, Lister, Loc, Vfs};
use hecate_scry::{Options as ScryOptions, Scry};

use crate::dnd::{self, Wl, WlEvent};
use crate::preview::{self, Preview};

use bus::Take;
use hints::Help;
use list::{Col, ListMsg};
use menu::Menu;
use model::{Folder, Row};
use prompt::{Ask, Prompt};
use spot::Spot;
use tab::Tab;

/// What a listing reports, rows already made.
#[derive(Clone, Debug)]
pub enum Listed {
    Batch(Take<Vec<Row>>),
    Slow,
    Done(Result<(), String>, Option<Problem>),
}

#[derive(Clone, Debug)]
pub enum TaskNote {
    Info(TaskInfo),
    Ask(Ask),
    Finished {
        info: TaskInfo,
        failed: Vec<String>,
        fatal: Option<String>,
        problem: Option<Problem>,
        skipped: usize,
    },
}

#[derive(Clone, Debug)]
pub enum SearchNote {
    Hits(Take<Vec<(Hit, Row)>>),
    Done(Summary),
}

/// What workers send.
#[derive(Clone, Debug)]
pub enum Event {
    Listed {
        id: u64,
        loc: Loc,
        ev: Listed,
    },
    /// The watcher: these names changed in a folder (each with its new row, `None` if gone).
    Changed {
        dir: PathBuf,
        rows: Take<Vec<(OsString, Option<Row>)>>,
    },
    Rescan(PathBuf),
    Gone(PathBuf),
    /// Entry counts of a folder's subfolders.
    Items {
        loc: Loc,
        counts: Take<Vec<(OsString, u32)>>,
    },
    Git {
        dir: PathBuf,
        status: Option<Arc<RepoStatus>>,
    },
    Task(TaskNote),
    Preview(preview::Note),
    Search {
        generation: u64,
        note: SearchNote,
    },
    Opener(Take<Opener>),
    Free {
        path: PathBuf,
        free: u64,
    },
    /// Something the open spot asked for (`id` says which spot).
    Spot {
        id: u64,
        fact: spot::Fact,
    },
    Wl(WlEvent),
    Notice(String, bool),
    /// Bytes in every trash.
    TrashSize(u64),
    /// The drives udisks has, read again.
    Drives(Vec<crate::dbus::udisks::Drive>),
    /// A drive was mounted (or unlocked and mounted) for goto: go there.
    DriveOpened(PathBuf),
    /// How a connect to a server went.
    Connected {
        uri: String,
        remember: bool,
        password: Option<String>,
        result: Result<PathBuf, String>,
    },
    /// Another program asks to show these (a second `hecate-satchel`, FileManager1).
    Show {
        how: Show,
        paths: Vec<PathBuf>,
        token: Option<String>,
    },
}

/// How [`Event::Show`] shows its paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    /// A folder opens in a tab; a file opens its folder with the cursor on it.
    Open,
    /// `ShowFolders`: each folder in a tab.
    Folders,
    /// `ShowItems`: each item's folder, the cursor on it.
    Items,
    /// `ShowItemProperties`: as `Items`, with the spot open.
    Properties,
}

#[derive(Clone, Debug)]
pub enum Message {
    Bus(Event),
    Opened(Option<window::Id>),
    Handles(Option<RawHandles>),
    Scry(hecate_scry::Message),
    /// The PDF in the preview.
    Pages(hecate_lectern::Message),
    /// The window's pixels in a logical one, without the text size.
    Scale(f32),
    Scribe(hecate_scribe::Input),
    /// The bulk rename editor.
    Bulk(hecate_scribe::Input),
    Key {
        key: keyboard::Key,
        modified: keyboard::Key,
        mods: keyboard::Modifiers,
        text: Option<String>,
        /// The key's auto-repeat, not a new press.
        repeat: bool,
    },
    Modifiers(keyboard::Modifiers),
    Resized(Size),
    List(Col, ListMsg),
    MenuHover(usize),
    MenuPick(usize),
    MenuClose,
    /// The wheel over a menu that doesn't fit the window.
    MenuStep(i32),
    TabClick(usize),
    Tick,
    CloseRequested,
    /// Text read from the clipboard for the prompt.
    PasteText(Option<String>),
    /// The shell's pad route: gamepad mode reached the window (or left), a pad command, View.
    Route(haiiro_iced::pad::route::Routed),
    /// The file chooser's buttons and rows (`--portal`).
    Portal(crate::portal::update::Msg),
}

/// A short line on the status bar that fades after a while.
pub struct Notice {
    pub text: String,
    pub error: bool,
    pub until: Instant,
}

/// An archive that wants its password.
pub struct Locked {
    pub archive: Loc,
    /// The password it had didn't open it.
    pub wrong: bool,
    /// The job that needs it; without one, the listing of the folder on screen does.
    pub job: Option<ops::Retry>,
}

/// What `y` or `x` took.
pub struct Yank {
    pub locs: Vec<Loc>,
    pub cut: bool,
}

/// A drag over the window (ours or another app's).
pub struct DragIn {
    pub at: Point,
    /// The folder row under the pointer, and since when (spring-loaded folders open after a
    /// while over them).
    pub over: Option<(Col, usize, Instant)>,
    pub files: bool,
}

/// A drop waiting for the drop menu.
pub struct PendingDrop {
    pub paths: Vec<PathBuf>,
    pub dest: Loc,
    pub offer: Option<dnd::Dropped>,
}

/// A folder to open, and the file in it the cursor goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub dir: PathBuf,
    pub select: Option<OsString>,
}

impl Place {
    pub fn folder(dir: PathBuf) -> Place {
        Place { dir, select: None }
    }

    /// The path it stands for: the file, else the folder.
    pub fn path(&self) -> PathBuf {
        match &self.select {
            Some(n) => self.dir.join(n),
            None => self.dir.clone(),
        }
    }
}

/// Where Satchel starts, and how.
#[derive(Clone, Debug, Default)]
pub struct Start {
    /// One tab each, the first one shown.
    pub places: Vec<Place>,
    /// Bring back the last session's tabs (no PATH was given).
    pub restore: bool,
    /// `--chooser-file`: opening files writes their paths here and quits.
    pub chooser_file: Option<PathBuf>,
    /// `--cwd-file`: the last folder is written here on quit.
    pub cwd_file: Option<PathBuf>,
    /// Own the D-Bus names (single instance, FileManager1).
    pub single_instance: bool,
}

impl Start {
    pub fn at(dir: PathBuf, select: Option<OsString>) -> Start {
        Start {
            places: vec![Place { dir, select }],
            ..Start::default()
        }
    }
}

pub struct App {
    pub window: Option<window::Id>,
    pub size: Size,
    /// The shell's on-screen keyboard, for the pad.
    pub osk: osk::Osk,
    pub mods: keyboard::Modifiers,
    pub cfg: Config,
    pub dirs: Dirs,
    pub warnings: Vec<String>,
    pub keymap: Keymap,
    pub vfs: Vfs,
    pub lister: Lister,
    pub archives: Arc<Archives>,
    pub mimes: Mimes,
    pub watcher: Watcher,
    pub watched: Vec<(PathBuf, hecate_satchel::core::vfs::WatchMode)>,
    pub sched: Scheduler,
    pub opener: Option<Arc<Opener>>,
    pub folders: HashMap<Loc, Folder>,
    pub folder_state: Folders,
    pub marks_file: Marks,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub yank: Option<Yank>,
    pub pending: Vec<Key>,
    pub hints: Vec<hints::Hint>,
    /// Gamepad mode reached the window, with this pad's glyphs: the pad's hints are drawn.
    pub pad: Option<haiiro_iced::pad::Kind>,
    pub prompt: Option<Prompt>,
    /// Conflicts waiting behind the one on screen.
    pub asks: Vec<Ask>,
    pub help: Option<Help>,
    pub help_typing: bool,
    pub spot: Option<Spot>,
    pub menu: Option<Menu>,
    /// The target of a context menu: the rows it acts on.
    pub menu_targets: Vec<Loc>,
    pub tasks: BTreeMap<u64, TaskInfo>,
    pub notice: Option<Notice>,
    pub preview: Preview,
    pub scry: Scry,
    pub scale: f32,
    pub wl: Option<Wl>,
    pub drag_in: Option<DragIn>,
    pub pending_drop: Option<PendingDrop>,
    /// Paths of a drag we started, to refresh their folder when it ends.
    pub dragging: Option<Vec<PathBuf>>,
    pub row_h: f32,
    pub free: HashMap<PathBuf, u64>,
    pub git: HashMap<PathBuf, Arc<RepoStatus>>,
    /// Folders whose git status was asked for, so it's asked once per listing.
    pub git_asked: HashSet<PathBuf>,
    pub search_generation: u64,
    /// Archive jobs to submit again once the password is known, by task id.
    pub retry: HashMap<u64, (Loc, ops::Retry)>,
    /// The paste-as-file name waiting for the clipboard's bytes.
    pub paste_as: Option<(Loc, String)>,
    /// A paste waiting for the clipboard's files.
    pub paste_wanted: Option<(Loc, bool)>,
    /// An archive job to submit again once its password is typed.
    pub after_password: Option<ops::Retry>,
    /// Archives whose password is still to be asked for, once no other prompt is open.
    pub locked: Vec<Locked>,
    /// `P`: tasks whose conflicts are answered "overwrite" without asking.
    pub force_tasks: HashSet<u64>,
    /// Where the cursor was when find opened (find moves from there as you type).
    pub find_origin: usize,
    /// Which answering prompt is up (confirm, pick, conflict), to notice a new one.
    pub prompt_tag: Option<String>,
    /// Until then the answering prompt takes no answer, only Esc: the Enter that opened a file
    /// (held or pressed twice) must not run it unread.
    pub armed_until: Option<Instant>,
    /// Bytes in every trash, measured when the trash place opens.
    pub trash_size: Option<u64>,
    /// Tasks that ended, newest first, for the task list.
    pub ended: VecDeque<tasks::Ended>,
    /// The task list (`w`) while it is open.
    pub task_list: Option<tasks::TaskList>,
    /// The folder each task works in ("show the folder").
    pub task_dirs: HashMap<u64, PathBuf>,
    /// The bulk rename editor while it is open.
    pub bulk: Option<bulk::Bulk>,
    /// `--chooser-file`, `--cwd-file` (see [`Start`]).
    pub chooser_file: Option<PathBuf>,
    pub cwd_file: Option<PathBuf>,
    /// `Q`: quit without writing the cwd file.
    pub skip_cwd_file: bool,
    /// The open tabs, kept for the next start.
    pub session: hecate_satchel::core::state::Session,
    /// Whether this window writes the session: the one that would own the name, not a second
    /// window started beside it.
    pub keeps_session: bool,
    /// The session bus names, when this is the single instance.
    pub service: Option<crate::dbus::Service>,
    /// The drives goto lists (udisks).
    pub drives: Vec<crate::dbus::udisks::Drive>,
    /// Drives waiting for their tasks to end before they are ejected.
    pub ejecting: Vec<goto::Ejecting>,
    /// What the places in the `g` panel answer to, while it is up.
    pub goto_keys: Vec<(String, goto::Jump)>,
    /// The connect prompt's saved addresses and its panel.
    pub connect_saved: Vec<String>,
    pub connect_hints: Vec<hints::Hint>,
    /// Open the spot once the current folder is listed (`ShowItemProperties`).
    pub pending_spot: bool,
    /// Satchel as the portal's file chooser (`--portal`, F3).
    pub chooser: Option<crate::portal::Chooser>,
}

pub const CONFIG_FILE: &str = "hecate-satchel.toml";

impl App {
    pub fn new(start: Start, chooser: Option<crate::portal::Chooser>) -> (App, Task<Message>) {
        App::with_dirs(start, chooser, Dirs::from_env())
    }

    fn with_dirs(start: Start, chooser: Option<crate::portal::Chooser>, dirs: Dirs) -> (App, Task<Message>) {
        let loaded = Config::load(&dirs.satchel_config().join(CONFIG_FILE));
        let cfg = loaded.config;
        let mut warnings = loaded.warnings;
        let keymap = load_keymap(&dirs, cfg.keys.use_yazi_keymap);
        warnings.extend(keymap.diagnostics().iter().map(|d| d.to_string()));
        let archives = Archives::new();
        let mut vfs = Vfs::new();
        vfs.set_archive(archives.clone());
        let lister = Lister::new(vfs.clone());
        #[cfg(not(test))]
        let mimes = Mimes::system();
        #[cfg(test)]
        let mimes = rig::mimes();

        let watch_mimes = mimes.clone();
        let watcher = Watcher::new(move |ev| {
            let dir = ev.dir;
            match ev.change {
                Change::Names(names) => {
                    let rows = names
                        .into_iter()
                        .map(|n| {
                            let row = Entry::from_path(&dir.join(&n)).ok().map(|mut e| {
                                e.name = n.clone();
                                Row::new(e, &watch_mimes)
                            });
                            (n, row)
                        })
                        .collect();
                    bus::send(Event::Changed {
                        dir,
                        rows: Take::new(rows),
                    });
                }
                Change::Rescan => bus::send(Event::Rescan(dir)),
                Change::Gone => bus::send(Event::Gone(dir)),
            }
        });

        let sched = Scheduler::new(2, |ev| bus::send(Event::Task(task_note(ev))));

        std::thread::Builder::new()
            .name("satchel-apps".into())
            .spawn({
                let dirs = dirs.clone();
                move || {
                    let env = |k: &str| std::env::var_os(k);
                    use hecate_preview::mime::{Mime, MimeDb};
                    let db = MimeDb::load();
                    let parents = Box::new(move |m: &str| {
                        let mut v: Vec<String> = db
                            .parents(&Mime::new(m))
                            .iter()
                            .map(|p| p.as_str().to_string())
                            .collect();
                        for p in hecate_satchel::core::open::default_parents(m) {
                            if !v.contains(&p) {
                                v.push(p);
                            }
                        }
                        v
                    });
                    bus::send(Event::Opener(Take::new(Opener::new(&dirs, &env, parents))));
                }
            })
            .expect("spawn app index");

        let (folder_state, warn) = Folders::load(&dirs);
        warnings.extend(warn);
        let (marks_file, warn) = Marks::load(&dirs);
        warnings.extend(warn);

        let (session, warn) = hecate_satchel::core::state::Session::load(&dirs);
        warnings.extend(warn);
        let mut tabs = Vec::new();
        let mut active = 0;
        if start.restore && cfg.session.restore {
            let (dirs_back, a) = session.restore(|p| p.is_dir());
            tabs = dirs_back.into_iter().map(|d| Tab::new(Loc::Local(d))).collect();
            active = a;
        }
        if tabs.is_empty() {
            for p in &start.places {
                let mut tab = Tab::new(Loc::Local(p.dir.clone()));
                if let Some(name) = p.select.clone() {
                    // a chooser only points at files
                    let choosing = chooser.is_some() || start.chooser_file.is_some();
                    let inside = session::opened_archive(&p.dir, &name).filter(|_| !choosing);
                    tab.cursors.insert(tab.cwd.clone(), name);
                    if let Some(inside) = inside {
                        tab.back.push(std::mem::replace(&mut tab.cwd, inside));
                    }
                }
                tabs.push(tab);
            }
            active = 0;
        }
        if tabs.is_empty() {
            tabs.push(Tab::new(Loc::Local(dirs.home.clone())));
        }

        let mut app = App {
            window: None,
            size: Size::new(1280., 800.),
            osk: osk::Osk::default(),
            mods: keyboard::Modifiers::empty(),
            cfg,
            dirs,
            warnings,
            keymap,
            vfs,
            lister,
            archives,
            mimes,
            watcher,
            watched: Vec::new(),
            sched,
            opener: None,
            folders: HashMap::new(),
            folder_state,
            marks_file,
            tabs,
            active,
            yank: None,
            pending: Vec::new(),
            hints: Vec::new(),
            prompt: None,
            asks: Vec::new(),
            help: None,
            help_typing: false,
            spot: None,
            menu: None,
            pad: None,
            menu_targets: Vec::new(),
            tasks: BTreeMap::new(),
            notice: None,
            preview: Preview::new(),
            scry: Scry::new(ScryOptions::preview()),
            scale: 1.,
            wl: None,
            drag_in: None,
            pending_drop: None,
            dragging: None,
            row_h: list::ROW,
            free: HashMap::new(),
            git: HashMap::new(),
            git_asked: HashSet::new(),
            search_generation: 0,
            retry: HashMap::new(),
            paste_as: None,
            paste_wanted: None,
            after_password: None,
            locked: Vec::new(),
            force_tasks: HashSet::new(),
            find_origin: 0,
            prompt_tag: None,
            armed_until: None,
            trash_size: None,
            ended: VecDeque::new(),
            task_list: None,
            task_dirs: HashMap::new(),
            bulk: None,
            chooser_file: start.chooser_file.clone(),
            cwd_file: start.cwd_file.clone(),
            skip_cwd_file: false,
            session,
            keeps_session: start.single_instance,
            service: None,
            pending_spot: false,
            drives: Vec::new(),
            ejecting: Vec::new(),
            goto_keys: Vec::new(),
            connect_saved: Vec::new(),
            connect_hints: Vec::new(),
            chooser,
        };
        crate::dbus::udisks::run(crate::dbus::udisks::Op::List);
        if start.single_instance {
            match crate::dbus::serve() {
                Ok(s) => {
                    if let Some(s) = &s
                        && !s.file_manager
                    {
                        tracing::info!("another file manager answers org.freedesktop.FileManager1");
                    }
                    app.service = s;
                }
                Err(e) => tracing::info!("no session bus: one window per process ({e})"),
            }
        }
        for w in &app.warnings {
            tracing::warn!("{w}");
        }
        if let Some(w) = app.warnings.first().cloned() {
            let more = app.warnings.len() - 1;
            let text = if more > 0 {
                format!("{w} (and {more} more, all in the log)")
            } else {
                w
            };
            app.say(text, true);
        }
        app.refresh_free();
        let settled = app.settle();
        (app, Task::batch([settled, window::oldest().map(Message::Opened)]))
    }

    pub fn title(&self) -> String {
        if let Some(c) = &self.chooser {
            return c.ask.window_title();
        }
        format!("satchel: {}", fmt::tilde(&archive::display(&self.tab().cwd)))
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn say(&mut self, text: impl Into<String>, error: bool) {
        let text = text.into();
        if error {
            tracing::warn!("{text}");
        }
        self.notice = Some(Notice {
            text,
            error,
            until: Instant::now() + std::time::Duration::from_secs(if error { 8 } else { 4 }),
        });
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            bus::subscription().map(Message::Bus),
            event::listen_with(|ev, status, _| match ev {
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
                iced::Event::Keyboard(keyboard::Event::KeyReleased {
                    key,
                    modified_key,
                    modifiers,
                    ..
                }) => hecate_scribe::widget::keys::from_iced(&key, &modified_key, modifiers)
                    .map(|k| Message::Portal(crate::portal::update::Msg::KeyUp(k.code))),
                iced::Event::Window(window::Event::Focused) => {
                    Some(Message::Portal(crate::portal::update::Msg::Focused))
                }
                iced::Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => Some(Message::Modifiers(m)),
                iced::Event::Window(window::Event::Resized(s)) => Some(Message::Resized(s)),
                iced::Event::Window(window::Event::Rescaled(s)) => Some(Message::Scale(s)),
                iced::Event::Window(window::Event::CloseRequested) => Some(Message::CloseRequested),
                _ => None,
            }),
            self.scry.subscription().map(Message::Scry),
            haiiro_iced::pad::route::subscription().map(Message::Route),
        ];
        let timed = self.notice.is_some() || self.drag_in.as_ref().is_some_and(|d| d.over.is_some());
        if timed {
            subs.push(iced::time::every(std::time::Duration::from_millis(150)).map(|_| Message::Tick));
        }
        Subscription::batch(subs)
    }
}

fn task_note(ev: TaskEvent) -> TaskNote {
    match ev {
        TaskEvent::Added(i) | TaskEvent::Progress(i) => TaskNote::Info(i),
        TaskEvent::Ask { id, conflict, reply } => TaskNote::Ask(Ask {
            task: id,
            conflict: Arc::new(*conflict),
            reply: Take::new(reply),
        }),
        TaskEvent::Finished(f) => {
            let problem = f
                .fatal
                .as_ref()
                .and_then(archive::problem)
                .or_else(|| f.failed.iter().find_map(archive::problem));
            TaskNote::Finished {
                failed: f.failed.iter().map(|e| e.to_string()).collect(),
                fatal: f
                    .fatal
                    .as_ref()
                    .filter(|e| !e.is_cancelled())
                    .map(|e| e.to_string()),
                problem,
                skipped: f.skipped,
                info: f.info,
            }
        }
    }
}

/// Runs the window (`chooser`: as the portal's file chooser, a smaller dialog).
pub fn run(start: Start, chooser: Option<crate::portal::Chooser>) -> iced::Result {
    let dialog = chooser.is_some();
    let size = if dialog {
        Size::new(1100., 640.)
    } else {
        Size::new(1280., 800.)
    };
    let chooser = std::sync::Mutex::new(chooser);
    haiiro_iced::app(iced::application(
        move || App::new(start.clone(), chooser.lock().ok().and_then(|mut c| c.take())),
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
        size,
        min_size: Some(Size::new(480., 240.)),
        transparent: true,
        decorations: false,
        exit_on_close_request: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: if dialog {
                "hecate-satchel-chooser"
            } else {
                "hecate-satchel"
            }
            .into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .run()
}
