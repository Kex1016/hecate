//! The shell process: one iced daemon on `iced_exwlshell`, holding every panel, the config,
//! the compositor state, the IPC socket and the surfaces.
//!
//! Flow: subscriptions (config watch, hecate's event stream, the shell socket, Wayland
//! outputs, each panel's own) turn into [`Message`]s; [`Shell::update`] routes them; after
//! each one [`Shell::reconcile`] asks the enabled panels which surfaces they want and opens,
//! changes or closes layer surfaces to match ([`surfaces::plan`]).
//!
//! The session lock is apart from that: while a panel wants it ([`panel::Panel::session_lock`])
//! the core asks for ext-session-lock, and `iced_exwlshell` makes a lock surface on every
//! output (and on outputs plugged in while locked); the core routes those to the panel. It
//! unlocks only when that panel lets go.

pub mod arm;
pub mod panel;
pub mod panels;
pub mod portal;
pub mod probe;
pub mod surfaces;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use iced::window::Id;
use iced::{Element, Subscription, Task};
use iced_exwlshell::actions::IcedNewPopupSettings;
use iced_exwlshell::reexport::{NewLayerShellSettings, OutputOption, PixelSize, Position};
use iced_exwlshell::settings::{ExWlSettings, LayerShellSettings, StartMode};
use iced_exwlshell::shell::{ShellEvent, ShellReceiver, ShellType};
use iced_exwlshell::to_exwlshell_message;

use crate::config::{self, Store};
use crate::ipc::server::{self, Incoming, ServerEvent};
use crate::ipc::{Request, Response, compositor};
use panel::{Answer, AnyMessage, Ctx, Erased, Event, LockEvent};
use surfaces::{Kind, Placed, Step, SurfaceKey};

/// The panels to run, comma-separated, instead of all of them: demo runs and tests.
pub const PANELS_ENV: &str = "HECATE_SHELL_PANELS";

#[to_exwlshell_message]
#[derive(Debug, Clone)]
pub enum Message {
    Config(config::watch::Update),
    Compositor(compositor::Update),
    Wayland(ShellEvent),
    Ipc(ServerEvent),
    Panel(usize, AnyMessage),
    Opened(Id),
    Closed(Id),
    /// `iced_exwlshell` made a session-lock surface (before its first frame).
    LockSurface(Id),
    /// A key went down on one of the shell's own surfaces (for gamepad mode's leave rule).
    KeyActivity,
    /// The keyboard came to a window of the shell or left one.
    KeyboardMoved,
}

/// Options for [`run`].
#[derive(Debug, Clone)]
pub struct Options {
    pub config: PathBuf,
    pub socket: PathBuf,
    /// The panels switched on, over `$HECATE_SHELL_PANELS` (`hecate-shell greeter` runs the
    /// greeter alone). `None`: every panel but the probe and the greeter.
    pub panels: Option<Vec<String>>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            config: config::path(),
            socket: crate::ipc::socket_path(),
            panels: None,
        }
    }
}

/// Run the shell until it is killed.
pub fn run(options: Options) -> anyhow::Result<()> {
    // One shell per user: a second one would draw every surface twice.
    if std::os::unix::net::UnixStream::connect(&options.socket).is_ok() {
        anyhow::bail!(
            "{} answers already: another hecate-shell is running",
            options.socket.display()
        );
    }
    wayland_reachable()?;
    let fonts = haiiro_iced::fonts::load();
    if !fonts.missing.is_empty() {
        tracing::warn!("haiiro fonts missing: {}", fonts.missing.join(", "));
    }
    // Before the first surface, so a login or lock screen is never drawn small first.
    if let Some(access) = haiiro_iced::access::read(&options.config) {
        haiiro_iced::access::set(access);
    }
    let (broadcast, shell_events) = iced_exwlshell::shell::channel();
    let mut app = iced_exwlshell::daemon(
        move || Shell::new(options.clone(), shell_events.clone()),
        || "hecate-shell".to_owned(),
        Shell::update,
        Shell::view,
    )
    .subscription(Shell::subscription)
    .style(|_, _| iced::theme::Style {
        background_color: iced::Color::TRANSPARENT,
        text_color: iced::Color::WHITE,
    })
    .redraw_scope(redraw_scope)
    // Larger text draws everything larger; `reconcile` asks for surfaces to match.
    .scale_factor(|_, _| haiiro_iced::access::scale())
    // Known before the first frame, so a lock surface never shows a frame of nothing.
    .on_new_shell(|info| (info.shell == ShellType::SessionLock).then_some(Message::LockSurface(info.window)))
    .wl_settings(ExWlSettings {
        layer_settings: LayerShellSettings {
            // No surface of its own: every surface comes from a panel.
            start_mode: StartMode::Background,
            ..Default::default()
        },
        shell_broadcast: broadcast,
        ..Default::default()
    });
    if !fonts.files.is_empty() {
        app = app.default_font(haiiro_iced::fonts::MONO);
    }
    app.run().map_err(|e| anyhow::anyhow!("{e}"))
}

/// Fail with a message, not iced's `NoCompositor` panic, when there is no Wayland display.
fn wayland_reachable() -> anyhow::Result<()> {
    if std::env::var_os("WAYLAND_SOCKET").is_some() {
        return Ok(());
    }
    let display = std::env::var_os("WAYLAND_DISPLAY")
        .filter(|d| !d.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!("WAYLAND_DISPLAY is not set: run hecate-shell inside a Wayland session")
        })?;
    let path = PathBuf::from(&display);
    let path = if path.is_absolute() {
        path
    } else {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .ok_or_else(|| anyhow::anyhow!("XDG_RUNTIME_DIR is not set"))?;
        PathBuf::from(dir).join(path)
    };
    std::os::unix::net::UnixStream::connect(&path)
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!("no Wayland compositor at {}: {e}", path.display()))
}

/// No message redraws anything by itself: after each update the core asks for a redraw of
/// just the surfaces whose panel handled it, and only when their [`panel::Panel::stamp`]
/// changed (see [`Shell::redraw`]). Input on a surface still redraws it through iced.
fn redraw_scope(_: &Message) -> iced_exwlshell::redraw::Scope {
    iced_exwlshell::redraw::Scope::None
}

struct Open {
    id: Id,
    placed: Placed,
    /// iced has the surface (its `Opened` came). Before that, a redraw or close would be
    /// dropped as "unknown window".
    shown: bool,
    /// The panel's stamp at the last redraw.
    stamp: Option<u64>,
}

/// Where the session lock is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LockPhase {
    #[default]
    Idle,
    /// Asked for, no answer yet.
    Requested,
    /// The compositor confirmed it.
    Locked,
    /// The compositor refused; asked again once no panel wants it.
    Refused,
}

/// A session-lock surface: its output (once Wayland says) and the stamp at its last redraw.
#[derive(Debug, Default)]
struct LockWindow {
    output: Option<String>,
    stamp: Option<u64>,
}

/// Which panels a message reached, so which surfaces may need a redraw.
#[derive(Debug, Default)]
enum Touched {
    #[default]
    None,
    Panels(BTreeSet<usize>),
    All,
}

impl Touched {
    fn panel(&mut self, i: usize) {
        match self {
            Touched::All => {}
            Touched::Panels(set) => {
                set.insert(i);
            }
            Touched::None => *self = Touched::Panels(BTreeSet::from([i])),
        }
    }

    fn has(&self, i: usize) -> bool {
        match self {
            Touched::None => false,
            Touched::Panels(set) => set.contains(&i),
            Touched::All => true,
        }
    }
}

pub struct Shell {
    options: Options,
    store: Store,
    ctx: Ctx,
    panels: Vec<Box<dyn Erased>>,
    enabled: Vec<bool>,
    /// What is on screen.
    open: BTreeMap<SurfaceKey, Open>,
    by_id: HashMap<Id, SurfaceKey>,
    /// What each panel's keyboard listeners may hear, by panel index.
    key_windows: Vec<KeyWindows>,
    /// Closed by the core before iced had them: closed for real when their `Opened` comes.
    closing: HashSet<Id>,
    /// Popups asked to close whose `Closed` hasn't come: no popup opens until they are gone
    /// ([`surfaces::hold_popup_opens`]). When it was asked, so one that never shows can't
    /// hold the others for good.
    popups_going: HashMap<Id, std::time::Instant>,
    /// Panels the current update reached.
    touched: Touched,
    /// Wayland outputs: registry name -> output name.
    outputs: BTreeMap<u32, String>,
    shell_events: ShellReceiver,
    panels_override: Option<Vec<String>>,
    lock: LockPhase,
    /// The panel the lock is for, from the request until it is unlocked.
    lock_owner: Option<usize>,
    lock_windows: BTreeMap<Id, LockWindow>,
    /// Crossroads' questions: the one shown and the ones waiting (`portal` target).
    portal: portal::Queue,
}

impl Shell {
    fn new(options: Options, shell_events: ShellReceiver) -> (Shell, Task<Message>) {
        // The config arrives from the watch's first load; until then, the defaults.
        let store = Store::defaults(options.config.clone());
        let panels_override = options
            .panels
            .clone()
            .or_else(|| std::env::var(PANELS_ENV).ok().map(|v| panels::listed(&v)));
        let ctx = Ctx::new(store.config().clone());
        let panels = crate::panels::all();
        let enabled = vec![false; panels.len()];
        let key_windows = panels.iter().map(|_| KeyWindows::default()).collect();
        let mut shell = Shell {
            options,
            store,
            ctx,
            panels,
            enabled,
            open: BTreeMap::new(),
            by_id: HashMap::new(),
            key_windows,
            closing: HashSet::new(),
            popups_going: HashMap::new(),
            touched: Touched::None,
            outputs: BTreeMap::new(),
            shell_events,
            panels_override,
            lock: LockPhase::Idle,
            lock_owner: None,
            lock_windows: BTreeMap::new(),
            portal: portal::Queue::default(),
        };
        let task = shell.apply_enabled();
        (shell, task)
    }

    /// Switch panels on and off to match the run: all of them unless a list was given. Unknown
    /// names in a list are logged.
    fn apply_enabled(&mut self) -> Task<Message> {
        if let Some(names) = &self.panels_override {
            for n in names {
                if !panels::known(n) {
                    tracing::warn!("unknown panel {n:?}");
                }
            }
        }
        let mut tasks = Vec::new();
        for i in 0..self.panels.len() {
            let name = self.panels[i].name();
            let listed = match &self.panels_override {
                Some(names) => names.iter().any(|n| n == name),
                None => !panels::off_by_default(name),
            };
            // The panel that holds the lock stays on until it unlocks: nothing may be a way to
            // unlock without it.
            let on = listed || self.lock_owner == Some(i);
            if on != self.enabled[i] {
                tracing::info!("{name}: {}", if on { "on" } else { "off" });
                self.enabled[i] = on;
                self.touched.panel(i);
                let task = self.panels[i].event(&Event::Enabled(on), &self.ctx);
                tasks.push(task.map(move |m| Message::Panel(i, m)));
            }
        }
        Task::batch(tasks)
    }

    /// Tell every enabled panel.
    fn broadcast(&mut self, event: Event) -> Task<Message> {
        self.touched = Touched::All;
        let mut tasks = Vec::new();
        for (i, p) in self.panels.iter_mut().enumerate() {
            if self.enabled[i] {
                tasks.push(p.event(&event, &self.ctx).map(move |m| Message::Panel(i, m)));
            }
        }
        Task::batch(tasks)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let task = match message {
            Message::Config(config::watch::Update::Loaded(store)) => {
                self.store = *store;
                self.ctx.config = self.store.config().clone();
                let access = haiiro_iced::access::Access::from_config(self.store.raw());
                if haiiro_iced::access::set(access) {
                    self.restamp();
                }
                Task::batch([self.broadcast(Event::Config), self.apply_enabled()])
            }
            Message::Config(config::watch::Update::Failed(e)) => {
                tracing::warn!("config: {e}; keeping the last good one");
                Task::none()
            }
            Message::Compositor(update) => {
                match &update {
                    compositor::Update::Disconnected(e) => tracing::info!("hecate: {e}"),
                    compositor::Update::Unavailable => {
                        tracing::info!("hecate: no HECATE_SOCKET, running without it")
                    }
                    _ => {}
                }
                self.ctx.compositor.apply(&update);
                match update {
                    compositor::Update::Event(e) => self.broadcast(Event::Compositor(Arc::new(*e))),
                    _ => {
                        // Panels read `ctx.compositor` in their views.
                        self.touched = Touched::All;
                        Task::none()
                    }
                }
            }
            Message::Wayland(event) => self.wayland(event),
            Message::Ipc(ServerEvent::Listening(path)) => {
                tracing::info!("ipc: listening on {}", path.display());
                Task::none()
            }
            Message::Ipc(ServerEvent::Failed(e)) => {
                tracing::error!("ipc: {e}");
                Task::none()
            }
            Message::Ipc(ServerEvent::Request(incoming)) => self.ipc(incoming),
            // Its question ends in `pump_portal`.
            Message::Ipc(ServerEvent::HungUp) => Task::none(),
            Message::Panel(i, m) => match self.panels.get_mut(i) {
                Some(p) if self.enabled[i] => {
                    self.touched.panel(i);
                    p.update(m, &self.ctx).map(move |m| Message::Panel(i, m))
                }
                _ => Task::none(),
            },
            Message::Opened(id) => self.opened(id),
            Message::LockSurface(id) => self.lock_surface(id, None),
            Message::KeyboardMoved => {
                arm::keyboard_moved();
                Task::none()
            }
            Message::KeyActivity => {
                use crate::services::{gamepad, hub::Handle};
                if Handle::<gamepad::Gamepad>::is_running() {
                    Handle::<gamepad::Gamepad>::get()
                        .send(gamepad::Command::Activity(gamepad::Activity::Keyboard));
                }
                Task::none()
            }
            Message::Closed(id) => {
                self.lock_windows.remove(&id);
                self.closing.remove(&id);
                self.popups_going.remove(&id);
                if let Some(key) = self.by_id.remove(&id) {
                    tracing::debug!("surface closed: {key}");
                    self.open.remove(&key);
                }
                Task::none()
            }
            // The layer-shell actions never come back here.
            _ => Task::none(),
        };
        let settled = self.settle();
        let locking = self.ctx.locking;
        // The pad drives nothing under the lock (N18 #2); idempotent, so it also covers a
        // shell that starts locked.
        crate::services::gamepad::block("lock", locking);
        // Clipboard history and auto-mounting pause under the lock (X1 #3). Set on every update
        // and before either service has a handle: a panel takes one only once
        // [`services_may_start`] says the lock state is known.
        crate::services::clipboard::set_locked(locking);
        crate::services::udisks::set_locked(locking);
        let redraw = self.redraw();
        Task::batch([task, settled, redraw])
    }

    /// What follows from a message: the lock, then the question shown, then the surfaces, which
    /// both of those change. In this order, because an idle shell gets no further message soon
    /// that would make up for a surface left out here.
    fn settle(&mut self) -> Task<Message> {
        let lock = self.reconcile_lock();
        let locking = locking_now(self.lock, &self.ctx.compositor);
        if locking != self.ctx.locking {
            self.ctx.locking = locking;
            self.touched = Touched::All;
        }
        let portal = self.pump_portal();
        let surfaces = self.reconcile();
        Task::batch([lock, portal, surfaces])
    }

    /// A session-lock surface came (or Wayland named its output): it is the lock owner's.
    fn lock_surface(&mut self, id: Id, output: Option<String>) -> Task<Message> {
        let window = self.lock_windows.entry(id).or_default();
        if output.is_some() {
            window.output = output;
        }
        tracing::debug!("lock surface {id:?} on {:?}", window.output);
        if let Some(i) = self.lock_owner {
            self.touched.panel(i);
        }
        // Drawn now even if the owner's stamp didn't change.
        window.stamp = None;
        Task::done(Message::RedrawWindow(id))
    }

    /// Lock or unlock to match what the panels want. The lock is asked for once a panel wants
    /// it, and let go only once its owner, confirmed locked, no longer does.
    fn reconcile_lock(&mut self) -> Task<Message> {
        let wanted = (0..self.panels.len()).find(|&i| self.enabled[i] && self.panels[i].session_lock());
        let owner_wants = self
            .lock_owner
            .is_some_and(|i| self.enabled[i] && self.panels[i].session_lock());
        match self.lock {
            LockPhase::Idle => match wanted {
                Some(i) => {
                    tracing::info!(
                        "lock: asking hecate to lock the session for {}",
                        self.panels[i].name()
                    );
                    self.lock = LockPhase::Requested;
                    self.lock_owner = Some(i);
                    Task::done(Message::Lock)
                }
                None => Task::none(),
            },
            // An unlock while the request is pending would race it: wait for the answer.
            LockPhase::Requested => Task::none(),
            LockPhase::Locked if !owner_wants => {
                tracing::info!("lock: unlocking the session");
                self.lock = LockPhase::Idle;
                self.ctx.locked = false;
                self.lock_owner = None;
                self.touched = Touched::All;
                let enabled = self.apply_enabled();
                Task::batch([Task::done(Message::UnLock), enabled])
            }
            LockPhase::Locked => Task::none(),
            LockPhase::Refused if !owner_wants => {
                self.lock = LockPhase::Idle;
                self.lock_owner = None;
                self.apply_enabled()
            }
            LockPhase::Refused => Task::none(),
        }
    }

    /// The compositor's answer, passed to the lock's owner.
    fn lock_answer(&mut self, event: LockEvent) -> Task<Message> {
        match (self.lock, event) {
            (LockPhase::Requested, LockEvent::Locked) => {
                tracing::info!("lock: locked");
                self.lock = LockPhase::Locked;
                self.ctx.locked = true;
            }
            (LockPhase::Requested, LockEvent::Denied) => {
                tracing::warn!("lock: hecate refused to lock the session");
                self.lock = LockPhase::Refused;
            }
            (LockPhase::Locked, LockEvent::Finished) => {
                tracing::warn!("lock: hecate ended the lock");
                self.lock = LockPhase::Idle;
                self.ctx.locked = false;
                self.lock_windows.clear();
            }
            (phase, event) => {
                tracing::debug!("lock: {event:?} while {phase:?}, ignored");
                return Task::none();
            }
        }
        self.touched = Touched::All;
        let Some(i) = self.lock_owner else {
            return Task::none();
        };
        if self.lock == LockPhase::Idle {
            self.lock_owner = None;
        }
        let task = self.panels[i].lock_event(event, &self.ctx);
        let enabled = self.apply_enabled();
        Task::batch([task.map(move |m| Message::Panel(i, m)), enabled])
    }

    /// iced has the surface now: close it if the core already gave it up, else note its stamp
    /// (its first frame draws the panel as it is now).
    fn opened(&mut self, id: Id) -> Task<Message> {
        if self.closing.remove(&id) {
            tracing::debug!("close {id:?}, which opened after it was given up");
            return iced::window::close(id);
        }
        let Some(key) = self.by_id.get(&id) else {
            return Task::none();
        };
        let stamp = self
            .panels
            .iter()
            .find(|p| p.name() == key.panel)
            .and_then(|p| p.stamp(key, &self.ctx));
        if let Some(open) = self.open.get_mut(key) {
            open.shown = true;
            open.stamp = stamp;
        }
        Task::none()
    }

    /// Every surface is stale, whatever its panel's stamp says: the text size or the contrast
    /// changed.
    fn restamp(&mut self) {
        for open in self.open.values_mut() {
            open.stamp = None;
        }
        for window in self.lock_windows.values_mut() {
            window.stamp = None;
        }
    }

    /// Redraw the shown surfaces of the panels this update reached whose stamp changed (or that
    /// have none).
    fn redraw(&mut self) -> Task<Message> {
        let touched = std::mem::take(&mut self.touched);
        if matches!(touched, Touched::None) {
            return Task::none();
        }
        let mut tasks = Vec::new();
        for (key, open) in self.open.iter_mut().filter(|(_, o)| o.shown) {
            let Some(i) = self.panels.iter().position(|p| p.name() == key.panel) else {
                continue;
            };
            if !touched.has(i) {
                continue;
            }
            let stamp = self.panels[i].stamp(key, &self.ctx);
            if stamp.is_some() && stamp == open.stamp {
                continue;
            }
            open.stamp = stamp;
            tasks.push(Task::done(Message::RedrawWindow(open.id)));
        }
        if let Some(i) = self.lock_owner.filter(|&i| touched.has(i)) {
            for (id, window) in &mut self.lock_windows {
                let key = SurfaceKey {
                    panel: self.panels[i].name(),
                    key: "lock".into(),
                    output: window.output.clone(),
                };
                let stamp = self.panels[i].stamp(&key, &self.ctx);
                if stamp.is_some() && stamp == window.stamp {
                    continue;
                }
                window.stamp = stamp;
                tasks.push(Task::done(Message::RedrawWindow(*id)));
            }
        }
        Task::batch(tasks)
    }

    fn wayland(&mut self, event: ShellEvent) -> Task<Message> {
        match event {
            ShellEvent::NewShell(info) if info.shell == ShellType::SessionLock => {
                return self.lock_surface(info.window, None);
            }
            ShellEvent::WindowOutputChanged { window, output } if self.lock_windows.contains_key(&window) => {
                let name = output.map(|o| {
                    o.info
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("wl-output-{}", o.info.id))
                });
                return self.lock_surface(window, name);
            }
            ShellEvent::Locked => return self.lock_answer(LockEvent::Locked),
            ShellEvent::LockDenied => return self.lock_answer(LockEvent::Denied),
            ShellEvent::LockedFinished => return self.lock_answer(LockEvent::Finished),
            ShellEvent::OutputAdded(o) | ShellEvent::OutputUpdated(o) => {
                let name = o
                    .info
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("wl-output-{}", o.info.id));
                if self.outputs.insert(o.info.id, name.clone()).as_ref() != Some(&name) {
                    tracing::info!("output {name}");
                }
            }
            ShellEvent::OutputRemoved(o) => {
                if let Some(name) = self.outputs.remove(&o.info.id) {
                    tracing::info!("output {name} gone");
                }
            }
            _ => return Task::none(),
        }
        let names: BTreeSet<String> = self.outputs.values().cloned().collect();
        if names == self.ctx.outputs {
            return Task::none();
        }
        self.ctx.outputs = names;
        self.broadcast(Event::Outputs)
    }

    fn ipc(&mut self, incoming: Incoming) -> Task<Message> {
        let Incoming { request, responder } = incoming;
        let call = match request {
            Request::Targets => {
                let mut names: BTreeSet<&str> = BTreeSet::new();
                for (i, p) in self.panels.iter().enumerate() {
                    if self.enabled[i] {
                        names.extend(p.targets());
                        if !p.shortcuts().is_empty() {
                            names.insert("shortcut");
                        }
                        if !p.portal_kinds().is_empty() {
                            names.insert("portal");
                        }
                    }
                }
                responder.send(Response::Targets(names.into_iter().map(str::to_owned).collect()));
                return Task::none();
            }
            Request::Call(call) => call,
        };
        if call.target == "shortcut" {
            return self.shortcut_call(&call, &responder);
        }
        if call.target == "portal" {
            return self.portal_call(&call, responder);
        }
        let Some(i) = (0..self.panels.len())
            .find(|&i| self.enabled[i] && self.panels[i].targets().contains(&call.target.as_str()))
        else {
            responder.send(Response::NotMine);
            return Task::none();
        };
        let checked = match call.check() {
            Ok(c) => c,
            Err(e) => {
                responder.send(Response::Error(e));
                return Task::none();
            }
        };
        self.touched.panel(i);
        match self.panels[i].ipc(&checked, &self.ctx) {
            Answer::Pass => {
                responder.send(Response::NotMine);
                Task::none()
            }
            Answer::Done(result, task) => {
                responder.send(response(result));
                task.map(move |m| Message::Panel(i, m))
            }
            Answer::Later(answer) => {
                // Off the UI's loop: nothing is drawn for it, and it may take hours.
                crate::services::hub::runtime().spawn(async move { responder.send(response(answer.await)) });
                Task::none()
            }
        }
    }

    /// `portal ask|update|close` (see [`portal`]). `ask` is answered when the person answers.
    fn portal_call(&mut self, call: &crate::ipc::Call, responder: server::Responder) -> Task<Message> {
        let checked = match call.check() {
            Ok(c) => c,
            Err(e) => {
                responder.send(Response::Error(e));
                return Task::none();
            }
        };
        let step = match checked.function() {
            "ask" => {
                let panels = &self.panels;
                let enabled = &self.enabled;
                let panel_for = |kind: &str| {
                    (0..panels.len()).find(|&i| enabled[i] && panels[i].portal_kinds().contains(&kind))
                };
                if let Err((e, responder)) = self.portal.ask(checked.str_arg(0), responder, panel_for) {
                    responder.send(Response::Error(e));
                }
                // Handed on (or not) by the pump after this update.
                return Task::none();
            }
            "update" => {
                let changes = serde_json::from_str(checked.str_arg(1)).unwrap_or_default();
                self.portal.update(checked.str_arg(0), changes)
            }
            _ => self.portal.close(checked.str_arg(0)),
        };
        responder.send(Response::Ok(None));
        match step {
            Some(step) => self.portal_step(step),
            None => Task::none(),
        }
    }

    /// Pass the panels' answers on and show the next question when nothing is shown and the
    /// session isn't locked. After every message, and until nothing is left to do: a panel can
    /// refuse a question right away, and the program and the next question shouldn't wait for
    /// another message.
    fn pump_portal(&mut self) -> Task<Message> {
        let enabled = self.enabled.clone();
        let mut tasks = Vec::new();
        loop {
            let steps = self
                .portal
                .pump(self.ctx.locking, |i| enabled.get(i).copied().unwrap_or(false));
            if steps.is_empty() {
                return Task::batch(tasks);
            }
            tasks.extend(steps.into_iter().map(|s| self.portal_step(s)));
        }
    }

    fn portal_step(&mut self, step: portal::Step) -> Task<Message> {
        let (i, task) = match step {
            portal::Step::Ask { panel, id } => {
                let Some(question) = self.portal.open().map(|h| h.question.clone()) else {
                    return Task::none();
                };
                (panel, self.panels[panel].portal_ask(&id, &question, &self.ctx))
            }
            portal::Step::Update { panel, id, changes } => {
                (panel, self.panels[panel].portal_update(&id, &changes, &self.ctx))
            }
            portal::Step::Close { panel, id } => (panel, self.panels[panel].portal_close(&id, &self.ctx)),
        };
        self.touched.panel(i);
        task.map(move |m| Message::Panel(i, m))
    }

    /// `shortcut press|release|trigger|list`, answered for the shortcuts native panels own.
    fn shortcut_call(&mut self, call: &crate::ipc::Call, responder: &server::Responder) -> Task<Message> {
        let checked = match call.check() {
            Ok(c) => c,
            Err(e) => {
                responder.send(Response::Error(e));
                return Task::none();
            }
        };
        if checked.function() == "list" {
            let mut names: Vec<&str> = (0..self.panels.len())
                .filter(|&i| self.enabled[i])
                .flat_map(|i| self.panels[i].shortcuts().iter().copied())
                .collect();
            names.sort_unstable();
            responder.send(Response::Ok(Some(names.join("\n"))));
            return Task::none();
        }
        let name = checked.str_arg(0).to_owned();
        let Some(i) = (0..self.panels.len())
            .find(|&i| self.enabled[i] && self.panels[i].shortcuts().contains(&name.as_str()))
        else {
            responder.send(Response::NotMine);
            return Task::none();
        };
        let presses: &[bool] = match checked.function() {
            "press" => &[true],
            "release" => &[false],
            _ => &[true, false],
        };
        self.touched.panel(i);
        let mut tasks = Vec::new();
        for &pressed in presses {
            let task = self.panels[i].shortcut(&name, pressed, &self.ctx);
            tasks.push(task.map(move |m| Message::Panel(i, m)));
        }
        responder.send(Response::Ok(None));
        Task::batch(tasks)
    }

    /// Open, change and close surfaces until they match what the enabled panels want.
    fn reconcile(&mut self) -> Task<Message> {
        let wanted: Vec<(&'static str, Vec<surfaces::Surface>)> = self
            .panels
            .iter()
            .enumerate()
            .filter(|(i, _)| self.enabled[*i])
            .map(|(_, p)| (p.name(), p.surfaces(&self.ctx)))
            .collect();
        let pinned = self
            .open
            .keys()
            .map(|k| ((k.panel, k.key.clone()), k.output.clone()))
            .collect();
        let mut placed = surfaces::expand(
            &wanted,
            &self.ctx.outputs,
            self.ctx.compositor.focused_output.as_deref(),
            &pinned,
        );
        surfaces::scaled(&mut placed, haiiro_iced::access::scale());
        let current: BTreeMap<SurfaceKey, Placed> = self
            .open
            .iter()
            .map(|(k, o)| (k.clone(), o.placed.clone()))
            .collect();
        // a field focus asked by a panel that closed stops trying (R5 #6)
        crate::panels::common::focus_settle(|name| !wanted.iter().any(|(n, s)| *n == name && !s.is_empty()));
        let steps = surfaces::plan(&current, &placed);
        self.popups_going
            .retain(|_, at| at.elapsed() < std::time::Duration::from_secs(2));
        let steps = surfaces::hold_popup_opens(steps, &current, !self.popups_going.is_empty());
        let tasks: Vec<Task<Message>> = steps.into_iter().filter_map(|s| self.step(s)).collect();
        Task::batch(tasks)
    }

    fn output_option(&self, output: &Option<String>) -> OutputOption {
        match output {
            None => OutputOption::Active,
            Some(name) => match self.outputs.iter().find(|(_, n)| *n == name) {
                Some((global, _)) => OutputOption::GlobalName(*global),
                None => OutputOption::OutputName(name.clone()),
            },
        }
    }

    fn step(&mut self, step: Step) -> Option<Task<Message>> {
        match step {
            Step::Close(key) => {
                let open = self.open.remove(&key)?;
                self.by_id.remove(&open.id);
                if matches!(open.placed.kind, Kind::Popup(_)) {
                    self.popups_going.insert(open.id, std::time::Instant::now());
                }
                tracing::debug!("close {key}");
                if !open.shown {
                    // iced would drop the close of a surface it doesn't have yet, and the surface
                    // would stay for good (R3 #1): close it when it opens.
                    self.closing.insert(open.id);
                    return None;
                }
                Some(iced::window::close(open.id))
            }
            Step::Change(key, from, to) => {
                let id = self.open.get(&key)?.id;
                let mut tasks = Vec::new();
                if from.anchor != to.anchor || from.size != to.size {
                    tasks.push(Task::done(Message::LayoutChange {
                        id,
                        anchor: to.anchor,
                        size: to.size,
                    }));
                }
                if from.layer != to.layer {
                    tasks.push(Task::done(Message::LayerChange { id, layer: to.layer }));
                }
                if from.margin != to.margin {
                    tasks.push(Task::done(Message::MarginChange {
                        id,
                        margin: to.margin.unwrap_or_default(),
                    }));
                }
                if from.exclusive_zone != to.exclusive_zone {
                    tasks.push(Task::done(Message::ExclusiveZoneChange {
                        id,
                        zone_size: to.exclusive_zone.unwrap_or(0),
                    }));
                }
                if from.keyboard != to.keyboard {
                    tasks.push(Task::done(Message::KeyboardInteractivityChange {
                        id,
                        keyboard_interactivity: to.keyboard,
                    }));
                }
                if let Some(open) = self.open.get_mut(&key) {
                    open.placed.kind = Kind::Layer(to);
                }
                Some(Task::batch(tasks))
            }
            Step::Open(key, placed) => {
                let id = Id::unique();
                let task = match &placed.kind {
                    Kind::Layer(spec) => Task::done(Message::NewLayerShell {
                        settings: NewLayerShellSettings {
                            size: spec.size,
                            layer: spec.layer,
                            anchor: spec.anchor,
                            exclusive_zone: spec.exclusive_zone,
                            margin: spec.margin,
                            keyboard_interactivity: spec.keyboard,
                            output_option: self.output_option(&key.output),
                            events_transparent: spec.events_transparent,
                            namespace: Some(placed.namespace.clone()),
                            ..Default::default()
                        },
                        id,
                    }),
                    Kind::Popup(pop) => {
                        let parent = SurfaceKey {
                            panel: key.panel,
                            key: pop.parent.clone(),
                            output: key.output.clone(),
                        };
                        let parent = self.open.get(&parent)?.id;
                        let (x, y, w, h) = pop.anchor_rect;
                        Task::done(Message::NewPopUp {
                            settings: IcedNewPopupSettings::new(
                                parent,
                                PixelSize::px(pop.width, pop.height),
                                Position::new(x, y),
                                PixelSize::px(w.max(1), h.max(1)),
                            ),
                            id,
                        })
                    }
                };
                tracing::debug!("open {key} as {}", placed.namespace);
                self.by_id.insert(id, key.clone());
                self.open.insert(
                    key,
                    Open {
                        id,
                        placed,
                        shown: false,
                        stamp: None,
                    },
                );
                Some(task)
            }
        }
    }

    fn view(&self, id: Id) -> Element<'_, Message> {
        if let Some(window) = self.lock_windows.get(&id) {
            let Some(i) = self.lock_owner else {
                return iced::widget::Space::new().into();
            };
            let key = SurfaceKey {
                panel: self.panels[i].name(),
                key: "lock".into(),
                output: window.output.clone(),
            };
            return self.panels[i]
                .view(&key, &self.ctx)
                .map(move |m| Message::Panel(i, m));
        }
        let Some(key) = self.by_id.get(&id) else {
            return iced::widget::Space::new().into();
        };
        let Some(i) = self.panels.iter().position(|p| p.name() == key.panel) else {
            return iced::widget::Space::new().into();
        };
        self.panels[i]
            .view(key, &self.ctx)
            .map(move |m| Message::Panel(i, m))
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            Subscription::run_with(self.options.config.clone(), |p| config::watch::watch(p.clone()))
                .map(Message::Config),
            Subscription::run(compositor::events).map(Message::Compositor),
            Subscription::run_with(self.options.socket.clone(), |p| server::serve(p.clone()))
                .map(Message::Ipc),
            self.shell_events.listen().map(Message::Wayland),
            iced::window::open_events().map(Message::Opened),
            iced::window::close_events().map(Message::Closed),
            iced::event::listen_with(heard),
        ];
        for (i, p) in self.panels.iter().enumerate() {
            if self.enabled[i] {
                subs.push(
                    p.subscription(&self.ctx)
                        .with(i)
                        .map(|(i, m)| Message::Panel(i, m)),
                );
            }
        }
        subs.extend(self.key_subscriptions());
        Subscription::batch(subs)
    }

    fn key_subscriptions(&self) -> Vec<Subscription<Message>> {
        for (i, windows) in self.key_windows.iter().enumerate() {
            windows.set(if hears_keys(self.lock, self.lock_owner, i) {
                self.windows_of(i)
            } else {
                Vec::new()
            });
        }
        key_subscriptions(
            &self.panels,
            &self.enabled,
            &self.ctx,
            self.lock,
            self.lock_owner,
            &self.key_windows,
        )
    }

    /// The windows panel `i` owns, sorted: its layer surfaces and popups, and the lock
    /// surfaces while it holds the lock.
    fn windows_of(&self, i: usize) -> Vec<Id> {
        let name = self.panels[i].name();
        let mut ids: Vec<Id> = self
            .by_id
            .iter()
            .filter(|(_, key)| key.panel == name)
            .map(|(id, _)| *id)
            .collect();
        if self.lock_owner == Some(i) {
            ids.extend(self.lock_windows.keys().copied());
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

/// The keyboard listeners ([`panel::Panel::keys`]) of the enabled panels that may hear the
/// keyboard now ([`hears_keys`]), each fed only the events of the windows that panel owns
/// (`windows[i]`, [`OwnWindows`]).
fn key_subscriptions(
    panels: &[Box<dyn Erased>],
    enabled: &[bool],
    ctx: &Ctx,
    lock: LockPhase,
    owner: Option<usize>,
    windows: &[KeyWindows],
) -> Vec<Subscription<Message>> {
    (0..panels.len())
        .filter(|&i| enabled[i] && hears_keys(lock, owner, i))
        .map(|i| {
            own_windows(panels[i].keys(ctx), &windows[i])
                .with(i)
                .map(|(i, m)| Message::Panel(i, m))
        })
        .collect()
}

/// `subscription` fed only the events of `windows`. iced hands every window's keys to every
/// keyboard listener, with the id of the window they arrived on; a panel must act only on
/// keys typed into its own surfaces, or a polkit password typed before its field has focus
/// lands in the Claude ask or the launcher, and an Enter in settings presses a card (R5 #1).
fn own_windows<T: 'static>(subscription: Subscription<T>, windows: &KeyWindows) -> Subscription<T> {
    Subscription::batch(
        iced::advanced::subscription::into_recipes(subscription)
            .into_iter()
            .map(|recipe| {
                iced::advanced::subscription::from_recipe(OwnWindows {
                    recipe,
                    windows: windows.clone(),
                })
            }),
    )
}

/// The windows one panel owns now (sorted), shared with its running keyboard listeners so that
/// a window opening or closing doesn't restart them.
#[derive(Debug, Clone, Default)]
struct KeyWindows(Arc<RwLock<Vec<Id>>>);

impl KeyWindows {
    fn set(&self, windows: Vec<Id>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = windows;
    }

    fn contains(&self, window: Id) -> bool {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .binary_search(&window)
            .is_ok()
    }
}

/// A recipe whose interaction events are only those of `windows`. Events that are not tied to
/// a window pass. The windows are left out of the hash: iced restarts a stream whose hash
/// changed and drops the keys on their way through it, such as the first ones of a password
/// typed while the lock's surfaces are still opening.
struct OwnWindows<T> {
    recipe: Box<dyn iced::advanced::subscription::Recipe<Output = T>>,
    windows: KeyWindows,
}

impl<T: 'static> iced::advanced::subscription::Recipe for OwnWindows<T> {
    type Output = T;

    fn hash(&self, state: &mut iced::advanced::subscription::Hasher) {
        use std::hash::Hash;
        std::any::TypeId::of::<OwnWindows<()>>().hash(state);
        self.recipe.hash(state);
    }

    fn stream(
        self: Box<Self>,
        input: iced::advanced::subscription::EventStream,
    ) -> futures::stream::BoxStream<'static, T> {
        use futures::StreamExt;
        use iced::advanced::subscription::Event;
        let windows = self.windows;
        let input = input
            .filter(move |event| {
                std::future::ready(match event {
                    Event::Interaction { window, .. } => windows.contains(*window),
                    _ => true,
                })
            })
            .boxed();
        self.recipe.stream(input)
    }
}

/// A panel's answer as the socket says it.
fn response(result: Result<Option<String>, String>) -> Response {
    match result {
        Ok(v) => Response::Ok(v),
        Err(e) => Response::Error(e),
    }
}

/// Whether panel `i` may hear the keyboard. iced gives every window's keys to every keyboard
/// listener, and a lock surface's keys are the unlock password and whatever else is typed at
/// the locked machine: from the lock request until the unlock, only the lock's owner hears
/// them. Its own surfaces take keys through their widgets anyway; this keeps an open Claude
/// ask from running its command on Ctrl+Enter, the polkit dialog from denying on Esc and the
/// launcher from deleting a clipboard entry on Delete (R4 #3, #5).
/// [`Ctx::locking`]: from this shell's lock request until its unlock, and while hecate says the
/// session is locked by anyone, another locker or a lock whose owner died (R4 #16).
fn locking_now(lock: LockPhase, compositor: &compositor::State) -> bool {
    lock != LockPhase::Idle || compositor.session_locked
}

/// Whether a service that must not run under the lock may start: hecate has said whether the
/// session is locked (so a shell restarted under the lock doesn't record one copy or mount one
/// stick first), or there is no hecate to ask.
pub fn services_may_start(compositor: &compositor::State) -> bool {
    compositor.lock_known || crate::ipc::compositor::socket().is_none()
}

fn hears_keys(lock: LockPhase, owner: Option<usize>, i: usize) -> bool {
    lock == LockPhase::Idle || owner == Some(i)
}

/// What the core itself takes from any window's events.
fn heard(event: iced::Event, _: iced::event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { .. }) => Some(Message::KeyActivity),
        iced::Event::Window(iced::window::Event::Focused | iced::window::Event::Unfocused) => {
            Some(Message::KeyboardMoved)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
