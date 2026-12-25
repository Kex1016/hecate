//! Wisp's window: an overview in btop's layout and the process list with its details.
//!
//! - `mod.rs`: the state, sampling, keys and what they run;
//! - `prompt.rs`: the prompt line and the menus (what is typed, how it is read);
//! - `view.rs`: the header, the status line, the process page and what floats over it;
//! - `overview.rs`: the boxes of the overview;
//! - `pane.rs`: the details of the process under the cursor.

pub mod overview;
pub mod pad;
pub mod pane;
pub mod prompt;
pub mod view;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::iced::keyboard::{self, key::Named};
use haiiro_iced::iced::{self, Size, Subscription, Task, event, mouse, window};
use hecate_keys::{Key, KeyCode, Keymap, Mods, Outcome};
use hecate_sysinfo::proc::{Details, Users};
use hecate_sysinfo::{Process, Roots, Snapshot, Want, shared};

use crate::act::{self, IoClass, Request, Signal, Who};
use crate::config::{self, Config, Dirs, Layout, Page};
use crate::history::History;
use crate::keys::{Command, SECTION, Sort, Step};
use crate::table::{self, Column, Cursor, Line, Mode, Query, Sel};
use prompt::{Act, Menu, Prompt};

/// What the command line asked for.
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub page: Option<Page>,
    pub mode: Option<Mode>,
    pub filter: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Fetched {
    pub pid: u32,
    pub start_time: u64,
    pub details: Details,
    pub io: Option<(IoClass, u32)>,
    pub at: Instant,
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    Sampled(Option<Arc<Snapshot>>),
    Fetched(Option<Box<Fetched>>),
    Key {
        key: keyboard::Key,
        modified: keyboard::Key,
        mods: keyboard::Modifiers,
        text: Option<String>,
    },
    Resized(Size),
    Click(usize),
    Wheel(f32),
    /// A finger moved the list by whole rows.
    Swipe(i32),
    Page(Page),
    Done(String, act::Report),
    CloseRequested,
    /// The shell's pad route: gamepad mode reached the window (or left), or a pad command.
    Route(haiiro_iced::pad::route::Routed),
}

pub struct Notice {
    pub text: String,
    pub ok: bool,
    at: Instant,
}

pub struct App {
    dirs: Dirs,
    pub config: Config,
    pub layout: Layout,
    keymap: Keymap,
    pub page: Page,
    pub snap: Arc<Snapshot>,
    users: Users,
    pub history: History,
    sampling: bool,
    ticks: u64,
    me: u32,
    own_pid: u32,
    pub host: String,
    pub size: Size,
    pub filter: String,
    pub open: HashSet<String>,
    seeded: bool,
    pub lines: Vec<Line>,
    pub cursor: Cursor,
    pub marks: HashSet<(u32, u64)>,
    pub prompt: Option<Prompt>,
    pub menu: Option<Menu>,
    /// Gamepad mode reached the window, with this pad's glyphs: the pad layout is drawn.
    pub pad: Option<haiiro_iced::pad::Kind>,
    pub help: bool,
    pending: Vec<Key>,
    pub notice: Option<Notice>,
    pub fetched: Option<Fetched>,
    fetching: Option<(u32, u64)>,
    pub files: bool,
    pub env: bool,
    pub diagnostics: Vec<String>,
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is 256 bytes and gethostname writes at most that, NUL-terminated.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    if !ok {
        return "localhost".into();
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

/// An iced key press as a `hecate-keys` key.
pub fn to_key(key: &keyboard::Key, modified: &keyboard::Key, m: keyboard::Modifiers) -> Option<Key> {
    let mods = Mods {
        ctrl: m.control(),
        alt: m.alt(),
        shift: m.shift(),
        logo: m.logo(),
    };
    let code = match key.as_ref() {
        keyboard::Key::Named(n) => match n {
            Named::Escape => KeyCode::Esc,
            Named::Enter => KeyCode::Enter,
            Named::Tab => KeyCode::Tab,
            Named::Backspace => KeyCode::Backspace,
            Named::Delete => KeyCode::Delete,
            Named::Insert => KeyCode::Insert,
            Named::ArrowUp => KeyCode::Up,
            Named::ArrowDown => KeyCode::Down,
            Named::ArrowLeft => KeyCode::Left,
            Named::ArrowRight => KeyCode::Right,
            Named::Home => KeyCode::Home,
            Named::End => KeyCode::End,
            Named::PageUp => KeyCode::PageUp,
            Named::PageDown => KeyCode::PageDown,
            Named::Space => KeyCode::Char(' '),
            Named::F1 => KeyCode::F(1),
            Named::F2 => KeyCode::F(2),
            Named::F3 => KeyCode::F(3),
            Named::F4 => KeyCode::F(4),
            Named::F5 => KeyCode::F(5),
            _ => return None,
        },
        keyboard::Key::Character(_) => {
            // the character with shift applied, so a file's `K` or `~` matches
            let s = match modified.as_ref() {
                keyboard::Key::Character(s) => s,
                _ => match key.as_ref() {
                    keyboard::Key::Character(s) => s,
                    _ => return None,
                },
            };
            let mut chars = s.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            KeyCode::Char(c)
        }
        keyboard::Key::Unidentified => return None,
    };
    Some(Key::new(code, mods))
}

fn sample() -> Task<Message> {
    Task::perform(
        async {
            tokio::task::spawn_blocking(|| shared().sample(Want::monitor(), Duration::ZERO))
                .await
                .ok()
        },
        Message::Sampled,
    )
}

impl App {
    pub fn new(start: Start) -> (App, Task<Message>) {
        Self::with_dirs(start, Dirs::from_env())
    }

    pub fn with_dirs(start: Start, dirs: Dirs) -> (App, Task<Message>) {
        let (config, bad) = config::load_config(&dirs);
        let mut layout = config::load_layout(&dirs);
        if let Some(m) = start.mode {
            layout.mode = m;
        }
        let keymap = crate::keys::load_keymap(&dirs);
        let mut diagnostics: Vec<String> = keymap.diagnostics().iter().map(|d| d.to_string()).collect();
        diagnostics.extend(bad);
        let app = App {
            page: start.page.unwrap_or(config.page),
            dirs,
            config,
            layout,
            keymap,
            snap: Arc::new(Snapshot::default()),
            users: Users::load(&Roots::default()),
            history: History::default(),
            sampling: true,
            ticks: 0,
            // SAFETY: getuid cannot fail.
            me: unsafe { libc::getuid() },
            own_pid: std::process::id(),
            host: hostname(),
            size: Size::new(1280., 800.),
            filter: start.filter.unwrap_or_default(),
            open: HashSet::new(),
            seeded: false,
            lines: Vec::new(),
            cursor: Cursor::default(),
            marks: HashSet::new(),
            prompt: None,
            menu: None,
            pad: None,
            help: false,
            pending: Vec::new(),
            notice: None,
            fetched: None,
            fetching: None,
            files: false,
            env: false,
            diagnostics,
        };
        // the first sample has no interval to measure against: a second one follows soon
        let first = Task::batch([
            sample(),
            Task::perform(tokio::time::sleep(Duration::from_millis(400)), |_| Message::Tick),
        ]);
        (app, first)
    }

    pub fn title(&self) -> String {
        format!("wisp: {}", self.host)
    }

    pub fn me(&self) -> u32 {
        self.me
    }

    pub fn users(&self) -> &Users {
        &self.users
    }

    pub fn procs(&self) -> &[Process] {
        &self.snap.processes
    }

    /// How many process rows the page shows.
    pub fn rows(&self) -> usize {
        view::rows_in(self.size.height, self.prompt.is_some())
    }

    pub fn current(&self) -> Option<&Line> {
        self.lines.get(self.cursor.index)
    }

    /// The process under the cursor.
    pub fn current_proc(&self) -> Option<&Process> {
        match self.current()? {
            Line::Proc(r) => self.procs().get(r.index),
            Line::Group(_) => None,
        }
    }

    fn relayout(&mut self) -> Task<Message> {
        let q = Query {
            mode: self.layout.mode,
            sort: self.layout.sort,
            desc: self.layout.desc,
            filter: &self.filter,
            open: &self.open,
        };
        self.lines = table::lines(&self.snap.processes, &self.users, &q);
        let rows = self.rows();
        self.cursor.reconcile(&self.lines, &self.snap.processes, rows);
        let live: HashSet<(u32, u64)> = self
            .snap
            .processes
            .iter()
            .map(|p| (p.pid, p.start_time))
            .collect();
        self.marks.retain(|m| live.contains(m));
        self.want_details()
    }

    fn save_layout(&self) {
        config::save_layout(&self.dirs, &self.layout);
    }

    fn selection(&self) -> Option<(u32, u64)> {
        self.current_proc().map(|p| (p.pid, p.start_time))
    }

    /// Reads the details of the process under the cursor when they aren't the ones held.
    fn want_details(&mut self) -> Task<Message> {
        if self.page != Page::Processes {
            return Task::none();
        }
        let Some((pid, start)) = self.selection() else {
            self.fetched = None;
            return Task::none();
        };
        let fresh = self.fetched.as_ref().is_some_and(|f| {
            (f.pid, f.start_time) == (pid, start) && f.at.elapsed() < Duration::from_secs(4)
        });
        if fresh || self.fetching == Some((pid, start)) {
            return Task::none();
        }
        self.fetching = Some((pid, start));
        let nice = self.current_proc().map(|p| p.nice).unwrap_or(0);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    Box::new(Fetched {
                        pid,
                        start_time: start,
                        details: shared().details(pid),
                        io: act::ioprio_of(pid, nice),
                        at: Instant::now(),
                    })
                })
                .await
                .ok()
            },
            Message::Fetched,
        )
    }

    fn say(&mut self, text: impl Into<String>, ok: bool) {
        self.notice = Some(Notice {
            text: text.into(),
            ok,
            at: Instant::now(),
        });
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.ticks += 1;
                if self
                    .notice
                    .as_ref()
                    .is_some_and(|n| n.at.elapsed() > Duration::from_secs(6))
                {
                    self.notice = None;
                }
                if self.sampling {
                    return Task::none();
                }
                self.sampling = true;
                sample()
            }
            Message::Sampled(snap) => {
                self.sampling = false;
                let Some(snap) = snap else { return Task::none() };
                if !snap.interval.is_zero() {
                    self.history.push(&snap);
                }
                self.snap = snap;
                if self.ticks % 60 == 59 {
                    self.users = Users::load(&Roots::default());
                }
                if !self.seeded && !self.snap.processes.is_empty() {
                    self.seeded = true;
                    // the busiest units start open
                    let procs = self.snap.processes.clone();
                    let q = Query {
                        mode: Mode::Unit,
                        sort: Column::Cpu,
                        desc: true,
                        filter: "",
                        open: &HashSet::new(),
                    };
                    for l in table::lines(&procs, &self.users, &q).into_iter().take(3) {
                        if let Line::Group(g) = l {
                            self.open.insert(g.name);
                        }
                    }
                }
                self.relayout()
            }
            Message::Fetched(f) => {
                self.fetching = None;
                if let Some(f) = f {
                    self.fetched = Some(*f);
                }
                // the cursor may have moved while it was read
                self.want_details()
            }
            Message::Resized(s) => {
                self.size = s;
                let rows = self.rows();
                self.cursor.keep_visible(self.lines.len(), rows);
                Task::none()
            }
            Message::Click(i) => {
                let rows = self.rows();
                let again = i == self.cursor.index;
                self.cursor.jump(i, &self.lines, &self.snap.processes, rows);
                if again && matches!(self.current(), Some(Line::Group(_))) {
                    return self.command(Command::Open { toggle: true });
                }
                self.want_details()
            }
            Message::Wheel(y) => {
                let rows = self.rows();
                self.cursor
                    .scroll((-y * 3.).round() as isize, self.lines.len(), rows);
                Task::none()
            }
            Message::Swipe(by) => {
                let rows = self.rows();
                self.cursor.scroll(by as isize, self.lines.len(), rows);
                Task::none()
            }
            Message::Page(p) => self.set_page(p),
            Message::Done(what, report) => {
                let ok = report.ok();
                self.say(report.summary(&what), ok);
                self.sampling = true;
                sample()
            }
            Message::CloseRequested => iced::exit(),
            Message::Route(r) => self.route(r),
            Message::Key {
                key,
                modified,
                mods,
                text,
            } => self.key(key, modified, mods, text),
        }
    }

    fn set_page(&mut self, p: Page) -> Task<Message> {
        self.page = p;
        self.menu = None;
        self.want_details()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            iced::time::every(self.config.every()).map(|_| Message::Tick),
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
                iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                    let y = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => y,
                        mouse::ScrollDelta::Pixels { y, .. } => y / 20.,
                    };
                    Some(Message::Wheel(y))
                }
                iced::Event::Window(window::Event::Resized(s)) => Some(Message::Resized(s)),
                iced::Event::Window(window::Event::CloseRequested) => Some(Message::CloseRequested),
                _ => None,
            }),
            haiiro_iced::pad::route::subscription().map(Message::Route),
        ])
    }

    // ── pad ──────────────────────────────────────────────────────────────────────────────

    /// What is on top, for the pad mapping.
    pub fn pad_ctx(&self) -> pad::Ctx {
        if matches!(self.prompt, Some(Prompt::Confirm { .. })) {
            pad::Ctx::Confirm
        } else if self.prompt.is_some() || self.menu.is_some() {
            pad::Ctx::Asking
        } else if self.help {
            pad::Ctx::Help
        } else if self.page == Page::Overview {
            pad::Ctx::Overview
        } else {
            pad::Ctx::Main
        }
    }

    fn route(&mut self, r: haiiro_iced::pad::route::Routed) -> Task<Message> {
        use haiiro_iced::pad::route::Routed;
        match r {
            Routed::On(kind) => self.pad = Some(kind),
            Routed::Off => self.pad = None,
            Routed::Cmd(cmd) if self.pad.is_some() => match pad::map(self.pad_ctx(), &cmd) {
                Some(pad::PadAct::Run(c)) => return self.command(c),
                // the A that opened the second question does not answer it
                Some(pad::PadAct::Key(pad::Key::Yes)) => {
                    let waited = match &self.prompt {
                        Some(Prompt::Confirm { since, .. }) => since.elapsed(),
                        _ => Duration::ZERO,
                    };
                    if !pad::armed(waited) {
                        return Task::none();
                    }
                    let key = keyboard::Key::Character("y".into());
                    return self.key(key.clone(), key, keyboard::Modifiers::empty(), Some("y".into()));
                }
                Some(pad::PadAct::Key(k)) => {
                    let named = match k {
                        pad::Key::Up => Named::ArrowUp,
                        pad::Key::Down => Named::ArrowDown,
                        pad::Key::Enter => Named::Enter,
                        pad::Key::Escape => Named::Escape,
                        pad::Key::Yes => unreachable!("answered above"),
                    };
                    let key = keyboard::Key::Named(named);
                    return self.key(key.clone(), key, keyboard::Modifiers::empty(), None);
                }
                None => {}
            },
            Routed::Cmd(_) | Routed::Stick(..) | Routed::View | Routed::LetGo => {}
        }
        Task::none()
    }

    // ── keys ─────────────────────────────────────────────────────────────────────────────

    fn key(
        &mut self,
        key: keyboard::Key,
        modified: keyboard::Key,
        mods: keyboard::Modifiers,
        text: Option<String>,
    ) -> Task<Message> {
        if self.prompt.is_some() {
            return self.prompt_key(&key, mods, text);
        }
        if self.menu.is_some() {
            return self.menu_key(&key, mods, text);
        }
        if self.help {
            if matches!(key.as_ref(), keyboard::Key::Named(Named::Escape))
                || matches!(key.as_ref(), keyboard::Key::Character("q" | "~"))
                || matches!(key.as_ref(), keyboard::Key::Named(Named::F1))
            {
                self.help = false;
            }
            return Task::none();
        }
        let Some(k) = to_key(&key, &modified, mods) else {
            return Task::none();
        };
        self.pending.push(k);
        let cmds: Option<Vec<Command>> = match self.keymap.step(SECTION, &self.pending) {
            Outcome::Run(c) => Some(c.run.iter().filter_map(|a| Command::parse(a).ok()).collect()),
            Outcome::Pending(_) => return Task::none(),
            Outcome::None => None,
        };
        self.pending.clear();
        Task::batch(cmds.unwrap_or_default().into_iter().map(|c| self.command(c)))
    }

    /// The process page's commands do nothing on the overview.
    fn processes_page(&self) -> bool {
        self.page == Page::Processes
    }

    pub fn command(&mut self, c: Command) -> Task<Message> {
        let rows = self.rows();
        match c {
            Command::Quit => iced::exit(),
            Command::Escape => {
                if !self.marks.is_empty() {
                    self.marks.clear();
                } else if !self.filter.is_empty() {
                    self.filter.clear();
                    return self.relayout();
                }
                Task::none()
            }
            Command::Arrow(step) if self.processes_page() => {
                let page = rows.max(1) as f32;
                let to = match step {
                    Step::Rows(n) => self.cursor.index as isize + n,
                    Step::Page(f) => self.cursor.index as isize + (f * page).round() as isize,
                    Step::Top => 0,
                    Step::Bottom => isize::MAX / 2,
                };
                let to = to.clamp(0, self.lines.len().saturating_sub(1) as isize) as usize;
                self.cursor.jump(to, &self.lines, &self.snap.processes, rows);
                self.want_details()
            }
            Command::Tab(n) => {
                let p = match n {
                    Some(1) => Page::Overview,
                    Some(_) => Page::Processes,
                    None if self.page == Page::Overview => Page::Processes,
                    None => Page::Overview,
                };
                self.set_page(p)
            }
            Command::Mode(m) => {
                self.layout.mode = m.unwrap_or(self.layout.mode.next());
                self.save_layout();
                self.say(format!("view: {}", self.layout.mode.word()), true);
                self.relayout()
            }
            Command::Filter => {
                self.page = Page::Processes;
                self.prompt = Some(Prompt::Filter);
                Task::none()
            }
            Command::Follow if self.processes_page() => {
                self.cursor.follow = !self.cursor.follow;
                let text = if self.cursor.follow {
                    "following it"
                } else {
                    "not following"
                };
                self.say(text, true);
                Task::none()
            }
            Command::Sort(s) => {
                let all = Column::ALL;
                let at = all.iter().position(|c| *c == self.layout.sort).unwrap_or(0);
                match s {
                    Sort::By(col) if col == self.layout.sort => self.layout.desc = !self.layout.desc,
                    Sort::By(col) => {
                        self.layout.sort = col;
                        self.layout.desc = col.numeric();
                    }
                    Sort::Next => {
                        self.layout.sort = all[(at + 1) % all.len()];
                        self.layout.desc = self.layout.sort.numeric();
                    }
                    Sort::Prev => {
                        self.layout.sort = all[(at + all.len() - 1) % all.len()];
                        self.layout.desc = self.layout.sort.numeric();
                    }
                    Sort::Reverse => self.layout.desc = !self.layout.desc,
                }
                self.save_layout();
                self.relayout()
            }
            Command::Signal(None) if self.processes_page() => {
                let (who, label) = self.targets();
                if who.is_empty() {
                    return Task::none();
                }
                let unit = self.unit_of_cursor().map(|(u, n)| (u.name, n));
                self.menu = Some(Menu::signal(&label, unit.as_ref().map(|(u, n)| (u.as_str(), *n))));
                Task::none()
            }
            Command::Signal(Some(s)) if self.processes_page() => self.send(s),
            Command::Priority if self.processes_page() => {
                let (who, label) = self.targets();
                if !who.is_empty() {
                    self.menu = Some(Menu::priority(&label, self.unit_of_cursor().is_some()));
                }
                Task::none()
            }
            Command::Nice if self.processes_page() => self.ask_nice(),
            Command::Io if self.processes_page() => self.ask_io(),
            Command::StopUnit if self.processes_page() => self.stop_unit(),
            Command::Open { toggle } if self.processes_page() => {
                if let Some(Line::Group(g)) = self.current().cloned() {
                    if toggle && g.open && !self.filter.trim().is_empty() {
                        return Task::none();
                    }
                    if g.open && toggle {
                        self.open.remove(&g.name);
                    } else {
                        self.open.insert(g.name);
                    }
                    return self.relayout();
                }
                Task::none()
            }
            Command::Close if self.processes_page() => {
                // a group closes; a process closes its group and the cursor goes to it
                let name = match self.current() {
                    Some(Line::Group(g)) => Some(g.name.clone()),
                    Some(Line::Proc(r)) if self.layout.mode == Mode::Unit => {
                        self.procs().get(r.index).map(|p| {
                            p.unit
                                .as_ref()
                                .map(|u| u.name.clone())
                                .unwrap_or(table::NO_UNIT.into())
                        })
                    }
                    _ => None,
                };
                if let Some(n) = name {
                    self.open.remove(&n);
                    self.cursor.sel = Some(Sel::Group(n));
                    self.cursor.follow = true;
                    let t = self.relayout();
                    self.cursor.follow = false;
                    return t;
                }
                Task::none()
            }
            Command::Mark if self.processes_page() => {
                if let Some(p) = self.current_proc() {
                    let key = (p.pid, p.start_time);
                    if !self.marks.remove(&key) {
                        self.marks.insert(key);
                    }
                }
                self.cursor.step(1, &self.lines, &self.snap.processes, rows);
                self.want_details()
            }
            Command::Boxes if self.page == Page::Overview => {
                self.menu = Some(Menu::boxes(&self.layout));
                Task::none()
            }
            Command::Overlay => {
                if let Err(e) = std::process::Command::new("hecate-shell")
                    .args(["msg", "wisp", "toggle"])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .spawn()
                {
                    self.say(format!("the game overlay needs hecate-shell: {e}"), false);
                } else {
                    self.say("game overlay toggled", true);
                }
                Task::none()
            }
            Command::Files if self.processes_page() => {
                self.files = !self.files;
                Task::none()
            }
            Command::Environment if self.processes_page() => {
                self.env = !self.env;
                Task::none()
            }
            Command::Help => {
                self.help = !self.help;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    // ── targets and actions ───────────────────────────────────────────────────────────────

    /// What an action acts on: the marked processes, else the one under the cursor (a unit's
    /// row stands for all of its processes), and how to call it.
    pub fn targets(&self) -> (Vec<Who>, String) {
        let procs = self.procs();
        if !self.marks.is_empty() {
            let who: Vec<Who> = procs
                .iter()
                .filter(|p| self.marks.contains(&(p.pid, p.start_time)))
                .map(Who::from)
                .collect();
            let label = match who.as_slice() {
                [one] => format!("{} ({})", one.name, one.pid),
                many => format!("{} marked", many.len()),
            };
            return (who, label);
        }
        match self.current() {
            Some(Line::Proc(r)) => {
                let p = &procs[r.index];
                (vec![Who::from(p)], format!("{} ({})", p.name, p.pid))
            }
            Some(Line::Group(g)) => {
                let who = table::members(procs, &g.name)
                    .into_iter()
                    .map(|i| Who::from(&procs[i]))
                    .collect();
                (who, g.name.clone())
            }
            None => (Vec::new(), String::new()),
        }
    }

    /// The unit under the cursor (or of the process under it) and how many processes it has.
    fn unit_of_cursor(&self) -> Option<(hecate_sysinfo::Unit, usize)> {
        let unit = match self.current()? {
            Line::Group(g) => g.unit.clone()?,
            Line::Proc(r) => self.procs()[r.index].unit.clone()?,
        };
        let n = table::members(self.procs(), &unit.name).len();
        Some((unit, n))
    }

    /// Something the person would not want ended by accident, among `who`.
    fn danger_in(&self, who: &[Who]) -> Option<(String, &'static str)> {
        who.iter().find_map(|w| {
            let p = self.procs().iter().find(|p| p.pid == w.pid)?;
            act::danger(p, self.own_pid).map(|why| (w.name.clone(), why))
        })
    }

    fn run(&mut self, req: Request, what: String) -> Task<Message> {
        let me = self.me;
        self.say(format!("{what}…"), true);
        Task::perform(act::perform(req, me), move |r| Message::Done(what.clone(), r))
    }

    fn send(&mut self, signal: Signal) -> Task<Message> {
        let (who, label) = self.targets();
        if who.is_empty() {
            return Task::none();
        }
        let request = Request::Signal {
            who: who.clone(),
            signal,
        };
        let what = format!("{} {label}", signal.name());
        // a signal that stops what runs the desktop is asked again
        if matches!(
            signal,
            Signal::Term | Signal::Kill | Signal::Stop | Signal::Hup | Signal::Int
        ) && let Some((name, why)) = self.danger_in(&who)
        {
            self.prompt = Some(Prompt::Confirm {
                text: format!("{} {name}?", signal.name().to_lowercase()),
                because: why.into(),
                request,
                since: Instant::now(),
            });
            return Task::none();
        }
        self.run(request, what)
    }

    fn stop_unit(&mut self) -> Task<Message> {
        let Some((unit, n)) = self.unit_of_cursor() else {
            self.say("it runs in no unit", false);
            return Task::none();
        };
        let (who, _) = (
            table::members(self.procs(), &unit.name)
                .into_iter()
                .map(|i| Who::from(&self.procs()[i]))
                .collect::<Vec<_>>(),
            (),
        );
        let request = Request::StopUnit {
            unit: unit.name.clone(),
            user: unit.user,
        };
        if let Some((name, why)) = self.danger_in(&who) {
            self.prompt = Some(Prompt::Confirm {
                text: format!("stop {} with {name} in it?", unit.name),
                because: why.into(),
                request,
                since: Instant::now(),
            });
            return Task::none();
        }
        let what = format!("stop {} ({n})", unit.name);
        self.run(request, what)
    }

    fn privileged(&self, who: &[Who], lowering: bool) -> bool {
        !lowering || who.iter().any(|w| w.uid != self.me)
    }

    fn ask_nice(&mut self) -> Task<Message> {
        let (who, label) = self.targets();
        if who.is_empty() {
            return Task::none();
        }
        let current = self.current_proc().map(|p| p.nice);
        self.prompt = Some(Prompt::Nice {
            privileged: self.privileged(&who, false),
            text: current.map(|n| n.to_string()).unwrap_or_default(),
            who,
            label,
        });
        Task::none()
    }

    fn ask_io(&mut self) -> Task<Message> {
        let (who, label) = self.targets();
        if who.is_empty() {
            return Task::none();
        }
        self.prompt = Some(Prompt::Io {
            privileged: self.privileged(&who, false),
            text: "be 4".into(),
            who,
            label,
        });
        Task::none()
    }

    fn act(&mut self, a: Act) -> Task<Message> {
        match a {
            Act::Signal(s) => {
                self.menu = None;
                self.send(s)
            }
            Act::StopUnit => {
                self.menu = None;
                self.stop_unit()
            }
            Act::Priority => {
                let (_, label) = self.targets();
                self.menu = Some(Menu::priority(&label, self.unit_of_cursor().is_some()));
                Task::none()
            }
            Act::Nice => {
                self.menu = None;
                self.ask_nice()
            }
            Act::Io => {
                self.menu = None;
                self.ask_io()
            }
            Act::Weights => {
                self.menu = None;
                if let Some((u, _)) = self.unit_of_cursor() {
                    self.prompt = Some(Prompt::Weights {
                        unit: u.name,
                        user: u.user,
                        text: "100".into(),
                    });
                }
                Task::none()
            }
            Act::Box(b) => {
                self.layout.toggle(b);
                self.save_layout();
                if let Some(m) = &mut self.menu {
                    let at = m.cursor;
                    *m = Menu::boxes(&self.layout);
                    m.cursor = at;
                }
                Task::none()
            }
        }
    }

    fn menu_key(
        &mut self,
        key: &keyboard::Key,
        mods: keyboard::Modifiers,
        text: Option<String>,
    ) -> Task<Message> {
        let Some(menu) = &mut self.menu else {
            return Task::none();
        };
        match key.as_ref() {
            keyboard::Key::Named(Named::Escape) => {
                self.menu = None;
                Task::none()
            }
            keyboard::Key::Named(Named::ArrowDown) => {
                menu.step(1);
                Task::none()
            }
            keyboard::Key::Named(Named::ArrowUp) => {
                menu.step(-1);
                Task::none()
            }
            keyboard::Key::Named(Named::Enter) => match menu.current() {
                Some(a) => self.act(a),
                None => Task::none(),
            },
            _ => {
                let c = text
                    .as_deref()
                    .and_then(|t| t.chars().next())
                    .filter(|_| !mods.control() && !mods.alt());
                match c {
                    Some('j') => {
                        menu.step(1);
                        Task::none()
                    }
                    Some('k') if menu.choose('k').is_none() => {
                        menu.step(-1);
                        Task::none()
                    }
                    Some('q') => {
                        self.menu = None;
                        Task::none()
                    }
                    Some(c) => match menu.choose(c) {
                        Some(a) => self.act(a),
                        None => Task::none(),
                    },
                    None => Task::none(),
                }
            }
        }
    }

    fn prompt_key(
        &mut self,
        key: &keyboard::Key,
        mods: keyboard::Modifiers,
        text: Option<String>,
    ) -> Task<Message> {
        let named = |n: Named| matches!(key.as_ref(), keyboard::Key::Named(k) if k == n);
        if named(Named::Escape) {
            if matches!(self.prompt, Some(Prompt::Filter)) {
                self.filter.clear();
                self.prompt = None;
                return self.relayout();
            }
            self.prompt = None;
            return Task::none();
        }
        let typed: Option<String> = text
            .filter(|t| !mods.control() && !mods.alt() && t.chars().all(|c| !c.is_control()))
            .filter(|t| !t.is_empty());
        // a second question is answered with a letter
        if matches!(self.prompt, Some(Prompt::Confirm { .. })) {
            let yes = matches!(typed.as_deref(), Some("y" | "Y"));
            if let Some(Prompt::Confirm { request, text, .. }) = self.prompt.take()
                && yes
            {
                return self.run(request, text.trim_end_matches('?').to_owned());
            }
            return Task::none();
        }
        if matches!(self.prompt, Some(Prompt::Filter)) {
            if named(Named::Enter) {
                self.prompt = None;
                return Task::none();
            }
            if named(Named::Backspace) {
                self.filter.pop();
            } else if matches!(key.as_ref(), keyboard::Key::Character("u")) && mods.control() {
                self.filter.clear();
            } else if let Some(t) = typed {
                self.filter.push_str(&t);
            } else {
                return Task::none();
            }
            return self.relayout();
        }
        if named(Named::Enter) {
            return self.submit();
        }
        if let Some(t) = self.prompt.as_mut().and_then(Prompt::text_mut) {
            if named(Named::Backspace) {
                t.pop();
            } else if matches!(key.as_ref(), keyboard::Key::Character("u")) && mods.control() {
                t.clear();
            } else if let Some(typed) = typed {
                t.push_str(&typed);
            }
        }
        Task::none()
    }

    fn submit(&mut self) -> Task<Message> {
        match self.prompt.clone() {
            Some(Prompt::Nice { who, label, text, .. }) => match prompt::parse_nice(&text) {
                Ok(nice) => {
                    self.prompt = None;
                    self.run(Request::Nice { who, nice }, format!("renice {label} to {nice}"))
                }
                Err(e) => {
                    self.say(e, false);
                    Task::none()
                }
            },
            Some(Prompt::Io { who, label, text, .. }) => match prompt::parse_io(&text) {
                Ok((class, level)) => {
                    self.prompt = None;
                    self.run(
                        Request::Io { who, class, level },
                        format!("io {label} to {}", class.describe(level)),
                    )
                }
                Err(e) => {
                    self.say(e, false);
                    Task::none()
                }
            },
            Some(Prompt::Weights { unit, user, text }) => match prompt::parse_weights(&text) {
                Ok((cpu, io)) => {
                    self.prompt = None;
                    self.run(
                        Request::UnitWeights {
                            unit: unit.clone(),
                            user,
                            cpu,
                            io,
                        },
                        format!("weights of {unit}"),
                    )
                }
                Err(e) => {
                    self.say(e, false);
                    Task::none()
                }
            },
            _ => Task::none(),
        }
    }
}

/// Runs the window.
pub fn run(start: Start) -> iced::Result {
    haiiro_iced::app(iced::application(
        move || App::new(start.clone()),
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
        min_size: Some(Size::new(640., 360.)),
        transparent: true,
        decorations: false,
        exit_on_close_request: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: "hecate-wisp".into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .run()
}
