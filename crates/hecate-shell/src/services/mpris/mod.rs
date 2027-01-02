//! MPRIS players on the session bus, replacing Quickshell's `Mpris` and
//! `services/MprisController.qml`: every real player, ranked ([`rank`]), the one the shell
//! shows (picked by hand or the best ranked), and controls.
//!
//! Positions: players send `Position` only when asked and `Seeked` when it jumps, so a player's
//! [`Player::position_at`] extrapolates from the last sample while it plays. Panels that show a
//! moving position send [`Command::RefreshPositions`] now and then (every few seconds is
//! plenty) to correct the drift.
//!
//! A player can take a call and never answer it, and a connection whose streams are not read
//! stops for everyone on it. So the main loop never waits for a player: what a player is told
//! goes through a queue of its own ([`Peer`]), and the service has a connection of its own, on
//! which every call gives up after [`REPLY`].

pub mod rank;

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};
use tokio::sync::mpsc;
use zbus::fdo::{DBusProxy, PropertiesProxy};
use zbus::names::{BusName, InterfaceName};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, Proxy};

use super::dbus;
use super::hub::{Backoff, Io, Service, Status};
use super::value::{Props, PropsExt, owned};
use rank::Rankable;

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

/// How long a player has to answer a call.
const REPLY: Duration = Duration::from_secs(5);
/// Calls that wait for one player; more are dropped.
const QUEUE: usize = 16;
/// The first and the longest wait before a player that didn't say what it is is asked again.
const AGAIN: (Duration, Duration) = (Duration::from_millis(500), Duration::from_secs(60));
/// Properties of one player being fetched at a time.
const FETCHES: usize = 32;
/// The longest name or title kept, in characters, and the longest id or address, in bytes.
const TEXT: usize = 400;
const ADDRESS: usize = 8192;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Playback {
    Playing,
    Paused,
    #[default]
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loop {
    None,
    Track,
    Playlist,
}

impl Loop {
    fn parse(s: &str) -> Option<Loop> {
        Some(match s {
            "None" => Loop::None,
            "Track" => Loop::Track,
            "Playlist" => Loop::Playlist,
            _ => return None,
        })
    }

    fn as_str(self) -> &'static str {
        match self {
            Loop::None => "None",
            Loop::Track => "Track",
            Loop::Playlist => "Playlist",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    /// Artists joined with ", ".
    pub artist: String,
    pub album: String,
    pub art_url: String,
    /// `xesam:url`: the page a browser is playing (the equalizer's Auto checks it).
    pub url: String,
    /// µs, 0 when unknown.
    pub length: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Player {
    /// `org.mpris.MediaPlayer2.<name>`.
    pub bus_name: String,
    pub identity: String,
    pub desktop_entry: String,
    /// The chip name (`spotify`, `zen`, `mpv`).
    pub short_name: String,
    pub playback: Playback,
    pub track: Track,
    /// µs at [`Self::position_time`].
    pub position: i64,
    /// ms since the epoch of the position sample.
    pub position_time: i64,
    pub rate: f64,
    pub can_control: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_seek: bool,
    pub can_raise: bool,
    /// 0..1 when the player has one.
    pub volume: Option<f64>,
    pub loop_status: Option<Loop>,
    pub shuffle: Option<bool>,
    /// ms of its last start or stop (ranking).
    pub stamp: i64,
    /// Its order of appearance on the bus (ranking's last tie-break).
    pub order: usize,
}

impl Player {
    pub fn is_playing(&self) -> bool {
        self.playback == Playback::Playing
    }

    pub fn can_toggle(&self) -> bool {
        self.can_control
            && (if self.is_playing() {
                self.can_pause
            } else {
                self.can_play
            })
    }

    /// The position (µs) at `now_ms`, moving on from the sample while it plays.
    pub fn position_at(&self, now_ms: i64) -> i64 {
        let mut p = self.position;
        if self.is_playing() {
            let passed = now_ms.saturating_sub(self.position_time).max(0);
            p = p.saturating_add((passed as f64 * 1000.0 * self.rate.max(0.0)) as i64);
        }
        if self.track.length > 0 {
            p = p.min(self.track.length);
        }
        p.max(0)
    }
}

impl Rankable for Player {
    fn identity(&self) -> &str {
        &self.identity
    }
    fn desktop_entry(&self) -> &str {
        &self.desktop_entry
    }
    fn bus_name(&self) -> &str {
        &self.bus_name
    }
    fn is_playing(&self) -> bool {
        Player::is_playing(self)
    }
    fn stamp(&self) -> i64 {
        self.stamp
    }
    fn order(&self) -> usize {
        self.order
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Skip {
    #[default]
    Forward,
    Back,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    /// Real players (duplicates filtered per `media.filterDuplicatePlayers`), best first.
    pub players: Vec<Player>,
    /// The player picked by hand, until it closes or is picked again.
    pub manual: Option<String>,
    /// The shown player's track changes; with [`Self::skip`] for the slide direction.
    pub track_serial: u64,
    pub skip: Skip,
}

impl State {
    /// The player the shell shows.
    pub fn active(&self) -> Option<&Player> {
        self.manual
            .as_ref()
            .and_then(|m| self.players.iter().find(|p| &p.bus_name == m))
            .or_else(|| self.players.first())
    }

    pub fn player(&self, bus_name: &str) -> Option<&Player> {
        self.players.iter().find(|p| p.bus_name == bus_name)
    }
}

/// `None` targets the active player.
#[derive(Debug, Clone)]
pub enum Command {
    PlayPause(Option<String>),
    Play(Option<String>),
    Pause(Option<String>),
    Next(Option<String>),
    Previous(Option<String>),
    /// Every player that can pause.
    PauseAll,
    /// Relative, µs.
    Seek(Option<String>, i64),
    /// Absolute, µs.
    SetPosition(Option<String>, i64),
    SetVolume(Option<String>, f64),
    SetLoop(Option<String>, Loop),
    SetShuffle(Option<String>, bool),
    Raise(Option<String>),
    /// Pick a player by hand; picking the picked one (or `None`) goes back to automatic.
    Pick(Option<String>),
    /// Ask every player for its position.
    RefreshPositions,
}

pub struct Mpris;

impl Service for Mpris {
    const NAME: &'static str = "mpris";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = watch_players(&mut io).await {
                tracing::warn!("mpris: {e}");
                io.state.modify(|s| s.status = Status::Unavailable(e.to_string()));
            }
            backoff.wait().await;
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// What the per-player watchers tell the main loop.
enum Update {
    Props(String, Props),
    Position(String, i64),
}

/// Every player on the bus, raw (before filtering and ranking).
#[derive(Default)]
struct Players {
    all: BTreeMap<String, Player>,
    order: usize,
    peers: BTreeMap<String, Peer>,
}

/// A call to a player, ready to go.
type Call = BoxFuture<'static, zbus::Result<()>>;

/// What runs for one player while it is on the bus.
struct Peer {
    watcher: tokio::task::JoinHandle<()>,
    caller: tokio::task::JoinHandle<()>,
    /// Made one after the other, in the order they came.
    calls: mpsc::Sender<Call>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.watcher.abort();
        self.caller.abort();
    }
}

impl Peer {
    fn new(conn: &Connection, name: &str, tx: &mpsc::UnboundedSender<Update>) -> Self {
        let (calls, mut queue) = mpsc::channel::<Call>(QUEUE);
        let caller = name.to_owned();
        Peer {
            watcher: tokio::spawn(watch_player(conn.clone(), name.to_owned(), tx.clone())),
            caller: tokio::spawn(async move {
                while let Some(call) = queue.recv().await {
                    if let Err(e) = call.await {
                        tracing::debug!("mpris: {caller}: {e}");
                    }
                }
            }),
            calls,
        }
    }
}

async fn watch_players(io: &mut Io<Mpris>) -> zbus::Result<()> {
    let conn = zbus::connection::Builder::session()?
        .method_timeout(REPLY)
        .build()
        .await?;
    let dbus = DBusProxy::new(&conn).await?;
    let mut owners = dbus.receive_name_owner_changed().await?;
    let (tx, mut rx) = mpsc::unbounded_channel::<Update>();
    let mut players = Players::default();

    for name in dbus.list_names().await? {
        if name.starts_with(PREFIX) {
            add(&conn, &mut players, name.as_str(), &tx);
        }
    }
    io.state.modify(|s| s.status = Status::Ready);
    publish(io, &players);

    let mut config = io.config.clone();
    loop {
        tokio::select! {
            change = owners.next() => {
                let Some(change) = change else { return Ok(()) };
                let Ok(args) = change.args() else { continue };
                let name = args.name().as_str();
                if !name.starts_with(PREFIX) {
                    continue;
                }
                if args.new_owner().is_some() {
                    add(&conn, &mut players, name, &tx);
                } else {
                    remove(&mut players, name);
                }
                publish(io, &players);
            }
            Some(update) = rx.recv() => {
                apply(&mut players, update);
                // Drain what else is queued before telling the panels once.
                while let Ok(update) = rx.try_recv() {
                    apply(&mut players, update);
                }
                publish(io, &players);
            }
            Ok(()) = config.changed() => publish(io, &players),
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                command_(io, &conn, &players, command, &tx);
            }
        }
    }
}

fn add(conn: &Connection, players: &mut Players, name: &str, tx: &mpsc::UnboundedSender<Update>) {
    if players.all.contains_key(name) {
        return;
    }
    players.order += 1;
    players.all.insert(
        name.to_owned(),
        Player {
            bus_name: name.to_owned(),
            short_name: rank::short_name("", name),
            rate: 1.0,
            order: players.order,
            ..Default::default()
        },
    );
    players.peers.insert(name.to_owned(), Peer::new(conn, name, tx));
}

fn remove(players: &mut Players, name: &str) {
    players.all.remove(name);
    players.peers.remove(name);
}

async fn props_proxy<'a>(conn: &Connection, name: &'a str) -> zbus::Result<PropertiesProxy<'a>> {
    PropertiesProxy::builder(conn)
        .destination(name)?
        .path(PATH)?
        .build()
        .await
}

/// An answer a watcher waits for.
enum Read {
    All(&'static str, zbus::Result<Props>),
    One(String, zbus::Result<OwnedValue>),
}

/// One player: all its properties, then every change and seek.
async fn watch_player(conn: Connection, name: String, tx: mpsc::UnboundedSender<Update>) {
    if let Err(e) = follow(&conn, &name, &tx).await {
        tracing::debug!("mpris: {name}: {e}");
    }
}

async fn follow(conn: &Connection, name: &str, tx: &mpsc::UnboundedSender<Update>) -> zbus::Result<()> {
    let props = props_proxy(conn, name).await?;
    let player = Proxy::new(conn, name, PATH, PLAYER).await?;
    let mut changed = props.receive_properties_changed().await?;
    let mut seeked = player.receive_signal("Seeked").await?;
    let all = |iface: &'static str| {
        dbus::get_all(conn, name, PATH, iface)
            .map(move |r| Read::All(iface, r))
            .boxed()
    };
    let one = |iface: String, prop: String| {
        async move { Read::One(prop.clone(), dbus::get(conn, name, PATH, &iface, &prop).await) }.boxed()
    };
    let mut reads = FuturesUnordered::new();
    for iface in [ROOT, PLAYER] {
        reads.push(all(iface));
    }
    // Many take their name before they have anything there to ask.
    let mut unread: Vec<&'static str> = Vec::new();
    let mut wait = AGAIN.0;
    let again = tokio::time::sleep(wait);
    tokio::pin!(again);
    loop {
        tokio::select! {
            // an answer came before the changes that are seen with it
            biased;
            Some(read) = reads.next() => match read {
                Read::All(iface, Ok(all)) => {
                    let _ = tx.send(Update::Props(name.to_owned(), all));
                    if iface == PLAYER {
                        reads.push(one(PLAYER.into(), "Position".into()));
                    }
                }
                Read::All(iface, Err(e)) => {
                    tracing::debug!("mpris: {name}: {e}");
                    if unread.is_empty() {
                        again.as_mut().reset(tokio::time::Instant::now() + wait);
                        wait = (wait * 2).min(AGAIN.1);
                    }
                    unread.push(iface);
                }
                Read::One(prop, Ok(v)) => {
                    let _ = tx.send(Update::Props(name.to_owned(), Props::from([(prop, v)])));
                }
                Read::One(..) => {}
            },
            Some(c) = changed.next() => {
                if let Ok(args) = c.args() {
                    let _ = tx.send(Update::Props(name.to_owned(), owned(args.changed_properties())));
                    // Invalidated ones (Metadata from some players): fetch them.
                    for k in args.invalidated_properties().iter() {
                        if reads.len() < FETCHES {
                            reads.push(one(args.interface_name().to_string(), k.to_string()));
                        }
                    }
                }
            }
            Some(s) = seeked.next() => {
                if let Ok(pos) = s.body().deserialize::<i64>() {
                    let _ = tx.send(Update::Position(name.to_owned(), pos));
                }
            }
            () = &mut again, if !unread.is_empty() => {
                for iface in unread.drain(..) {
                    reads.push(all(iface));
                }
            }
            else => return Ok(()),
        }
    }
}

fn apply(players: &mut Players, update: Update) {
    let now = now_ms();
    match update {
        Update::Props(name, props) => {
            if let Some(p) = players.all.get_mut(&name) {
                merge(p, &props, now);
            }
        }
        Update::Position(name, pos) => {
            if let Some(p) = players.all.get_mut(&name) {
                p.position = pos;
                p.position_time = now;
            }
        }
    }
}

/// At most [`TEXT`] characters.
fn cut(mut s: String) -> String {
    if let Some((at, _)) = s.char_indices().nth(TEXT) {
        s.truncate(at);
    }
    s
}

/// An id or an address: whole or not at all.
fn whole(s: String) -> String {
    if s.len() > ADDRESS { String::new() } else { s }
}

/// Fold `props` (either interface's) into a player.
fn merge(p: &mut Player, props: &Props, now: i64) {
    if let Some(v) = props.str("Identity") {
        p.identity = cut(v);
        p.short_name = rank::short_name(&p.identity, &p.bus_name);
    }
    if let Some(v) = props.str("DesktopEntry") {
        p.desktop_entry = cut(v);
    }
    if let Some(v) = props.bool("CanRaise") {
        p.can_raise = v;
    }
    if let Some(v) = props.str("PlaybackStatus") {
        let playback = match v.as_str() {
            "Playing" => Playback::Playing,
            "Paused" => Playback::Paused,
            _ => Playback::Stopped,
        };
        if playback != p.playback {
            // Keep the position where it got to before the state flips.
            p.position = p.position_at(now);
            p.position_time = now;
            p.playback = playback;
            p.stamp = now;
        }
    }
    if props.contains_key("Metadata") {
        let m = props.dict("Metadata");
        let track = Track {
            id: whole(m.str("mpris:trackid").unwrap_or_default()),
            title: cut(m.str("xesam:title").unwrap_or_default()),
            artist: cut(m.strs("xesam:artist").join(", ")),
            album: cut(m.str("xesam:album").unwrap_or_default()),
            art_url: whole(m.str("mpris:artUrl").unwrap_or_default()),
            url: whole(m.str("xesam:url").unwrap_or_default()),
            length: m.i64("mpris:length").unwrap_or(0).max(0),
        };
        if track.id != p.track.id || track.title != p.track.title {
            p.position = 0;
            p.position_time = now;
        }
        p.track = track;
    }
    if let Some(v) = props.i64("Position") {
        p.position = v;
        p.position_time = now;
    }
    if let Some(v) = props.f64("Rate").filter(|v| v.is_finite()) {
        p.position = p.position_at(now);
        p.position_time = now;
        p.rate = v;
    }
    if let Some(v) = props.bool("CanControl") {
        p.can_control = v;
    }
    if let Some(v) = props.bool("CanPlay") {
        p.can_play = v;
    }
    if let Some(v) = props.bool("CanPause") {
        p.can_pause = v;
    }
    if let Some(v) = props.bool("CanGoNext") {
        p.can_go_next = v;
    }
    if let Some(v) = props.bool("CanGoPrevious") {
        p.can_go_previous = v;
    }
    if let Some(v) = props.bool("CanSeek") {
        p.can_seek = v;
    }
    if let Some(v) = props.f64("Volume").filter(|v| v.is_finite()) {
        p.volume = Some(v.clamp(0.0, 1.0));
    }
    if let Some(v) = props.str("LoopStatus") {
        p.loop_status = Loop::parse(&v);
    }
    if let Some(v) = props.bool("Shuffle") {
        p.shuffle = Some(v);
    }
}

fn publish(io: &Io<Mpris>, players: &Players) {
    let filter = io.config.borrow().media.filter_duplicate_players;
    let plasma = players
        .all
        .keys()
        .any(|n| n.starts_with("org.mpris.MediaPlayer2.plasma-browser-integration"));
    let mut list: Vec<Player> = players
        .all
        .values()
        .filter(|p| !filter || rank::is_real_player(&p.bus_name, plasma))
        .cloned()
        .collect();
    rank::rank(&mut list);
    io.state.modify(|s| {
        let before = s
            .active()
            .map(|p| (p.bus_name.clone(), p.track.id.clone(), p.track.title.clone()));
        s.players = list;
        if s.manual.as_ref().is_some_and(|m| s.player(m).is_none()) {
            s.manual = None;
        }
        let after = s
            .active()
            .map(|p| (p.bus_name.clone(), p.track.id.clone(), p.track.title.clone()));
        if before != after {
            s.track_serial += 1;
        }
    });
}

fn command_(
    io: &mut Io<Mpris>,
    conn: &Connection,
    players: &Players,
    command: Command,
    tx: &mpsc::UnboundedSender<Update>,
) {
    let state = io.state.get();
    let target = |t: &Option<String>| -> Option<Player> {
        match t {
            Some(name) => state.player(name).cloned(),
            None => state.active().cloned(),
        }
    };
    let tell = |p: &Player, call: Call| {
        if let Some(peer) = players.peers.get(&p.bus_name)
            && peer.calls.try_send(call).is_err()
        {
            tracing::debug!("mpris: {} has enough to answer", p.bus_name);
        }
    };
    let call = |p: &Player, method: &'static str| tell(p, call(conn, p, PLAYER, method, ()));
    let set = |p: &Player, prop: &'static str, v: Value<'static>| tell(p, set(conn, p, prop, v));
    match command {
        Command::PlayPause(t) => match target(&t) {
            Some(p) if p.can_toggle() => call(&p, "PlayPause"),
            _ => {}
        },
        Command::Play(t) => match target(&t) {
            Some(p) if p.can_play => call(&p, "Play"),
            _ => {}
        },
        Command::Pause(t) => match target(&t) {
            Some(p) if p.can_pause => call(&p, "Pause"),
            _ => {}
        },
        Command::Next(t) => match target(&t) {
            Some(p) if p.can_go_next => {
                io.state.modify(|s| s.skip = Skip::Forward);
                call(&p, "Next")
            }
            _ => {}
        },
        Command::Previous(t) => match target(&t) {
            Some(p) if p.can_go_previous => {
                io.state.modify(|s| s.skip = Skip::Back);
                call(&p, "Previous")
            }
            _ => {}
        },
        Command::PauseAll => {
            // Every player on the bus, duplicates included, as the QML shell did.
            for p in players.all.values().filter(|p| p.can_pause && p.is_playing()) {
                call(p, "Pause");
            }
        }
        Command::Seek(t, by) => match target(&t) {
            Some(p) if p.can_seek => tell(&p, self::call(conn, &p, PLAYER, "Seek", (by,))),
            _ => {}
        },
        Command::SetPosition(t, to) => match target(&t) {
            Some(p) if p.can_seek && !p.track.id.is_empty() => {
                if let Ok(id) = OwnedObjectPath::try_from(p.track.id.as_str()) {
                    tell(&p, self::call(conn, &p, PLAYER, "SetPosition", (id, to.max(0))));
                }
            }
            _ => {}
        },
        Command::SetVolume(t, v) => match target(&t) {
            Some(p) if p.volume.is_some() && p.can_control => {
                set(&p, "Volume", Value::F64(v.clamp(0.0, 1.0)))
            }
            _ => {}
        },
        Command::SetLoop(t, l) => match target(&t) {
            Some(p) if p.loop_status.is_some() && p.can_control => {
                set(&p, "LoopStatus", Value::from(l.as_str()))
            }
            _ => {}
        },
        Command::SetShuffle(t, on) => match target(&t) {
            Some(p) if p.shuffle.is_some() && p.can_control => set(&p, "Shuffle", Value::Bool(on)),
            _ => {}
        },
        Command::Raise(t) => match target(&t) {
            Some(p) if p.can_raise => tell(&p, self::call(conn, &p, ROOT, "Raise", ())),
            _ => {}
        },
        Command::Pick(name) => {
            io.state.modify(|s| {
                let before = s.active().map(|p| p.order);
                s.manual = match name {
                    Some(n) if s.manual.as_ref() != Some(&n) && s.player(&n).is_some() => Some(n),
                    _ => None,
                };
                let after = s.active().map(|p| p.order);
                if before != after {
                    s.skip = if after < before { Skip::Back } else { Skip::Forward };
                    s.track_serial += 1;
                }
            });
        }
        Command::RefreshPositions => {
            for p in state.players.iter() {
                let conn = conn.clone();
                let tx = tx.clone();
                let name = p.bus_name.clone();
                tokio::spawn(async move {
                    let Ok(props) = props_proxy(&conn, &name).await else {
                        return;
                    };
                    if let Ok(v) = props
                        .get(InterfaceName::from_static_str_unchecked(PLAYER), "Position")
                        .await
                        && let Some(pos) = super::value::i64(&v)
                    {
                        let _ = tx.send(Update::Position(name, pos));
                    }
                });
            }
        }
    }
}

fn call<B>(conn: &Connection, p: &Player, iface: &'static str, method: &'static str, body: B) -> Call
where
    B: serde::Serialize + zbus::zvariant::DynamicType + Send + Sync + 'static,
{
    let (conn, name) = (conn.clone(), p.bus_name.clone());
    async move {
        conn.call_method(
            Some(BusName::try_from(name.as_str())?),
            PATH,
            Some(iface),
            method,
            &body,
        )
        .await
        .map(|_| ())
    }
    .boxed()
}

fn set(conn: &Connection, p: &Player, prop: &'static str, value: Value<'static>) -> Call {
    let (conn, name) = (conn.clone(), p.bus_name.clone());
    async move { dbus::set(&conn, &name, PATH, PLAYER, prop, value).await }.boxed()
}

#[cfg(test)]
mod tests;
