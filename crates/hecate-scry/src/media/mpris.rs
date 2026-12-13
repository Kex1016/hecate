//! MPRIS for what Scry plays (libmpv doesn't publish it by itself), so the shell's media panel,
//! its bar chip and the media keys control a video or a folder of audio like any player.
//!
//! The bus name `org.mpris.MediaPlayer2.scry` (`.instance<pid>` when another Scry has it) is
//! held only while a video or audio file is loaded: a picture on screen isn't a player, and a
//! name on the bus would put an empty chip in the bar. The app [`publish`]es a [`Snapshot`]
//! whenever something the panel shows changes; calls from the bus come back as [`Cmd`]s from
//! [`subscription`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use haiiro_iced::iced::Subscription;
use haiiro_iced::iced::futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender, unbounded};
use haiiro_iced::iced::futures::{SinkExt, StreamExt};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

pub const PATH: &str = "/org/mpris/MediaPlayer2";
pub const NAME: &str = "org.mpris.MediaPlayer2.scry";

/// A call from the bus.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    /// Relative, microseconds.
    Seek(i64),
    /// Absolute, microseconds.
    SetPosition(i64),
    /// 0..1 (MPRIS), as mpv's 0..100.
    Volume(f64),
    Rate(f64),
    Loop(String),
    Shuffle(bool),
    Quit,
}

/// What the bus sees.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// A video or audio file is loaded: hold the name.
    pub active: bool,
    pub status: &'static str,
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub length_us: Option<i64>,
    pub art_url: Option<String>,
    pub url: Option<String>,
    /// Changes with the file (a hash of its path).
    pub track: u64,
    pub position_us: i64,
    pub rate: f64,
    /// 0..1
    pub volume: f64,
    pub loop_status: &'static str,
    pub shuffle: bool,
    pub can_next: bool,
    pub can_previous: bool,
    pub can_seek: bool,
}

impl Default for Snapshot {
    fn default() -> Self {
        Snapshot {
            active: false,
            status: "Stopped",
            title: None,
            artists: Vec::new(),
            album: None,
            length_us: None,
            art_url: None,
            url: None,
            track: 0,
            position_us: 0,
            rate: 1.,
            volume: 1.,
            loop_status: "None",
            shuffle: false,
            can_next: false,
            can_previous: false,
            can_seek: false,
        }
    }
}

impl Snapshot {
    pub fn metadata(&self) -> HashMap<String, OwnedValue> {
        let mut m: HashMap<String, OwnedValue> = HashMap::new();
        let mut put = |k: &str, v: Value<'_>| {
            if let Ok(v) = v.try_to_owned() {
                m.insert(k.into(), v);
            }
        };
        let id = format!("/moe/haiiro/scry/track/t{:016x}", self.track);
        if let Ok(p) = ObjectPath::try_from(id.as_str()) {
            put("mpris:trackid", Value::from(p));
        }
        if let Some(l) = self.length_us {
            put("mpris:length", Value::from(l));
        }
        if let Some(t) = &self.title {
            put("xesam:title", Value::from(t.as_str()));
        }
        if !self.artists.is_empty() {
            put("xesam:artist", Value::from(self.artists.clone()));
        }
        if let Some(a) = &self.album {
            put("xesam:album", Value::from(a.as_str()));
        }
        if let Some(u) = &self.art_url {
            put("mpris:artUrl", Value::from(u.as_str()));
        }
        if let Some(u) = &self.url {
            put("xesam:url", Value::from(u.as_str()));
        }
        m
    }
}

struct Update {
    snap: Snapshot,
    /// The position jumped (a seek, a new file): send `Seeked`.
    seeked: bool,
}

type Updates = Mutex<(UnboundedSender<Update>, Option<UnboundedReceiver<Update>>)>;

fn updates() -> &'static Updates {
    static U: OnceLock<Updates> = OnceLock::new();
    U.get_or_init(|| {
        let (tx, rx) = unbounded();
        Mutex::new((tx, Some(rx)))
    })
}

/// Tell the bus. Cheap; call it on every change.
pub fn publish(snap: Snapshot, seeked: bool) {
    let _ = updates()
        .lock()
        .unwrap()
        .0
        .unbounded_send(Update { snap, seeked });
}

type Shared = Arc<Mutex<Snapshot>>;

struct Root {
    out: mpsc::Sender<Cmd>,
}

fn send(out: &mpsc::Sender<Cmd>, c: Cmd) {
    let _ = out.clone().try_send(c);
}

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}

    fn quit(&self) {
        send(&self.out, Cmd::Quit);
    }

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &str {
        "Scry"
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        "hecate-scry"
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<String> {
        vec!["file".into()]
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

struct Player {
    snap: Shared,
    out: mpsc::Sender<Cmd>,
}

impl Player {
    fn s(&self) -> Snapshot {
        self.snap.lock().unwrap().clone()
    }
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        send(&self.out, Cmd::Next);
    }
    fn previous(&self) {
        send(&self.out, Cmd::Previous);
    }
    fn pause(&self) {
        send(&self.out, Cmd::Pause);
    }
    fn play_pause(&self) {
        send(&self.out, Cmd::PlayPause);
    }
    fn stop(&self) {
        send(&self.out, Cmd::Stop);
    }
    fn play(&self) {
        send(&self.out, Cmd::Play);
    }
    fn seek(&self, offset: i64) {
        send(&self.out, Cmd::Seek(offset));
    }
    fn set_position(&self, track: ObjectPath<'_>, position: i64) {
        let want = format!("/moe/haiiro/scry/track/t{:016x}", self.s().track);
        if track.as_str() == want {
            send(&self.out, Cmd::SetPosition(position));
        }
    }
    fn open_uri(&self, _uri: &str) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::NotSupported("open the file in Scry".into()))
    }

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.s().status.into()
    }
    #[zbus(property)]
    fn loop_status(&self) -> String {
        self.s().loop_status.into()
    }
    #[zbus(property)]
    fn set_loop_status(&mut self, v: String) {
        send(&self.out, Cmd::Loop(v));
    }
    #[zbus(property)]
    fn rate(&self) -> f64 {
        self.s().rate
    }
    #[zbus(property)]
    fn set_rate(&mut self, v: f64) {
        send(&self.out, Cmd::Rate(v));
    }
    #[zbus(property)]
    fn shuffle(&self) -> bool {
        self.s().shuffle
    }
    #[zbus(property)]
    fn set_shuffle(&mut self, v: bool) {
        send(&self.out, Cmd::Shuffle(v));
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        self.s().metadata()
    }
    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.s().volume
    }
    #[zbus(property)]
    fn set_volume(&mut self, v: f64) {
        send(&self.out, Cmd::Volume(v));
    }
    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.s().position_us
    }
    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        0.25
    }
    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        4.0
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        self.s().can_next
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        self.s().can_previous
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        self.s().active
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        self.s().active
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        self.s().can_seek
    }
    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}

async fn emit_changes(p: &Player, e: &SignalEmitter<'_>, old: &Snapshot, new: &Snapshot) -> zbus::Result<()> {
    if old.status != new.status {
        p.playback_status_changed(e).await?;
    }
    if old.loop_status != new.loop_status {
        p.loop_status_changed(e).await?;
    }
    if old.rate != new.rate {
        p.rate_changed(e).await?;
    }
    if old.shuffle != new.shuffle {
        p.shuffle_changed(e).await?;
    }
    if (
        &old.title,
        &old.artists,
        &old.album,
        old.length_us,
        &old.art_url,
        old.track,
    ) != (
        &new.title,
        &new.artists,
        &new.album,
        new.length_us,
        &new.art_url,
        new.track,
    ) {
        p.metadata_changed(e).await?;
    }
    if old.volume != new.volume {
        p.volume_changed(e).await?;
    }
    if old.can_next != new.can_next {
        p.can_go_next_changed(e).await?;
    }
    if old.can_previous != new.can_previous {
        p.can_go_previous_changed(e).await?;
    }
    if old.active != new.active {
        p.can_play_changed(e).await?;
        p.can_pause_changed(e).await?;
    }
    if old.can_seek != new.can_seek {
        p.can_seek_changed(e).await?;
    }
    Ok(())
}

async fn serve(out: mpsc::Sender<Cmd>, mut rx: UnboundedReceiver<Update>) -> zbus::Result<()> {
    let snap: Shared = Arc::new(Mutex::new(Snapshot::default()));
    let conn = zbus::connection::Builder::session()?
        .serve_at(PATH, Root { out: out.clone() })?
        .serve_at(
            PATH,
            Player {
                snap: snap.clone(),
                out,
            },
        )?
        .build()
        .await?;
    let iface = conn.object_server().interface::<_, Player>(PATH).await?;
    let mut held: Option<String> = None;
    while let Some(mut u) = rx.next().await {
        // Only the latest matters, but a seek on the way must still be told.
        while let Ok(next) = rx.try_recv() {
            u = Update {
                seeked: u.seeked || next.seeked,
                snap: next.snap,
            };
        }
        let old = std::mem::replace(&mut *snap.lock().unwrap(), u.snap.clone());
        let new = u.snap;
        if new.active && held.is_none() {
            for name in [NAME.to_string(), format!("{NAME}.instance{}", std::process::id())] {
                if conn.request_name(name.as_str()).await.is_ok() {
                    held = Some(name);
                    break;
                }
            }
        } else if !new.active
            && let Some(name) = held.take()
        {
            let _ = conn.release_name(name.as_str()).await;
        }
        let p = iface.get().await;
        let e = iface.signal_emitter();
        if let Err(err) = emit_changes(&p, e, &old, &new).await {
            tracing::debug!("mpris: {err}");
        }
        if u.seeked && new.active {
            let _ = Player::seeked(e, new.position_us).await;
        }
    }
    Ok(())
}

/// Serve MPRIS; the bus's calls come back from here. Subscribe once, for the app's life.
pub fn subscription() -> Subscription<Cmd> {
    Subscription::run(|| {
        haiiro_iced::iced::stream::channel(16, async move |mut out: mpsc::Sender<Cmd>| {
            let Some(rx) = updates().lock().unwrap().1.take() else {
                return;
            };
            if let Err(e) = serve(out.clone(), rx).await {
                tracing::info!("mpris: no session bus ({e}); the media panel won't see Scry");
            }
            // Keep the stream open so the subscription isn't restarted.
            let _ = out.flush().await;
            std::future::pending::<()>().await;
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_names_the_track_and_its_length() {
        let s = Snapshot {
            title: Some("rain on pines".into()),
            artists: vec!["cakes".into()],
            length_us: Some(372_000_000),
            track: 0xabc,
            ..Snapshot::default()
        };
        let m = s.metadata();
        let id = m.get("mpris:trackid").map(|v| v.to_string()).unwrap();
        assert!(
            id.contains("\"/moe/haiiro/scry/track/t0000000000000abc\""),
            "{id}"
        );
        assert!(id.starts_with("objectpath"), "{id}");
        assert_eq!(
            i64::try_from(m.get("mpris:length").unwrap()).unwrap(),
            372_000_000
        );
        assert_eq!(
            <&str>::try_from(m.get("xesam:title").unwrap()).unwrap(),
            "rain on pines"
        );
        assert!(!m.contains_key("xesam:album"));
    }
}
