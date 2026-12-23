//! `lock`: the lock screen, the QML shell's `Lock` (`LockScreen`, `LockContext`, `LockSurface`).
//!
//! - **Surfaces**: ext-session-lock through the core ([`Panel::session_lock`]): one lock
//!   surface per output, outputs plugged in while locked included. The core keeps the session
//!   locked until this panel lets go, which it does only on the authenticator's success
//!   ([`auth`]). No IPC call, shortcut, config change or Esc unlocks it.
//! - **Auth**: [`auth::Auth`] on PAM in a helper process ([`pam`]), and a second PAM
//!   conversation for fingerprints when fprintd knows the user's fingers (`LockContext`'s
//!   `fingerPam`). hecate-greetd's greeter reuses [`view`] and [`auth`] with its own backend.
//! - **Keys**: the view's [`view::KeyTrap`] takes every key on a lock surface and marks it
//!   captured, so the field needs no focus (no `Pixelate` focus race, R2 #3) and panels that
//!   listen to every window's keys see them as taken.
//! - **Without a keyboard**: a finger on the password opens the two-stick keyboard, and a pad
//!   walks the screen and types on it ([`entry`]). The pad comes on a stream of its own
//!   ([`gamepad::lock_events`]); nothing else hears it under the lock.
//! - **Senses**: who uses the microphone or the camera stays marked in the corner. A click or
//!   Alt+M mutes every microphone in use; letting one hear again waits for the unlock.
//! - **Sleep**: locks before the machine sleeps and on logind's `Lock` ([`sleep`]).
//! - **Restart**: a file in `$XDG_RUNTIME_DIR` says the session is locked; a shell started
//!   while it exists (after a crash: hecate keeps the session locked) locks again at once.
//!
//! IPC: `lock activate`, `lock focus`; shortcuts `lock`, `lockFocus`.

mod arrange;
pub mod auth;
pub mod clear;
pub mod entry;
pub mod greeter;
pub mod idle;
pub mod pam;
pub mod secret;
pub mod sleep;
pub mod view;
pub mod words;

use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use haiiro_iced::iced;
use iced::keyboard::key::{Named, Physical};
use iced::keyboard::{Key, Modifiers};
use iced::{Element, Subscription, Task};

use crate::core::arm::Held;
use crate::core::panel::{Answer, Ctx, Event, LockEvent, Panel};
use crate::core::surfaces::SurfaceKey;
use crate::ipc::Checked;
use crate::panels::bar::fmt::{Now, qt_format};
use crate::panels::bar::senses;
use crate::panels::common;
use crate::services::gamepad;
use crate::services::privacy::{self, Privacy};
use crate::services::{Handle, schedule};
use crate::services::{mpris, notifications, upower};
use auth::{Auth, Backend, Effect, Outcome, Target};
use clear::{ClearTimer, RanOut};
use entry::{Do, Entry, Reach, Way};
use haiiro_iced::pad::keyboard;
use view::{KeyPress, Portrait};

/// Seconds after the last keystroke before the field clears (`passwordClearTimer`).
pub const CLEAR_AFTER: Duration = Duration::from_secs(10);
/// Fingerprint attempts in a row that fail before it stops retrying (a reader that is gone
/// would otherwise retry forever).
pub const FINGER_TRIES: u32 = 5;
/// How long after hecate refused to give back the lock of a shell that died before it is asked
/// again: doubling from the first to the most, for as long as another locker holds it.
const RELOCK_FIRST: Duration = Duration::from_secs(1);
const RELOCK_MOST: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub enum Message {
    Key(KeyPress),
    /// A key let go: what tells a held key from a new press ([`Held`]).
    KeyUp(Physical),
    /// The keyboard came to this surface or left it: the keys that were down are let go elsewhere.
    KeyboardMoved,
    Modifiers(Modifiers),
    /// An event of password conversation `serial`.
    Auth(u64, auth::Event),
    /// An event of fingerprint conversation `serial`.
    Finger(u64, auth::Event),
    FingersEnrolled(bool),
    /// The clear timer of generation `n` ran out.
    Expire(u64),
    Tick,
    Arm(Target),
    Suspend,
    Media(mpris::Command),
    MediaState(Arc<mpris::State>),
    Power(Arc<upower::State>),
    Notes(Arc<notifications::State>),
    Senses(Arc<privacy::State>),
    /// Mute every microphone a program hears now.
    MuteMicrophones,
    Logind(sleep::Sleep),
    /// Ask again for the lock of a shell that died while locked.
    Relock,
    /// Retry the fingerprint after a failure.
    FingerRetry(u64),
    /// A user chip was clicked (the greeter's; the lock shows none).
    PickUser(String),
    /// A session chip was clicked (the greeter's).
    PickSession(String),
    /// A finger landed on the screen (true) or left it; what it landed on comes after.
    Touch(bool),
    /// The password line was pressed: a finger opens the keyboard, a click does nothing.
    Field,
    /// A key of the keyboard on the screen. What it types is never logged.
    Tap(keyboard::Tap),
    Pad(gamepad::PadEvent),
    /// The user's picture, read anew.
    Portrait(Option<Portrait>),
    /// The accessibility button, and a line of its list (the greeter's).
    OpenAccess,
    Access(usize),
    /// The scheduler's state: an alarm may be ringing.
    Schedule(Arc<schedule::State>),
    /// The ringing window's button.
    SnoozeAlarm,
}

impl Message {
    /// Sent by something on the screen that was clicked or touched.
    fn is_press(&self) -> bool {
        matches!(
            self,
            Message::Arm(_)
                | Message::Suspend
                | Message::Media(_)
                | Message::MuteMicrophones
                | Message::PickUser(_)
                | Message::PickSession(_)
                | Message::Field
                | Message::Tap(_)
                | Message::OpenAccess
                | Message::Access(_)
                | Message::SnoozeAlarm
        )
    }
}

/// The fingerprint conversation.
#[derive(Default)]
struct Finger {
    /// fprintd knows a finger of this user.
    enrolled: bool,
    serial: u64,
    answers: Option<futures::channel::mpsc::UnboundedSender<Option<secret::Secret>>>,
    failures: u32,
}

pub struct Lock {
    /// The session lock is wanted (until authenticated).
    want: bool,
    /// The compositor confirmed it.
    locked: bool,
    pub auth: Auth,
    answers: Option<futures::channel::mpsc::UnboundedSender<Option<secret::Secret>>>,
    backend: Arc<dyn Backend>,
    finger_backend: Option<Arc<dyn Backend>>,
    finger: Finger,
    ctrl: bool,
    entry: Entry,
    /// A finger is on the screen.
    touching: bool,
    portrait: Option<Portrait>,
    down: Held,
    clear: ClearTimer,
    now: Now,
    /// When the lock came up, in minutes since the epoch.
    locked_at: i64,
    media: Option<Arc<mpris::State>>,
    power: Option<Arc<upower::State>>,
    notes: Option<Arc<notifications::State>>,
    senses: Arc<privacy::State>,
    layouts: Option<hecate_ipc::KeyboardLayouts>,
    schedule: Arc<schedule::State>,
    /// Where an answer to a ringing alarm goes.
    alarm_commands: Arc<dyn Fn(schedule::Command) + Send + Sync>,
    pub user: String,
    pub host: String,
    /// Where "the session is locked" is kept across a crash.
    flag: PathBuf,
    started: bool,
    /// Taking back the lock of a shell that died while locked, and how often hecate said no
    /// (another locker took over meanwhile). `None`: not doing that.
    relock: Option<u32>,
}

impl Default for Lock {
    fn default() -> Self {
        Lock::new(
            Arc::new(pam::Pam::new(pam::password_service(), None)),
            pam::finger_service().map(|(s, dir)| Arc::new(pam::Pam::new(s, dir)) as Arc<dyn Backend>),
        )
    }
}

impl Lock {
    pub fn new(backend: Arc<dyn Backend>, finger_backend: Option<Arc<dyn Backend>>) -> Lock {
        Lock {
            want: false,
            locked: false,
            auth: Auth::default(),
            answers: None,
            backend,
            finger_backend,
            finger: Finger::default(),
            ctrl: false,
            entry: Entry::default(),
            touching: false,
            portrait: None,
            down: Held::until_released(),
            clear: ClearTimer::default(),
            now: Now::local(),
            locked_at: 0,
            media: None,
            power: None,
            notes: None,
            senses: Default::default(),
            layouts: None,
            schedule: Arc::default(),
            alarm_commands: Arc::new(|c| Handle::<schedule::Schedule>::get().send(c)),
            user: account().unwrap_or_else(uid),
            host: hostname(),
            flag: flag_path(),
            started: false,
            relock: None,
        }
    }

    pub fn wants_lock(&self) -> bool {
        self.want
    }

    /// `lock activate`: lock unless locked.
    pub fn activate(&mut self, ctx: &Ctx) -> Task<Message> {
        if self.want {
            return Task::none();
        }
        tracing::info!("lock: locking");
        self.want = true;
        // Up only once hecate confirms this lock.
        self.locked = false;
        self.auth.reset();
        self.auth.failed = false;
        self.auth.failure = None;
        self.auth.failures = 0;
        self.auth.keep_password = ctx.config.lock.security.unlock_keyring;
        self.now = Now::local();
        self.locked_at = minutes_now();
        self.finger.failures = 0;
        self.found_account(account());
        self.down = Held::until_released();
        if let Some(dir) = self.flag.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&self.flag, b"") {
            tracing::warn!("lock: {}: {e}", self.flag.display());
        }
        self.entry = Entry::default();
        self.touching = false;
        // The one from last time shows until this is read.
        portrait(std::env::home_dir().unwrap_or_default()).map(Message::Portrait)
    }

    /// A lookup that fails (no free descriptor, a directory service that is down) keeps the name
    /// found before: with the wrong one the right password is refused.
    fn found_account(&mut self, name: Option<String>) {
        match name {
            Some(name) => self.user = name,
            None => tracing::warn!("lock: the account lookup failed, still {}", self.user),
        }
    }

    /// Nothing left to take back: another locker unlocked the session.
    fn relocked(&mut self, why: &str) {
        if self.relock.take().is_some() {
            tracing::info!("lock: {why}, not locking again");
            let _ = std::fs::remove_file(&self.flag);
        }
    }

    /// The one key a ringing alarm takes: Esc snoozes it, and what was typed stays. Every
    /// other key is the password's.
    fn alarm_key(&mut self, press: &KeyPress) -> bool {
        press.key == Key::Named(Named::Escape) && self.snooze_alarm()
    }

    /// Snooze the alarm the lock shows, if one rings. Stopping it needs the password.
    fn snooze_alarm(&self) -> bool {
        let Some(ring) = self.schedule.loud().next() else {
            return false;
        };
        (self.alarm_commands)(schedule::Command::Snooze(ring.id));
        true
    }

    fn key(&mut self, press: KeyPress, ctx: &Ctx) -> Task<Message> {
        self.ctrl = press.modifiers.control();
        let counts = press.counts(&mut self.down);
        if !counts || self.entry.echoes_key(&press.physical) || self.alarm_key(&press) {
            return Task::none();
        }
        let m = press.modifiers;
        // Alt, because a bare letter is the password's
        if let Key::Character(c) = press.key.as_ref()
            && c.eq_ignore_ascii_case("m")
            && m.alt()
            && !m.control()
            && !m.logo()
        {
            self.mute();
            return Task::none();
        }
        if press.does_something() {
            self.entry.typed();
        }
        let effect = match press.key.as_ref() {
            Key::Named(Named::Escape) => self.back(),
            Key::Named(Named::Backspace) => {
                self.auth.backspace();
                Effect::None
            }
            Key::Named(Named::Enter) => self.auth.submit(press.modifiers.control()),
            _ => {
                if let Some(t) = press.text.as_deref()
                    && !m.control()
                    && !m.alt()
                    && !m.logo()
                {
                    self.auth.type_text(t);
                }
                Effect::None
            }
        };
        self.then(effect, ctx)
    }

    /// Esc: an empty field, or out of a question the authenticator asked.
    fn back(&mut self) -> Effect {
        if let auth::Phase::Asked { .. } = self.auth.phase {
            return self.auth.cancel();
        }
        self.auth.clear();
        Effect::None
    }

    fn then(&mut self, effect: Effect, ctx: &Ctx) -> Task<Message> {
        let timer = self.restart_clear_timer();
        Task::batch([timer, self.apply(effect, ctx)])
    }

    /// What a finger or a pad meant: the same as the key or the button it stands for.
    fn act(&mut self, what: Do, ctx: &Ctx) -> Task<Message> {
        let effect = match what {
            Do::Type(t) => {
                self.auth.type_text(&t);
                Effect::None
            }
            Do::Backspace => {
                self.auth.backspace();
                Effect::None
            }
            Do::Submit => self.auth.submit(false),
            // Esc's first answer is an alarm's.
            Do::Back if self.snooze_alarm() => Effect::None,
            Do::Back => self.back(),
            Do::Power(0) => return suspend(),
            Do::Power(1) => return self.power(Target::Reboot, ctx),
            Do::Power(_) => return self.power(Target::Poweroff, ctx),
            // One user, one session.
            Do::User(_) | Do::Session(_) => Effect::None,
        };
        self.then(effect, ctx)
    }

    fn power(&mut self, target: Target, ctx: &Ctx) -> Task<Message> {
        if !ctx.config.lock.security.require_password_to_power {
            // `requirePasswordToPower` off: the button does it at once, as in QML.
            return self.unlocked(target, false, None, ctx);
        }
        self.auth.arm(target);
        self.restart_clear_timer()
    }

    /// The microphones a program hears now, to mute. Nothing here lets one hear again.
    fn silence(&self) -> Option<privacy::Command> {
        let live = self.senses.live_sources();
        (!live.is_empty()).then_some(privacy::Command::End(privacy::End::Mute(live)))
    }

    fn mute(&self) {
        if let Some(c) = self.silence() {
            crate::services::Handle::<Privacy>::get().send(c);
        }
    }

    fn restart_clear_timer(&mut self) -> Task<Message> {
        let generation = self.clear.restart();
        Task::perform(common::sleep(CLEAR_AFTER), move |_| Message::Expire(generation))
    }

    /// Do what the machine says.
    fn apply(&mut self, effect: Effect, ctx: &Ctx) -> Task<Message> {
        match effect {
            Effect::None => Task::none(),
            Effect::Start(serial) => {
                // A password goes first: the fingerprint conversation stops (`stopFingerPam`).
                self.stop_finger();
                let conversation = self.backend.start(&self.user);
                self.answers = Some(conversation.answers);
                Task::run(conversation.events, move |e| Message::Auth(serial, e))
            }
            Effect::Answer(secret) => {
                if let Some(a) = &self.answers {
                    let _ = a.unbounded_send(Some(secret));
                }
                Task::none()
            }
            Effect::Cancel => {
                self.answers = None;
                Task::none()
            }
            Effect::Unlocked {
                target,
                keep_awake,
                password,
            } => self.unlocked(target, keep_awake, password, ctx),
        }
    }

    /// Authenticated: unlock, or shut down or reboot (still locked, as in QML).
    fn unlocked(
        &mut self,
        target: Target,
        keep_awake: bool,
        password: Option<secret::Secret>,
        ctx: &Ctx,
    ) -> Task<Message> {
        self.answers = None;
        self.stop_finger();
        match target {
            Target::Poweroff => {
                crate::panels::launcher::apps::sh("systemctl poweroff || loginctl poweroff");
                return Task::none();
            }
            Target::Reboot => {
                crate::panels::launcher::apps::sh("reboot || loginctl reboot");
                return Task::none();
            }
            Target::Unlock => {}
        }
        tracing::info!("lock: authenticated, unlocking");
        self.want = false;
        // The core unlocks without a lock event: forget the confirmation here, or the next
        // sleep would let its inhibitor go before the new lock is up.
        self.locked = false;
        let _ = std::fs::remove_file(&self.flag);
        if let Some(p) = password
            && ctx.config.lock.security.unlock_keyring
        {
            unlock_keyring(p);
        }
        if keep_awake {
            crate::services::Handle::<crate::services::idle::Idle>::get()
                .send(crate::services::idle::Command::Inhibit(Some(true)));
        }
        Task::none()
    }

    fn start_finger(&mut self) -> Task<Message> {
        if !self.locked || !self.finger.enrolled || self.finger.answers.is_some() || self.auth.busy() {
            return Task::none();
        }
        if self.finger.failures >= FINGER_TRIES {
            return Task::none();
        }
        let Some(backend) = self.finger_backend.clone() else {
            return Task::none();
        };
        self.finger.serial += 1;
        let serial = self.finger.serial;
        let conversation = backend.start(&self.user);
        self.finger.answers = Some(conversation.answers);
        Task::run(conversation.events, move |e| Message::Finger(serial, e))
    }

    fn stop_finger(&mut self) {
        // Dropping the sender kills the helper.
        self.finger.answers = None;
        self.finger.serial += 1;
    }

    fn finger_event(&mut self, serial: u64, event: auth::Event, ctx: &Ctx) -> Task<Message> {
        if serial != self.finger.serial || !self.want {
            return Task::none();
        }
        match event {
            auth::Event::Done(Outcome::Success) => {
                tracing::info!("lock: fingerprint matched");
                let target = self.auth.target;
                self.auth.cancel();
                self.auth.reset();
                self.unlocked(target, false, None, ctx)
            }
            auth::Event::Done(Outcome::Failure(why)) => {
                self.finger.answers = None;
                self.finger.failures += 1;
                tracing::debug!("lock: fingerprint: {why}");
                let serial = self.finger.serial;
                Task::perform(common::sleep(Duration::from_secs(2)), move |_| {
                    Message::FingerRetry(serial)
                })
            }
            // pam_fprintd asks nothing; anything it asks gets no answer.
            auth::Event::Prompt { .. } => {
                if let Some(a) = &self.finger.answers {
                    let _ = a.unbounded_send(None);
                }
                Task::none()
            }
            auth::Event::Info(_) | auth::Event::Error(_) => Task::none(),
        }
    }

    /// The minute shown, for "locked 4 minutes ago".
    fn locked_minutes(&self) -> i64 {
        (minutes_now() - self.locked_at).max(0)
    }

    /// Everything the view shows, as strings, for [`view::view`] and the stamp.
    pub fn shown(&self, ctx: &Ctx) -> view::Shown {
        let words = words::of(&self.auth);
        let ringing = self.schedule.loud().next().is_some();
        let cfg = &ctx.config;
        let media = self
            .media
            .as_ref()
            .filter(|_| cfg.lock.show_media)
            .and_then(|m| m.active())
            .map(|p| view::Media {
                words: if p.track.artist.is_empty() {
                    format!("♪ {}", p.track.title)
                } else {
                    format!("♪ {} — {}", p.track.title, p.track.artist)
                },
                playing: p.is_playing(),
                can_previous: p.can_go_previous,
                can_toggle: p.can_toggle(),
                can_next: p.can_go_next,
            });
        let battery = self
            .power
            .as_ref()
            .and_then(|p| p.battery().cloned())
            .map(|b| view::Battery {
                charging: b.state == upower::Charge::Charging,
                percent: b.percentage.round() as i64,
                low: b.state != upower::Charge::Charging && b.percentage <= cfg.battery.low as f64,
            });
        let notes = self
            .notes
            .as_ref()
            .map(|n| {
                n.on_lock(
                    &notifications::rules::Rules::new(cfg),
                    crate::panels::widgets::time::now_ms(),
                )
            })
            .unwrap_or_default();
        let hint = if self.auth.busy() {
            "checking…".to_owned()
        } else if words.asks {
            "enter: next · esc: back".to_owned()
        } else if self.entry.way == Way::Touch && self.auth.target == Target::Unlock && !ringing {
            "tap the password to type".to_owned()
        } else {
            match self.auth.target {
                Target::Poweroff => "enter to shut down".into(),
                Target::Reboot => "enter to reboot".into(),
                Target::Unlock if self.ctrl => "enter to unlock and keep the screen awake".into(),
                Target::Unlock if ringing => "unlock to stop the alarm".into(),
                Target::Unlock
                    if self.finger.enrolled
                        && self.finger_backend.is_some()
                        && self.auth.typed.is_empty() =>
                {
                    "touch the fingerprint reader · or type your password".into()
                }
                Target::Unlock => "enter to unlock · esc to clear".into(),
            }
        };
        let minutes = self.locked_minutes();
        let alarm = self.schedule.loud().next().map(|r| view::Alarm {
            time: r.time(),
            label: r.label.clone(),
            snooze_minutes: cfg.schedule.alarm_snooze.clamp(1, 120),
        });
        view::Shown {
            time: qt_format(&self.now, &cfg.time.format),
            date: qt_format(&self.now, "dddd, d MMMM").to_lowercase(),
            status: if words.status.is_empty() {
                "The screen is locked. It waits for you.".into()
            } else {
                words.status
            },
            who: Some(&cfg.profile.display_name)
                .filter(|n| !n.is_empty())
                .unwrap_or(&self.user)
                .clone(),
            portrait: self.portrait.clone(),
            user: self.user.clone(),
            host: self.host.clone(),
            locked: if minutes < 1 {
                "locked just now".into()
            } else if minutes == 1 {
                "locked 1 minute ago".into()
            } else {
                format!("locked {minutes} minutes ago")
            },
            prompt: words.prompt,
            typed: words.typed,
            // With the keyboard on the screen the keys say what they type.
            caps_lock: ctx.compositor.caps_lock && words.secret && self.entry.way == Way::Keys,
            secret: words.secret,
            before: words.before,
            after: words.after,
            asks: words.asks,
            busy: words.busy,
            hint,
            info: words.info,
            failed: words.failed,
            // A failed attempt is always "That's not it."; the greeter shows greetd's words.
            failure: words.failure.filter(|_| words.asks),
            advice: words.advice,
            target: self.auth.target,
            require_password_to_power: cfg.lock.security.require_password_to_power,
            media,
            layout: self
                .layouts
                .as_ref()
                .and_then(|l| l.names.get(l.current_idx as usize))
                .map(|n| crate::panels::bar::layout_code(n))
                .unwrap_or_default(),
            battery,
            unread: notes.more,
            recent: notes.lines,
            senses: senses::entries(
                &self.senses.uses,
                &[],
                &Default::default(),
                &Default::default(),
                std::time::Instant::now(),
            ),
            can_mute: self.silence().is_some(),
            reduced_motion: common::reduced_motion(ctx),
            users: Vec::new(),
            sessions: Vec::new(),
            alarm,
            leaving: false,
            unveiled: false,
            distro_mark: false,
            stranger: false,
            access: None,
        }
    }
}

/// The picture in `home`, read and dithered off the UI thread.
fn portrait(home: PathBuf) -> Task<Option<Portrait>> {
    Task::perform(
        async move {
            crate::services::hub::runtime()
                .spawn_blocking(move || Portrait::load(&home))
                .await
                .ok()
                .flatten()
        },
        |p| p,
    )
}

fn suspend() -> Task<Message> {
    crate::panels::launcher::apps::sh("systemctl suspend || loginctl suspend");
    Task::none()
}

/// The pad's kind, for the glyphs on the keyboard.
fn pad_kind(pad: gamepad::PadId) -> haiiro_iced::pad::Kind {
    use crate::services::Handle;
    if !Handle::<gamepad::Gamepad>::is_running() {
        return haiiro_iced::pad::Kind::default();
    }
    let state = Handle::<gamepad::Gamepad>::get().state();
    let kind = state.pads.iter().find(|p| p.id == pad).map(|p| p.kind);
    kind.map_or(haiiro_iced::pad::Kind::default(), crate::panels::pad::kit_kind)
}

/// `$XDG_RUNTIME_DIR/hecate-shell/locked`: there while the session is locked.
fn flag_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("hecate-shell").join("locked")
}

/// The account the lock authenticates: the one this process runs as, by its uid. `$USER` is
/// whatever the environment says.
fn account() -> Option<String> {
    // SAFETY: getuid never fails.
    crate::services::polkit::user_name(unsafe { libc::getuid() })
}

/// The uid as a name, when it has none: PAM turns it down.
fn uid() -> String {
    // SAFETY: getuid never fails.
    unsafe { libc::getuid() }.to_string()
}

fn minutes_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64 / 60)
}

/// The machine's name: the kernel's hostname, else `/etc/hostname`, else the system's
/// os-release `ID` (`nixos`, `arch`), else `localhost`. Never a distribution's name the shell
/// assumes.
fn hostname() -> String {
    let read = |p: &str| {
        std::fs::read_to_string(p)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    };
    let os_release = || {
        let text = std::fs::read_to_string("/etc/os-release")
            .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        os_release_id(&text)
    };
    pick_host(
        &read("/proc/sys/kernel/hostname"),
        &read("/etc/hostname"),
        os_release,
    )
}

fn pick_host(kernel: &str, etc: &str, os_release: impl FnOnce() -> String) -> String {
    [kernel, etc]
        .into_iter()
        .find(|h| !h.is_empty() && *h != "(none)")
        .map(str::to_owned)
        .unwrap_or_else(|| {
            Some(os_release())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "localhost".into())
        })
}

/// `ID=` of an os-release file, quotes taken off.
fn os_release_id(text: &str) -> String {
    text.lines()
        .find_map(|l| l.strip_prefix("ID="))
        .map(|v| v.trim().trim_matches(|c| c == '"' || c == '\'').to_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod host_tests {
    use super::*;

    #[test]
    fn the_kernel_name_wins() {
        assert_eq!(pick_host("box", "other", || "nixos".into()), "box");
    }

    #[test]
    fn an_unnamed_machine_falls_back_to_the_system_not_a_distribution() {
        assert_eq!(pick_host("", "", || "arch".into()), "arch");
        assert_eq!(pick_host("(none)", "etc-name", || "arch".into()), "etc-name");
        assert_eq!(pick_host("", "", String::new), "localhost");
    }

    #[test]
    fn os_release_id_drops_quotes() {
        assert_eq!(os_release_id("NAME=NixOS\nID=\"nixos\"\nID_LIKE=x"), "nixos");
        assert_eq!(os_release_id("ID=arch"), "arch");
        assert_eq!(os_release_id("NAME=x"), "");
    }
}

/// `scripts/keyring/unlock.sh`, with the password on its stdin (not in its environment, where
/// QML put it). Zeroed once written.
fn unlock_keyring(password: secret::Secret) {
    let script = crate::services::claude::bridge::script("keyring/unlock.sh");
    crate::services::hub::runtime().spawn(async move {
        use tokio::io::AsyncWriteExt;
        let child = tokio::process::Command::new("bash")
            .arg(&script)
            .env_remove("UNLOCK_PASSWORD")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                tracing::debug!("lock: keyring: {e}");
                return;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let mut line = Vec::with_capacity(password.as_bytes().len() + 1);
            line.extend_from_slice(password.as_bytes());
            line.push(b'\n');
            drop(password);
            let _ = stdin.write_all(&line).await;
            zeroize::Zeroize::zeroize(&mut line);
        }
        let _ = child.wait().await;
    });
}

/// fprintd knows a finger of `user` (`fprintd-list`, as `LockContext` asks).
async fn fingers_enrolled(user: String) -> bool {
    let out = crate::services::hub::runtime()
        .spawn(async move {
            tokio::process::Command::new("fprintd-list")
                .arg(user)
                .stderr(std::process::Stdio::null())
                .output()
                .await
        })
        .await;
    match out {
        Ok(Ok(o)) => String::from_utf8_lossy(&o.stdout).contains("Fingerprints for user"),
        _ => false,
    }
}

impl Panel for Lock {
    type Message = Message;

    fn name(&self) -> &'static str {
        "lock"
    }

    fn session_lock(&self) -> bool {
        self.want
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        view::view(self.shown(ctx), &self.entry)
    }

    fn stamp(&self, _: &SurfaceKey, ctx: &Ctx) -> Option<u64> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.shown(ctx).hash(&mut h);
        self.entry.drawn().hash(&mut h);
        Some(h.finish())
    }

    fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        if message.is_press() && !self.touching && self.entry.echoes() {
            return Task::none();
        }
        match message {
            Message::Key(press) => {
                if !self.want {
                    return Task::none();
                }
                self.key(press, ctx)
            }
            Message::Modifiers(m) => {
                self.ctrl = m.control();
                Task::none()
            }
            Message::Auth(serial, event) => {
                let failed_before = self.auth.failures;
                let effect = self.auth.event(serial, event);
                let mut tasks = vec![self.apply(effect, ctx)];
                if self.auth.phase == auth::Phase::Idle {
                    self.answers = None;
                }
                let failed = self.auth.failures > failed_before;
                if failed || matches!(self.auth.phase, auth::Phase::Asked { .. }) {
                    self.entry.again();
                }
                if failed {
                    tracing::info!("lock: authentication failed ({} so far)", self.auth.failures);
                    // `tryFingerUnlock` after a failed password.
                    self.finger.failures = 0;
                    tasks.push(self.start_finger());
                }
                Task::batch(tasks)
            }
            Message::Finger(serial, event) => self.finger_event(serial, event, ctx),
            Message::FingerRetry(serial) => {
                if serial == self.finger.serial {
                    self.start_finger()
                } else {
                    Task::none()
                }
            }
            Message::FingersEnrolled(on) => {
                self.finger.enrolled = on;
                self.start_finger()
            }
            Message::Expire(generation) => match self.clear.ran_out(generation) {
                RanOut::Before => Task::none(),
                RanOut::Look => {
                    let look = common::sleep(clear::LOOK);
                    Task::perform(look, move |_| Message::Expire(generation))
                }
                RanOut::Now => {
                    self.auth.expire();
                    Task::none()
                }
            },
            Message::Tick => {
                self.now = Now::local();
                Task::none()
            }
            Message::Arm(target) => self.power(target, ctx),
            Message::Suspend => suspend(),
            Message::Media(cmd) => {
                crate::services::Handle::<mpris::Mpris>::get().send(cmd);
                Task::none()
            }
            Message::MediaState(s) => {
                self.media = Some(s);
                Task::none()
            }
            Message::Power(s) => {
                self.power = Some(s);
                Task::none()
            }
            Message::Notes(s) => {
                self.notes = Some(s);
                Task::none()
            }
            Message::Senses(s) => {
                self.senses = s;
                Task::none()
            }
            Message::MuteMicrophones => {
                self.mute();
                Task::none()
            }
            Message::Logind(sleep::Sleep::Preparing) => {
                if !sleep::lock_before_sleep(&ctx.config) {
                    // `idle.lock` = 0 and `lock.beforeSleep` off: the one way to sleep unlocked.
                    sleep::release();
                    return Task::none();
                }
                let task = self.activate(ctx);
                if self.locked {
                    sleep::release();
                }
                task
            }
            Message::Logind(sleep::Sleep::LockRequested) => self.activate(ctx),
            Message::Logind(sleep::Sleep::Woke) => Task::none(),
            Message::Relock => {
                if self.relock.is_none() || self.want {
                    return Task::none();
                }
                if ctx.compositor.lock_known && !ctx.compositor.session_locked {
                    self.relocked("the other locker unlocked the session");
                    return Task::none();
                }
                self.activate(ctx)
            }
            Message::KeyboardMoved => {
                self.down.clear();
                self.entry.keys_left();
                Task::none()
            }
            Message::KeyUp(key) => {
                self.down.release(&key);
                self.entry.key_up(&key);
                Task::none()
            }
            // The greeter's; the lock has none.
            Message::PickUser(_) | Message::PickSession(_) | Message::OpenAccess | Message::Access(_) => {
                Task::none()
            }
            Message::Touch(on) => {
                self.touching = on;
                Task::none()
            }
            Message::Field => {
                if self.touching && self.want {
                    self.entry.touched();
                }
                Task::none()
            }
            Message::Tap(tap) => match self.entry.tap(tap) {
                Some(what) if self.want => self.act(what, ctx),
                _ => Task::none(),
            },
            Message::Pad(ev) => {
                if !self.want {
                    return Task::none();
                }
                self.entry.set_kind(pad_kind(ev.pad));
                let input = crate::panels::pad::kit_input(ev.input);
                self.entry.hears(input, ev.at);
                let meant = self.entry.pad(input, ev.at, Reach::default());
                Task::batch(
                    meant
                        .into_iter()
                        .map(|what| self.act(what, ctx))
                        .collect::<Vec<_>>(),
                )
            }
            Message::Portrait(p) => {
                self.portrait = p;
                Task::none()
            }
            Message::Schedule(s) => {
                self.schedule = s;
                Task::none()
            }
            Message::SnoozeAlarm => {
                self.snooze_alarm();
                Task::none()
            }
        }
    }

    fn lock_event(&mut self, event: LockEvent, _: &Ctx) -> Task<Message> {
        match event {
            LockEvent::Locked => {
                self.locked = true;
                self.relock = None;
                // Locked before the machine sleeps: let it (an ordinary lock keeps the
                // inhibitor for the next sleep).
                sleep::locked();
                let user = self.user.clone();
                Task::perform(fingers_enrolled(user), Message::FingersEnrolled)
            }
            LockEvent::Denied | LockEvent::Finished => {
                tracing::warn!("lock: the compositor {event:?} the lock");
                self.want = false;
                self.locked = false;
                self.answers = None;
                self.auth.cancel();
                self.stop_finger();
                // The session this shell came back to is still locked, by a locker that took
                // over. If that one goes without unlocking, nobody draws a lock screen: keep
                // the flag and keep asking.
                if event == LockEvent::Denied
                    && let Some(tries) = &mut self.relock
                {
                    let wait = RELOCK_FIRST * 2u32.pow((*tries).min(3));
                    *tries += 1;
                    return Task::perform(common::sleep(wait.min(RELOCK_MOST)), |_| Message::Relock);
                }
                self.relock = None;
                let _ = std::fs::remove_file(&self.flag);
                Task::none()
            }
        }
    }

    fn event(&mut self, event: &Event, ctx: &Ctx) -> Task<Message> {
        match event {
            Event::Enabled(true) if !self.started => {
                self.started = true;
                // A shell that died while locked left the session locked: lock again.
                let relock = self.flag.exists();
                let at_start = ctx.config.lock.launch_on_startup && new_compositor_instance();
                self.relock = relock.then_some(0);
                if relock || at_start {
                    tracing::info!(
                        "lock: locking at start ({})",
                        if relock { "was locked" } else { "launchOnStartup" }
                    );
                    return self.activate(ctx);
                }
                Task::none()
            }
            Event::Enabled(false) => {
                self.started = false;
                Task::none()
            }
            Event::Compositor(e) => {
                match &**e {
                    hecate_ipc::Event::LockChanged { locked: false } if !self.want => {
                        self.relocked("the session was unlocked");
                    }
                    hecate_ipc::Event::KeyboardLayoutsChanged { keyboard_layouts } => {
                        self.layouts = Some(keyboard_layouts.clone());
                    }
                    hecate_ipc::Event::KeyboardLayoutSwitched { idx } => {
                        if let Some(l) = &mut self.layouts {
                            l.current_idx = *idx;
                        }
                    }
                    _ => {}
                }
                Task::none()
            }
            Event::Config => {
                self.auth.keep_password = ctx.config.lock.security.unlock_keyring;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        let mut subs = vec![sleep::watch().map(Message::Logind)];
        if self.want {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick));
            subs.push(crate::services::watch::<upower::UPower>(ctx).map(Message::Power));
            subs.push(crate::services::watch::<Privacy>(ctx).map(Message::Senses));
            if ctx.config.lock.show_media {
                subs.push(crate::services::watch::<mpris::Mpris>(ctx).map(Message::MediaState));
            }
            if ctx.config.lock.notifications != "none" {
                subs.push(crate::services::watch::<notifications::Notifications>(ctx).map(Message::Notes));
            }
            if ctx.config.gamepad.enable {
                subs.push(gamepad::lock_events().map(Message::Pad));
            }
            // Whoever holds the scheduler runs it; the lock never starts it.
            if Handle::<schedule::Schedule>::is_running() {
                subs.push(crate::services::watch::<schedule::Schedule>(ctx).map(Message::Schedule));
            }
        }
        Subscription::batch(subs)
    }

    fn targets(&self) -> &'static [&'static str] {
        &["lock"]
    }

    fn ipc(&mut self, call: &Checked, ctx: &Ctx) -> Answer<Message> {
        match call.function() {
            "activate" => Answer::ok(self.activate(ctx)),
            // Keys reach the lock without focus; nothing to re-focus.
            "focus" => Answer::ok(Task::none()),
            _ => Answer::Pass,
        }
    }

    fn shortcuts(&self) -> &'static [&'static str] {
        &["lock", "lockFocus"]
    }

    fn shortcut(&mut self, name: &str, pressed: bool, ctx: &Ctx) -> Task<Message> {
        match (name, pressed) {
            ("lock", true) => self.activate(ctx),
            _ => Task::none(),
        }
    }
}

/// Whether this hecate started after the last shell that ran under it (`Persistent`'s
/// `isNewHyprlandInstance`): the compositor's socket path is remembered in the runtime dir.
fn new_compositor_instance() -> bool {
    let Ok(socket) = std::env::var("HECATE_SOCKET") else {
        return false;
    };
    let seen = flag_path().with_file_name("compositor");
    let old = std::fs::read_to_string(&seen).unwrap_or_default();
    let _ = std::fs::write(&seen, &socket);
    old != socket
}

#[cfg(test)]
mod tests;
