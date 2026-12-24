//! `updater`: what waits for an update, in one window, and installing it.
//! `hecate-shell msg cakeosUpdater open` shows CakeOS (or Arch), Flatpak apps and device
//! firmware, each with its own update. CakeOS asks when to apply (next boot or now), takes the
//! sudo password at a prompt and runs `update-cakeos apply`. An app that now asks for more, and
//! firmware, which can't be taken back, each wait for their own yes. What runs lives here, not
//! in the window: hiding the window does not stop it. Nothing new starts under the lock.
//!
//! The checking is [`crate::services::updates`]; the installs and the yes are [`jobs`].

mod jobs;
mod logic;
mod view;

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use futures::SinkExt;
use futures::channel::mpsc;
use haiiro_iced::iced;
use haiiro_iced::{Pixelate, Typed};
use iced::keyboard::key::{Named, Physical};
use iced::keyboard::{Key, Modifiers};
use iced::widget::stack;
use iced::{Element, Length, Subscription, Task, event};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use self::jobs::{AppsJob, Consent, FwJob, Question};
use self::logic::Log;
pub(crate) use self::logic::{Commit, Status};
use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{KeyboardInteractivity, Layer, On, Surface, SurfaceKey};
use crate::ipc::Checked;
use crate::panels::common;
use crate::panels::quick::support;
use crate::services::Handle;
use crate::services::polkit::Polkit;
use crate::services::updates::flatpak::{self, App, Notes, Unused};
use crate::services::updates::fwupd;
use crate::services::updates::run::{self, Step};
use crate::services::updates::{self, Updates, notice};
use crate::services::upower::{self, UPower};

const PASSWORD_FIELD: &str = "updater-password";
/// The scrolling body of a question.
const QUESTION: &str = "updater-question";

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
pub enum Page {
    /// Every source with what waits.
    Overview,
    Apps,
    Firmware,
    /// sudo's, before `update-cakeos apply`.
    Password,
    /// `update-cakeos apply`.
    Progress,
    /// Apps updating, or done.
    Updating,
    /// Firmware installing, or done.
    Flashing,
}

/// A source's row on the first page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    System,
    Packages,
    Apps,
    Firmware,
}

#[derive(Debug, Clone)]
pub enum Message {
    Nop,
    State(Arc<updates::State>),
    Power(Arc<upower::State>),
    /// A password dialog is up (or gone).
    Polkit(bool),
    CheckAgain,
    Choose(Mode),
    Password(Typed),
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
    Go(Page),
    Select(usize),
    UpdateAll,
    UpdateOne(usize),
    /// The dialog's buttons.
    Yes,
    No,
    /// The yes is awake now.
    Armed,
    /// The question is on screen: the wait counts from here.
    Drawn,
    /// Whether the end of the question is on screen.
    Seen(bool),
    /// What an app asks for now.
    Compared(String, flatpak::Compared),
    AppStep(Step),
    StopAfter,
    Notes(String, Option<Notes>),
    Unused(Vec<Unused>),
    RemoveUnused,
    Removed,
    Device(usize),
    FwStep(Step),
    /// fwupd asks the person to do something.
    FwRequest(String),
    ShowLog,
    Browse(&'static str),
    /// The notification was answered.
    Offered(bool),
    Key(Key, Modifiers, bool, Physical),
    KeyUp(Physical),
}

/// An open question and the yes it waits for.
struct Asking {
    question: Question,
    /// The key that says yes, while it is down.
    yes: Option<Physical>,
}

#[derive(Default)]
pub struct Updater {
    open: bool,
    mapped: bool,
    /// What the service knows.
    info: Arc<updates::State>,
    step: Option<Page>,
    /// The cursor on the current page.
    at: usize,
    /// CakeOS's commits are all listed.
    all_commits: bool,
    mode: Mode,
    password: Typed,
    applying: bool,
    outcome: Outcome,
    apply_mode: Mode,
    log: Log,
    /// What the header line says while it runs, and once it ends.
    result_line: String,
    asking: Option<Asking>,
    /// Counts the questions: what tells one from the next when it is drawn.
    asked: u64,
    /// The end of the question has been on screen.
    seen: bool,
    /// Sees every press and release, asked or not: a key that was down before a question
    /// is no yes to it.
    consent: Consent,
    /// A job ended while the window was away: shown first at the next opening.
    unseen: Option<Page>,
    /// The apps to update once their questions are answered, and the answers.
    queued: Vec<App>,
    agreed: Vec<String>,
    refused: Vec<String>,
    apps: AppsJob,
    firmware: Option<FwJob>,
    /// Firmware refused for lack of mains power: the battery's percentage.
    on_battery_at: Option<f64>,
    power: Arc<upower::State>,
    notes: HashMap<String, Option<Notes>>,
    unused: Vec<Unused>,
    removing: bool,
    show_log: bool,
    /// A password dialog is up: the keyboard is its.
    polkit: bool,
    /// The progress the bar was last told.
    told: Option<u8>,
}

/// nu (the script's interpreter) and the user's tools may only be in a profile.
pub(crate) async fn probe() -> Option<String> {
    let script = format!(
        r#"PATH={}
u=$(command -v update-cakeos || echo "$HOME/.local/bin/update-cakeos")
if [ -f /etc/cakeos/flake.nix ] && [ -x "$u" ]; then echo "$u"; fi"#,
        support::q(&run::path())
    );
    support::out(script)
        .await
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub(crate) async fn check(tool: String) -> Option<String> {
    support::out(format!(
        "env PATH={} {} check --json",
        support::q(&run::path()),
        support::q(&tool)
    ))
    .await
}

/// `sudo -S update-cakeos apply`, the password on stdin; every line it prints (both streams)
/// becomes a message, then its exit code.
fn apply_stream(tool: String, mode: Mode, password: Typed) -> impl futures::Stream<Item = Message> {
    iced::stream::channel(64, async move |mut out: mpsc::Sender<Message>| {
        let spawned = tokio::process::Command::new("sudo")
            .args(["-S", "-k", "-p", ""])
            .arg("env")
            .arg(format!("PATH={}", run::path()))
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
            let _ = stdin.write_all(password.as_bytes()).await;
            let _ = stdin.write_all(b"\n").await;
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

/// Remove the runtimes nothing uses, from the installations that have some.
async fn remove_unused(unused: Vec<Unused>) {
    for inst in [flatpak::Inst::User, flatpak::Inst::System] {
        if unused.iter().any(|u| u.inst == inst) {
            let args = ["uninstall", inst.flag(), "--unused", "-y", "--noninteractive"];
            let _ = run::run("flatpak", &args, "", Duration::from_secs(30 * 60)).await;
        }
    }
}

fn ask_service(command: updates::Command) {
    if Handle::<Updates>::is_running() {
        Handle::<Updates>::get().send(command);
    }
}

/// `12 updates`, `cakeos 6 commits, apps 5, firmware 1`.
fn notice_words(s: &updates::State) -> (String, String) {
    let summary = format!("{} update{}", s.count, if s.count == 1 { "" } else { "s" });
    let mut parts = Vec::new();
    if s.commits() > 0 {
        let n = s.commits();
        parts.push(format!("cakeos {n} commit{}", if n == 1 { "" } else { "s" }));
    }
    if let Some(n) = s.packages.found.filter(|&n| n > 0) {
        parts.push(format!("packages {n}"));
    }
    if s.apps() > 0 {
        parts.push(format!("apps {}", s.apps()));
    }
    if s.devices() > 0 {
        parts.push(format!("firmware {}", s.devices()));
    }
    (summary, parts.join(", "))
}

impl Updater {
    fn page(&self) -> Page {
        match self.step {
            Some(p @ (Page::Updating | Page::Flashing)) => p,
            _ if self.applying || matches!(self.outcome, Outcome::Ok | Outcome::Failed) => Page::Progress,
            _ if self.outcome == Outcome::WrongPassword => Page::Password,
            p => p.unwrap_or(Page::Overview),
        }
    }

    fn sources(&self) -> Vec<Source> {
        let i = &self.info;
        [
            (i.cakeos() || i.system.present(), Source::System),
            (i.packages.present(), Source::Packages),
            (i.flatpak.present(), Source::Apps),
            (i.firmware.present(), Source::Firmware),
        ]
        .into_iter()
        .filter_map(|(there, s)| there.then_some(s))
        .collect()
    }

    fn waiting_apps(&self) -> &[App] {
        self.info.flatpak.found.as_ref().map_or(&[], |r| &r.apps)
    }

    fn devices(&self) -> &[fwupd::Device] {
        self.info.firmware.found.as_ref().map_or(&[], |r| &r.devices)
    }

    /// One install at a time.
    fn busy(&self) -> bool {
        self.applying
            || self.removing
            || self.apps.running()
            || self.firmware.as_ref().is_some_and(FwJob::running)
    }

    fn set_open(&mut self, open: bool) -> Task<Message> {
        if open == self.open {
            return Task::none();
        }
        self.open = open;
        if !open {
            self.password.clear();
            // a question nobody sees gets no answer
            self.asking = None;
            // and keys let go from here on are never heard of
            self.consent = Consent::default();
            return Task::none();
        }
        self.mapped = true;
        self.step = None;
        self.at = 0;
        self.all_commits = false;
        self.show_log = false;
        self.on_battery_at = None;
        let unseen = self.unseen.take();
        if !self.applying && self.outcome != Outcome::None && unseen != Some(Page::Progress) {
            self.outcome = Outcome::None;
        }
        // what runs, or ended unseen, is shown again
        if self.apps.running() {
            self.step = Some(Page::Updating);
        } else if self.firmware.as_ref().is_some_and(FwJob::running) {
            self.step = Some(Page::Flashing);
        } else if let Some(page @ (Page::Updating | Page::Flashing)) = unseen {
            self.step = Some(page);
        }
        ask_service(updates::Command::Check);
        self.look_for_unused()
    }

    fn look_for_unused(&self) -> Task<Message> {
        if self.busy() {
            return Task::none();
        }
        Task::perform(flatpak::unused(), Message::Unused)
    }

    fn back(&mut self) -> Task<Message> {
        match self.page() {
            Page::Password if !self.applying => {
                self.outcome = Outcome::None;
                self.step = Some(Page::Overview);
                self.password.clear();
                Task::none()
            }
            Page::Apps | Page::Firmware => {
                self.step = Some(Page::Overview);
                self.at = 0;
                self.on_battery_at = None;
                Task::none()
            }
            _ => self.set_open(false),
        }
    }

    fn submit(&mut self) -> Task<Message> {
        if self.password.is_empty() || self.busy() || !self.info.cakeos() {
            return Task::none();
        }
        self.log = Log::default();
        self.result_line = "Starting…".into();
        self.outcome = Outcome::None;
        self.apply_mode = self.mode;
        self.applying = true;
        let password = std::mem::take(&mut self.password);
        Task::run(apply_stream(self.info.tool.clone(), self.mode, password), |m| m)
    }

    fn exited(&mut self, code: i32) -> Task<Message> {
        self.applying = false;
        if !self.open {
            self.unseen = Some(Page::Progress);
        }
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
        ask_service(updates::Command::Check);
        if self.outcome == Outcome::WrongPassword && self.open {
            common::focus(PASSWORD_FIELD)
        } else {
            Task::none()
        }
    }

    // ---- apps ---------------------------------------------------------------------------

    fn update_apps(&mut self, apps: Vec<App>) -> Task<Message> {
        if self.busy() || apps.is_empty() {
            return Task::none();
        }
        self.queued = apps;
        self.agreed.clear();
        self.refused.clear();
        self.next_question()
    }

    /// Ask about the next app that wants more; once all are answered, start.
    fn next_question(&mut self) -> Task<Message> {
        let open = self
            .queued
            .iter()
            .find(|a| {
                a.asks_more() && !self.agreed.contains(&a.reference) && !self.refused.contains(&a.reference)
            })
            .cloned();
        if let Some(app) = open {
            self.step = Some(Page::Apps);
            self.at = self
                .waiting_apps()
                .iter()
                .position(|a| a.reference == app.reference)
                .unwrap_or(0);
            let notes = self.load_notes();
            return Task::batch([notes, self.ask(Question::App(Box::new(app)))]);
        }
        self.asking = None;
        let apps = std::mem::take(&mut self.queued);
        if apps.iter().all(|a| self.refused.contains(&a.reference)) {
            return Task::none();
        }
        self.apps = AppsJob::new(apps, &self.refused);
        self.show_log = false;
        self.step = Some(Page::Updating);
        self.advance()
    }

    /// Start the job's next item.
    fn advance(&mut self) -> Task<Message> {
        let Some(app) = self.apps.next().cloned() else {
            if !self.open {
                self.unseen = Some(Page::Updating);
            }
            ask_service(updates::Command::Check);
            return self.look_for_unused();
        };
        if app.runtime {
            return self.install(flatpak::Compared {
                commit: None,
                asks: Vec::new(),
                moved: None,
                via: Vec::new(),
            });
        }
        let reference = app.reference.clone();
        Task::perform(async move { flatpak::compare(&app).await }, move |found| {
            Message::Compared(reference.clone(), found)
        })
    }

    fn install(&mut self, found: flatpak::Compared) -> Task<Message> {
        match self.apps.allowed(found) {
            Some(args) => Task::run(run::follow("flatpak", args), Message::AppStep),
            None => self.advance(),
        }
    }

    fn load_notes(&mut self) -> Task<Message> {
        let Some(app) = self.waiting_apps().get(self.at).filter(|a| !a.runtime).cloned() else {
            return Task::none();
        };
        if self.notes.contains_key(&app.reference) {
            return Task::none();
        }
        self.notes.insert(app.reference.clone(), None);
        let reference = app.reference.clone();
        Task::perform(flatpak::notes(app), move |n| Message::Notes(reference.clone(), n))
    }

    // ---- firmware -----------------------------------------------------------------------

    /// The battery's percentage, when the machine runs on it.
    fn battery(&self) -> Option<f64> {
        self.power
            .on_battery
            .then(|| self.power.battery().map_or(0., |d| d.percentage))
    }

    fn pick_device(&mut self, at: usize) -> Task<Message> {
        let Some(device) = self.devices().get(at).cloned() else {
            return Task::none();
        };
        self.at = at;
        self.on_battery_at = None;
        if device.staged.is_some() {
            // installed already: what is left is the restart
            let mut job = FwJob::new(device);
            job.result = Some(Ok(()));
            self.firmware = Some(job);
            self.step = Some(Page::Flashing);
            return Task::none();
        }
        if self.busy() || device.upgrade.is_none() || !device.supported {
            return Task::none();
        }
        if self.battery().is_some() || device.needs_power {
            self.on_battery_at = Some(self.battery().unwrap_or(0.));
            return Task::none();
        }
        self.ask(Question::Firmware(Box::new(device)))
    }

    fn flash(&mut self, device: fwupd::Device) -> Task<Message> {
        // the cable may have been pulled while the question was up
        if let Some(percent) = self.battery() {
            self.on_battery_at = Some(percent);
            self.step = Some(Page::Firmware);
            return Task::none();
        }
        let Some(version) = device.upgrade.as_ref().map(|u| u.version.clone()) else {
            return Task::none();
        };
        let args = fwupd::install_args(&device.id, &version);
        self.firmware = Some(FwJob::new(device));
        self.step = Some(Page::Flashing);
        Task::run(run::follow("fwupdmgr", args), Message::FwStep)
    }

    // ---- the yes ------------------------------------------------------------------------

    fn ask(&mut self, question: Question) -> Task<Message> {
        // the wait counts from the drawing, and the end has to come into view again
        self.consent.start();
        self.asked += 1;
        self.seen = false;
        self.asking = Some(Asking { question, yes: None });
        Task::none()
    }

    fn answer(&mut self, yes: bool) -> Task<Message> {
        // a focused button takes Enter and Space itself: not while one of them is held
        if yes && !(self.seen && self.consent.arm.may_click()) {
            return Task::none();
        }
        let Some(asking) = self.asking.take() else {
            return Task::none();
        };
        match asking.question {
            Question::App(app) => {
                if yes {
                    self.agreed.push(app.reference);
                } else {
                    self.refused.push(app.reference);
                }
                self.next_question()
            }
            Question::Firmware(device) => {
                if yes {
                    self.flash(*device)
                } else {
                    Task::none()
                }
            }
        }
    }

    // ---- keys ---------------------------------------------------------------------------

    fn key(&mut self, key: Key, mods: Modifiers, captured: bool, physical: Physical) -> Task<Message> {
        let plain = !mods.control() && !mods.alt() && !mods.logo();
        let letter = match &key {
            Key::Character(c) if plain && !captured => c.to_lowercase(),
            _ => String::new(),
        };
        let escape = plain && key == Key::Named(Named::Escape);
        let enter = plain && !captured && key == Key::Named(Named::Enter);
        self.consent.press(physical);
        if let Some(a) = &mut self.asking {
            if letter == "y" && self.seen {
                a.yes = Some(physical);
                return Task::none();
            }
            if escape || enter || letter == "n" {
                return self.answer(false);
            }
            // down the question: a yes waits for its end
            if letter == "y" || letter == "j" || (plain && key == Key::Named(Named::ArrowDown)) {
                return common::more(QUESTION);
            }
            return Task::none();
        }
        if escape {
            return self.back();
        }
        let down = letter == "j" || (plain && key == Key::Named(Named::ArrowDown));
        let up = letter == "k" || (plain && key == Key::Named(Named::ArrowUp));
        let page = self.page();
        let rows = match page {
            Page::Overview => self.sources().len(),
            Page::Apps => self.waiting_apps().len(),
            Page::Firmware => self.devices().len(),
            _ => 0,
        };
        if (down || up) && rows > 0 {
            self.at = if down {
                (self.at + 1).min(rows - 1)
            } else {
                self.at.min(rows - 1).saturating_sub(1)
            };
            return match page {
                Page::Apps => self.load_notes(),
                Page::Firmware => {
                    self.on_battery_at = None;
                    Task::none()
                }
                _ => Task::none(),
            };
        }
        if letter == "r" && matches!(page, Page::Overview | Page::Apps | Page::Firmware) {
            ask_service(updates::Command::Refresh);
            return Task::none();
        }
        match page {
            Page::Overview => match self.sources().get(self.at) {
                Some(Source::System) if enter => self.all_commits = !self.all_commits,
                Some(Source::System) if letter == "u" && !self.busy() && self.info.cakeos() => {
                    return Task::done(Message::Choose(Mode::Boot));
                }
                Some(Source::Apps) if enter => return Task::done(Message::Go(Page::Apps)),
                Some(Source::Apps) if letter == "u" => return Task::done(Message::UpdateAll),
                Some(Source::Firmware) if enter => return Task::done(Message::Go(Page::Firmware)),
                Some(Source::Firmware) if letter == "u" => {
                    // one thing to do is asked about here; more are chosen on their page
                    let open: Vec<usize> = (0..self.devices().len())
                        .filter(|&i| {
                            let d = &self.devices()[i];
                            d.staged.is_none() && d.upgrade.is_some() && d.supported
                        })
                        .collect();
                    self.step = Some(Page::Firmware);
                    self.at = open.first().copied().unwrap_or(0);
                    if let [one] = open[..] {
                        return Task::done(Message::Device(one));
                    }
                }
                _ => {}
            },
            Page::Apps => {
                if letter == "u" {
                    return Task::done(Message::UpdateOne(self.at));
                }
                if letter == "x" {
                    return Task::done(Message::RemoveUnused);
                }
            }
            Page::Firmware if letter == "u" || enter => return Task::done(Message::Device(self.at)),
            _ => {}
        }
        Task::none()
    }

    fn key_up(&mut self, physical: Physical) -> Task<Message> {
        let once = self.consent.release(&physical);
        let Some(a) = &mut self.asking else {
            return Task::none();
        };
        let is_yes = a.yes == Some(physical);
        if is_yes {
            a.yes = None;
        }
        if once && is_yes {
            self.answer(true)
        } else {
            Task::none()
        }
    }

    /// Tell the bar how far the install is, a percent at a time.
    fn tell_progress(&mut self) {
        let at = if self.apps.running() {
            Some(self.apps.fraction())
        } else if let Some(f) = self.firmware.as_ref().filter(|f| f.running()) {
            Some(f.fraction)
        } else if self.applying {
            let (total, done) = (self.log.drv_total(), self.log.drv_done());
            Some(if total == 0 {
                0.
            } else {
                done as f32 / total as f32
            })
        } else {
            None
        };
        let percent = at.map(|f| (f.clamp(0., 1.) * 100.) as u8);
        if percent != self.told {
            self.told = percent;
            ask_service(updates::Command::Installing(at));
        }
    }

    /// A check ended while the window is away: say so, now and then.
    fn notice(&mut self, before: &updates::State, ctx: &Ctx) -> Task<Message> {
        let now = support::now_ms() / 1000;
        let ended = before.checking && !self.info.checking;
        let playing =
            crate::panels::notify::fullscreen_on(&ctx.compositor, ctx.compositor.focused_output.as_deref());
        if !ended
            || self.info.count <= 0
            || !ctx.config.updates.enable_check
            || self.open
            || ctx.locking
            || playing
            || !notice::due(now)
        {
            return Task::none();
        }
        notice::shown(now);
        let (summary, body) = notice_words(&self.info);
        Task::perform(notice::offer(summary, body), Message::Offered)
    }

    fn handle(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        // nothing new starts, and nothing is agreed to, under the lock
        if ctx.locking
            && matches!(
                message,
                Message::Choose(_)
                    | Message::Submit
                    | Message::UpdateAll
                    | Message::UpdateOne(_)
                    | Message::Device(_)
                    | Message::Yes
                    | Message::RemoveUnused
            )
        {
            return Task::none();
        }
        match message {
            Message::Nop => {}
            Message::State(state) => {
                let before = std::mem::replace(&mut self.info, state);
                let rows = match self.page() {
                    Page::Overview => self.sources().len(),
                    Page::Apps => self.waiting_apps().len(),
                    Page::Firmware => self.devices().len(),
                    _ => 0,
                };
                self.at = self.at.min(rows.saturating_sub(1));
                if before.flatpak.at != self.info.flatpak.at {
                    self.notes.clear();
                }
                return self.notice(&before, ctx);
            }
            Message::Power(p) => self.power = p,
            Message::Polkit(up) => self.polkit = up,
            Message::CheckAgain => ask_service(updates::Command::Refresh),
            Message::Choose(mode) => {
                if self.busy() || !self.info.cakeos() {
                    return Task::none();
                }
                self.mode = mode;
                self.outcome = Outcome::None;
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
                if self.page() == Page::Updating {
                    let failed: Vec<App> = self.apps.failed().map(|(a, _)| a.clone()).collect();
                    return self.update_apps(failed);
                }
                self.outcome = Outcome::None;
                self.step = Some(Page::Overview);
            }
            Message::Go(page) => {
                self.step = Some(page);
                self.at = 0;
                self.on_battery_at = None;
                if page == Page::Apps {
                    return self.load_notes();
                }
            }
            Message::Select(at) => {
                self.at = at;
                self.on_battery_at = None;
                if self.page() == Page::Apps {
                    return self.load_notes();
                }
            }
            Message::UpdateAll => return self.update_apps(self.waiting_apps().to_vec()),
            Message::UpdateOne(i) => {
                let one = self.waiting_apps().get(i).cloned();
                return self.update_apps(one.into_iter().collect());
            }
            Message::Yes => return self.answer(true),
            Message::No => return self.answer(false),
            Message::Armed => {}
            Message::Drawn if self.asking.is_some() => {
                self.consent.arm.drawn();
                let wakes = crate::core::arm::DELAY + Duration::from_millis(20);
                return Task::perform(common::sleep(wakes), |_| Message::Armed);
            }
            Message::Drawn => {}
            Message::Seen(seen) => self.seen = seen,
            Message::Compared(reference, found) => {
                let current = self.apps.current.and_then(|i| self.apps.items.get(i));
                if current.is_some_and(|i| i.app.reference == reference) {
                    return self.install(found);
                }
            }
            Message::AppStep(Step::Line(line)) => self.apps.line(line),
            Message::AppStep(Step::Exit(code)) => {
                self.apps.exit(code);
                return self.advance();
            }
            Message::StopAfter => self.apps.stop_after = true,
            Message::Notes(reference, notes) => {
                self.notes.insert(reference, notes);
            }
            Message::Unused(unused) => self.unused = unused,
            Message::RemoveUnused => {
                if self.busy() || self.unused.is_empty() {
                    return Task::none();
                }
                self.removing = true;
                return Task::perform(remove_unused(self.unused.clone()), |_| Message::Removed);
            }
            Message::Removed => {
                self.removing = false;
                return self.look_for_unused();
            }
            Message::Device(i) => return self.pick_device(i),
            Message::FwStep(step) => {
                if let Some(f) = &mut self.firmware {
                    match step {
                        Step::Line(line) => f.line(line),
                        Step::Exit(code) => {
                            f.exit(code);
                            if !self.open {
                                self.unseen = Some(Page::Flashing);
                            }
                            ask_service(updates::Command::Check);
                        }
                    }
                }
            }
            Message::FwRequest(said) => {
                if let Some(f) = self.firmware.as_mut().filter(|f| f.running()) {
                    f.request = Some(said);
                }
            }
            Message::ShowLog => self.show_log = !self.show_log,
            Message::Browse(what) => {
                return Task::perform(support::run(what.into()), |_| Message::Nop);
            }
            Message::Offered(show) => {
                if show {
                    return self.set_open(true);
                }
            }
            Message::Key(key, mods, captured, physical) => {
                if self.open {
                    return self.key(key, mods, captured, physical);
                }
            }
            Message::KeyUp(physical) => {
                if self.open && !ctx.locking {
                    return self.key_up(physical);
                }
            }
        }
        Task::none()
    }
}

fn keys(event: iced::Event, status: event::Status, _: iced::window::Id) -> Option<Message> {
    match event {
        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key,
            modifiers,
            physical_key,
            ..
        }) => Some(Message::Key(
            key,
            modifiers,
            status == event::Status::Captured,
            physical_key,
        )),
        iced::Event::Keyboard(iced::keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyUp(physical_key))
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
        // a password dialog over this window needs the keyboard more than it does
        let keyboard = if self.open && !self.polkit {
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
        haiiro_iced::focus::walk(stack([
            // a click outside is a click on "later"; mid-update it hides the window
            common::veil(true, self.open.then_some(Message::Close)),
            iced::widget::container(window).center(Length::Fill).into(),
        ]))
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        let task = self.handle(message, ctx);
        self.tell_progress();
        task
    }

    fn event(&mut self, event: &Event, _: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.open = false;
            self.mapped = false;
            self.password.clear();
            self.asking = None;
            self.consent = Consent::default();
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        // always: the notification comes from here
        let mut subs = vec![crate::services::watch::<Updates>(ctx).map(Message::State)];
        if self.open {
            subs.push(crate::services::watch::<UPower>(ctx).map(Message::Power));
        }
        if self.firmware.as_ref().is_some_and(FwJob::running) {
            subs.push(Subscription::run(fwupd::requests).map(Message::FwRequest));
        }
        // only the agent that is already there: watching must not register one
        if self.busy() && Handle::<Polkit>::is_running() {
            subs.push(crate::services::watch::<Polkit>(ctx).map(|s| Message::Polkit(s.request.is_some())));
        }
        Subscription::batch(subs)
    }

    fn keys(&self, _: &Ctx) -> Subscription<Message> {
        if self.open {
            event::listen_with(keys)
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

#[cfg(test)]
impl Updater {
    /// Open, without asking the machine anything.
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
