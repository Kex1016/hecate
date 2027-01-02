//! `session`: the session menu (`./session.sh` in a pine window over the heavy veil), the QML
//! shell's `SessionScreen` + `BootWindowsDialog`. Choose with the arrow keys and Enter, or the
//! key beside the row; Esc or a click outside cancels. Log out, reboot, shut down and firmware
//! settings ask first while a package manager or a download runs, or while an app keeps the
//! session through the portal's `Inhibit` ([`blockers`]); sleep and hibernate ask first while
//! an app asks the machine to stay awake. Sleeping goes through the lock's
//! [`sleep::suspend`](crate::panels::lock::sleep::suspend), which locks first.

use haiiro_iced::held;
use haiiro_iced::iced;
use haiiro_iced::text::seg;
use haiiro_iced::tokens::{LINE, Role};
use haiiro_iced::{Frame, Ink, InkButton, ListRow, Pixelate, PromptLine, TextInput, hint, hr, keycap};
use iced::keyboard::{self, Key, key::Named, key::Physical};
use iced::widget::{Column, Space, column, container, mouse_area, row, stack};
use iced::{Alignment, Element, Length, Subscription, Task, event};

use crate::core::arm::Arm;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::launcher::apps;
use crate::panels::lock::sleep;
use crate::panels::pad as pp;
use haiiro_iced::pad as kit;
use std::time::Instant;

pub mod blockers;
mod me;
pub mod pad;

use blockers::Blocker;

pub const PASSWORD: &str = "session-boot-password";
/// The scrolling words of the warning, and of the boot dialog.
pub(crate) const MIDDLE: &str = "session-middle";
const BOOT_MIDDLE: &str = "session-boot-middle";
pub(crate) const HUM: &str = "The computer hums. It seems to be giving you a choice.";

/// One choice of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Lock,
    Sleep,
    Logout,
    Hibernate,
    Reboot,
    Shutdown,
    Windows,
    Firmware,
}

pub struct Item {
    pub choice: Choice,
    pub text: &'static str,
    pub key: &'static str,
    pub ink: Ink,
    /// Asks first while something that would be interrupted runs.
    pub warn: bool,
    /// A rule above it.
    pub rule: bool,
}

const fn item(
    choice: Choice,
    text: &'static str,
    key: &'static str,
    ink: Ink,
    warn: bool,
    rule: bool,
) -> Item {
    Item {
        choice,
        text,
        key,
        ink,
        warn,
        rule,
    }
}

pub const ITEMS: &[Item] = &[
    item(Choice::Lock, "lock", "l", Ink::Text, false, false),
    item(Choice::Sleep, "sleep", "s", Ink::Text, false, false),
    item(Choice::Logout, "log out", "o", Ink::Text, true, false),
    item(Choice::Hibernate, "hibernate", "h", Ink::Text, false, false),
    item(Choice::Reboot, "reboot", "r", Ink::Gold, true, true),
    item(Choice::Shutdown, "shut down", "p", Ink::Love, true, false),
    item(Choice::Windows, "boot windows", "w", Ink::Iris, false, false),
    item(
        Choice::Firmware,
        "firmware settings",
        "f",
        Ink::Muted,
        true,
        false,
    ),
];

#[derive(Debug, Clone)]
pub enum Message {
    /// A key, which physical key it was, whether it repeats, whether a widget took it already.
    Key(Key, Physical, bool, bool),
    KeyUp(Physical),
    Hover(usize),
    Choose(usize),
    Confirm,
    Refuse,
    Close,
    Closed,
    Warnings(bool, bool),
    /// Crossroads' inhibitions at open (`None`: Crossroads isn't running).
    Blockers(Option<Vec<Blocker>>),
    /// `Warnings` and `Blockers` had their time, for the opening with this number.
    Waited(u64),
    /// What `QueryEnd` said for a choice that ends the session (`None`: no answer).
    Queried(Choice, Option<Vec<Blocker>>),
    /// The boot-to-Windows dialog.
    Password(haiiro_iced::Typed),
    BootSubmit,
    BootCancel,
    BootDone(Result<(), String>),
    BootClosed,
    /// Pad mode (plan part 5).
    Pad(kit::Input),
    PadTick(Instant),
    PadEvent(kit::Event),
    Gamepad(std::sync::Arc<crate::services::gamepad::State>),
    /// The end of the warning came on screen, or left it.
    Seen(bool),
    /// The warning is on screen.
    Drawn,
    /// The same for the boot dialog.
    BootSeen(bool),
    /// The hidden copy of the warning says nothing.
    Spacer,
    /// Whose session it is.
    Me(me::Me),
}

#[derive(Debug, Default, Clone)]
pub struct Boot {
    pub open: bool,
    pub password: haiiro_iced::Typed,
    pub busy: bool,
    pub error: String,
    /// The end of the dialog's words is on screen; until it is, Enter doesn't reboot.
    pub seen: bool,
}

#[derive(Default)]
pub struct Session {
    pub open: bool,
    mapped: bool,
    pub current: usize,
    /// The choice waiting for a yes or no; `last_pending` keeps its words while the warning
    /// pixelates out.
    pub pending: Option<Choice>,
    last_pending: Option<Choice>,
    pub package_manager: bool,
    pub download: bool,
    /// What is still being read since the menu opened: `Warnings`, `Blockers`.
    reading: (bool, bool),
    /// It wasn't read in time, so nobody knows what runs.
    unread: bool,
    /// Crossroads gave no answer to the last `QueryEnd`, so nobody knows about the apps.
    unheard: bool,
    /// The row chosen while it is read: decided once it is.
    waiting: Option<usize>,
    /// Counts the openings.
    opened: u64,
    /// Apps keeping the session (Crossroads), and whether Crossroads runs.
    pub blockers: Vec<Blocker>,
    pub crossroads: bool,
    /// A `QueryEnd` is out for this choice.
    pub querying: Option<Choice>,
    /// Crossroads told the apps the session is ending: `EndSession` or `CancelEnd` is owed.
    queried: bool,
    /// The keys and buttons that say yes: not at once after the question, and not a held Enter.
    arm: Arm,
    /// The end of the warning is on screen; until it is, nothing says yes to it.
    pub seen: bool,
    /// Counts the warnings and boot dialogs, so each one is looked at afresh.
    pub(crate) asked: u64,
    pub boot: Boot,
    boot_mapped: bool,
    pub pad: kit::Pad,
    /// Kept from the last time the menu was open, until it is read again.
    pub(crate) me: me::Me,
}

impl Session {
    fn set_open(&mut self, open: bool) -> Task<Message> {
        if open == self.open {
            return Task::none();
        }
        self.open = open;
        if !open {
            self.pending = None;
            self.querying = None;
            self.waiting = None;
            self.cancel_end();
            return Task::none();
        }
        self.mapped = true;
        self.current = 0;
        self.pending = None;
        self.arm = Arm::default();
        self.boot = Boot::default();
        self.package_manager = false;
        self.download = false;
        self.blockers.clear();
        self.crossroads = false;
        self.querying = None;
        self.reading = (true, true);
        self.unread = false;
        self.unheard = false;
        self.waiting = None;
        self.opened += 1;
        let opened = self.opened;
        self.pad.release_all();
        // the surface has no widget tree yet for a focus operation: start on the top row
        self.pad.set_focus(Some(pad::id(pad::ROWS[0])));
        Task::batch([
            Task::perform(warnings(), |(p, d)| Message::Warnings(p, d)),
            Task::perform(blockers::inhibitors(), Message::Blockers),
            Task::perform(me::read(), Message::Me),
            Task::perform(common::sleep(READING), move |()| Message::Waited(opened)),
        ])
    }

    /// Something was read: once all is, the choice that waited for it is decided.
    fn read(&mut self, ctx: &Ctx) -> Task<Message> {
        if self.reading != (false, false) {
            return Task::none();
        }
        match self.waiting.take() {
            Some(index) if self.open => self.choose(index, ctx),
            _ => Task::none(),
        }
    }

    /// Back out of a `QueryEnd`.
    fn cancel_end(&mut self) {
        if std::mem::take(&mut self.queried) {
            blockers::cancel_end();
        }
    }

    /// The apps keeping `choice` from happening: the session's for the ends, the machine's
    /// for sleeping.
    pub fn blocking(&self, choice: Choice) -> Vec<&Blocker> {
        let flag = if ends(choice) {
            blockers::LOGOUT
        } else if sleeps(choice) {
            blockers::SUSPEND
        } else {
            return vec![];
        };
        self.blockers.iter().filter(|b| b.flags & flag != 0).collect()
    }

    /// Whether `choice` asks first.
    fn asks(&self, choice: Choice) -> bool {
        let warned = ITEMS.iter().any(|i| i.choice == choice && i.warn) && self.warned();
        warned || (ends(choice) && self.unheard) || !self.blocking(choice).is_empty()
    }

    /// Ask first, or do it.
    fn decide(&mut self, choice: Choice, ctx: &Ctx) -> Task<Message> {
        if self.asks(choice) {
            self.pending = Some(choice);
            self.last_pending = Some(choice);
            self.seen = false;
            self.asked += 1;
            self.arm.start();
            return kit::focus_first(Message::PadEvent);
        }
        self.go(choice, ctx)
    }

    fn go(&mut self, choice: Choice, ctx: &Ctx) -> Task<Message> {
        if std::mem::take(&mut self.queried) {
            blockers::end_session();
        }
        run(choice, ctx);
        self.set_open(false)
    }

    /// The pad's commands: B cancels (the warning first, then the menu; the boot dialog leaves
    /// its field); the kit does the rest.
    fn pad_cmds(&self, cmds: Vec<kit::Cmd>) -> Task<Message> {
        let (boot, pending) = (self.boot.open, self.pending.is_some());
        pp::handle(&self.pad, cmds, Message::PadEvent, move |cmd| match cmd {
            kit::Cmd::B if boot => Some(Message::BootCancel),
            kit::Cmd::B if pending => Some(Message::Refuse),
            kit::Cmd::B => Some(Message::Close),
            _ => None,
        })
    }

    /// Part 9: whether the boot dialog's password field has the keyboard.
    pub fn typing(&self) -> bool {
        self.open && self.boot.open
    }

    fn warned(&self) -> bool {
        self.package_manager || self.download || self.unread
    }

    fn choose(&mut self, index: usize, ctx: &Ctx) -> Task<Message> {
        let Some(it) = ITEMS.get(index) else {
            return Task::none();
        };
        self.current = index;
        if it.choice == Choice::Windows {
            self.boot = Boot {
                open: true,
                ..Boot::default()
            };
            self.asked += 1;
            self.boot_mapped = true;
            return common::focus(PASSWORD);
        }
        if self.querying.is_some() || self.pending.is_some() || self.waiting.is_some() {
            return Task::none();
        }
        let choice = it.choice;
        if (ends(choice) || sleeps(choice)) && self.reading != (false, false) {
            // what would be interrupted isn't known yet
            self.waiting = Some(index);
            return Task::none();
        }
        if ends(choice) && self.crossroads {
            // Let the apps have their say first (up to 5 s).
            self.querying = Some(choice);
            return Task::perform(blockers::ask_end(blockers::LOGOUT), move |b| {
                Message::Queried(choice, b)
            });
        }
        self.decide(choice, ctx)
    }

    fn confirm(&mut self, ctx: &Ctx) -> Task<Message> {
        // what wasn't shown is not said yes to: the warning scrolls on instead
        if self.pending.is_some() && !self.seen {
            return common::more(MIDDLE);
        }
        if let Some(choice) = self.pending.take() {
            return self.go(choice, ctx);
        }
        Task::none()
    }

    fn refuse(&mut self) {
        self.pending = None;
        self.cancel_end();
    }

    fn key(
        &mut self,
        key: Key,
        physical: &Physical,
        repeat: bool,
        captured: bool,
        ctx: &Ctx,
    ) -> Task<Message> {
        let answers = self.arm.press(physical, repeat);
        if !self.open {
            return Task::none();
        }
        if self.boot.open {
            // the password field has the keys; Esc cancels
            if matches!(key, Key::Named(Named::Escape)) {
                return self.update(Message::BootCancel, ctx);
            }
            return Task::none();
        }
        if captured {
            return Task::none();
        }
        if self.pending.is_some() {
            return match key.as_ref() {
                Key::Character("y") | Key::Named(Named::Enter) if answers => self.confirm(ctx),
                Key::Character("n") | Key::Named(Named::Escape) => {
                    self.refuse();
                    Task::none()
                }
                _ => Task::none(),
            };
        }
        let n = ITEMS.len();
        // told to the kit as well: windows opens a password field, and a held `w` would type there
        let choose = |s: &mut Self, i| match held::fresh(physical, repeat) {
            true => s.choose(i, ctx),
            false => Task::none(),
        };
        match key.as_ref() {
            Key::Named(Named::Escape) => self.set_open(false),
            Key::Named(Named::ArrowDown) | Key::Character("j") => {
                self.current = (self.current + 1) % n;
                Task::none()
            }
            Key::Named(Named::ArrowUp) | Key::Character("k") => {
                self.current = (self.current + n - 1) % n;
                Task::none()
            }
            Key::Named(Named::Tab) => {
                self.current = (self.current + 1) % n;
                Task::none()
            }
            Key::Named(Named::Enter) => choose(self, self.current),
            Key::Character(c) => match ITEMS.iter().position(|i| i.key == c.to_lowercase()) {
                Some(hit) => choose(self, hit),
                None => Task::none(),
            },
            _ => Task::none(),
        }
    }
}

/// How long a choice waits for what runs to be read.
const READING: std::time::Duration = std::time::Duration::from_secs(5);

/// `SessionWarnings.qml`: is a package manager or a download running?
async fn warnings() -> (bool, bool) {
    let ok = |script: &str| crate::panels::quick::support::ok(script.to_owned());
    let p = ok("pidof yay paru dnf zypper apt apx xbps snap apk yum epsi pikman nix nixos-rebuild || ls /var/lib/pacman/db.lck").await;
    let d = ok("pidof curl wget aria2c yt-dlp || ls ~/Downloads | grep -E '\\.crdownload$|\\.part$'").await;
    (p, d)
}

/// The choices that end the session.
pub fn ends(choice: Choice) -> bool {
    matches!(
        choice,
        Choice::Logout | Choice::Reboot | Choice::Shutdown | Choice::Firmware
    )
}

pub fn sleeps(choice: Choice) -> bool {
    matches!(choice, Choice::Sleep | Choice::Hibernate)
}

/// `Session.qml`'s functions.
pub fn run(choice: Choice, ctx: &Ctx) {
    let windows: Vec<u64> = ctx.compositor.windows.iter().map(|w| w.id).collect();
    match choice {
        Choice::Lock => apps::spawn(&[
            "hecate-shell".into(),
            "msg".into(),
            "lock".into(),
            "activate".into(),
        ]),
        Choice::Sleep => sleep::suspend(sleep::Verb::Suspend, sleep::lock_before_sleep(&ctx.config)),
        Choice::Hibernate => sleep::suspend(sleep::Verb::Hibernate, sleep::lock_before_sleep(&ctx.config)),
        Choice::Logout => close_all_then(windows, None),
        Choice::Shutdown => close_all_then(windows, Some("systemctl poweroff || loginctl poweroff")),
        Choice::Reboot => close_all_then(windows, Some("reboot || loginctl reboot")),
        Choice::Firmware => close_all_then(
            windows,
            Some("systemctl reboot --firmware-setup || loginctl reboot --firmware-setup"),
        ),
        Choice::Windows => {}
    }
}

/// Asks every window to close (`closeAllWindows`), then runs `then`, or ends the hecate
/// session when it is `None`.
fn close_all_then(windows: Vec<u64>, then: Option<&'static str>) {
    crate::services::hub::runtime().spawn(async move {
        use crate::ipc::compositor;
        for id in windows {
            let _ = compositor::request(hecate_ipc::Request::Action {
                action: serde_json::json!("close"),
                target: Some(hecate_ipc::Selector::Id(id)),
            })
            .await;
        }
        match then {
            Some(cmd) => apps::sh(cmd),
            None => {
                if compositor::action(serde_json::json!("exit")).await.is_err() {
                    apps::spawn(&["hecate".into(), "msg".into(), "exit".into()]);
                }
            }
        }
    });
}

/// It sets one variable and restarts.
const BOOT_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The boot-to-Windows script as root: `sudo -S -k`, the password on stdin, the user's PATH.
async fn boot_windows(script: String, password: haiiro_iced::Typed) -> Result<(), String> {
    let fut = async move {
        use tokio::io::AsyncWriteExt;
        let path = std::env::var("PATH").unwrap_or_default();
        let mut child = tokio::process::Command::new("sudo")
            .args(["-S", "-k", "-p", "", "env", &format!("PATH={path}"), &script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(password.as_bytes()).await;
            let _ = stdin.write_all(b"\n").await;
        }
        let ended = tokio::time::timeout(BOOT_LIMIT, child.wait_with_output()).await;
        let out = ended
            .map_err(|_| "It takes too long; it may still restart.".to_owned())?
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(());
        }
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout)
        );
        Err(boot_error(&text, &script, out.status.code()))
    };
    crate::services::hub::runtime()
        .spawn(fut)
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
}

/// What the dialog says when the script failed.
pub fn boot_error(out: &str, script: &str, code: Option<i32>) -> String {
    let lower = out.to_lowercase();
    if ["incorrect password", "try again", "no password was provided"]
        .iter()
        .any(|w| lower.contains(w))
    {
        return "Wrong password.".into();
    }
    if lower.contains("command not found") || lower.contains("no such file") {
        return format!("{script} doesn't exist.");
    }
    out.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_owned())
        .unwrap_or_else(|| format!("Failed (exit code {}).", code.unwrap_or(-1)))
}

fn expand_home(path: &str) -> String {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", std::env::var("HOME").unwrap_or_default())
        }
        _ => path.to_owned(),
    }
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            repeat,
            ..
        }) => Some(Message::Key(
            key,
            physical_key,
            repeat,
            status == event::Status::Captured,
        )),
        iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyUp(physical_key))
        }
        _ => None,
    }
}

impl Panel for Session {
    type Message = Message;

    fn name(&self) -> &'static str {
        "session"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        // pad mode bookkeeping (the core asks for surfaces after every message): the pad
        // bar's crumb, and part 9's text field that keeps gamepad mode on
        pp::set_open("session", kit::Icon::Power, self.open);
        pp::set_typing("session", self.typing() && pp::on(ctx));
        if !self.mapped {
            return vec![];
        }
        let keyboard = if self.open {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        };
        vec![Surface::layer(
            "main",
            On::Focused,
            common::fullscreen(Layer::Overlay, keyboard, pp::bar_height(ctx) as i32),
        )]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        view(self, ctx)
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Key(key, physical, repeat, captured) => self.key(key, &physical, repeat, captured, ctx),
            Message::KeyUp(physical) => {
                self.arm.release(&physical);
                held::released(&physical);
                Task::none()
            }
            Message::Hover(i) => {
                self.current = i;
                Task::none()
            }
            Message::Choose(i) => self.choose(i, ctx),
            Message::Confirm if !self.arm.may_click() => Task::none(),
            Message::Confirm => self.confirm(ctx),
            Message::Refuse => {
                self.refuse();
                Task::none()
            }
            Message::Close => self.set_open(false),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                    self.boot_mapped = false;
                }
                Task::none()
            }
            Message::Warnings(p, d) => {
                self.package_manager = p;
                self.download = d;
                self.reading.0 = false;
                self.read(ctx)
            }
            Message::Blockers(b) => {
                self.crossroads = b.is_some();
                self.blockers = b.unwrap_or_default();
                self.reading.1 = false;
                self.read(ctx)
            }
            Message::Waited(opened) => {
                if opened != self.opened || self.reading == (false, false) {
                    return Task::none();
                }
                // ask, rather than end what nobody could look at
                self.reading = (false, false);
                self.unread = true;
                self.read(ctx)
            }
            Message::Queried(choice, b) => {
                if self.querying != Some(choice) || !self.open {
                    // Cancelled while Crossroads asked around.
                    blockers::cancel_end();
                    return Task::none();
                }
                self.querying = None;
                self.queried = true;
                // QueryEnd's answer is the current word on the session; keep the sleep ones.
                // Without one, what was known at the opening still counts.
                self.unheard = b.is_none();
                if let Some(b) = b {
                    self.blockers.retain(|x| x.flags & blockers::LOGOUT == 0);
                    self.blockers.extend(b);
                }
                self.decide(choice, ctx)
            }
            Message::Password(p) => {
                self.boot.password = p;
                Task::none()
            }
            Message::Seen(seen) => {
                self.seen = seen;
                Task::none()
            }
            Message::BootSeen(seen) => {
                self.boot.seen = seen;
                Task::none()
            }
            Message::Spacer => Task::none(),
            Message::Me(me) => {
                self.me = me;
                Task::none()
            }
            Message::Drawn => {
                self.arm.drawn();
                Task::none()
            }
            Message::BootSubmit => {
                if self.boot.busy || self.boot.password.is_empty() {
                    return Task::none();
                }
                if !self.boot.seen {
                    return common::more(BOOT_MIDDLE);
                }
                self.boot.error.clear();
                self.boot.busy = true;
                let password = std::mem::take(&mut self.boot.password);
                let script = expand_home(&ctx.config.apps.boot_windows);
                Task::perform(boot_windows(script, password), Message::BootDone)
            }
            Message::BootDone(result) => {
                self.boot.busy = false;
                match result {
                    // rebooting
                    Ok(()) => Task::none(),
                    Err(e) => {
                        self.boot.error = e.replace(
                            &expand_home(&ctx.config.apps.boot_windows),
                            &ctx.config.apps.boot_windows,
                        );
                        common::focus(PASSWORD)
                    }
                }
            }
            Message::BootCancel => {
                if !self.boot.busy {
                    self.boot.open = false;
                    self.boot.password.clear();
                }
                Task::none()
            }
            Message::BootClosed => {
                if !self.boot.open {
                    self.boot_mapped = false;
                }
                Task::none()
            }
            Message::Pad(input) => {
                if !self.open {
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
                Task::none()
            }
            Message::Gamepad(_) => {
                // the mode may have flipped: the layout switches in place, with a focus
                if self.open && pp::on(ctx) {
                    kit::ensure_focus(&self.pad, Message::PadEvent)
                } else {
                    self.pad.release_all();
                    Task::none()
                }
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
        let gamepad = Subscription::batch([
            pp::watch(ctx).map(Message::Gamepad),
            pp::input(ctx, self.open).map(Message::Pad),
        ]);
        if self.open {
            Subscription::batch([gamepad, self.pad.subscription().map(Message::PadTick)])
        } else {
            gamepad
        }
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["session"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        let open = match call.function() {
            "toggle" => !self.open,
            "open" => true,
            "close" => false,
            _ => return Answer::Pass,
        };
        Answer::ok(self.set_open(open))
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["sessionToggle", "sessionOpen", "sessionClose"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, _: &Ctx) -> Task<Message> {
        if !pressed {
            return Task::none();
        }
        match name {
            "sessionToggle" => self.set_open(!self.open),
            "sessionOpen" => self.set_open(true),
            "sessionClose" => self.set_open(false),
            _ => Task::none(),
        }
    }
}

/// The height the menu and a one-line warning under it need, what each further line of the
/// warning adds, and the menu alone with who you are and its words.
const ROOM: f32 = 790.;
const MORE: f32 = 80.;
const WORDS: f32 = 500.;

/// What a screen with `room` units under the bar takes away: whether the warning of `lines`
/// lines takes the menu's place (at any text size), and whether the menu goes without who you
/// are and its words (larger text).
fn fit(room: f32, scale: f32, lines: usize) -> (bool, bool) {
    let need = ROOM + MORE * lines.saturating_sub(1) as f32;
    (room < need, scale > 1. && room < WORDS)
}

/// The focused screen in the panel's units.
pub(crate) fn screen(ctx: &Ctx) -> (f32, f32) {
    use haiiro_iced::access::px;
    ctx.compositor
        .focused_output
        .as_ref()
        .and_then(|o| ctx.compositor.outputs.get(o))
        .and_then(|o| o.logical.as_ref())
        .map_or((1920., 1080.), |g| (px(g.width as f32), px(g.height as f32)))
}

fn menu<'a>(s: &'a Session, ctx: &'a Ctx, short: bool) -> Element<'a, Message> {
    let mut rows = Column::new().width(Length::Fill);
    for (i, it) in ITEMS.iter().enumerate() {
        if it.rule {
            rows = rows.push(hr());
        }
        let r = ListRow::new(it.text)
            .label_ink(it.ink)
            .selected(s.current == i)
            .tab_stop(false)
            .push(keycap(it.key))
            .on_press(Message::Choose(i));
        rows = rows.push(mouse_area(Element::from(r)).on_enter(Message::Hover(i)));
    }
    let mut frame = Frame::new().label("hecate: ~/session").width(560.).gap(10.);
    if !short {
        let words = haiiro_iced::body(HUM).ink(Ink::Rose).wrap().width(Length::Fill);
        frame = frame
            .push(haiiro_iced::rich(
                PromptLine::shell("~", "./session.sh").segments(),
            ))
            .push(Space::new().height(LINE))
            .push(s.me.beside(ctx, Role::Body, words))
            .push(Space::new().height(LINE));
    }
    frame
        .push(rows)
        .foot(hint("↑↓", "move"))
        .foot(hint("enter", "do it"))
        .foot(hint("esc", "or click outside: cancel"))
        .into()
}

/// Why the pending choice asks first, one line each.
pub(super) fn why(s: &Session) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    if let Some(choice) = s.last_pending {
        let warned = ITEMS.iter().any(|i| i.choice == choice && i.warn);
        if warned && s.package_manager {
            lines.push("Your package manager is running.".into());
        } else if warned && s.download {
            lines.push("There might be a download in progress. Check your Downloads folder.".into());
        } else if warned && s.unread {
            lines.push("Couldn't tell whether something is still running.".into());
        }
        let sleep = sleeps(choice);
        lines.extend(s.blocking(choice).iter().map(|b| b.words(sleep)));
        if ends(choice) && s.unheard {
            lines.push(blockers::UNHEARD.into());
        }
    }
    lines
}

fn warning<'a>(s: &Session, seen: bool, on_seen: fn(bool) -> Message) -> Element<'a, Message> {
    let what = s
        .last_pending
        .and_then(|c| ITEMS.iter().find(|i| i.choice == c))
        .map_or("", |i| i.text);
    let mut body = Column::new().spacing(8.).width(Length::Fill);
    for line in why(s) {
        body = body.push(haiiro_iced::body(line).wrap().width(Length::Fill));
    }
    let body = body.push(haiiro_iced::body(format!("{what} anyway?")).ink(Ink::Muted));
    let answers = row![
        InkButton::new("yes").gold().on_press(Message::Confirm),
        InkButton::new("no").love().on_press(Message::Refuse),
    ]
    .spacing(8.);
    Frame::new()
        .label("wait")
        .gold()
        .width(560.)
        .padding(0.)
        .push(common::asking(
            body,
            answers,
            Vec::new(),
            MIDDLE,
            s.asked,
            seen,
            on_seen,
        ))
        .into()
}

/// The warning that is really asking (not the hidden copy that keeps the menu centred).
fn asked<'a>(s: &Session) -> Element<'a, Message> {
    common::drawn(warning(s, s.seen, Message::Seen), s.asked, Message::Drawn)
}

fn boot_dialog<'a>(s: &'a Session) -> Element<'a, Message> {
    let b = &s.boot;
    let user = common::user();
    let ready = !b.busy && !b.password.is_empty();
    let mut body = column![
        haiiro_iced::body(if b.busy {
            "The other drive hums. Hold on."
        } else {
            "You reach for the other drive. It asks who you are."
        })
        .ink(Ink::Rose)
        .wrap()
        .width(Length::Fill),
        haiiro_iced::rich([
            seg("Next boot goes to ", Ink::Text),
            seg("Windows Boot Manager", Ink::Iris),
            seg(", once.", Ink::Text),
        ]),
    ]
    .spacing(12.);
    if !b.error.is_empty() {
        body = body.push(
            haiiro_iced::body(b.error.clone())
                .ink(Ink::Love)
                .wrap()
                .width(Length::Fill),
        );
    }
    let answers = column![
        row![
            haiiro_iced::rich([
                seg("[sudo]", Ink::Gold),
                seg(" password for ", Ink::Text),
                seg(format!("{user}:"), Ink::Pine),
                seg(" ", Ink::Text),
            ]),
            TextInput::new(&b.password)
                .id(PASSWORD)
                .secret()
                .disabled(b.busy)
                .on_input(|text| Message::Password(text.into()))
                .on_submit(Message::BootSubmit),
        ]
        .align_y(Alignment::Center),
        row![
            InkButton::new("reboot into windows")
                .ink(Ink::Iris)
                .disabled(!ready)
                .on_press(Message::BootSubmit),
            InkButton::new("cancel")
                .muted()
                .disabled(b.busy)
                .on_press(Message::BootCancel),
        ]
        .spacing(8.),
    ]
    .spacing(12.);
    let does = if b.busy { "working" } else { "reboot into windows" };
    Frame::new()
        .label("sudo: boot-windows")
        .width(540.)
        .padding(0.)
        .push(common::asking(
            body,
            answers,
            vec![("enter".into(), does.into()), ("esc".into(), "cancel".into())],
            BOOT_MIDDLE,
            s.asked,
            b.seen,
            Message::BootSeen,
        ))
        .into()
}

fn view<'a>(s: &'a Session, ctx: &'a Ctx) -> Element<'a, Message> {
    if pp::on(ctx) {
        return pad_view(s, ctx);
    }
    let reduced = common::reduced_motion(ctx);
    let scale = haiiro_iced::access::scale();
    let (tight, short) = fit(screen(ctx).1 - pp::bar_height(ctx), scale, why(s).len());
    let stack_: Element<'a, Message> = if tight && s.pending.is_some() {
        // no room for both: the warning takes the menu's place, its answers kept on screen
        Pixelate::new(asked(s), s.open)
            .reduced_motion(reduced)
            .on_closed(Message::Closed)
            .into()
    } else if tight {
        haiiro_iced::scroll(
            Pixelate::new(menu(s, ctx, short), s.open)
                .reduced_motion(reduced)
                .on_closed(Message::Closed),
        )
        .height(Length::Shrink)
        .into()
    } else {
        // A hidden copy of the warning above the menu keeps the menu centred whether or not
        // the warning shows under it.
        let spacer = Pixelate::new(warning(s, true, |_| Message::Spacer), false).initial(false);
        column![
            spacer,
            Space::new().height(30.),
            Pixelate::new(menu(s, ctx, false), s.open)
                .reduced_motion(reduced)
                .on_closed(Message::Closed),
            Space::new().height(30.),
            Pixelate::new(asked(s), s.pending.is_some())
                .index(1)
                .reduced_motion(reduced),
        ]
        .align_x(Alignment::Center)
        .into()
    };
    let mut layers: Vec<Element<'a, Message>> = vec![
        common::veil(true, s.open.then_some(Message::Close)),
        container(stack_).center(Length::Fill).into(),
    ];
    if s.boot_mapped {
        layers.push(common::veil(false, s.boot.open.then_some(Message::BootCancel)));
        layers.push(
            container(
                Pixelate::new(boot_dialog(s), s.boot.open)
                    .reduced_motion(reduced)
                    .on_closed(Message::BootClosed),
            )
            .center(Length::Fill)
            .into(),
        );
    }
    stack(layers).into()
}

/// The pad layout: the menu (with its warning) in one pad frame; the boot dialog stays the
/// keyboard one.
fn pad_view<'a>(s: &'a Session, ctx: &'a Ctx) -> Element<'a, Message> {
    let reduced = common::reduced_motion(ctx);
    let mut layers: Vec<Element<'a, Message>> = vec![
        common::veil(true, s.open.then_some(Message::Close)),
        container(
            Pixelate::new(common::drawn(pad::view(s, ctx), s.asked, Message::Drawn), s.open)
                .reduced_motion(reduced)
                .on_closed(Message::Closed),
        )
        .center(Length::Fill)
        .into(),
    ];
    if s.boot_mapped {
        layers.push(common::veil(false, s.boot.open.then_some(Message::BootCancel)));
        layers.push(
            container(
                Pixelate::new(boot_dialog(s), s.boot.open)
                    .reduced_motion(reduced)
                    .on_closed(Message::BootClosed),
            )
            .center(Length::Fill)
            .into(),
        );
    }
    stack(layers).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use iced::keyboard::key::Code;
    use std::sync::Arc;

    fn ctx() -> Ctx {
        Ctx::new(Arc::new(Config::default()))
    }

    const ENTER: Physical = Physical::Code(Code::Enter);

    /// A key pressed for the first time, each on a place of its own.
    fn tap(key: Key) -> Message {
        Message::Key(
            key.clone(),
            crate::panels::lock::view::physical(&key),
            false,
            false,
        )
    }

    /// What runs is read while the menu is up already: a quick press waits for it.
    #[test]
    fn a_choice_waits_until_what_runs_is_known() {
        let ctx = ctx();
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(tap(Key::Character("r".into())), &ctx);
        assert!(s.open && s.pending.is_none(), "nothing happens yet");
        let _ = s.update(Message::Blockers(None), &ctx);
        assert!(s.open && s.pending.is_none(), "half of it is not enough");
        let _ = s.update(Message::Warnings(true, false), &ctx);
        assert_eq!(s.pending, Some(Choice::Reboot));
        assert_eq!(why(&s), ["Your package manager is running."]);

        // Crossroads is asked too, though it was known to run only afterwards
        let _ = s.set_open(false);
        let _ = s.set_open(true);
        let _ = s.update(tap(Key::Character("p".into())), &ctx);
        let _ = s.update(Message::Warnings(false, false), &ctx);
        let _ = s.update(Message::Blockers(Some(vec![])), &ctx);
        assert_eq!(s.querying, Some(Choice::Shutdown));
    }

    #[test]
    fn what_cant_be_read_in_time_is_asked_about() {
        let ctx = ctx();
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(tap(Key::Character("o".into())), &ctx);
        let _ = s.update(Message::Waited(s.opened - 1), &ctx);
        assert!(s.pending.is_none(), "an earlier opening's");
        let _ = s.update(Message::Waited(s.opened), &ctx);
        assert_eq!(s.pending, Some(Choice::Logout));
        assert_eq!(why(&s), ["Couldn't tell whether something is still running."]);
    }

    /// Crossroads hung: who kept the session when the menu opened still does.
    #[test]
    fn no_answer_to_query_end_is_not_a_go() {
        let ctx = ctx();
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(Message::Warnings(false, false), &ctx);
        let _ = s.update(Message::Blockers(Some(vec![zen(blockers::LOGOUT)])), &ctx);
        let _ = s.update(tap(Key::Character("p".into())), &ctx);
        let _ = s.update(Message::Queried(Choice::Shutdown, None), &ctx);
        assert_eq!(s.pending, Some(Choice::Shutdown));
        assert_eq!(
            why(&s),
            [
                "Zen is keeping the session: Download in progress",
                blockers::UNHEARD
            ]
        );
    }

    /// Nobody was known to keep the session when the menu opened: still no go.
    #[test]
    fn no_answer_to_query_end_asks_without_a_known_app_too() {
        let ctx = ctx();
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(Message::Warnings(false, false), &ctx);
        let _ = s.update(Message::Blockers(Some(vec![])), &ctx);
        let _ = s.update(tap(Key::Character("p".into())), &ctx);
        let _ = s.update(Message::Queried(Choice::Shutdown, None), &ctx);
        assert!(s.open);
        assert_eq!(s.pending, Some(Choice::Shutdown));
        assert_eq!(why(&s), [blockers::UNHEARD]);
    }

    /// Enter held since `choose`: the toolkit's repeats look like new presses.
    #[test]
    fn a_held_enter_does_not_answer_the_warning() {
        let ctx = ctx();
        let enter = || Message::Key(Key::Named(Named::Enter), ENTER, false, false);
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(Message::Warnings(true, false), &ctx);
        s.current = ITEMS.iter().position(|i| i.choice == Choice::Sleep).unwrap();
        let _ = s.update(Message::Blockers(Some(vec![zen(blockers::SUSPEND)])), &ctx);
        let _ = s.update(enter(), &ctx);
        assert_eq!(s.pending, Some(Choice::Sleep));
        s.arm.backdate();
        let _ = s.update(enter(), &ctx);
        assert_eq!(s.pending, Some(Choice::Sleep), "the same press, still held");
        let _ = s.update(Message::Confirm, &ctx);
        assert_eq!(s.pending, Some(Choice::Sleep), "nor through the focused button");
        let _ = s.update(Message::KeyUp(ENTER), &ctx);
        assert!(s.arm.press(&ENTER, false), "a new press answers");
    }

    /// The question can come seconds after the choice, under an impatient second press.
    #[test]
    fn the_warning_takes_no_answer_at_once() {
        let ctx = ctx();
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(Message::Warnings(true, false), &ctx);
        let _ = s.update(Message::Blockers(None), &ctx);
        let _ = s.update(tap(Key::Character("r".into())), &ctx);
        let _ = s.update(tap(Key::Character("y".into())), &ctx);
        assert_eq!(s.pending, Some(Choice::Reboot));
        let _ = s.update(Message::Confirm, &ctx);
        assert_eq!(s.pending, Some(Choice::Reboot));
        // no always works
        let _ = s.update(tap(Key::Character("n".into())), &ctx);
        assert_eq!(s.pending, None);
    }

    #[test]
    fn a_low_screen_drops_what_does_not_fit() {
        assert_eq!(fit(1048., 1., 1), (false, false));
        // 768 rows: a warning under the menu would be cut at any text size
        assert_eq!(fit(728., 1., 1), (true, false));
        assert_eq!(fit(860., 1., 1), (false, false));
        assert_eq!(fit(860., 1., 3), (true, false));
        assert_eq!(fit(508., 2., 1), (true, false));
        assert_eq!(fit(352., 2., 1), (true, true));
    }

    #[test]
    fn the_warning_takes_no_yes_before_it_was_shown() {
        let ctx = ctx();
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(Message::Warnings(true, false), &ctx);
        let _ = s.update(Message::Blockers(None), &ctx);
        let _ = s.update(tap(Key::Character("r".into())), &ctx);
        s.arm.backdate();
        let _ = s.update(tap(Key::Character("y".into())), &ctx);
        let _ = s.update(tap(Key::Named(Named::Enter)), &ctx);
        assert_eq!(s.pending, Some(Choice::Reboot));
        // the hidden copy's word changes nothing
        let _ = s.update(Message::Spacer, &ctx);
        assert!(!s.seen);
        let _ = s.update(tap(Key::Character("n".into())), &ctx);
        assert_eq!(s.pending, None, "no always works");
    }

    /// It is read again each time the menu opens; until then the last picture stays.
    #[test]
    fn says_whose_session_it_is() {
        let mut s = Session::default();
        let _ = s.update(Message::Me(me::Me::of("lamp")), &ctx());
        let _ = s.set_open(true);
        let mut config = Config::default();
        config.profile.display_name = "Mina".into();
        let named = Ctx::new(Arc::new(config));
        assert_eq!(s.me.who(&named), "Mina@lamp");
        assert_eq!(s.me.who(&ctx()), format!("{}@lamp", common::user()));
        assert_eq!(me::Me::default().who(&named), "Mina", "a machine without a name");
    }

    #[test]
    fn opens_moves_and_closes() {
        let mut s = Session::default();
        let _ = s.set_open(true);
        assert!(s.open && s.mapped);
        let _ = s.update(tap(Key::Named(Named::ArrowUp)), &ctx());
        assert_eq!(s.current, ITEMS.len() - 1);
        let _ = s.update(tap(Key::Character("j".into())), &ctx());
        assert_eq!(s.current, 0);
        let _ = s.update(tap(Key::Named(Named::Escape)), &ctx());
        assert!(!s.open && s.mapped);
        let _ = s.update(Message::Closed, &ctx());
        assert!(s.surfaces(&ctx()).is_empty());
    }

    fn zen(flags: u32) -> Blocker {
        Blocker {
            app_id: "app.zen_browser.zen".into(),
            flags,
            reason: "Download in progress".into(),
        }
    }

    /// Plan part 3: the session menu shows who keeps the session (Crossroads' `Inhibit`).
    #[test]
    fn apps_keeping_the_session_ask_first() {
        let ctx = ctx();
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(Message::Warnings(false, false), &ctx);
        let _ = s.update(Message::Blockers(Some(vec![zen(blockers::SUSPEND)])), &ctx);
        assert!(s.crossroads);
        // log out: Crossroads asks the apps first, nothing is done yet
        let _ = s.update(tap(Key::Character("o".into())), &ctx);
        assert_eq!(s.querying, Some(Choice::Logout));
        assert_eq!(s.pending, None);
        // a second press while it asks does nothing
        let _ = s.update(tap(Key::Character("r".into())), &ctx);
        assert_eq!(s.querying, Some(Choice::Logout));
        let _ = s.update(
            Message::Queried(Choice::Logout, Some(vec![zen(blockers::LOGOUT)])),
            &ctx,
        );
        assert_eq!(s.querying, None);
        assert_eq!(s.pending, Some(Choice::Logout), "Zen keeps it: asked first");
        assert!(s.queried, "EndSession or CancelEnd is owed");
        let words: Vec<String> = s
            .blocking(Choice::Logout)
            .iter()
            .map(|b| b.words(false))
            .collect();
        assert_eq!(words, ["Zen is keeping the session: Download in progress"]);
        let _ = warning(&s, s.seen, Message::Seen);
        // no: back out, and Crossroads hears CancelEnd
        let _ = s.update(Message::Refuse, &ctx);
        assert_eq!(s.pending, None);
        assert!(!s.queried);
        assert!(s.open);

        // sleeping: only the apps that asked the machine to stay awake count
        let _ = s.update(tap(Key::Character("s".into())), &ctx);
        assert_eq!(s.pending, Some(Choice::Sleep));
        assert_eq!(s.querying, None, "sleeping doesn't end the session");
        assert_eq!(
            s.blocking(Choice::Sleep)[0].words(true),
            "Zen asks the machine to stay awake: Download in progress"
        );
        let _ = s.update(tap(Key::Character("n".into())), &ctx);
        assert!(s.blocking(Choice::Lock).is_empty(), "locking never asks");

        // cancelled while asking: the late answer is dropped
        let _ = s.update(tap(Key::Character("p".into())), &ctx);
        assert_eq!(s.querying, Some(Choice::Shutdown));
        let _ = s.update(Message::Close, &ctx);
        let _ = s.update(Message::Queried(Choice::Shutdown, Some(vec![])), &ctx);
        assert_eq!(s.pending, None);
        assert!(!s.open);
    }

    #[test]
    fn asks_first_while_something_runs() {
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(Message::Warnings(true, false), &ctx());
        let _ = s.update(Message::Blockers(None), &ctx());
        // `r` reboots: asked first
        let _ = s.update(tap(Key::Character("r".into())), &ctx());
        assert_eq!(s.pending, Some(Choice::Reboot));
        assert!(s.open);
        let _ = s.update(tap(Key::Character("n".into())), &ctx());
        assert_eq!(s.pending, None);
        assert!(s.open);
    }

    #[test]
    fn boot_windows_opens_its_dialog() {
        let mut s = Session::default();
        let _ = s.set_open(true);
        let _ = s.update(tap(Key::Character("w".into())), &ctx());
        assert!(s.boot.open);
        let w = crate::panels::lock::view::physical(&Key::Character("w".into()));
        assert!(!held::fresh(&w, false), "held on, it doesn't type in the field");
        let _ = s.update(Message::KeyUp(w), &ctx());
        assert!(held::fresh(&w, false), "let go, it types");
        // keys go to the field, Esc cancels the dialog only
        let _ = s.update(tap(Key::Named(Named::Escape)), &ctx());
        assert!(!s.boot.open && s.open);
    }

    #[test]
    fn boot_errors() {
        assert_eq!(boot_error("Sorry, try again.\n", "x", Some(1)), "Wrong password.");
        assert_eq!(
            boot_error("env: x: No such file or directory", "~/x", Some(127)),
            "~/x doesn't exist."
        );
        assert_eq!(
            boot_error("one\nefibootmgr: oops\n\n", "x", Some(1)),
            "efibootmgr: oops"
        );
        assert_eq!(boot_error("", "x", Some(3)), "Failed (exit code 3).");
    }

    #[test]
    fn ipc_and_shortcuts() {
        let mut s = Session::default();
        let call = crate::ipc::Call::new("session", "toggle", &[]).check().unwrap();
        let _ = s.ipc(&call, &ctx());
        assert!(s.open);
        let _ = s.shortcut("sessionClose", true, &ctx());
        assert!(!s.open);
    }
}
