//! The notification server (`org.freedesktop.Notifications`, spec 1.2), replacing Quickshell's
//! `NotificationServer` and `services/Notifications.qml`. The rules are in [`store`].
//!
//! It asks for the bus name with queueing allowed: while the QML shell still owns the name
//! (its `Notifications` singleton), this server waits in the queue ([`Ownership::Waiting`])
//! and takes over the moment the QML side lets go.
//!
//! Replies are KDE's extension: an app that sends an action `inline-reply` gets the text back in
//! `NotificationReplied`. Only the app that sent the notification gets it, and only while it is
//! still on the bus; else the reply is [`State::undelivered`] and the popup says so.

pub mod rules;
pub mod store;
pub(crate) mod wake;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use zbus::fdo::{DBusProxy, RequestNameFlags, RequestNameReply};
use zbus::interface;
use zbus::message::Header;
use zbus::names::BusName;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};

use rules::{Hush, OnLock, Rules};
pub use store::{Action, CloseReason, Notification, ReplyLine, Seen, Urgency};
use store::{Incoming, Kept, Outgoing, REPLY, Store};

use super::hub::{Handle, Io, Publisher, Service, Status};
use super::recorder::Recorder;
use super::value::{self, Lean, LeanProps, Picture};

pub const BUS_NAME: &str = "org.freedesktop.Notifications";
pub const PATH: &str = "/org/freedesktop/Notifications";

// What an app sends is kept to what a card can show; a page of text in a title would be laid
// out again on every frame.
const NAME: usize = 200;
const SUMMARY: usize = 500;
const BODY: usize = 4000;
const LABEL: usize = 80;
/// Bytes of a path, a category or an action's name; a longer one is none at all, since half of
/// it means something else.
const WORD: usize = 4096;
const ACTIONS: usize = 8;
/// The longest side a picture is kept at.
const PICTURE: u32 = 1024;

/// Two sounds are at least this far apart.
const BETWEEN_SOUNDS: Duration = Duration::from_millis(500);

/// Whether this server has the bus name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ownership {
    #[default]
    None,
    /// Someone else (the QML shell, mako, ...) has it; we are next in the queue.
    Waiting,
    Owned,
}

/// Lines of each kind on the lock screen; what is over is counted.
const LOCK_LINES: usize = 3;

/// What the lock screen says about the notifications.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OnLockLines {
    /// A title and its text, or an app and how many it sent.
    pub lines: Vec<(String, String)>,
    /// How many there are besides those.
    pub more: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub ownership: Ownership,
    /// Oldest first.
    pub list: Vec<Notification>,
    pub unread: u32,
    /// Do not disturb, by its switch or by the clock.
    pub silent: bool,
    /// Why nothing pops up right now: do not disturb, or what is on the screen.
    pub quiet: Option<Hush>,
    /// The screen is shared or recorded, and that keeps popups away.
    pub screen_seen: bool,
    pub popups_inhibited: bool,
    /// What [`Command::Situation`] said last: something is fullscreen, the screen is shared, it
    /// is recorded.
    pub situation: (bool, bool, bool),
    /// The apps that sent something, by [`rules::key`].
    pub apps: BTreeMap<String, Seen>,
    /// Notifications whose reply could not be sent, because the app is gone.
    pub undelivered: Vec<u32>,
    /// How many replies were sent, and the notification the last one answered.
    pub replied: (u64, u32),
}

impl State {
    /// Whether the shell's own toasts stay away too: do not disturb, or somebody sees the screen.
    pub fn keeps_quiet(&self) -> bool {
        self.silent || self.screen_seen
    }

    pub fn popups(&self) -> impl Iterator<Item = &Notification> {
        self.list.iter().filter(|n| n.popup)
    }

    /// What waits for the quiet to end, oldest first.
    pub fn held(&self) -> impl Iterator<Item = &Notification> {
        self.list.iter().filter(|n| n.held)
    }

    /// What the lock screen may say at `now`: the unread ones, each as far as its app's rule
    /// goes ([`rules::Rule::lock`]). Hidden and muted ones are not even counted.
    pub fn on_lock(&self, rules: &Rules, now: i64) -> OnLockLines {
        let mut out = OnLockLines::default();
        let mut apps: Vec<(String, u32)> = Vec::new();
        for n in self.list.iter().rev().filter(|n| n.unread) {
            let rule = rules.app(&n.key(), now);
            if rule.muted.is_some() {
                continue;
            }
            match rule.lock {
                OnLock::Hidden => {}
                OnLock::Everything if out.lines.len() < LOCK_LINES => {
                    let line = |s: &str| {
                        let plain = crate::panels::notify::plain(s);
                        plain.split_whitespace().collect::<Vec<_>>().join(" ")
                    };
                    out.lines.push((line(&n.summary), line(&n.body)));
                }
                OnLock::App => match apps.iter_mut().find(|(app, _)| *app == n.key()) {
                    Some((_, count)) => *count += 1,
                    None => apps.push((n.key(), 1)),
                },
                OnLock::Everything | OnLock::Count => out.more += 1,
            }
        }
        out.lines.reverse();
        for (i, (app, count)) in apps.into_iter().enumerate() {
            if i < LOCK_LINES {
                out.lines.push((app, count.to_string()));
            } else {
                out.more += count;
            }
        }
        out
    }

    /// Grouped by app, the group with the newest notification first; inside a group oldest
    /// first (the QML shell's `groupsByAppName` + `appNameList`).
    pub fn groups(&self) -> Vec<(&str, Vec<&Notification>)> {
        group(self.list.iter())
    }

    pub fn popup_groups(&self) -> Vec<(&str, Vec<&Notification>)> {
        group(self.popups())
    }
}

fn group<'a>(it: impl Iterator<Item = &'a Notification>) -> Vec<(&'a str, Vec<&'a Notification>)> {
    let mut groups: Vec<(&str, Vec<&Notification>)> = Vec::new();
    for n in it {
        match groups.iter_mut().find(|(app, _)| *app == n.app_name) {
            Some((_, list)) => list.push(n),
            None => groups.push((&n.app_name, vec![n])),
        }
    }
    let latest = |l: &Vec<&Notification>| l.iter().map(|n| n.time).max().unwrap_or(0);
    groups.sort_by_key(|(_, l)| std::cmp::Reverse(latest(l)));
    groups
}

#[derive(Debug, Clone)]
pub enum Command {
    Discard(Vec<u32>),
    DiscardAll,
    /// Invoke an action (`"default"` for a click on the card), with an XDG activation token
    /// for the app's window if the panel has one.
    Invoke {
        id: u32,
        action: String,
        activation_token: Option<String>,
    },
    /// Keep a popup up while a reply is typed in it (`true`), and let it go after.
    Pin(u32, bool),
    /// Send a reply to the app.
    Reply {
        id: u32,
        text: String,
    },
    /// Take a popup down now (it stays in the history).
    Timeout(u32),
    TimeoutAll,
    MarkAllRead,
    /// Do not disturb. By the clock it holds until the hours next change.
    SetSilent(bool),
    /// End the quiet, whatever it is for.
    EndQuiet,
    /// Something is fullscreen on the focused screen; the screen is shared; it is recorded.
    Situation {
        fullscreen: bool,
        shared: bool,
        recording: bool,
    },
    /// Hold popups off (the quick panel is open).
    InhibitPopups(bool),
}

pub struct Notifications;

impl Service for Notifications {
    const NAME: &'static str = "notifications";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = super::hub::Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = serve(&mut io).await {
                tracing::warn!("notifications: {e}");
                io.state.modify(|s| {
                    s.status = Status::Unavailable(e.to_string());
                    s.ownership = Ownership::None;
                });
            }
            backoff.wait().await;
        }
    }
}

/// Shared by the D-Bus interface and the command loop.
struct Shared {
    store: Mutex<Store>,
    publisher: Publisher<State>,
    history: Saver,
    kept: Saver,
    images: PathBuf,
    config: tokio::sync::watch::Receiver<Arc<crate::config::Config>>,
    undelivered: Mutex<Vec<u32>>,
    replied: Mutex<(u64, u32)>,
    last_sound: Mutex<Option<Instant>>,
    /// Wakes the timer when something changes sooner.
    wake: tokio::sync::Notify,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Writes a file off the async threads. The writes may overtake each other there; an older one
/// never replaces a newer one.
#[derive(Clone)]
struct Saver {
    file: PathBuf,
    /// The last write asked for, and the last one done.
    asked: Arc<Mutex<u64>>,
    done: Arc<Mutex<u64>>,
}

impl Saver {
    fn new(file: PathBuf) -> Saver {
        Saver {
            file,
            asked: Arc::default(),
            done: Arc::default(),
        }
    }

    /// Call it with the store locked, so that the order is the order of the changes.
    fn save(&self, text: String) {
        let number = {
            let mut asked = lock(&self.asked);
            *asked += 1;
            *asked
        };
        let this = self.clone();
        super::hub::runtime().spawn_blocking(move || {
            let mut done = lock(&this.done);
            if *done > number {
                return;
            }
            *done = number;
            if let Err(e) = store::save(&this.file, &text) {
                tracing::warn!("notifications: writing {}: {e}", this.file.display());
            }
        });
    }
}

/// The pictures of `list` that are files of ours.
fn own_images(list: &[Notification], dir: &Path) -> HashSet<PathBuf> {
    list.iter()
        .map(|n| Path::new(&n.image))
        .filter(|p| p.parent() == Some(dir))
        .map(Path::to_path_buf)
        .collect()
}

fn remove_images(gone: Vec<PathBuf>) {
    if gone.is_empty() {
        return;
    }
    super::hub::runtime().spawn_blocking(move || {
        for path in gone {
            if let Err(e) = std::fs::remove_file(&path) {
                tracing::debug!("notifications: removing {}: {e}", path.display());
            }
        }
    });
}

impl Shared {
    fn publish(&self, store: &Store) {
        let now = now_ms();
        let undelivered = lock(&self.undelivered).clone();
        let replied = *lock(&self.replied);
        self.publisher.modify(|s| {
            s.list = store.list.clone();
            s.unread = store.unread();
            s.silent = store.dnd(now).is_some();
            s.quiet = store.hush(now);
            s.screen_seen = store.screen_seen();
            s.popups_inhibited = store.popups_inhibited;
            s.situation = (store.fullscreen, store.shared, store.recording);
            s.apps = store.kept.apps.clone();
            s.undelivered = undelivered;
            s.replied = replied;
        });
    }

    /// Run `f` on the store, publish, write the history if `persist`, and send the signals it
    /// produced.
    async fn change(
        &self,
        emitter: &SignalEmitter<'_>,
        persist: bool,
        f: impl FnOnce(&mut Store) -> Vec<Outgoing>,
    ) {
        let out = {
            let mut store = lock(&self.store);
            let images = own_images(&store.list, &self.images);
            let kept = store.kept.clone();
            let mut out = f(&mut store);
            out.extend(store.drop_spent());
            out.extend(store.drop_old());
            lock(&self.undelivered).retain(|id| store.get(*id).is_some_and(|n| n.popup));
            self.publish(&store);
            if persist {
                self.history.save(store.to_json());
            }
            if store.kept != kept {
                self.kept
                    .save(serde_json::to_string(&store.kept).unwrap_or_default());
            }
            let left = own_images(&store.list, &self.images);
            remove_images(images.difference(&left).cloned().collect());
            out
        };
        self.wake.notify_one();
        for o in out {
            let r = match &o {
                Outgoing::Closed(id, reason) => {
                    Server::notification_closed(emitter, *id, *reason as u32).await
                }
                Outgoing::Action(id, key) => Server::action_invoked(emitter, *id, key).await,
            };
            if let Err(e) = r {
                tracing::debug!("notifications: signal {o:?}: {e}");
            }
        }
    }

    /// [`Shared::change`] for what the file doesn't hold.
    async fn set(&self, emitter: &SignalEmitter<'_>, f: impl FnOnce(&mut Store, i64)) {
        self.change(emitter, false, |s| {
            f(s, now_ms());
            vec![]
        })
        .await
    }

    /// Sends a reply to the app that sent the notification, if it is still there.
    async fn reply(&self, conn: &zbus::Connection, emitter: &SignalEmitter<'_>, id: u32, text: &str) {
        let sender = lock(&self.store)
            .get(id)
            .filter(|n| n.live && n.reply.is_some())
            .map(|n| n.sender.clone());
        let Some(sender) = sender else { return };
        match send_reply(conn, emitter, &sender, id, text).await {
            Ok(()) => {
                lock(&self.undelivered).retain(|u| *u != id);
                {
                    let mut replied = lock(&self.replied);
                    *replied = (replied.0 + 1, id);
                }
                self.change(emitter, true, |s| s.replied(id)).await;
            }
            Err(e) => {
                tracing::info!("notifications: the reply to {id} was not sent: {e}");
                {
                    let mut undelivered = lock(&self.undelivered);
                    if !undelivered.contains(&id) {
                        undelivered.push(id);
                    }
                }
                self.set(emitter, |_, _| ()).await;
            }
        }
    }

    /// Plays the sound the store asks for.
    fn ring(&self) {
        let Some(name) = lock(&self.store).take_ring() else {
            return;
        };
        let mut last = lock(&self.last_sound);
        if last.is_some_and(|t| t.elapsed() < BETWEEN_SOUNDS) {
            return;
        }
        *last = Some(Instant::now());
        super::sounds::play(&name, &self.config.borrow());
    }
}

async fn send_reply(
    conn: &zbus::Connection,
    emitter: &SignalEmitter<'_>,
    sender: &str,
    id: u32,
    text: &str,
) -> zbus::Result<()> {
    let to = BusName::try_from(sender.to_owned())?;
    if !DBusProxy::new(conn).await?.name_has_owner(to.clone()).await? {
        return Err(zbus::Error::Failure(format!("{sender} is gone")));
    }
    // to that app alone: what is typed is nobody else's business
    let emitter = emitter.clone().set_destination(to);
    Server::notification_replied(&emitter, id, text).await
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

async fn read(file: &Path) -> Option<String> {
    tokio::fs::read_to_string(file).await.ok()
}

async fn serve(io: &mut Io<Notifications>) -> zbus::Result<()> {
    let (file, kept, images) = (store::path(), store::kept_path(), store::images_dir());
    let mut store = Store::new(vec![]);
    if let Some(text) = read(&file).await {
        store = Store::new(store::parse(&text));
        // pictures left behind by a shell that died, or by one that never removed any
        let (dir, list) = (images.clone(), store.list.clone());
        super::hub::runtime().spawn_blocking(move || {
            for path in store::stray_images(&dir, &list) {
                let _ = std::fs::remove_file(path);
            }
        });
    }
    store.kept = read(&kept)
        .await
        .and_then(|text| serde_json::from_str::<Kept>(&text).ok())
        .unwrap_or_default();
    store.rules = Rules::new(&io.config.borrow());
    let shared = Arc::new(Shared {
        store: Mutex::new(store),
        publisher: io.state.clone(),
        history: Saver::new(file),
        kept: Saver::new(kept),
        images,
        config: io.config.clone(),
        undelivered: Mutex::default(),
        replied: Mutex::default(),
        last_sound: Mutex::default(),
        wake: tokio::sync::Notify::new(),
    });
    {
        let mut store = lock(&shared.store);
        store.settle(now_ms());
        shared.publish(&store);
    }

    // Our own connection: dropping it (the service stopping) gives the name back.
    let conn = zbus::connection::Builder::session()?
        .serve_at(
            PATH,
            Server {
                shared: shared.clone(),
            },
        )?
        .build()
        .await?;
    let dbus = DBusProxy::new(&conn).await?;
    let mut acquired = dbus.receive_name_acquired().await?;
    // Nobody may take the name while we have it: its owner reads every notification and can answer
    // it, questions included.
    let no_flags = std::iter::empty::<RequestNameFlags>().collect(); // zbus' default allows it
    let reply = conn.request_name_with_flags(BUS_NAME, no_flags).await?;
    let ownership = match reply {
        RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner => Ownership::Owned,
        _ => Ownership::Waiting,
    };
    if ownership == Ownership::Waiting {
        tracing::info!("notifications: {BUS_NAME} is taken; waiting in the queue");
    }
    io.state.modify(|s| {
        s.status = Status::Ready;
        s.ownership = ownership;
    });

    let emitter = SignalEmitter::new(&conn, PATH)?.into_owned();
    let mut config = io.config.clone();
    let clock = wake::Clock::new()?;
    let mut zones = std::pin::pin!(wake::zones());
    loop {
        let next = lock(&shared.store).next(now_ms());
        tokio::select! {
            () = clock.at(next) => {
                let now = now_ms();
                shared.change(&emitter, true, |s| s.tick(now)).await;
            }
            () = shared.wake.notified() => {}
            // every time of day is another moment now
            Some(()) = zones.next() => {
                let now = now_ms();
                shared.change(&emitter, true, |s| s.tick(now)).await;
            }
            Some(signal) = acquired.next() => {
                if signal.args().is_ok_and(|a| a.name() == BUS_NAME) {
                    tracing::info!("notifications: now serving {BUS_NAME}");
                    io.state.modify(|s| s.ownership = Ownership::Owned);
                }
            }
            Ok(()) = config.changed() => {
                let rules = Rules::new(&config.borrow_and_update());
                shared.set(&emitter, |s, now| s.set_rules(rules, now)).await;
            }
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                command_(&shared, &conn, &emitter, command).await;
            }
        }
    }
}

async fn command_(shared: &Shared, conn: &zbus::Connection, emitter: &SignalEmitter<'_>, command: Command) {
    match command {
        Command::Discard(ids) => shared.change(emitter, true, |s| s.discard(&ids)).await,
        Command::DiscardAll => shared.change(emitter, true, Store::discard_all).await,
        Command::Invoke {
            id,
            action,
            activation_token,
        } => {
            if let Some(token) = activation_token
                && let Err(e) = Server::activation_token(emitter, id, &token).await
            {
                tracing::debug!("notifications: activation token: {e}");
            }
            shared.change(emitter, true, |s| s.invoke(id, &action)).await
        }
        Command::Pin(id, on) => {
            lock(&shared.undelivered).retain(|u| *u != id);
            shared.set(emitter, |s, now| s.pin(id, on, now)).await
        }
        Command::Reply { id, text } => {
            if !text.trim().is_empty() {
                shared.reply(conn, emitter, id, &text).await
            }
        }
        Command::Timeout(id) => shared.set(emitter, |s, _| s.timeout(id)).await,
        Command::TimeoutAll => shared.set(emitter, |s, _| s.timeout_all()).await,
        Command::MarkAllRead => shared.set(emitter, |s, _| s.mark_all_read()).await,
        Command::SetSilent(on) => shared.set(emitter, |s, now| s.set_silent(on, now)).await,
        Command::EndQuiet => shared.set(emitter, |s, now| s.end_quiet(now)).await,
        Command::Situation {
            fullscreen,
            shared: seen,
            recording,
        } => {
            shared
                .set(emitter, |s, now| s.situation(fullscreen, seen, recording, now))
                .await
        }
        Command::InhibitPopups(on) => shared.set(emitter, |s, _| s.popups_inhibited = on).await,
    }
}

struct Server {
    shared: Arc<Shared>,
}

#[interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        mut hints: LeanProps,
        expire_timeout: i32,
        #[zbus(header)] header: Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> u32 {
        let plain = value::plain(&hints);
        let mut incoming = incoming(app_name, replaces_id, app_icon, summary, body, actions, &plain);
        incoming.expire_timeout = expire_timeout;
        let picture = picture(&mut hints);
        incoming.sender = header.sender().map(|s| s.to_string()).unwrap_or_default();
        let now = now_ms();
        let (mut id, mut serial) = (0, 0);
        // a bar that moves is written down when it is done, not on every step
        let step = lock(&self.shared.store).is_step(&incoming);
        // "recording saved" comes before the panel says that the recording is over
        let recorded =
            Handle::<Recorder>::is_running() && Handle::<Recorder>::get().state().recording.is_none();
        self.shared
            .change(&emitter, !step, |s| {
                s.recorded = recorded;
                id = s.notify(incoming, now);
                serial = s.get(id).map_or(0, |n| n.serial);
                vec![]
            })
            .await;
        self.shared.ring();
        if let Some(picture) = picture {
            // Saved as a file so it outlives the app and the history can show it.
            let path = store::images_dir().join(format!("{id}-{now}.png"));
            let saved = {
                let path = path.clone();
                super::hub::runtime()
                    .spawn_blocking(move || match pixels(&picture) {
                        Some((w, h, rgba)) => store::write_png(&path, w, h, &rgba),
                        None => Err(std::io::ErrorKind::InvalidData.into()),
                    })
                    .await
            };
            match saved {
                Ok(Ok(())) => {
                    let image = path.to_string_lossy().into_owned();
                    let mut used = false;
                    self.shared
                        .change(&emitter, !step, |s| {
                            // not on what replaced it meanwhile
                            if let Some(n) = s.list.iter_mut().find(|n| n.id == id && n.serial == serial) {
                                n.image = image;
                                used = true;
                            }
                            vec![]
                        })
                        .await;
                    if !used {
                        remove_images(vec![path]);
                    }
                }
                Ok(Err(e)) => tracing::debug!("notifications: image: {e}"),
                Err(e) => tracing::debug!("notifications: image: {e}"),
            }
        }
        id
    }

    async fn close_notification(&self, id: u32, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) {
        self.shared
            .change(&emitter, true, |s| {
                if s.close(id) {
                    vec![Outgoing::Closed(id, CloseReason::Closed)]
                } else {
                    vec![]
                }
            })
            .await;
    }

    fn get_capabilities(&self) -> Vec<&'static str> {
        vec![
            "actions",
            "body",
            "body-hyperlinks",
            "body-images",
            "body-markup",
            "icon-static",
            REPLY,
            "persistence",
        ]
    }

    fn get_server_information(&self) -> (&'static str, &'static str, &'static str, &'static str) {
        ("hecate-shell", "haiiro", env!("CARGO_PKG_VERSION"), "1.2")
    }

    #[zbus(signal)]
    async fn notification_closed(emitter: &SignalEmitter<'_>, id: u32, reason: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(emitter: &SignalEmitter<'_>, id: u32, action_key: &str) -> zbus::Result<()>;

    /// KDE's: the text of a reply (`inline-reply`).
    #[zbus(signal)]
    async fn notification_replied(emitter: &SignalEmitter<'_>, id: u32, text: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn activation_token(emitter: &SignalEmitter<'_>, id: u32, token: &str) -> zbus::Result<()>;
}

/// At most `max` characters, with an ellipsis where something was cut.
fn cut(mut s: String, max: usize) -> String {
    if let Some((at, _)) = s.char_indices().nth(max) {
        s.truncate(at);
        s.push('…');
    }
    s
}

/// A path, a category or a name: whole or not at all.
fn word(s: String) -> String {
    if s.len() > WORD { String::new() } else { s }
}

/// Take a `Notify` call apart (everything but the pixel data), cut to what a card can show.
pub(crate) fn incoming(
    app_name: String,
    replaces_id: u32,
    app_icon: String,
    summary: String,
    body: String,
    actions: Vec<String>,
    hints: &HashMap<String, OwnedValue>,
) -> Incoming {
    let s = |k: &str| -> Option<String> {
        hints
            .get(k)
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
    };
    let b = |k: &str| -> bool {
        hints.get(k).is_some_and(|v| match &**v {
            Value::Bool(b) => *b,
            Value::U8(n) => *n != 0,
            Value::I32(n) => *n != 0,
            Value::U32(n) => *n != 0,
            Value::I64(n) => *n != 0,
            _ => false,
        })
    };
    let urgency = hints
        .get("urgency")
        .map(|v| match &**v {
            Value::U8(n) => *n,
            Value::I32(n) => *n as u8,
            Value::U32(n) => *n as u8,
            _ => 1,
        })
        .map(Urgency::from_byte)
        .unwrap_or_default();
    let image = s("image-path").or_else(|| s("image_path")).unwrap_or_default();
    let label = |s: String| cut(s, LABEL);
    let hint = |k: &str| s(k).filter(|s| !s.trim().is_empty()).map(label);
    let actions: Vec<Action> = actions
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|c| c[0].len() <= WORD)
        .map(|c| Action {
            identifier: c[0].clone(),
            text: label(c[1].clone()),
        })
        .collect();
    let reply = actions.iter().find(|a| a.identifier == REPLY).map(|a| ReplyLine {
        label: a.text.clone(),
        placeholder: hint("x-kde-reply-placeholder-text").unwrap_or_default(),
        submit: hint("x-kde-reply-submit-button-text").unwrap_or_default(),
    });
    Incoming {
        app_name: cut(app_name, NAME),
        replaces_id,
        app_icon: word(app_icon),
        summary: cut(summary, SUMMARY),
        body: cut(body, BODY),
        actions: actions.into_iter().take(ACTIONS).collect(),
        reply,
        suppress_sound: b("suppress-sound"),
        sender: String::new(),
        urgency,
        category: word(s("category").unwrap_or_default()),
        desktop_entry: word(s("desktop-entry").unwrap_or_default()),
        image: word(image),
        transient: b("transient"),
        resident: b("resident"),
        claude_request: hints.contains_key("x-hecate-claude-request"),
        request_id: word(s("x-hecate-claude-request").unwrap_or_default()),
        progress: hints.get("value").and_then(|v| progress_value(v)),
        expire_timeout: -1,
    }
}

/// The `value` hint (an int, 0 to 100 by the spec) as a percentage; anything else is ignored.
pub(crate) fn progress_value(v: &Value<'_>) -> Option<u8> {
    let n: i64 = match v {
        Value::U8(n) => *n as i64,
        Value::I16(n) => *n as i64,
        Value::U16(n) => *n as i64,
        Value::I32(n) => *n as i64,
        Value::U32(n) => *n as i64,
        Value::I64(n) => *n,
        Value::U64(n) => (*n).min(100) as i64,
        Value::F64(f) if f.is_finite() => f.round() as i64,
        _ => return None,
    };
    Some(n.clamp(0, 100) as u8)
}

/// The `image-data` hint (or its older names).
fn picture(hints: &mut LeanProps) -> Option<Box<Picture>> {
    ["image-data", "image_data", "icon_data"]
        .iter()
        .find_map(|k| match hints.remove(*k) {
            Some(Lean::Picture(p)) => Some(p),
            _ => None,
        })
}

/// A picture as RGBA8, no larger than [`PICTURE`].
fn pixels((w, h, stride, alpha, bits, channels, data): &Picture) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, rgba) = store::to_rgba(*w, *h, *stride, *alpha, *bits, *channels, data)?;
    if w.max(h) <= PICTURE {
        return Some((w, h, rgba));
    }
    let img = ::image::RgbaImage::from_raw(w, h, rgba)?;
    let img = ::image::DynamicImage::from(img)
        .thumbnail(PICTURE, PICTURE)
        .into_rgba8();
    Some((img.width(), img.height(), img.into_raw()))
}

#[cfg(test)]
mod tests;
