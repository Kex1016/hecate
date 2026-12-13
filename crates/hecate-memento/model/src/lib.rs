//! **Memento**'s model: what a recording is asked to be, the command line that carries it from
//! the shell to `hecate-memento`, the events `hecate-memento` prints back, and the estimates
//! Settings › recording shows (bit rate, the replay buffer's memory).
//!
//! No GStreamer here: the shell links this crate, the recorder links GStreamer.
//!
//! The conversation with a running `hecate-memento`:
//!
//! - it is started with [`Options::to_args`] (`record …` or `replay …`);
//! - it reads [`Command`]s from stdin, one per line (`stop`, `pause`, `resume`, `save`), and
//!   stops cleanly, finishing the file, when stdin closes (so a shell that dies or restarts
//!   never leaves a half-written recording behind);
//! - it prints one [`Event`] per line on stdout as JSON.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The video codec. H.264 is the default: it plays everywhere.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    #[default]
    H264,
    H265,
    Av1,
}

impl Codec {
    pub const ALL: [Codec; 3] = [Codec::H264, Codec::H265, Codec::Av1];

    /// As the config and the command line spell it.
    pub fn id(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::H265 => "h265",
            Codec::Av1 => "av1",
        }
    }

    /// As people read it.
    pub fn label(self) -> &'static str {
        match self {
            Codec::H264 => "h.264",
            Codec::H265 => "h.265",
            Codec::Av1 => "av1",
        }
    }

    pub fn from_id(id: &str) -> Option<Codec> {
        Codec::ALL.into_iter().find(|c| c.id() == id || c.label() == id)
    }

    /// Bits next to H.264's for the same look: H.265 and AV1 need fewer.
    pub fn efficiency(self) -> f64 {
        match self {
            Codec::H264 => 1.0,
            Codec::H265 => 0.65,
            Codec::Av1 => 0.55,
        }
    }
}

/// The file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    /// Plays everywhere; one mixed sound track.
    #[default]
    Mp4,
    /// Survives a crash mid-recording; the microphone gets a track of its own.
    Mkv,
}

impl Container {
    pub const ALL: [Container; 2] = [Container::Mp4, Container::Mkv];

    pub fn id(self) -> &'static str {
        match self {
            Container::Mp4 => "mp4",
            Container::Mkv => "mkv",
        }
    }

    pub fn from_id(id: &str) -> Option<Container> {
        Container::ALL.into_iter().find(|c| c.id() == id)
    }

    pub fn extension(self) -> &'static str {
        self.id()
    }
}

/// How many bits a frame gets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Small,
    Balanced,
    #[default]
    High,
    /// Constant quantiser at the codec's finest step (x264: truly lossless).
    Lossless,
}

impl Quality {
    pub const ALL: [Quality; 4] = [
        Quality::Small,
        Quality::Balanced,
        Quality::High,
        Quality::Lossless,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Quality::Small => "small",
            Quality::Balanced => "balanced",
            Quality::High => "high",
            Quality::Lossless => "lossless",
        }
    }

    pub fn from_id(id: &str) -> Option<Quality> {
        Quality::ALL.into_iter().find(|q| q.id() == id)
    }

    /// H.264 bits per pixel per frame. "high" is about 18 Mbit/s at 2560x1440 at 60 (board
    /// Recording). Lossless has no target rate; this is what screen content tends to take, for
    /// the estimate only.
    pub fn bits_per_pixel(self) -> f64 {
        match self {
            Quality::Small => 0.03,
            Quality::Balanced => 0.055,
            Quality::High => 0.0814,
            Quality::Lossless => 0.35,
        }
    }
}

/// What to record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// A whole output, by connector name.
    Output(String),
    /// A window, by hecate's IPC window id.
    Window(u64),
    /// A rectangle in the global layout, in logical pixels (what the region selector draws):
    /// the output under its centre is recorded, cropped to it.
    Region(Rect),
}

/// A rectangle in logical pixels of the global layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    /// `X,Y,WxH` (or wf-recorder's `X,Y WxH`).
    pub fn parse(text: &str) -> Option<Rect> {
        let text = text.trim().replace(' ', ",");
        let mut parts = text.split(',');
        let (x, y, size) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let (w, h) = size.split_once('x')?;
        let r = Rect {
            x: x.parse().ok()?,
            y: y.parse().ok()?,
            width: w.parse().ok()?,
            height: h.parse().ok()?,
        };
        (r.width > 0 && r.height > 0).then_some(r)
    }

    pub fn arg(&self) -> String {
        format!("{},{},{}x{}", self.x, self.y, self.width, self.height)
    }
}

/// Recording or replay buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Into a file until stopped.
    Record,
    /// The last `seconds` kept in memory, saved as a clip on `save`.
    Replay { seconds: u32 },
}

/// The replay buffer's length range (plan part 6: 5 s to 10 min).
pub const REPLAY_MIN: u32 = 5;
pub const REPLAY_MAX: u32 = 600;
pub const REPLAY_DEFAULT: u32 = 30;

/// Everything a run needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Options {
    pub mode: Mode,
    pub target: Target,
    pub codec: Codec,
    pub container: Container,
    pub quality: Quality,
    /// Frames a second at most (the screen's own rate below it).
    pub fps: u32,
    /// Paint the pointer in.
    pub cursor: bool,
    /// What you hear: the default output's monitor.
    pub system_audio: bool,
    /// The default input.
    pub microphone: bool,
    /// Where files go.
    pub dir: PathBuf,
}

impl Options {
    pub fn new(mode: Mode, target: Target, dir: impl Into<PathBuf>) -> Options {
        Options {
            mode,
            target,
            codec: Codec::default(),
            container: Container::default(),
            quality: Quality::default(),
            fps: 60,
            cursor: true,
            system_audio: false,
            microphone: false,
            dir: dir.into(),
        }
    }

    /// `hecate-memento`'s arguments (without the program).
    pub fn to_args(&self) -> Vec<String> {
        let mut a: Vec<String> = Vec::new();
        match self.mode {
            Mode::Record => a.push("record".into()),
            Mode::Replay { seconds } => {
                a.push("replay".into());
                a.push("--seconds".into());
                a.push(seconds.to_string());
            }
        }
        match &self.target {
            Target::Output(name) => {
                a.push("--output".into());
                a.push(name.clone());
            }
            Target::Window(id) => {
                a.push("--window".into());
                a.push(id.to_string());
            }
            Target::Region(r) => {
                a.push("--region".into());
                a.push(r.arg());
            }
        }
        a.extend([
            "--codec".into(),
            self.codec.id().into(),
            "--container".into(),
            self.container.id().into(),
            "--quality".into(),
            self.quality.id().into(),
            "--fps".into(),
            self.fps.to_string(),
        ]);
        a.push(if self.cursor { "--cursor" } else { "--no-cursor" }.into());
        if self.system_audio {
            a.push("--system-audio".into());
        }
        if self.microphone {
            a.push("--mic".into());
        }
        a.push("--dir".into());
        a.push(self.dir.display().to_string());
        a
    }

    /// The reverse of [`Options::to_args`]; `args` without the program.
    pub fn parse(args: &[String]) -> Result<Options, String> {
        let mut it = args.iter();
        let mode = match it.next().map(String::as_str) {
            Some("record") => Mode::Record,
            Some("replay") => Mode::Replay {
                seconds: REPLAY_DEFAULT,
            },
            Some(other) => return Err(format!("unknown command {other:?} (record or replay)")),
            None => return Err("record or replay?".into()),
        };
        let mut o = Options::new(mode, Target::Output(String::new()), PathBuf::new());
        let mut target = None;
        let mut dir = None;
        while let Some(flag) = it.next() {
            let mut value = |what: &str| it.next().cloned().ok_or_else(|| format!("{flag} needs {what}"));
            match flag.as_str() {
                "--seconds" => {
                    let s: u32 = value("a number")?
                        .parse()
                        .map_err(|_| "--seconds: not a number")?;
                    if !matches!(o.mode, Mode::Replay { .. }) {
                        return Err("--seconds is for replay".into());
                    }
                    o.mode = Mode::Replay {
                        seconds: s.clamp(REPLAY_MIN, REPLAY_MAX),
                    };
                }
                "--output" => target = Some(Target::Output(value("a name")?)),
                "--window" => {
                    target = Some(Target::Window(
                        value("an id")?.parse().map_err(|_| "--window: not an id")?,
                    ))
                }
                "--region" => {
                    target = Some(Target::Region(
                        Rect::parse(&value("X,Y,WxH")?).ok_or("--region: not X,Y,WxH")?,
                    ))
                }
                "--codec" => {
                    let v = value("h264, h265 or av1")?;
                    o.codec = Codec::from_id(&v).ok_or(format!("unknown codec {v}"))?;
                }
                "--container" => {
                    let v = value("mp4 or mkv")?;
                    o.container = Container::from_id(&v).ok_or(format!("unknown container {v}"))?;
                }
                "--quality" => {
                    let v = value("a quality")?;
                    o.quality = Quality::from_id(&v).ok_or(format!("unknown quality {v}"))?;
                }
                "--fps" => {
                    let v: u32 = value("a number")?.parse().map_err(|_| "--fps: not a number")?;
                    o.fps = v.clamp(1, 240);
                }
                "--cursor" => o.cursor = true,
                "--no-cursor" => o.cursor = false,
                "--system-audio" => o.system_audio = true,
                "--mic" => o.microphone = true,
                "--dir" => dir = Some(PathBuf::from(value("a folder")?)),
                other => return Err(format!("unknown flag {other}")),
            }
        }
        o.target = target.ok_or("what to record? --output, --window or --region")?;
        o.dir = dir.ok_or("--dir is missing")?;
        Ok(o)
    }

    /// The sound tracks a file gets: MP4 mixes everything into one, MKV gives the microphone a
    /// track of its own (board Recording).
    pub fn audio_tracks(&self) -> u32 {
        match (self.system_audio, self.microphone) {
            (false, false) => 0,
            (true, true) if self.container == Container::Mkv => 2,
            _ => 1,
        }
    }
}

/// What the shell writes to a running `hecate-memento`, one per line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Finish the file and exit (a replay buffer just exits).
    Stop,
    Pause,
    Resume,
    /// Replay buffer: write the last moments to a clip.
    Save,
}

impl Command {
    pub fn word(self) -> &'static str {
        match self {
            Command::Stop => "stop",
            Command::Pause => "pause",
            Command::Resume => "resume",
            Command::Save => "save",
        }
    }

    pub fn parse(line: &str) -> Option<Command> {
        Some(match line.trim() {
            "stop" | "quit" => Command::Stop,
            "pause" => Command::Pause,
            "resume" => Command::Resume,
            "save" => Command::Save,
            _ => return None,
        })
    }
}

/// What `hecate-memento` prints, one JSON object per line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// Running. `path` is the file a recording writes (none for a replay buffer).
    Started {
        path: Option<String>,
        /// The GStreamer encoder in use (`vah264enc`, `x264enc`).
        encoder: String,
        /// The codec really used: a codec the GPU can't encode falls back to H.264.
        codec: Codec,
        width: u32,
        height: u32,
        /// Why the codec or encoder isn't the one asked for, if it isn't.
        fallback: Option<String>,
    },
    Paused,
    Resumed,
    /// The replay buffer: what it holds now (sent every few seconds while it changes).
    Buffered {
        seconds: f64,
        bytes: u64,
    },
    /// A clip from the replay buffer is on disk.
    Saved {
        path: String,
        seconds: f64,
        bytes: u64,
    },
    /// Done; a recording's file is complete.
    Stopped {
        path: Option<String>,
        seconds: f64,
        bytes: u64,
    },
    /// Something failed; `fatal` means the run ends (a `stopped` follows).
    Error {
        message: String,
        fatal: bool,
    },
}

impl Event {
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn parse(line: &str) -> Option<Event> {
        serde_json::from_str(line.trim()).ok()
    }
}

/// Video bit rate in kbit/s for this size, rate and quality.
pub fn video_kbps(codec: Codec, quality: Quality, width: u32, height: u32, fps: u32) -> u32 {
    let bits =
        width as f64 * height as f64 * fps.max(1) as f64 * quality.bits_per_pixel() * codec.efficiency();
    ((bits / 1000.0).round() as u32).max(200)
}

/// Each sound track's bit rate in kbit/s (AAC in MP4, Opus in MKV).
pub fn audio_kbps(container: Container) -> u32 {
    match container {
        Container::Mp4 => 192,
        Container::Mkv => 160,
    }
}

/// How far apart keyframes are, in seconds. A clip starts on one, so it holds up to this much
/// more than asked for.
pub const KEYFRAME_SECONDS: u32 = 1;

/// The memory a replay buffer of `seconds` takes, in bytes, at this size, rate, codec and
/// quality, with `tracks` sound tracks (shown in Settings before it is turned on).
#[allow(clippy::too_many_arguments)]
pub fn replay_bytes(
    codec: Codec,
    quality: Quality,
    container: Container,
    width: u32,
    height: u32,
    fps: u32,
    tracks: u32,
    seconds: u32,
) -> u64 {
    let kbps =
        video_kbps(codec, quality, width, height, fps) as f64 + (tracks * audio_kbps(container)) as f64;
    let held = seconds as f64 + KEYFRAME_SECONDS as f64;
    // packets carry a little bookkeeping each
    (kbps * 1000.0 / 8.0 * held * 1.03) as u64
}

/// `68 MiB`, `1.3 GiB`.
pub fn human_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KIB * KIB {
        format!("{} KiB", (b / KIB).ceil() as u64)
    } else if b < KIB * KIB * KIB {
        format!("{} MiB", (b / KIB / KIB).round() as u64)
    } else {
        format!("{:.1} GiB", b / KIB / KIB / KIB)
    }
}

/// `30 s`, `2 min`, `1 min 30 s`.
pub fn human_seconds(seconds: u32) -> String {
    let (m, s) = (seconds / 60, seconds % 60);
    match (m, s) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

/// `02:14`, `1:02:14`.
pub fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// The user's videos folder: `XDG_VIDEOS_DIR` from `user-dirs.dirs`, else `~/Videos`.
pub fn videos_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into());
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| user_dir(&text, "XDG_VIDEOS_DIR", &home))
        .unwrap_or_else(|| home.join("Videos"))
}

/// One entry of `user-dirs.dirs` (`XDG_VIDEOS_DIR="$HOME/videos"`).
pub fn user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    text.lines().find_map(|l| {
        let v = l.trim().strip_prefix(key)?.trim_start().strip_prefix('=')?;
        let v = v.trim().trim_matches('"');
        let path = match v.strip_prefix("$HOME") {
            Some(rest) => home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(v),
        };
        // `$HOME/` alone means "not set" (xdg-user-dirs disables a folder that way)
        (path != home && path.is_absolute()).then_some(path)
    })
}

/// A folder from the config: empty means `default`, `~/` is the home folder.
pub fn folder(configured: &str, default: impl FnOnce() -> PathBuf) -> PathBuf {
    let c = configured.trim();
    if c.is_empty() {
        return default();
    }
    match c.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/".into())
            .join(rest),
        None if c == "~" => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/".into()),
        None => PathBuf::from(c),
    }
}

/// Where recordings go by default: `<videos>/recordings`.
pub fn default_recordings_dir() -> PathBuf {
    videos_dir().join("recordings")
}

/// Where replay clips go by default: `<videos>/clips`.
pub fn default_clips_dir() -> PathBuf {
    videos_dir().join("clips")
}

/// `rec-2026-12-12_20-41-07.mp4` in `dir` (or `clip-…`), local time, made unique.
pub fn file_name(dir: &Path, mode: Mode, container: Container, unix_seconds: i64) -> PathBuf {
    let prefix = match mode {
        Mode::Record => "rec",
        Mode::Replay { .. } => "clip",
    };
    let stamp = local_stamp(unix_seconds);
    let ext = container.extension();
    let first = dir.join(format!("{prefix}-{stamp}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| dir.join(format!("{prefix}-{stamp}-{n}.{ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// `2026-12-12_20-41-07` in local time.
pub fn local_stamp(unix_seconds: i64) -> String {
    let t = unix_seconds as libc::time_t;
    // SAFETY: localtime_r writes only into `tm`, which lives on this stack frame.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if !ok {
        return unix_seconds.to_string();
    }
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

#[cfg(test)]
mod tests;
