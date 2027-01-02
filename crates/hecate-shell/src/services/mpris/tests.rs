use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use super::*;
use crate::services::hub::Handle;
use crate::services::testing;

#[derive(Default)]
struct Log(Mutex<Vec<String>>);

struct Root {
    identity: String,
}

#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    #[zbus(property)]
    fn identity(&self) -> String {
        self.identity.clone()
    }
    #[zbus(property)]
    fn desktop_entry(&self) -> String {
        String::new()
    }
    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }
}

struct FakePlayer {
    log: Arc<Log>,
    status: String,
    title: String,
    /// Takes `PlayPause` and never answers it, or anything after it.
    stuck: bool,
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl FakePlayer {
    async fn play_pause(&mut self) {
        self.log.0.lock().unwrap().push("PlayPause".into());
        if self.stuck {
            std::future::pending::<()>().await;
        }
    }
    fn next(&self) {
        self.log.0.lock().unwrap().push("Next".into());
    }
    fn pause(&self) {
        self.log.0.lock().unwrap().push("Pause".into());
    }
    fn set_position(&self, id: ObjectPath<'_>, pos: i64) {
        self.log.0.lock().unwrap().push(format!("SetPosition {id} {pos}"));
    }
    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.status.clone()
    }
    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, OwnedValue> {
        let mut m = HashMap::new();
        let id = ObjectPath::try_from("/track/1").unwrap();
        m.insert(
            "mpris:trackid".into(),
            OwnedValue::try_from(Value::from(id)).unwrap(),
        );
        m.insert(
            "xesam:title".into(),
            OwnedValue::try_from(Value::from(self.title.as_str())).unwrap(),
        );
        m.insert(
            "xesam:artist".into(),
            OwnedValue::try_from(Value::from(vec!["A", "B"])).unwrap(),
        );
        // Some players send the length signed.
        m.insert("mpris:length".into(), OwnedValue::from(180_000_000i64));
        m
    }
    #[zbus(property)]
    fn position(&self) -> i64 {
        42_000_000
    }
    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }
    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;
}

async fn fake(
    bus: &testing::Bus,
    name: &str,
    identity: &str,
    status: &str,
    log: Arc<Log>,
) -> zbus::Connection {
    let conn = testing::client(bus).await;
    export(&conn, identity, status, log, false).await;
    conn.request_name(name).await.unwrap();
    conn
}

async fn export(conn: &zbus::Connection, identity: &str, status: &str, log: Arc<Log>, stuck: bool) {
    conn.object_server()
        .at(
            PATH,
            Root {
                identity: identity.into(),
            },
        )
        .await
        .unwrap();
    conn.object_server()
        .at(
            PATH,
            FakePlayer {
                log,
                status: status.into(),
                title: "Song".into(),
                stuck,
            },
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn follows_players_on_the_bus() {
    let Some(bus) = testing::bus() else { return };
    let t = Duration::from_secs(5);
    let h = Handle::<Mpris>::get();
    assert!(h.wait_for(t, |s| s.status.is_ready()).await.is_some());

    let mpv_log = Arc::new(Log::default());
    let mpv = fake(
        bus,
        "org.mpris.MediaPlayer2.mpv",
        "mpv",
        "Playing",
        mpv_log.clone(),
    )
    .await;
    let s = h
        .wait_for(t, |s| {
            s.players
                .iter()
                .any(|p| p.identity == "mpv" && p.track.title == "Song")
        })
        .await
        .expect("mpv listed with its track");
    let p = s.active().unwrap();
    assert_eq!(p.short_name, "mpv");
    assert!(p.is_playing());
    assert_eq!(p.track.artist, "A, B");
    assert_eq!(p.track.length, 180_000_000);
    assert!(
        h.wait_for(t, |s| s.active().is_some_and(|p| p.position == 42_000_000))
            .await
            .is_some()
    );

    // A paused Spotify still wins over a playing mpv.
    let spotify_log = Arc::new(Log::default());
    let spotify = fake(
        bus,
        "org.mpris.MediaPlayer2.spotify",
        "Spotify",
        "Paused",
        spotify_log.clone(),
    )
    .await;
    let s = h
        .wait_for(t, |s| s.active().is_some_and(|p| p.identity == "Spotify"))
        .await
        .expect("spotify ranked first");
    assert_eq!(s.players.len(), 2);
    let serial = s.track_serial;

    // playerctld copies other players: filtered.
    let ctld = fake(
        bus,
        "org.mpris.MediaPlayer2.playerctld",
        "playerctld",
        "Playing",
        Arc::new(Log::default()),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.state().players.len(), 2);
    drop(ctld);

    // Commands go to the active player, or the one named.
    h.send(Command::PlayPause(None));
    h.send(Command::Next(Some("org.mpris.MediaPlayer2.mpv".into())));
    h.send(Command::SetPosition(Some("org.mpris.MediaPlayer2.mpv".into()), 5));
    // Previous isn't allowed by the player: nothing is called.
    h.send(Command::Previous(None));
    h.send(Command::PauseAll);
    let ok = async {
        loop {
            let spotify = spotify_log.0.lock().unwrap().clone();
            let mpv = mpv_log.0.lock().unwrap().clone();
            if spotify == ["PlayPause"] && mpv == ["Next", "SetPosition /track/1 5", "Pause"] {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    if tokio::time::timeout(t, ok).await.is_err() {
        panic!(
            "calls: spotify {:?}, mpv {:?}",
            spotify_log.0.lock().unwrap(),
            mpv_log.0.lock().unwrap()
        );
    }

    // Picking by hand overrides the rank, until picked again.
    h.send(Command::Pick(Some("org.mpris.MediaPlayer2.mpv".into())));
    let s = h
        .wait_for(t, |s| s.active().is_some_and(|p| p.identity == "mpv"))
        .await
        .unwrap();
    assert!(s.track_serial > serial);
    h.send(Command::Pick(Some("org.mpris.MediaPlayer2.mpv".into())));
    assert!(h.wait_for(t, |s| s.manual.is_none()).await.is_some());

    // A player that leaves the bus leaves the list.
    drop(spotify);
    assert!(
        h.wait_for(t, |s| s.players.len() == 1 && s.players[0].identity == "mpv")
            .await
            .is_some()
    );

    // A player that hangs on a command holds up neither the others nor the rest of the shell.
    let stuck_log = Arc::new(Log::default());
    let stuck = testing::client(bus).await;
    export(&stuck, "Stuck", "Playing", stuck_log.clone(), true).await;
    stuck.request_name("org.mpris.MediaPlayer2.aaa").await.unwrap();
    assert!(
        h.wait_for(t, |s| s
            .players
            .iter()
            .any(|p| p.identity == "Stuck" && p.can_toggle()))
            .await
            .is_some()
    );
    mpv_log.0.lock().unwrap().clear();
    h.send(Command::PlayPause(Some("org.mpris.MediaPlayer2.aaa".into())));
    h.send(Command::PauseAll);
    let paused = async {
        while *mpv_log.0.lock().unwrap() != ["Pause"] {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let paused = tokio::time::timeout(Duration::from_secs(2), paused).await;
    // each of these is two owner changes, more than a stream that nobody reads holds
    for _ in 0..80 {
        drop(testing::client(bus).await);
    }
    let shared = crate::services::hub::bus::session().await.unwrap();
    let answered = tokio::time::timeout(
        Duration::from_secs(5),
        crate::services::dbus::has_owner(&shared, "org.mpris.MediaPlayer2.mpv"),
    )
    .await;
    assert_eq!(answered, Ok(true), "the shell's session connection still answers");
    assert!(paused.is_ok(), "the player behind it was paused");
    assert_eq!(*stuck_log.0.lock().unwrap(), ["PlayPause"]);
    // its hanging call would keep a dropped one open
    stuck.close().await.unwrap();

    // A player that takes its name before it has anything there is asked again.
    let late = testing::client(bus).await;
    // it says that there is nothing, rather than nothing
    let _ = late.object_server();
    late.request_name("org.mpris.MediaPlayer2.late").await.unwrap();
    assert!(
        h.wait_for(t, |s| s.player("org.mpris.MediaPlayer2.late").is_some())
            .await
            .is_some()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    export(&late, "Late", "Playing", Arc::new(Log::default()), false).await;
    assert!(
        h.wait_for(t, |s| {
            s.players
                .iter()
                .any(|p| p.identity == "Late" && p.track.title == "Song")
        })
        .await
        .is_some(),
        "read once it was there"
    );
    drop(late);

    drop(mpv);
    assert!(h.wait_for(t, |s| s.players.is_empty()).await.is_some());
}

/// Live streams give lengths and positions at the end of the range, and a rate can be anything.
#[test]
fn a_player_cannot_overflow_its_position() {
    let mut p = Player {
        playback: Playback::Playing,
        position: i64::MAX,
        position_time: 0,
        rate: 1e300,
        ..Default::default()
    };
    assert_eq!(p.position_at(10_000), i64::MAX);
    p.position = 0;
    assert_eq!(p.position_at(i64::MAX), i64::MAX);

    let mut props = Props::new();
    props.insert("Volume".into(), OwnedValue::from(f64::NAN));
    props.insert("Rate".into(), OwnedValue::from(f64::INFINITY));
    let mut p = Player {
        rate: 1.0,
        ..Default::default()
    };
    merge(&mut p, &props, 0);
    assert_eq!((p.volume, p.rate), (None, 1.0));
}

#[test]
fn a_players_texts_are_cut() {
    let long = "x".repeat(100_000);
    let mut m = HashMap::new();
    for k in ["xesam:title", "xesam:artist", "xesam:album"] {
        m.insert(k, Value::from(long.as_str()));
    }
    let mut props = Props::new();
    props.insert("Metadata".into(), OwnedValue::try_from(Value::from(m)).unwrap());
    props.insert(
        "Identity".into(),
        OwnedValue::try_from(Value::from(long.as_str())).unwrap(),
    );
    let mut p = Player::default();
    merge(&mut p, &props, 0);
    for text in [&p.identity, &p.track.title, &p.track.artist, &p.track.album] {
        assert!(!text.is_empty() && text.len() <= 2000, "{}", text.len());
    }
}

#[test]
fn position_moves_on_while_playing() {
    let p = Player {
        playback: Playback::Playing,
        position: 1_000_000,
        position_time: 10_000,
        rate: 1.0,
        track: Track {
            length: 2_000_000,
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(p.position_at(10_500), 1_500_000);
    assert_eq!(p.position_at(99_000), 2_000_000, "clamped to the length");
    let paused = Player {
        playback: Playback::Paused,
        ..p
    };
    assert_eq!(paused.position_at(10_500), 1_000_000);
}
