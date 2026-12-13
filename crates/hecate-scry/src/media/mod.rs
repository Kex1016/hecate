//! Video and audio around the widget's player (plan part 10d, the ScryVideo and ScryAudio
//! boards): chapters, sound and subtitle tracks, speed, volume, the a-b loop, the buffer, the
//! seek bar's thumbnails, screenshots, a folder of audio played as a list (shuffle, repeat),
//! and MPRIS ([`mpris`]) so the shell's media panel and the media keys control it.
//!
//! mpv's state comes in as the widget's [`hecate_mpv::Event`]s: [`Media::observe`] asks for the
//! properties the boards show once the player exists, and [`Media::event`] keeps them. Lists
//! (chapters, tracks) are read by index when their count changes or a file loads.

pub mod mpris;
pub mod view;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use haiiro_iced::iced::widget::image::Handle;
use hecate_mpv::{Event, Format, Player, Value};

/// A chapter mark.
#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub time: f64,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Sub,
}

/// A stream of the file (or an external subtitle file).
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: i64,
    pub kind: TrackKind,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub channels: Option<i64>,
    pub selected: bool,
    pub external: bool,
}

impl Track {
    /// The board's line: `stereo · opus`, `english · srt`, `commentary · en`.
    pub fn words(&self) -> String {
        let name = self
            .title
            .clone()
            .or_else(|| self.lang.as_deref().map(language))
            .or_else(|| self.channels.map(channels));
        let mut parts: Vec<String> = Vec::new();
        if let Some(n) = name {
            parts.push(n.to_lowercase());
        }
        if self.title.is_some()
            && let Some(l) = &self.lang
        {
            parts.push(l.clone());
        } else if let Some(c) = &self.codec {
            parts.push(c.to_lowercase());
        }
        if parts.is_empty() {
            parts.push(format!("track {}", self.id));
        }
        parts.join(" · ")
    }
}

/// `2` -> `stereo`.
pub fn channels(n: i64) -> String {
    match n {
        1 => "mono".into(),
        2 => "stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n} channels"),
    }
}

fn language(code: &str) -> String {
    match code {
        "en" | "eng" => "english",
        "hu" | "hun" => "magyar",
        "de" | "ger" | "deu" => "deutsch",
        "fr" | "fre" | "fra" => "français",
        "es" | "spa" => "español",
        "ja" | "jpn" => "日本語",
        "it" | "ita" => "italiano",
        other => other,
    }
    .to_owned()
}

/// What happens at the end of an audio file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    /// The next file, and stop after the last.
    #[default]
    Off,
    /// The next file, the first after the last.
    Folder,
    /// This file again.
    One,
}

impl Repeat {
    pub fn next(self) -> Repeat {
        match self {
            Repeat::Off => Repeat::Folder,
            Repeat::Folder => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Repeat::Off => "repeat off",
            Repeat::Folder => "repeat the folder",
            Repeat::One => "repeat this",
        }
    }
}

/// An audio file's tags, for the playlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tags {
    pub title: Option<String>,
    pub track: Option<u32>,
    pub duration: Option<f64>,
}

const OBSERVED: &[(&str, Format)] = &[
    ("chapter-list/count", Format::Int),
    ("chapter", Format::Int),
    ("track-list/count", Format::Int),
    ("aid", Format::String),
    ("sid", Format::String),
    ("volume", Format::Double),
    ("mute", Format::Flag),
    ("speed", Format::Double),
    ("ab-loop-a", Format::String),
    ("ab-loop-b", Format::String),
    ("demuxer-cache-time", Format::Double),
    ("media-title", Format::String),
];

/// What Scry keeps of mpv's state beyond what the widget does.
#[derive(Debug, Clone)]
pub struct Media {
    observed: bool,
    pub chapters: Vec<Chapter>,
    pub chapter: Option<usize>,
    pub tracks: Vec<Track>,
    pub volume: f64,
    pub mute: bool,
    pub speed: f64,
    pub ab: (Option<f64>, Option<f64>),
    /// How far mpv has read ahead (seconds into the file).
    pub cached_until: Option<f64>,
    pub title: Option<String>,
    /// The pointer over the seek bar, as a fraction.
    pub hover: Option<f32>,
    /// Seek-bar thumbnails by file and hundredth of the length.
    pub previews: HashMap<(PathBuf, u32), Option<Handle>>,
    pub repeat: Repeat,
    pub shuffle: bool,
    /// A shuffled order of the folder's audio, when shuffling.
    pub order: Vec<PathBuf>,
    pub tags: HashMap<PathBuf, Tags>,
    /// Lengths learnt while playing, for the gallery's tiles.
    pub durations: HashMap<PathBuf, f64>,
}

impl Default for Media {
    fn default() -> Self {
        Media {
            observed: false,
            chapters: Vec::new(),
            chapter: None,
            tracks: Vec::new(),
            volume: 100.,
            mute: false,
            speed: 1.,
            ab: (None, None),
            cached_until: None,
            title: None,
            hover: None,
            previews: HashMap::new(),
            repeat: Repeat::Off,
            shuffle: false,
            order: Vec::new(),
            tags: HashMap::new(),
            durations: HashMap::new(),
        }
    }
}

fn parse_time(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|t| t.is_finite())
}

impl Media {
    /// Ask the player for what the boards show (once per player) and set the start volume.
    pub fn observe(&mut self, p: &Player, volume: f64) {
        if self.observed {
            return;
        }
        self.observed = true;
        for (name, f) in OBSERVED {
            let _ = p.mpv().observe(name, *f);
        }
        let _ = p.mpv().set_property("volume", volume);
        self.volume = volume;
    }

    /// A new file: forget the old one's lists.
    pub fn reset(&mut self) {
        self.chapters.clear();
        self.chapter = None;
        self.tracks.clear();
        self.ab = (None, None);
        self.cached_until = None;
        self.title = None;
        self.hover = None;
    }

    /// Keep what an event says. `player` reads lists by index.
    pub fn event(&mut self, e: &Event, player: Option<&Player>, path: Option<&Path>) {
        match e {
            Event::FileLoaded => {
                if let Some(p) = player {
                    self.read_chapters(p);
                    self.read_tracks(p);
                }
            }
            Event::Property(name, v) => {
                let float = || match v {
                    Value::Double(d) => Some(*d),
                    Value::Int(i) => Some(*i as f64),
                    _ => None,
                };
                let string = || match v {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    _ => None,
                };
                match name.as_str() {
                    "chapter-list/count" => {
                        if let Some(p) = player {
                            self.read_chapters(p);
                        }
                    }
                    "chapter" => {
                        self.chapter = match v {
                            Value::Int(i) if *i >= 0 => Some(*i as usize),
                            _ => None,
                        }
                    }
                    "track-list/count" | "aid" | "sid" => {
                        if let Some(p) = player {
                            self.read_tracks(p);
                        }
                    }
                    "volume" => {
                        if let Some(f) = float() {
                            self.volume = f;
                        }
                    }
                    "mute" => self.mute = matches!(v, Value::Flag(true)),
                    "speed" => {
                        if let Some(f) = float() {
                            self.speed = f;
                        }
                    }
                    "ab-loop-a" => self.ab.0 = string().as_deref().and_then(parse_time),
                    "ab-loop-b" => self.ab.1 = string().as_deref().and_then(parse_time),
                    "demuxer-cache-time" => self.cached_until = float(),
                    "media-title" => self.title = string(),
                    "duration" => {
                        if let (Some(d), Some(path)) = (float(), path) {
                            self.durations.insert(path.to_path_buf(), d);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn read_chapters(&mut self, p: &Player) {
        let m = p.mpv();
        let n = m.get_i64("chapter-list/count").unwrap_or(0).clamp(0, 999);
        self.chapters = (0..n)
            .filter_map(|i| {
                let time = m.get_f64(&format!("chapter-list/{i}/time"))?;
                let title = m
                    .get_string(&format!("chapter-list/{i}/title"))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| format!("chapter {}", i + 1));
                Some(Chapter { time, title })
            })
            .collect();
    }

    fn read_tracks(&mut self, p: &Player) {
        let m = p.mpv();
        let n = m.get_i64("track-list/count").unwrap_or(0).clamp(0, 999);
        self.tracks = (0..n)
            .filter_map(|i| {
                let get = |k: &str| {
                    m.get_string(&format!("track-list/{i}/{k}"))
                        .filter(|s| !s.is_empty())
                };
                let kind = match get("type")?.as_str() {
                    "video" => TrackKind::Video,
                    "audio" => TrackKind::Audio,
                    "sub" => TrackKind::Sub,
                    _ => return None,
                };
                Some(Track {
                    id: m.get_i64(&format!("track-list/{i}/id"))?,
                    kind,
                    title: get("title"),
                    lang: get("lang"),
                    codec: get("codec"),
                    channels: m.get_i64(&format!("track-list/{i}/demux-channel-count")),
                    selected: m.get_flag(&format!("track-list/{i}/selected")).unwrap_or(false),
                    external: m.get_flag(&format!("track-list/{i}/external")).unwrap_or(false),
                })
            })
            .collect();
    }

    pub fn tracks_of(&self, kind: TrackKind) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(move |t| t.kind == kind)
    }

    /// The chapter at `t` seconds.
    pub fn chapter_at(&self, t: f64) -> Option<&Chapter> {
        self.chapters.iter().rev().find(|c| c.time <= t + 1e-3)
    }

    /// `[`, `]`, Backspace.
    pub fn speed(&self, p: &Player, s: crate::app::keys::Speed) {
        use crate::app::keys::Speed as S;
        let m = p.mpv();
        let _ = match s {
            S::Up => m.command(&["multiply", "speed", "1.1"]),
            S::Down => m.command(&["multiply", "speed", "0.9091"]),
            S::Reset => m.set_property("speed", 1.0f64),
        };
    }

    /// `A` / `B`: set the loop's end here, or clear it when it is already set.
    pub fn ab_loop(&self, p: &Player, b: bool, position: Option<f64>) {
        let m = p.mpv();
        let (prop, now) = if b {
            ("ab-loop-b", self.ab.1)
        } else {
            ("ab-loop-a", self.ab.0)
        };
        let _ = match (now, position) {
            (Some(_), _) => m.set_property(prop, "no"),
            (None, Some(pos)) => m.set_property(prop, format!("{pos:.3}").as_str()),
            (None, None) => Ok(()),
        };
    }

    pub fn volume(&self, p: &Player, by: f64) {
        let v = (self.volume + by).clamp(0., 130.);
        let _ = p.mpv().set_property("volume", v);
    }

    pub fn set_volume(&self, p: &Player, v: f64) {
        let _ = p.mpv().set_property("volume", v.clamp(0., 130.));
    }

    pub fn mute(&self, p: &Player) {
        let _ = p.mpv().command(&["cycle", "mute"]);
    }

    pub fn chapter_step(&self, p: &Player, by: i64) {
        let _ = p.mpv().command(&["add", "chapter", &by.to_string()]);
    }

    pub fn cycle_track(&self, p: &Player, kind: TrackKind) {
        let what = match kind {
            TrackKind::Audio => "audio",
            TrackKind::Sub => "sub",
            TrackKind::Video => "video",
        };
        let _ = p.mpv().command(&["cycle", what]);
    }

    /// Pick a track by id (`None`: off).
    pub fn set_track(&self, p: &Player, kind: TrackKind, id: Option<i64>) {
        let prop = match kind {
            TrackKind::Audio => "aid",
            TrackKind::Sub => "sid",
            TrackKind::Video => "vid",
        };
        let v = id.map_or("no".to_string(), |i| i.to_string());
        let _ = p.mpv().set_property(prop, v.as_str());
    }

    /// Save this frame (as decoded, no subtitles) to `dir`; returns the file.
    pub fn screenshot(&self, p: &Player, dir: &Path, playing: &Path) -> Result<PathBuf, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let stem = playing
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "frame".into());
        let pos = p.mpv().get_f64("time-pos").unwrap_or(0.);
        let file = crate::app::files::free_name(
            dir,
            &format!("{stem}-{}", hecate_scry::info::clock(pos).replace(':', ".")),
            "png",
        );
        let f = file.to_str().ok_or("the screenshots folder needs a UTF-8 path")?;
        p.mpv()
            .command(&["screenshot-to-file", f, "video"])
            .map(|_| file.clone())
            .map_err(|e| e.to_string())
    }

    /// The next audio file after `current` in `list` (the folder's audio), by shuffle and
    /// repeat. `None`: stop.
    pub fn next_audio(&self, list: &[PathBuf], current: &Path, by: i64, at_end: bool) -> Option<PathBuf> {
        if at_end && self.repeat == Repeat::One {
            return Some(current.to_path_buf());
        }
        let order: &[PathBuf] = if self.shuffle && !self.order.is_empty() {
            &self.order
        } else {
            list
        };
        let n = order.len() as i64;
        if n == 0 {
            return None;
        }
        let i = order.iter().position(|p| p == current)? as i64 + by;
        if (0..n).contains(&i) {
            return Some(order[i as usize].clone());
        }
        (self.repeat == Repeat::Folder || !at_end).then(|| order[i.rem_euclid(n) as usize].clone())
    }

    /// Turn shuffle on or off; on, the order starts with `current`.
    pub fn toggle_shuffle(&mut self, list: &[PathBuf], current: Option<&Path>) {
        self.shuffle = !self.shuffle;
        self.order.clear();
        if self.shuffle {
            let mut rest: Vec<PathBuf> = list
                .iter()
                .filter(|p| Some(p.as_path()) != current)
                .cloned()
                .collect();
            shuffle(&mut rest, seed());
            self.order.extend(current.map(Path::to_path_buf));
            self.order.extend(rest);
        }
    }
}

fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64)
        | 1
}

/// Fisher-Yates on a xorshift.
pub fn shuffle<T>(v: &mut [T], mut s: u64) {
    for i in (1..v.len()).rev() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        let j = (s % (i as u64 + 1)) as usize;
        v.swap(i, j);
    }
}

/// Read the tags of `files` (the folder's audio) on a thread, calling `done` for each.
pub fn read_tags(files: Vec<PathBuf>, done: impl Fn(PathBuf, Tags) + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("scry-tags".into())
        .spawn(move || {
            for f in files.into_iter().take(2000) {
                let m = hecate_scry::media::audio_meta(&f);
                done(
                    f,
                    Tags {
                        title: m.as_ref().and_then(|m| m.title.clone()),
                        track: m.as_ref().and_then(|m| m.track),
                        duration: m.as_ref().and_then(|m| m.duration).map(|d| d.as_secs_f64()),
                    },
                );
            }
        });
}

/// The hundredth of `length` the pointer is over (the seek preview's key).
pub fn bucket(fraction: f32) -> u32 {
    (fraction.clamp(0., 1.) * 100.).round() as u32
}

/// A seek-bar thumbnail of `file` at `percent` of its length, `max` pixels wide, by
/// ffmpegthumbnailer (`exe`). Blocks.
pub fn seek_preview(exe: &Path, file: &Path, percent: u32, max: u32) -> Option<Handle> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("hecate-scry-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join(format!("seek-{percent}.png"));
    let ok = std::process::Command::new(exe)
        .arg("-i")
        .arg(file)
        .arg("-o")
        .arg(&out)
        .args([
            "-s",
            &max.to_string(),
            "-c",
            "png",
            "-q",
            "5",
            "-t",
            &format!("{}%", percent.min(99)),
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let bytes = ok.then(|| std::fs::read(&out).ok()).flatten();
    let _ = std::fs::remove_file(&out);
    let img = image::load_from_memory(&bytes?).ok()?.into_rgba8();
    Some(Handle::from_rgba(img.width(), img.height(), img.into_raw()))
}

/// The cover of what plays, written where MPRIS clients can read it (`mpris:artUrl`).
pub fn art_file(path: &Path, cover: Option<&[u8]>) -> Option<PathBuf> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    if let Some(bytes) = cover {
        let mut h = DefaultHasher::new();
        path.hash(&mut h);
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("hecate-scry");
        std::fs::create_dir_all(&dir).ok()?;
        let file = dir.join(format!("cover-{:016x}", h.finish()));
        if !file.exists() {
            std::fs::write(&file, bytes).ok()?;
        }
        return Some(file);
    }
    hecate_scry::media::folder_cover(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Vec<PathBuf> {
        ["a", "b", "c"].iter().map(PathBuf::from).collect()
    }

    #[test]
    fn the_folder_plays_as_a_list() {
        let mut m = Media::default();
        let l = list();
        assert_eq!(m.next_audio(&l, Path::new("a"), 1, true), Some("b".into()));
        assert_eq!(m.next_audio(&l, Path::new("c"), 1, true), None);
        // `j` past the end goes round; the end of the last file stops.
        assert_eq!(m.next_audio(&l, Path::new("c"), 1, false), Some("a".into()));
        m.repeat = Repeat::Folder;
        assert_eq!(m.next_audio(&l, Path::new("c"), 1, true), Some("a".into()));
        m.repeat = Repeat::One;
        assert_eq!(m.next_audio(&l, Path::new("b"), 1, true), Some("b".into()));
        assert_eq!(m.next_audio(&l, Path::new("b"), 1, false), Some("c".into()));
        assert_eq!(m.next_audio(&l, Path::new("b"), -1, false), Some("a".into()));
    }

    #[test]
    fn shuffle_starts_with_what_plays_and_keeps_every_file() {
        let mut m = Media::default();
        let l: Vec<PathBuf> = (0..20).map(|i| PathBuf::from(i.to_string())).collect();
        m.toggle_shuffle(&l, Some(Path::new("7")));
        assert_eq!(m.order[0], PathBuf::from("7"));
        let mut sorted = m.order.clone();
        sorted.sort();
        let mut want = l.clone();
        want.sort();
        assert_eq!(sorted, want);
        assert_eq!(
            m.next_audio(&l, Path::new("7"), 1, true),
            Some(m.order[1].clone())
        );
        m.toggle_shuffle(&l, None);
        assert!(m.order.is_empty());
    }

    #[test]
    fn track_words_follow_the_board() {
        let t = Track {
            id: 1,
            kind: TrackKind::Audio,
            title: None,
            lang: None,
            codec: Some("opus".into()),
            channels: Some(2),
            selected: true,
            external: false,
        };
        assert_eq!(t.words(), "stereo · opus");
        let s = Track {
            id: 2,
            kind: TrackKind::Sub,
            title: None,
            lang: Some("hun".into()),
            codec: Some("ass".into()),
            channels: None,
            selected: false,
            external: true,
        };
        assert_eq!(s.words(), "magyar · ass");
        let c = Track {
            title: Some("Commentary".into()),
            lang: Some("en".into()),
            ..s
        };
        assert_eq!(c.words(), "commentary · en");
    }

    #[test]
    fn the_seek_bar_keys_by_hundredths() {
        assert_eq!(bucket(0.0), 0);
        assert_eq!(bucket(0.424), 42);
        assert_eq!(bucket(2.0), 100);
    }
}
