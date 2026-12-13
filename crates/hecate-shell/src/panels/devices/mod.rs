//! `devices`: the drives UI (plan part 5). A drive that is plugged in is mounted by the udisks
//! service; this panel tells you (a toast: "<label> mounted", Open, Eject), lists the removable
//! volumes (`hecate-shell msg devices toggle`) with eject, unlock and "busy: these programs
//! have it open", and asks for the passphrase of a LUKS drive.
//!
//! The panel holds the udisks service for the whole session (a service runs only while a
//! handle exists), once hecate has said whether the session is locked: a shell restarted under
//! the lock must not auto-mount before the pause reaches the service (X1 #3). Nothing of it is
//! drawn while the session is locked. The passphrase lives in a zeroing string, goes to the
//! service once and is never logged; "remember" hands it to the keyring there, never to a file.
//!
//! "Open" asks `xdg-open` for the mount point (Satchel once it is the file manager); nothing
//! opens by itself. "Never mount this one" (`m` in the list) writes the volume's UUID to
//! `mounts.never`.

mod model;
pub mod pad;
mod view;

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::iced;
use haiiro_iced::pad as kit;
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::{Element, Subscription, Task, event};
use zeroize::Zeroizing;

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::services::udisks::{Command, Holder, Passphrase, State, Udisks};
use crate::services::{Handle as Lease, gamepad, watch};
use haiiro_iced::tokens::{BAR_HEIGHT, TOAST_WIDTH};
use model::{Action, Actions, Said, Toast, Tone};

/// The passphrase field's widget id.
pub const FIELD: &str = "devices-passphrase";
/// A finished-and-fine toast leaves by itself after this long; a failed one stays.
const TOAST_FOR: Duration = Duration::from_secs(8);
/// Room around a toast for the pixelate margin.
const PAD: f32 = 12.;

#[derive(Debug, Clone)]
pub enum Message {
    State(Arc<State>),
    Key(Key, Modifiers, bool),
    Hover(usize),
    /// A row's button: the volume's object path and what to do.
    Act(String, Action),
    /// Toggle `mounts.never` for the volume with this UUID.
    Never(String),
    Free(String, Option<(u64, u64)>),
    // the toast
    ToastOpen,
    ToastEject,
    ToastShow,
    ToastDismiss,
    ToastClosed,
    Tick(Instant),
    // the unlock dialog
    Passphrase(String),
    Remember(bool),
    Submit,
    NotNow,
    Close,
    Closed,
    // pad mode
    Pad(kit::Input),
    PadTick(Instant),
    PadEvent(kit::Event),
    Gamepad(Arc<gamepad::State>),
}

/// The passphrase dialog for one locked drive.
pub struct Unlock {
    pub device: String,
    pub label: String,
    pub size: u64,
    pub typed: Zeroizing<String>,
    pub remember: bool,
    /// The service is working on it.
    pub waiting: bool,
    /// Why the last try failed.
    pub failed: Option<String>,
}

#[derive(Default)]
pub struct Devices {
    state: Arc<State>,
    /// The newest notice already looked at.
    seen: u64,
    toast: Option<Toast>,
    /// The toast being drawn: kept while it pixelates out.
    shown: Option<Toast>,
    queue: VecDeque<Toast>,
    toast_mapped: bool,
    toast_since: Option<Instant>,
    list_open: bool,
    /// The main surface: the list, or the passphrase dialog over it.
    mapped: bool,
    selected: usize,
    unlock: Option<Unlock>,
    /// Drives waiting for their turn at the dialog: (path, label).
    waiting_unlock: VecDeque<(String, String)>,
    free: HashMap<String, (u64, u64)>,
    /// Who keeps a volume busy, from the eject that failed.
    holders: HashMap<String, Vec<Holder>>,
    pub(crate) pad: kit::Pad,
}

impl Devices {
    fn rows(&self) -> Vec<&crate::services::udisks::Device> {
        model::listed(&self.state.devices)
    }

    fn selected_device(&self) -> Option<crate::services::udisks::Device> {
        self.rows().get(self.selected).map(|d| (*d).clone())
    }

    fn modal(&self) -> bool {
        self.unlock.is_some()
    }

    /// The surfaces it wants, without the pad bookkeeping [`Panel::surfaces`] adds.
    fn wanted(&self, ctx: &Ctx) -> Vec<Surface> {
        let mut out = vec![];

        if ctx.locking {
            return out;
        }
        if self.mapped {
            let keyboard = if self.list_open || self.modal() {
                KeyboardInteractivity::Exclusive
            } else {
                KeyboardInteractivity::None
            };
            let top = if self.modal() { BAR_HEIGHT as i32 } else { 0 };
            out.push(Surface::layer(
                "main",
                On::Focused,
                common::fullscreen(Layer::Overlay, keyboard, top),
            ));
        }
        if self.toast_mapped
            && !crate::panels::notify::fullscreen_on(
                &ctx.compositor,
                ctx.compositor.focused_output.as_deref(),
            )
        {
            let under = crate::panels::claude::sessions::TOASTS_HEIGHT
                .load(std::sync::atomic::Ordering::Relaxed) as i32;
            out.push(
                Surface::layer(
                    "toast",
                    On::Focused,
                    LayerSpec {
                        layer: Layer::Overlay,
                        anchor: Anchor::Top | Anchor::Right,
                        size: LayerSize::px(
                            (TOAST_WIDTH + 2. * PAD) as u32,
                            view::toast_height(self.shown.as_ref()),
                        ),
                        exclusive_zone: Some(0),
                        margin: Some(Margin {
                            top: BAR_HEIGHT as i32 + 32 + under - PAD as i32,
                            right: 24 - PAD as i32,
                            bottom: 0,
                            left: 0,
                        }),
                        ..Default::default()
                    },
                )
                .namespace("devicesToast"),
            );
        }
        out
    }

    fn show_list(&mut self) -> Task<Message> {
        self.list_open = true;
        self.mapped = true;
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
        self.pad.release_all();
        self.pad.set_focus(self.rows().first().map(|_| pad::row_id(0)));
        self.refresh_free()
    }

    fn close_list(&mut self) -> Task<Message> {
        self.list_open = false;
        Task::none()
    }

    fn hide_now(&mut self) {
        self.list_open = false;
        self.mapped = false;
        self.toast = None;
        self.shown = None;
        self.queue.clear();
        self.toast_mapped = false;
        self.unlock = None;
        self.waiting_unlock.clear();
    }

    /// Free space of the mounted volumes, read off the main loop.
    fn refresh_free(&self) -> Task<Message> {
        let tasks = self.state.mounted().filter_map(|d| {
            let (path, mount) = (d.path.clone(), d.mount_point()?.to_owned());
            Some(Task::perform(
                async move {
                    let m = mount.clone();
                    let free = crate::services::hub::runtime()
                        .spawn_blocking(move || model::free_space(&m))
                        .await
                        .ok()
                        .flatten();
                    (path, free)
                },
                |(p, f)| Message::Free(p, f),
            ))
        });
        Task::batch(tasks.collect::<Vec<_>>())
    }

    fn set_state(&mut self, state: Arc<State>) -> Task<Message> {
        self.state = state;
        let mut tasks = vec![];
        let fresh: Vec<_> = self
            .state
            .notices
            .iter()
            .filter(|n| n.id > self.seen)
            .cloned()
            .collect();
        for n in fresh {
            self.seen = self.seen.max(n.id);
            let free = match &n.kind {
                crate::services::udisks::NoticeKind::Mounted { mount_point, .. } => {
                    model::free_space(mount_point)
                }
                _ => None,
            };
            match model::say(&n, &self.state.devices, free) {
                Said::Toast(t) => {
                    if let Some(dev) = &t.device
                        && t.actions == Actions::ShowThem
                        && let crate::services::udisks::NoticeKind::EjectFailed { holders, .. } = &n.kind
                    {
                        self.holders.insert(dev.clone(), holders.clone());
                    }
                    self.queue.push_back(t);
                }
                Said::Unlock { device, label } => tasks.push(self.ask_unlock(device, label)),
                Said::UnlockFailed { device, reason } => {
                    if let Some(u) = self.unlock.as_mut().filter(|u| u.device == device) {
                        u.waiting = false;
                        u.failed = Some(reason);
                        u.typed = Zeroizing::new(String::new());
                        tasks.push(common::focus(FIELD));
                    }
                }
                Said::Nothing => {}
            }
        }
        // A volume that is no longer mounted has nothing keeping it busy.
        self.holders
            .retain(|path, _| self.state.device(path).is_some_and(|d| d.is_mounted()));
        // The dialog's drive was unlocked (its container is gone) or unplugged: it is done.
        if let Some(u) = &self.unlock
            && !self.state.device(&u.device).is_some_and(|d| d.locked)
        {
            tasks.push(self.next_unlock());
        }
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
        if self.toast.is_none() {
            self.next_toast();
        }
        if self.list_open {
            tasks.push(self.refresh_free());
        }
        Task::batch(tasks)
    }

    fn next_toast(&mut self) {
        self.toast = self.queue.pop_front();
        if self.toast.is_some() {
            self.shown = self.toast.clone();
            self.toast_mapped = true;
            self.toast_since = Some(Instant::now());
        }
    }

    fn drop_toast(&mut self) {
        self.toast = None;
        self.toast_since = None;
    }

    /// Open the passphrase dialog for `device`, or queue it behind the one being answered.
    fn ask_unlock(&mut self, device: String, label: String) -> Task<Message> {
        if self.unlock.as_ref().is_some_and(|u| u.device == device)
            || self.waiting_unlock.iter().any(|(d, _)| *d == device)
        {
            return Task::none();
        }
        if self.unlock.is_some() {
            self.waiting_unlock.push_back((device, label));
            return Task::none();
        }
        let size = self.state.device(&device).map_or(0, |d| d.size);
        self.unlock = Some(Unlock {
            device,
            label,
            size,
            typed: Zeroizing::new(String::new()),
            remember: true,
            waiting: false,
            failed: None,
        });
        self.mapped = true;
        common::focus(FIELD)
    }

    /// The dialog is answered or gone: the next waiting drive's, if any.
    fn next_unlock(&mut self) -> Task<Message> {
        self.unlock = None;
        let mut next = None;
        while let Some((device, label)) = self.waiting_unlock.pop_front() {
            if self.state.device(&device).is_some_and(|d| d.locked) {
                next = Some((device, label));
                break;
            }
        }
        match next {
            Some((device, label)) => self.ask_unlock(device, label),
            None => Task::none(),
        }
    }

    fn submit(&mut self) -> Task<Message> {
        let Some(u) = self.unlock.as_mut() else {
            return Task::none();
        };
        if u.waiting || u.typed.is_empty() {
            return Task::none();
        }
        u.waiting = true;
        u.failed = None;
        // The passphrase moves to the service; what is left here is an empty string.
        let passphrase = Passphrase::new(std::mem::take(&mut *u.typed));
        Lease::<Udisks>::get().send(Command::Unlock {
            device: u.device.clone(),
            passphrase,
            remember: u.remember,
        });
        Task::none()
    }

    fn act(&mut self, path: &str, action: Action) -> Task<Message> {
        let handle = Lease::<Udisks>::get();
        match action {
            Action::Open => {
                if let Some(mp) = self.state.device(path).and_then(|d| d.mount_point()) {
                    crate::panels::launcher::apps::open(mp);
                }
                return self.close_list();
            }
            Action::Mount => handle.send(Command::Mount(path.to_owned())),
            Action::Unmount => handle.send(Command::Unmount(path.to_owned())),
            Action::Eject => {
                self.holders.remove(path);
                handle.send(Command::Eject(path.to_owned()));
            }
            Action::Unlock => {
                let label = self
                    .state
                    .device(path)
                    .map_or_else(|| "this drive".to_owned(), |d| d.label.clone());
                return self.ask_unlock(path.to_owned(), label);
            }
        }
        Task::none()
    }

    fn never(&self, uuid: &str, ctx: &Ctx) {
        let on = !ctx
            .config
            .mounts
            .never
            .iter()
            .any(|u| u.eq_ignore_ascii_case(uuid));
        let list = model::never_with(&ctx.config.mounts.never, uuid, on);
        common::set_config("mounts.never", serde_json::json!(list));
    }

    fn step(&mut self, delta: i64) {
        let n = self.rows().len();
        if n > 0 {
            self.selected = (self.selected as i64 + delta).clamp(0, n as i64 - 1) as usize;
            self.pad.set_focus(Some(pad::row_id(self.selected)));
        }
    }

    fn key(&mut self, key: Key, mods: Modifiers, captured: bool, ctx: &Ctx) -> Task<Message> {
        if self.unlock.is_some() {
            return match key.as_ref() {
                Key::Named(Named::Escape) => Task::done(Message::NotNow),
                // The field missed its focus (its surface came up late): it takes the key that
                // slipped past it, and the focus.
                _ if !captured => match common::stray_text(&key, mods) {
                    Some(text) => {
                        if let Some(u) = self.unlock.as_mut().filter(|u| !u.waiting) {
                            let mut next = std::mem::take(&mut *u.typed);
                            next.push_str(&text);
                            u.typed = Zeroizing::new(next);
                        }
                        common::focus(FIELD)
                    }
                    None => Task::none(),
                },
                _ => Task::none(),
            };
        }
        if !self.list_open {
            return Task::none();
        }
        let current = self.selected_device();
        let path = current.as_ref().map(|d| d.path.clone());
        match key.as_ref() {
            Key::Named(Named::Escape) => self.close_list(),
            Key::Named(Named::ArrowDown) => {
                self.step(1);
                Task::none()
            }
            Key::Named(Named::ArrowUp) => {
                self.step(-1);
                Task::none()
            }
            Key::Named(Named::Enter) => match (current.as_ref().and_then(model::primary), path) {
                (Some(a), Some(p)) => self.act(&p, a),
                _ => Task::none(),
            },
            Key::Character("e") if !mods.control() => {
                match (current.as_ref().is_some_and(model::can_eject), path) {
                    (true, Some(p)) => self.act(&p, Action::Eject),
                    _ => Task::none(),
                }
            }
            Key::Character("u") if !mods.control() => {
                match (current.as_ref().is_some_and(|d| d.locked), path) {
                    (true, Some(p)) => self.act(&p, Action::Unlock),
                    _ => Task::none(),
                }
            }
            Key::Character("m") if !mods.control() => {
                if let Some(d) = current.filter(|d| !d.uuid.is_empty()) {
                    self.never(&d.uuid, ctx);
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn pad_cmds(&self, cmds: Vec<kit::Cmd>) -> Task<Message> {
        let current = self.selected_device();
        pp::handle(&self.pad, cmds, Message::PadEvent, move |cmd| match cmd {
            kit::Cmd::B => Some(Message::Close),
            kit::Cmd::X => current
                .as_ref()
                .filter(|d| model::can_eject(d))
                .map(|d| Message::Act(d.path.clone(), Action::Eject)),
            kit::Cmd::Y => current
                .as_ref()
                .filter(|d| d.locked)
                .map(|d| Message::Act(d.path.clone(), Action::Unlock)),
            _ => None,
        })
    }
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
            Some(Message::Key(key, modifiers, status == event::Status::Captured))
        }
        _ => None,
    }
}

impl Panel for Devices {
    type Message = Message;

    fn name(&self) -> &'static str {
        "devices"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        // pad bar's crumb (the core asks for surfaces after every message)
        pp::set_open("devices", kit::Icon::Quick, self.list_open && !ctx.locking);
        self.wanted(ctx)
    }

    fn view<'a>(&'a self, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        if surface.key == "toast" {
            return view::toast(self, ctx);
        }
        if self.unlock.is_some() || !pp::on(ctx) {
            return view::main(self, surface, ctx);
        }
        pad::view(self, ctx)
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        let task = match message {
            Message::State(s) => self.set_state(s),
            Message::Key(key, mods, captured) => self.key(key, mods, captured, ctx),
            Message::Hover(i) => {
                self.selected = i;
                Task::none()
            }
            Message::Act(path, action) => self.act(&path, action),
            Message::Never(uuid) => {
                self.never(&uuid, ctx);
                Task::none()
            }
            Message::Free(path, free) => {
                match free {
                    Some(f) => self.free.insert(path, f),
                    None => self.free.remove(&path),
                };
                Task::none()
            }
            Message::ToastOpen => {
                if let Some(mp) = self.toast.as_ref().and_then(|t| t.mount_point.clone()) {
                    crate::panels::launcher::apps::open(&mp);
                }
                self.drop_toast();
                Task::none()
            }
            Message::ToastEject => {
                if let Some(dev) = self.toast.as_ref().and_then(|t| t.device.clone()) {
                    self.holders.remove(&dev);
                    Lease::<Udisks>::get().send(Command::Eject(dev));
                }
                self.drop_toast();
                Task::none()
            }
            Message::ToastShow => {
                let dev = self.toast.as_ref().and_then(|t| t.device.clone());
                self.drop_toast();
                if let Some(i) = dev.and_then(|p| self.rows().iter().position(|d| d.path == p)) {
                    self.selected = i;
                }
                self.show_list()
            }
            Message::ToastDismiss => {
                self.drop_toast();
                Task::none()
            }
            Message::ToastClosed => {
                if self.toast.is_none() {
                    self.next_toast();
                    if self.toast.is_none() {
                        self.toast_mapped = false;
                        self.shown = None;
                    }
                }
                Task::none()
            }
            Message::Tick(now) => {
                if let (Some(t), Some(since)) = (&self.toast, self.toast_since)
                    && t.tone == Tone::Done
                    && now.duration_since(since) >= TOAST_FOR
                {
                    self.drop_toast();
                }
                Task::none()
            }
            Message::Passphrase(text) => {
                if let Some(u) = self.unlock.as_mut().filter(|u| !u.waiting) {
                    u.typed = Zeroizing::new(text);
                    u.failed = None;
                }
                Task::none()
            }
            Message::Remember(on) => {
                if let Some(u) = self.unlock.as_mut() {
                    u.remember = on;
                }
                Task::none()
            }
            Message::Submit => self.submit(),
            Message::NotNow => self.next_unlock(),
            Message::Close => self.close_list(),
            Message::Closed => {
                if !self.list_open && self.unlock.is_none() {
                    self.mapped = false;
                }
                Task::none()
            }
            Message::Pad(input) => {
                if !self.list_open || self.modal() || ctx.locking {
                    return Task::none();
                }
                let cmds = self.pad.input(input, Instant::now());
                self.pad_cmds(cmds)
            }
            Message::PadTick(now) => {
                let cmds = self.pad.tick(now);
                self.pad_cmds(cmds)
            }
            Message::PadEvent(e) => {
                self.pad.apply(e, Instant::now());
                if let Some(i) = self.pad.focused().and_then(pad::row_index) {
                    self.selected = i;
                }
                Task::none()
            }
            Message::Gamepad(_) => {
                if !(self.list_open && pp::on(ctx)) {
                    self.pad.release_all();
                }
                Task::none()
            }
        };
        // the pad drives nothing behind the passphrase dialog (N18 #2)
        gamepad::block("devices", self.modal());
        task
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(false) => {
                self.hide_now();
                self.state = Arc::default();
                self.seen = 0;
                gamepad::block("devices", false);
            }
            // The lock comes up: nothing of the drives (a half-typed passphrase least of all)
            // stays on screen or in memory.
            _ if ctx.locking && (self.unlock.is_some() || self.list_open || self.toast.is_some()) => {
                self.hide_now();
                gamepad::block("devices", false);
            }
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![
            pp::watch(ctx).map(Message::Gamepad),
            pp::input(ctx, self.list_open && !self.modal()).map(Message::Pad),
        ];
        if crate::core::services_may_start(&ctx.compositor) {
            subs.push(watch::<Udisks>(ctx).map(Message::State));
        }
        if self.toast.is_some() {
            subs.push(iced::time::every(Duration::from_millis(500)).map(Message::Tick));
        }
        if self.list_open {
            subs.push(self.pad.subscription().map(Message::PadTick));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.list_open || self.modal() {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["devices"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        if ctx.locking {
            return Answer::Done(Err("the session is locked".into()), Task::none());
        }
        let task = match call.function() {
            "toggle" if self.list_open => self.close_list(),
            "toggle" | "open" => self.show_list(),
            "close" => self.close_list(),
            _ => return Answer::Pass,
        };
        Answer::ok(task)
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["devicesToggle"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        if !pressed || ctx.locking || name != "devicesToggle" {
            return Task::none();
        }
        if self.list_open {
            self.close_list()
        } else {
            self.show_list()
        }
    }
}

#[cfg(test)]
mod tests;
