//! Cider (cider.sh), the Apple Music client, through its local RPC server
//! (`http://localhost:10767`, Settings → Connectivity → WebSockets/RPC in Cider; `Cider.qml`).
//!
//! MPRIS already gives the shell the track and the transport; this adds what only Cider knows:
//! whether the track is in the library (and adding it), synced lyrics from Apple Music, and
//! the queue (reading it, removing, moving, clearing, shuffle, playing a list of songs).
//!
//! Lyrics: Cider's own lyrics endpoint does nothing, so they come from the Apple Music API
//! through Cider's `amapi/run-v3` passthrough, signed with Cider's own session, as TTML with
//! each line's start time. The token is `apple.cider.token`, else the keyring item
//! `application hecate service cider`. Off until `apple.cider.enable` is on, and nothing is
//! asked while no Cider MPRIS player exists.
//!
//! Not ported: the library listing (the launcher's `?` cards).

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command as Process;

use crate::config::Config;
use crate::services::hub::{Io, Service};
use crate::services::mpris;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Track {
    pub id: String,
    /// `playParams.kind`: `song` unless Cider says otherwise.
    pub kind: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: i64,
    pub in_library: bool,
    pub in_favorites: bool,
    pub has_lyrics: bool,
    /// Apple Music has time-synced lyrics for it.
    pub synced: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    /// Seconds.
    pub time: f64,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    /// The queue index to remove or move.
    pub index: i64,
    pub id: String,
    pub kind: String,
    pub name: String,
    pub artist: String,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub enabled: bool,
    /// A Cider MPRIS player exists.
    pub open: bool,
    pub reachable: bool,
    /// `""`, `off`, `token` or `ok`.
    pub status: String,
    pub track: Option<Track>,
    /// Seconds at `position_at`.
    pub position: f64,
    /// ms since the epoch.
    pub position_at: i64,
    pub playing: bool,
    pub shuffle: bool,
    pub lines: Vec<Line>,
    /// `""`, `loading`, `ok`, `unsynced` or `none`.
    pub lyrics_status: String,
    pub up_next: Vec<Item>,
    /// Your library's songs, newest additions first, at most [`LIBRARY_MAX`]: what the Claude
    /// queue card may choose from. Read on [`Command::LoadLibrary`].
    pub library: Vec<LibTrack>,
    pub library_loading: bool,
    /// ms since the epoch of the last read.
    pub library_at: i64,
}

/// One song of the library. Songs that are also in the catalogue carry the catalogue id, which
/// Cider plays like any other; the rest play by their library id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibTrack {
    pub id: String,
    /// `songs` or `library-songs`.
    pub kind: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub seconds: i64,
}

pub const LIBRARY_MAX: usize = 300;
/// Once every ten minutes is plenty for a list the queue card reads.
pub const LIBRARY_FRESH_MS: i64 = 10 * 60 * 1000;

/// One page of `/v1/me/library/songs` (amapi's `data` already taken out by [`amapi`]'s
/// caller): its songs, and whether there is a next page.
pub fn parse_library(page: &Value) -> (Vec<LibTrack>, bool) {
    let data = page
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| page.as_array())
        .cloned()
        .unwrap_or_default();
    let songs = data
        .iter()
        .map(|s| {
            let a = &s["attributes"];
            let catalog = a["playParams"]["catalogId"].as_str().unwrap_or("");
            let own = match &s["id"] {
                Value::String(x) => x.clone(),
                Value::Null => String::new(),
                v => v.to_string(),
            };
            LibTrack {
                id: if catalog.is_empty() {
                    own
                } else {
                    catalog.to_owned()
                },
                kind: if catalog.is_empty() {
                    s["type"].as_str().unwrap_or("library-songs").to_owned()
                } else {
                    "songs".into()
                },
                title: a["name"].as_str().unwrap_or("").to_owned(),
                artist: a["artistName"].as_str().unwrap_or("").to_owned(),
                album: a["albumName"].as_str().unwrap_or("").to_owned(),
                seconds: (a["durationInMillis"].as_f64().unwrap_or(0.) / 1000.).round() as i64,
            }
        })
        .collect::<Vec<_>>();
    let more = data.len() == 100 && page.get("next").is_some_and(|n| !n.is_null());
    (songs, more)
}

impl State {
    pub fn current_position(&self, now_ms: i64) -> f64 {
        if self.playing {
            self.position + (now_ms - self.position_at) as f64 / 1000.
        } else {
            self.position
        }
    }

    /// The lyric line at `pos` seconds (with a little lead), -1 before the first.
    pub fn line_index(&self, pos: f64) -> i32 {
        if self.lyrics_status == "unsynced" {
            return 0;
        }
        if self.lyrics_status != "ok" {
            return -1;
        }
        index_at(&self.lines, pos + 0.15)
    }

    pub fn line_at(&self, i: i32) -> &str {
        usize::try_from(i)
            .ok()
            .and_then(|i| self.lines.get(i))
            .map_or("", |l| l.text.as_str())
    }
}

#[derive(Debug)]
pub enum Command {
    AddToLibrary,
    RemoveFromQueue(i64),
    MoveInQueue(i64, i64),
    ToggleShuffle,
    ClearQueue,
    /// Play the first, queue the rest.
    PlayItems(Vec<(String, String)>),
    RefreshQueue,
    /// Read the library (again when `true`, else only when older than ten minutes).
    LoadLibrary(bool),
}

/// The last line that started at or before `pos`.
pub fn index_at(lines: &[Line], pos: f64) -> i32 {
    lines.partition_point(|l| l.time <= pos) as i32 - 1
}

fn ttml_time(value: &str) -> Option<f64> {
    let v = value.trim().trim_end_matches('s');
    if v.is_empty() {
        return None;
    }
    v.split(':').try_fold(0.0, |total, part| {
        part.parse::<f64>().ok().map(|n| total * 60. + n)
    })
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e <= 8) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "amp" => Some('&'),
            _ => ent
                .strip_prefix('#')
                .and_then(|n| n.parse::<u32>().ok())
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let start = attrs.find(&key)? + key.len();
    let end = attrs[start..].find('"')?;
    Some(&attrs[start..start + end])
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut i = 0;
    let b = s.as_bytes();
    while i < b.len() {
        match b[i] {
            b'<' => {
                let tag = &s[i..];
                if tag.starts_with("<br") {
                    out.push(' ');
                }
                in_tag = true;
            }
            b'>' if in_tag => in_tag = false,
            _ if !in_tag => {
                let ch = s[i..].chars().next().unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// Remove `<span ... ttm:role="x-bg" ...>...</span>` (background vocals).
fn drop_background(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    while let Some(i) = rest.find("<span") {
        let Some(gt) = rest[i..].find('>') else { break };
        let open = &rest[i..i + gt];
        if open.contains("ttm:role=\"x-bg\"")
            && let Some(close) = rest[i + gt..].find("</span>")
        {
            out.push_str(&rest[..i]);
            rest = &rest[i + gt + close + "</span>".len()..];
        } else {
            out.push_str(&rest[..i + gt + 1]);
            rest = &rest[i + gt + 1..];
        }
    }
    out.push_str(rest);
    out
}

/// The lines of a TTML document and whether every one had a start time.
pub fn parse_ttml(ttml: &str) -> (Vec<Line>, bool) {
    let mut out = Vec::new();
    let mut timed = true;
    let mut rest = ttml;
    while let Some(i) = rest.find("<p") {
        let after = &rest[i + 2..];
        // `<p` followed by a space or `>`, not `<pre`
        if !after.starts_with([' ', '>', '\n', '\t']) {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        let attrs = &after[..gt];
        let Some(close) = after[gt..].find("</p>") else {
            break;
        };
        let body = &after[gt + 1..gt + close];
        rest = &after[gt + close + 4..];
        let begin = attr(attrs, "begin").and_then(ttml_time);
        let text = decode_entities(&strip_tags(&drop_background(body)));
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            continue;
        }
        if begin.is_none() {
            timed = false;
        }
        out.push(Line {
            time: begin.unwrap_or(0.),
            text,
        });
    }
    let timed = timed && !out.is_empty();
    (out, timed)
}

/// The Cider track of `now-playing`'s answer.
pub fn parse_now_playing(v: &Value) -> Option<(Track, f64, Option<bool>)> {
    let info = v.get("info")?;
    if info.is_null() {
        return None;
    }
    // `String(playParams.id ?? playParams.catalogId)`: either may be a number
    let id = [&info["playParams"]["id"], &info["playParams"]["catalogId"]]
        .into_iter()
        .find_map(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default();
    let track = Track {
        id,
        kind: info["playParams"]["kind"].as_str().unwrap_or("song").into(),
        name: info["name"].as_str().unwrap_or("").into(),
        artist: info["artistName"].as_str().unwrap_or("").into(),
        album: info["albumName"].as_str().unwrap_or("").into(),
        duration_ms: info["durationInMillis"].as_i64().unwrap_or(0),
        in_library: info["inLibrary"].as_bool().unwrap_or(false),
        in_favorites: info["inFavorites"].as_bool().unwrap_or(false),
        has_lyrics: info["hasLyrics"].as_bool() != Some(false),
        synced: info["hasTimeSyncedLyrics"].as_bool().unwrap_or(false),
    };
    let shuffle = info["shuffleMode"].as_i64().map(|m| m == 1);
    Some((track, info["currentPlaybackTime"].as_f64().unwrap_or(0.), shuffle))
}

/// The queue after the current item, each with the index Cider wants for removing.
pub fn parse_queue(v: &Value) -> Vec<Item> {
    let items: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        _ => v["queue"]
            .as_array()
            .map(|a| a.iter().collect())
            .unwrap_or_default(),
    };
    let current = items.iter().position(|i| i["_state"]["current"] == 2);
    let skip = current.map_or(0, |c| c + 1);
    items
        .iter()
        .enumerate()
        .skip(skip)
        .map(|(n, item)| {
            let a = &item["attributes"];
            Item {
                index: n as i64 + 1,
                id: a["playParams"]["id"]
                    .as_str()
                    .or_else(|| item["id"].as_str())
                    .unwrap_or("")
                    .to_owned(),
                kind: item["type"].as_str().unwrap_or("songs").to_owned(),
                name: a["name"].as_str().unwrap_or("").into(),
                artist: a["artistName"].as_str().unwrap_or("").into(),
                duration_ms: a["durationInMillis"].as_i64().unwrap_or(0),
            }
        })
        .collect()
}

struct Client {
    base: String,
    token: String,
}

/// What curl reads on stdin: every user can read a command line, and this has the token.
fn curl_input(c: &Client, method: &str, path: &str, body: Option<&Value>) -> String {
    let token = format!("apptoken: {}", c.token);
    let body = body.map(Value::to_string);
    let url = format!("{}{path}", c.base);
    let mut lines = vec![
        ("silent", None),
        ("max-time", Some("3")),
        ("request", Some(method)),
        ("write-out", Some("\n%{http_code}")),
        ("url", Some(url.as_str())),
    ];
    if !c.token.is_empty() {
        lines.push(("header", Some(&token)));
    }
    if let Some(b) = &body {
        lines.push(("header", Some("Content-Type: application/json")));
        lines.push(("data", Some(b)));
    }
    crate::panels::settings::calendars::curl_config(&lines)
}

/// `(http status, body)`; status 0 when nothing answered.
async fn request(c: &Client, method: &str, path: &str, body: Option<&Value>) -> (u16, Option<Value>) {
    let config = curl_input(c, method, path, body);
    let run = async {
        let mut child = Process::new("curl")
            .args(["-K", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut stdin = child.stdin.take()?;
        stdin.write_all(config.as_bytes()).await.ok()?;
        drop(stdin);
        child.wait_with_output().await.ok()
    };
    let Some(out) = run.await else {
        return (0, None);
    };
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    let code: u16 = code.trim().parse().unwrap_or(0);
    (code, serde_json::from_str(body).ok())
}

async fn amapi(c: &Client, path: &str) -> (u16, Option<Value>) {
    let (code, json) = request(c, "POST", "/api/v1/amapi/run-v3", Some(&json!({ "path": path }))).await;
    (code, json.map(|j| j.get("data").cloned().unwrap_or(j)))
}

fn is_cider(p: &mpris::Player) -> bool {
    format!("{} {} {}", p.identity, p.desktop_entry, p.bus_name)
        .to_lowercase()
        .contains("cider")
}

pub struct Cider;

struct Run {
    client: Client,
    storefront: String,
}

impl Run {
    async fn poll(&mut self, io: &Io<Cider>, player_playing: bool) {
        let (code, json) = request(&self.client, "GET", "/api/v1/playback/now-playing", None).await;
        if !self.note_status(io, code) {
            return;
        }
        let parsed = json.as_ref().and_then(parse_now_playing);
        let Some((track, position, shuffle)) = parsed.filter(|_| code != 204 && code != 404) else {
            io.state.modify(|s| s.track = None);
            return;
        };
        let changed = io.state.get().track.as_ref().map(|t| t.id.as_str()) != Some(track.id.as_str());
        io.state.modify(|s| {
            s.track = Some(track.clone());
            // the reading is kept while the clock we run from still agrees with it, so a
            // steady song leaves the state alone (every change redraws the desk)
            let at = now_ms();
            let drift = if s.playing && player_playing {
                (s.current_position(at) - position).abs()
            } else {
                (s.position - position).abs()
            };
            if s.playing != player_playing || drift > 0.8 || s.position_at == 0 {
                s.position = position;
                s.position_at = at;
            }
            s.playing = player_playing;
            if let Some(sh) = shuffle {
                s.shuffle = sh;
            }
        });
        if changed {
            self.lyrics(io, &track).await;
        }
    }

    fn note_status(&self, io: &Io<Cider>, code: u16) -> bool {
        let (reachable, status, ok) = match code {
            0 => (false, "off", false),
            401 | 403 => (true, "token", false),
            _ => (true, "ok", true),
        };
        io.state.modify(|s| {
            s.reachable = reachable;
            s.status = status.into();
        });
        ok
    }

    async fn storefront(&mut self) -> String {
        if self.storefront.is_empty() {
            let (_, j) = amapi(&self.client, "/v1/me/storefront").await;
            self.storefront = j
                .and_then(|j| j["data"][0]["id"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "us".into());
        }
        self.storefront.clone()
    }

    async fn lyrics(&mut self, io: &Io<Cider>, track: &Track) {
        io.state.modify(|s| {
            s.lines.clear();
            s.lyrics_status = if track.id.is_empty() || !track.has_lyrics {
                "none".into()
            } else {
                "loading".into()
            };
        });
        if track.id.is_empty() || !track.has_lyrics {
            return;
        }
        let sf = self.storefront().await;
        let (_, j) = amapi(
            &self.client,
            &format!("/v1/catalog/{sf}/songs/{}/lyrics", track.id),
        )
        .await;
        let ttml = j
            .and_then(|j| j["data"][0]["attributes"]["ttml"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let (lines, timed) = parse_ttml(&ttml);
        // the track may have changed while we waited
        if io.state.get().track.as_ref().map(|t| &t.id) != Some(&track.id) {
            return;
        }
        io.state.modify(|s| {
            s.lyrics_status = if lines.is_empty() {
                "none".into()
            } else if timed {
                "ok".into()
            } else {
                "unsynced".into()
            };
            s.lines = lines;
        });
    }

    async fn queue(&self, io: &Io<Cider>) {
        let (_, json) = request(&self.client, "GET", "/api/v1/playback/queue", None).await;
        let items = json.as_ref().map(parse_queue).unwrap_or_default();
        io.state.modify(|s| s.up_next = items);
    }

    async fn library(&self, io: &Io<Cider>, force: bool) {
        let s = io.state.get();
        if s.library_loading
            || (!force && !s.library.is_empty() && now_ms() - s.library_at < LIBRARY_FRESH_MS)
        {
            return;
        }
        io.state.modify(|s| s.library_loading = true);
        let mut got = Vec::new();
        let mut offset = 0;
        loop {
            let (_, json) = request(
                &self.client,
                "POST",
                "/api/v1/amapi/run-v3",
                Some(&json!({ "path": format!("/v1/me/library/songs?limit=100&offset={offset}") })),
            )
            .await;
            let page = json
                .map(|j| j.get("data").cloned().unwrap_or(j))
                .unwrap_or(Value::Null);
            let (songs, more) = parse_library(&page);
            got.extend(songs);
            if !more || got.len() >= LIBRARY_MAX {
                break;
            }
            offset += 100;
        }
        got.truncate(LIBRARY_MAX);
        io.state.modify(|s| {
            s.library = got;
            s.library_at = now_ms();
            s.library_loading = false;
        });
    }

    async fn post(&self, path: &str, body: Option<Value>) -> u16 {
        request(&self.client, "POST", path, body.as_ref()).await.0
    }

    async fn command(&mut self, io: &Io<Cider>, c: Command) {
        match c {
            Command::AddToLibrary => {
                let Some(t) = io.state.get().track.clone() else {
                    return;
                };
                io.state.modify(|s| {
                    if let Some(t) = s.track.as_mut() {
                        t.in_library = true;
                    }
                });
                let code = self.post("/api/v1/playback/add-to-library", None).await;
                if !(200..300).contains(&code) {
                    io.state.modify(|s| {
                        if let Some(x) = s.track.as_mut().filter(|x| x.id == t.id) {
                            x.in_library = false;
                        }
                    });
                }
            }
            Command::RemoveFromQueue(index) => {
                self.post(
                    "/api/v1/playback/queue/remove-by-index",
                    Some(json!({ "index": index })),
                )
                .await;
                self.queue(io).await;
            }
            Command::MoveInQueue(from, to) => {
                self.post(
                    "/api/v1/playback/queue/move-to-position",
                    Some(json!({ "startIndex": from, "destinationIndex": to })),
                )
                .await;
                self.queue(io).await;
            }
            Command::ToggleShuffle => {
                self.post("/api/v1/playback/toggle-shuffle", None).await;
                let (_, j) = request(&self.client, "GET", "/api/v1/playback/shuffle-mode", None).await;
                if let Some(v) = j.and_then(|j| j["value"].as_i64()) {
                    io.state.modify(|s| s.shuffle = v == 1);
                }
                self.queue(io).await;
            }
            Command::ClearQueue => {
                self.post("/api/v1/playback/queue/clear-queue", None).await;
                self.queue(io).await;
            }
            Command::PlayItems(items) => {
                let mut it = items.into_iter().filter(|(id, _)| !id.is_empty());
                let Some((id, kind)) = it.next() else { return };
                self.post(
                    "/api/v1/playback/play-item",
                    Some(json!({ "type": kind, "id": id })),
                )
                .await;
                for (id, kind) in it {
                    self.post(
                        "/api/v1/playback/play-later",
                        Some(json!({ "type": kind, "id": id })),
                    )
                    .await;
                }
                self.queue(io).await;
            }
            Command::RefreshQueue => self.queue(io).await,
            Command::LoadLibrary(force) => self.library(io, force).await,
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

async fn keyring_token() -> String {
    let out = Process::new("sh")
        .args(["-c", "command -v secret-tool >/dev/null && secret-tool lookup application hecate service cider 2>/dev/null"])
        .output()
        .await;
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

fn client(config: &Config, keyring: &str) -> Client {
    let url = &config.apple.cider.url;
    Client {
        base: if url.is_empty() {
            "http://localhost:10767".into()
        } else {
            url.trim_end_matches('/').to_owned()
        },
        token: if config.apple.cider.token.is_empty() {
            keyring.to_owned()
        } else {
            config.apple.cider.token.clone()
        },
    }
}

impl Service for Cider {
    const NAME: &'static str = "apple-cider";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut keyring = String::new();
        let mut asked = false;
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        let mut n = 0u64;
        loop {
            let config = io.config.borrow().clone();
            if !config.apple.cider.enable {
                io.state.set(State::default());
                asked = false;
                if io.config.changed().await.is_err() {
                    return;
                }
                continue;
            }
            if !asked {
                keyring = keyring_token().await;
                asked = true;
            }
            let mut run = Run {
                client: client(&config, &keyring),
                storefront: String::new(),
            };
            io.state.modify(|s| s.enabled = true);
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        let players = crate::services::Handle::<mpris::Mpris>::get().state();
                        let cider = players.players.iter().find(|p| is_cider(p)).cloned();
                        let open = cider.is_some();
                        let was_open = io.state.get().open;
                        io.state.modify(|s| s.open = open);
                        if !open {
                            if was_open {
                                io.state.modify(|s| {
                                    *s = State { enabled: true, ..State::default() };
                                });
                            }
                            continue;
                        }
                        let playing = cider.is_some_and(|p| p.is_playing());
                        run.poll(&io, playing).await;
                        if n.is_multiple_of(8) { run.queue(&io).await; }
                        n += 1;
                    }
                    c = io.commands.recv() => {
                        let Some(c) = c else { return };
                        if io.state.get().open { run.command(&io, c).await; }
                    }
                    ch = io.config.changed() => {
                        if ch.is_err() { return }
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
