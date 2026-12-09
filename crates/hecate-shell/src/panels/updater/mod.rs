//! `updater`: the CakeOS updater (`modules/ii/cakeosUpdater/` and the CakeOS half of
//! `services/Updates.qml`). `hecate-shell msg cakeosUpdater open` shows what is new upstream
//! (`update-cakeos check --json`), asks when to apply it (next boot or now), takes the sudo
//! password at a prompt and runs `update-cakeos apply`, with its stages and log. The update's
//! state lives here, not in the window: hiding the window does not stop it.

mod logic;

use std::process::Stdio;

use futures::SinkExt;
use futures::channel::mpsc;
use haiiro_iced::iced;
use haiiro_iced::tokens::Role;
use haiiro_iced::{
    Frame, Ink, InkButton, Pixelate, PromptLine, TextInput, body, caption, chip, deco, hint, hr, rich, text,
};
use haiiro_iced::{draw, scroll, seg, slider::Job};
use iced::widget::{Column, Row, Space, stack};
use iced::{Alignment, Element, Length, Subscription, Task, event};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use self::logic::Log;
pub(crate) use self::logic::Status;
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::quick::support;
use crate::services::updates::{self, Updates};

const PASSWORD_FIELD: &str = "updater-password";
const WIDTH: f32 = 620.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Build now, take over at the next boot.
    #[default]
    Boot,
    /// Build and switch right away.
    Switch,
}

impl Mode {
    fn word(self) -> &'static str {
        match self {
            Mode::Boot => "boot",
            Mode::Switch => "switch",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Outcome {
    #[default]
    None,
    Ok,
    Failed,
    WrongPassword,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Password,
    Progress,
}

#[derive(Debug, Clone)]
pub enum Message {
    Nop,
    /// Where `update-cakeos` is, or nothing when this is not CakeOS.
    Probed(Option<String>),
    Checked(Option<String>),
    CheckAgain,
    Choose(Mode),
    Password(String),
    Submit,
    Back,
    Close,
    Closed,
    /// A line of `apply`'s output.
    Line(String),
    /// `apply` ended.
    Exit(i32),
    Reboot,
    TryAgain,
    Key(iced::keyboard::Key),
    /// Tab and Shift+Tab walk the buttons.
    Walk(haiiro_iced::focus::Step),
}

#[derive(Default)]
pub struct Updater {
    open: bool,
    mapped: bool,
    probed: bool,
    /// The path of `update-cakeos`; empty when this is not CakeOS.
    tool: String,
    checking: bool,
    status: Option<Status>,
    step: Option<Page>,
    mode: Mode,
    password: String,
    applying: bool,
    outcome: Outcome,
    apply_mode: Mode,
    log: Log,
    /// What the header line says while it runs, and once it ends.
    result_line: String,
}

/// nu (the script's interpreter) and the user's tools may only be in a profile.
fn tool_path() -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    let user = std::env::var("USER").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{path}:/run/current-system/sw/bin:/etc/profiles/per-user/{user}/bin:{home}/.nix-profile/bin")
}

pub(crate) async fn probe() -> Option<String> {
    let script = format!(
        r#"PATH={}
u=$(command -v update-cakeos || echo "$HOME/.local/bin/update-cakeos")
if [ -f /etc/cakeos/flake.nix ] && [ -x "$u" ]; then echo "$u"; fi"#,
        support::q(&tool_path())
    );
    support::out(script)
        .await
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub(crate) async fn check(tool: String) -> Option<String> {
    support::out(format!(
        "env PATH={} {} check --json",
        support::q(&tool_path()),
        support::q(&tool)
    ))
    .await
}

/// `sudo -S update-cakeos apply`, the password on stdin; every line it prints (both streams)
/// becomes a message, then its exit code.
fn apply_stream(tool: String, mode: Mode, password: String) -> impl futures::Stream<Item = Message> {
    iced::stream::channel(64, async move |mut out: mpsc::Sender<Message>| {
        let spawned = tokio::process::Command::new("sudo")
            .args(["-S", "-k", "-p", ""])
            .arg("env")
            .arg(format!("PATH={}", tool_path()))
            .arg(&tool)
            .args(["apply", "--mode", mode.word()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false)
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                let _ = out
                    .send(Message::Line(format!("!!! couldn't start sudo: {e}")))
                    .await;
                let _ = out.send(Message::Exit(127)).await;
                return;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(format!("{password}\n").as_bytes()).await;
            // closed: sudo doesn't wait for more
        }
        let mut stdout = BufReader::new(child.stdout.take().expect("piped")).lines();
        let mut stderr = BufReader::new(child.stderr.take().expect("piped")).lines();
        let (mut so_done, mut se_done) = (false, false);
        while !(so_done && se_done) {
            let line = tokio::select! {
                l = stdout.next_line(), if !so_done => match l { Ok(Some(l)) => Some(l), _ => { so_done = true; None } },
                l = stderr.next_line(), if !se_done => match l { Ok(Some(l)) => Some(l), _ => { se_done = true; None } },
            };
            if let Some(line) = line {
                let _ = out.send(Message::Line(line)).await;
            }
        }
        let code = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(-1);
        let _ = out.send(Message::Exit(code)).await;
    })
}

impl Updater {
    fn page(&self) -> Page {
        if self.applying || matches!(self.outcome, Outcome::Ok | Outcome::Failed) {
            Page::Progress
        } else if self.outcome == Outcome::WrongPassword {
            Page::Password
        } else {
            self.step.unwrap_or(Page::Overview)
        }
    }

    fn set_open(&mut self, open: bool) -> Task<Message> {
        if open == self.open {
            return Task::none();
        }
        self.open = open;
        if !open {
            self.password.clear();
            return Task::none();
        }
        self.mapped = true;
        self.step = None;
        if !self.applying && self.outcome != Outcome::None {
            self.outcome = Outcome::None;
        }
        self.refresh()
    }

    /// Probe once, then check (unless an update is running: the check would only race it).
    fn refresh(&mut self) -> Task<Message> {
        if self.applying {
            return Task::none();
        }
        if !self.probed {
            return Task::perform(probe(), Message::Probed);
        }
        if self.tool.is_empty() || self.checking {
            return Task::none();
        }
        self.checking = true;
        Task::perform(check(self.tool.clone()), Message::Checked)
    }

    fn back(&mut self) -> Task<Message> {
        if self.page() == Page::Password && !self.applying {
            self.outcome = Outcome::None;
            self.step = Some(Page::Overview);
            self.password.clear();
            Task::none()
        } else {
            self.set_open(false)
        }
    }

    fn submit(&mut self) -> Task<Message> {
        if self.password.is_empty() || self.applying || self.tool.is_empty() {
            return Task::none();
        }
        self.log = Log::default();
        self.result_line = "Starting…".into();
        self.outcome = Outcome::None;
        self.apply_mode = self.mode;
        self.applying = true;
        let password = std::mem::take(&mut self.password);
        Task::run(apply_stream(self.tool.clone(), self.mode, password), |m| m)
    }

    fn exited(&mut self, code: i32) -> Task<Message> {
        self.applying = false;
        if code == 0 {
            self.outcome = Outcome::Ok;
            self.result_line = match self.apply_mode {
                Mode::Boot => "Restart to finish the update".into(),
                Mode::Switch => "CakeOS is up to date".into(),
            };
        } else if self.log.wrong_password() {
            self.outcome = Outcome::WrongPassword;
        } else {
            self.outcome = Outcome::Failed;
            self.result_line = self
                .log
                .error()
                .unwrap_or_else(|| format!("The update failed (exit code {code})"));
        }
        let focus = if self.outcome == Outcome::WrongPassword && self.open {
            common::focus(PASSWORD_FIELD)
        } else {
            Task::none()
        };
        Task::batch([focus, self.refresh()])
    }

    fn header(&self) -> (String, Ink) {
        match self.page() {
            Page::Password => (
                format!("sudo: update-cakeos apply --mode {}", self.mode.word()),
                Ink::Gold,
            ),
            Page::Progress => match self.outcome {
                Outcome::Ok => ("update-cakeos: done".into(), Ink::Foam),
                Outcome::Failed => ("update-cakeos: failed".into(), Ink::Love),
                _ => (
                    format!("update-cakeos: apply --mode {}", self.apply_mode.word()),
                    Ink::Pine,
                ),
            },
            Page::Overview => ("update-cakeos: check".into(), Ink::Pine),
        }
    }

    fn status_line(&self) -> Vec<haiiro_iced::Seg> {
        let short = |s: &Option<String>| s.as_deref().unwrap_or("").chars().take(7).collect::<String>();
        let Some(s) = &self.status else {
            return vec![seg(
                if self.checking {
                    "Checking for updates…"
                } else {
                    ""
                },
                Ink::Text,
            )];
        };
        if let Some(e) = &s.error {
            return vec![seg(format!("Couldn't check for updates: {e}"), Ink::Love)];
        }
        match s.behind {
            Some(0) => vec![
                seg("You're on ", Ink::Text),
                seg(short(&s.installed), Ink::Gold),
                seg(". ", Ink::Text),
                seg(s.branch.clone(), Ink::Foam),
                seg(" has nothing newer.", Ink::Text),
            ],
            None => vec![
                seg("Installed version unknown. ", Ink::Text),
                seg(s.branch.clone(), Ink::Foam),
                seg(" is at ", Ink::Text),
                seg(short(&s.latest), Ink::Gold),
                seg(".", Ink::Text),
            ],
            Some(n) => vec![
                seg("You're on ", Ink::Text),
                seg(short(&s.installed), Ink::Gold),
                seg(". ", Ink::Text),
                seg(s.branch.clone(), Ink::Foam),
                seg(
                    format!(" is {n} {} ahead.", if n == 1 { "commit" } else { "commits" }),
                    Ink::Text,
                ),
            ],
        }
    }
}

fn keys(event: iced::Event, _: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. })
            if !modifiers.control() && !modifiers.alt() && !modifiers.logo() =>
        {
            Some(Message::Key(key))
        }
        _ => None,
    }
}

impl Panel for Updater {
    type Message = Message;

    fn name(&self) -> &'static str {
        "updater"
    }

    fn surfaces(&self, _: &Ctx) -> Vec<Surface> {
        if !self.mapped {
            return vec![];
        }
        let keyboard = if self.open {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        };
        vec![
            Surface::layer(
                "main",
                On::Focused,
                common::fullscreen(Layer::Overlay, keyboard, 0),
            )
            .namespace("cakeosUpdater"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let window = Pixelate::new(self.window(), self.open)
            .reduced_motion(common::reduced_motion(ctx))
            .on_closed(Message::Closed);
        stack([
            // a click outside is a click on "later"; mid-update it hides the window
            common::veil(true, self.open.then_some(Message::Close)),
            iced::widget::container(window).center(Length::Fill).into(),
        ])
        .into()
    }

    fn update(&mut self, message: Message, _: &Ctx) -> Task<Message> {
        match message {
            Message::Nop => {}
            Message::Probed(tool) => {
                self.probed = true;
                self.tool = tool.unwrap_or_default();
                if self.tool.is_empty() {
                    self.status = Some(Status::failed(
                        "This is not a CakeOS install (no /etc/cakeos or update-cakeos)",
                    ));
                } else {
                    return self.refresh();
                }
            }
            Message::Checked(text) => {
                self.checking = false;
                let status = Status::parse(text.as_deref());
                // the bar's count follows (it runs while the bar shows it)
                if crate::services::Handle::<Updates>::is_running() {
                    crate::services::Handle::<Updates>::get().send(updates::Command::Report(status.clone()));
                }
                self.status = Some(status);
            }
            Message::CheckAgain => return self.refresh(),
            Message::Choose(mode) => {
                self.mode = mode;
                self.step = Some(Page::Password);
                self.password.clear();
                return common::focus(PASSWORD_FIELD);
            }
            Message::Password(p) => self.password = p,
            Message::Submit => return self.submit(),
            Message::Back => return self.back(),
            Message::Close => return self.set_open(false),
            Message::Closed => {
                if !self.open {
                    self.mapped = false;
                }
            }
            Message::Line(line) => {
                self.log.push(line);
                if self.applying && !self.log.status.is_empty() {
                    self.result_line = self.log.status.clone();
                }
            }
            Message::Exit(code) => return self.exited(code),
            Message::Reboot => {
                return Task::perform(support::run("systemctl reboot || loginctl reboot".into()), |_| {
                    Message::Nop
                });
            }
            Message::TryAgain => {
                self.outcome = Outcome::None;
                self.step = Some(Page::Overview);
            }
            Message::Walk(step) => return haiiro_iced::focus::apply(step),
            Message::Key(key) => {
                if self.open
                    && matches!(
                        key,
                        iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape)
                    )
                {
                    return self.back();
                }
            }
        }
        Task::none()
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.open = false;
            self.mapped = false;
        }
        Task::none()
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            Subscription::batch([
                event::listen_with(keys),
                haiiro_iced::focus::listen().map(Message::Walk),
            ])
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["cakeosUpdater"]
    }

    fn ipc(&mut self, call: &Checked, _: &Ctx) -> Answer<Message> {
        match call.function() {
            "open" => Answer::ok(self.set_open(true)),
            _ => Answer::Pass,
        }
    }
}

impl Updater {
    fn window<'a>(&'a self) -> Element<'a, Message> {
        let (label, tone) = self.header();
        let mut f = Frame::new().label(label).tone(tone).width(WIDTH).gap(10.);
        match self.page() {
            Page::Overview => f = self.overview(f),
            Page::Password => f = self.password_page(f),
            Page::Progress => f = self.progress_page(f),
        }
        let hints: Vec<Element<'a, Message>> = match self.page() {
            Page::Password => vec![hint("enter", "run"), hint("esc", "back")],
            Page::Progress => vec![hint("esc", if self.applying { "hide" } else { "close" })],
            Page::Overview => vec![hint("esc", "close")],
        };
        for h in hints {
            f = f.foot(h);
        }
        f.into()
    }

    fn overview<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        f = f.push(rich(
            PromptLine::new()
                .at()
                .path("/etc/cakeos")
                .arrow()
                .cmd("update-cakeos")
                .arg("check")
                .segments(),
        ));
        f = f.push(Space::new().height(2));
        f = f.push(rich(self.status_line()));
        let now = support::now_ms() / 1000;
        let lines: Vec<Vec<haiiro_iced::Seg>> = match &self.status {
            Some(s) if !s.commits.is_empty() => s
                .commits
                .iter()
                .map(|c| {
                    vec![
                        seg(c.sha.chars().take(7).collect::<String>(), Ink::Gold),
                        seg(format!(" {}", c.subject), Ink::Text),
                        seg(format!(" · {}", logic::ago(&c.date, now)), Ink::Muted),
                    ]
                })
                .collect(),
            _ => vec![vec![seg(
                if self.checking {
                    "# checking…"
                } else {
                    "# nothing new upstream"
                },
                Ink::Muted,
            )]],
        };
        f = f.push(iced::widget::container(scroll(haiiro_iced::shell::code_block(lines))).max_height(200));
        f = f.push(hr());
        let nothing = self.status.as_ref().is_some_and(|s| s.behind == Some(0));
        f = f.push(
            body(if nothing {
                "Nothing to apply. You can still rebuild the system you are on."
            } else {
                "The machine can take these now, or quietly on the next boot."
            })
            .ink(Ink::Iris)
            .wrap()
            .width(Length::Fill),
        );
        let busy = self.checking || self.tool.is_empty();
        f.push(
            Row::new()
                .spacing(8)
                .push(
                    InkButton::new(if nothing {
                        "rebuild on next boot"
                    } else {
                        "apply on next boot"
                    })
                    .gold()
                    .disabled(busy)
                    .on_press(Message::Choose(Mode::Boot)),
                )
                .push(
                    InkButton::new(if nothing { "rebuild now" } else { "apply now" })
                        .pine()
                        .disabled(busy)
                        .on_press(Message::Choose(Mode::Switch)),
                )
                .push(
                    InkButton::new("check again")
                        .flat()
                        .disabled(busy)
                        .on_press(Message::CheckAgain),
                )
                .push(InkButton::new("later").muted().on_press(Message::Close)),
        )
    }

    fn password_page<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        f = f.push(rich(
            PromptLine::new()
                .at()
                .path("/etc/cakeos")
                .arrow()
                .cmd("sudo update-cakeos")
                .arg(format!("apply --mode {}", self.mode.word()))
                .segments(),
        ));
        f = f.push(
            body(match self.mode {
                Mode::Boot => "CakeOS will download the update and build it. It takes over at the next boot.",
                Mode::Switch => "CakeOS will download the update, build it and switch to it right away.",
            })
            .wrap()
            .width(Length::Fill),
        );
        f = f.push(
            TextInput::new(&self.password)
                .id(PASSWORD_FIELD)
                .secret()
                .prompt("password", "")
                .on_input(Message::Password)
                .on_submit(Message::Submit),
        );
        if self.outcome == Outcome::WrongPassword {
            f = f.push(body("sudo: wrong password, try again").ink(Ink::Love));
        }
        f.push(
            Row::new()
                .spacing(8)
                .push(
                    InkButton::new("run")
                        .gold()
                        .disabled(self.password.is_empty())
                        .on_press(Message::Submit),
                )
                .push(InkButton::new("back").muted().on_press(Message::Back)),
        )
    }

    fn progress_page<'a>(&'a self, mut f: Frame<'a, Message>) -> Frame<'a, Message> {
        let started = self.applying || !self.log.lines.is_empty();
        let build = self.log.build_started();
        let activate = self.outcome == Outcome::Ok || self.log.rebuild_done();
        f = f.push(
            Row::new()
                .spacing(8)
                .push(chip("sync", started))
                .push(chip("build", build))
                .push(chip("activate", activate)),
        );
        if self.outcome == Outcome::Failed {
            f = f.push(
                body(self.result_line.clone())
                    .ink(Ink::Love)
                    .wrap()
                    .width(Length::Fill),
            );
        } else {
            let (total, done) = (self.log.drv_total(), self.log.drv_done());
            let (count, job) = if self.outcome == Outcome::Ok {
                ("done".to_owned(), Job::Done)
            } else if total > 0 {
                (
                    format!("{done} / {total} drvs"),
                    Job::Running(done as f32 / total as f32),
                )
            } else {
                (String::new(), Job::Running(0.))
            };
            f = f.push(haiiro_iced::progress(self.result_line.clone(), count, job));
        }
        let mut lines = Column::new().spacing(2).width(Length::Fill);
        for l in &self.log.lines {
            let ink = if l.starts_with("==> ") {
                Ink::Foam
            } else if l.starts_with("!!! ") {
                Ink::Love
            } else {
                Ink::InkMuted
            };
            lines = lines.push(text(Role::Code, l.clone()).ink(ink).wrap().width(Length::Fill));
        }
        f = f.push(
            deco(scroll(lines).anchor_bottom())
                .width(Length::Fill)
                .height(220)
                .padding(8)
                .under(|r, b| draw::rect(r, b, Ink::Base)),
        );
        if self.applying {
            f = f.push(caption("Hiding this window does not stop the update.").ink(Ink::InkMuted));
        }
        let mut buttons = Row::new().spacing(8).align_y(Alignment::Center);
        if self.outcome == Outcome::Ok && self.apply_mode == Mode::Boot {
            buttons = buttons.push(InkButton::new("reboot now").gold().on_press(Message::Reboot));
        }
        if self.outcome == Outcome::Failed {
            buttons = buttons.push(InkButton::new("try again").gold().on_press(Message::TryAgain));
        }
        buttons = buttons.push(
            InkButton::new(if self.applying { "hide" } else { "close" })
                .muted()
                .on_press(Message::Close),
        );
        f.push(buttons)
    }
}

#[cfg(test)]
impl Updater {
    /// Open, without probing for `update-cakeos`.
    pub(crate) fn opened() -> Updater {
        Updater {
            open: true,
            mapped: true,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests;
